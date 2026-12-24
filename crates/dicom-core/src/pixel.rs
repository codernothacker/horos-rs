//! From stored samples to modality values or RGBA.

use std::sync::Arc;

use viewer_types::Pixels;

use crate::codec::{Decoded, Samples};
use crate::error::{DicomError, Result};
use crate::image::{ImageInfo, Photometric, Rescale};
use crate::lut::{ModalityLut, Palette};

/// Bytes of one native frame and the offset, in bits, where it starts.
pub(crate) fn native_frame_bits(image: &ImageInfo, frame: u32, full_422: bool) -> (u64, u64) {
    let samples = if image.photometric == Photometric::YbrFull422 && !full_422 {
        2
    } else {
        u64::from(image.samples_per_pixel)
    };
    // At most 2^32 pixels * 3 samples * 64 bits, times 2^32 frames.
    let bits = image.pixels() * samples * u64::from(image.bits_allocated);
    (bits, bits.saturating_mul(u64::from(frame)))
}

/// Turn little-endian native cells into samples. `first_bit` is non-zero only
/// for 1-bit images whose frames do not start on a byte.
pub(crate) fn unpack_native(
    bytes: &[u8],
    first_bit: u32,
    image: &ImageInfo,
    full_422: bool,
) -> Result<Decoded> {
    let samples = match image.bits_allocated {
        1 => {
            let n = image.pixels() * u64::from(image.samples_per_pixel);
            Samples::U8(
                (u64::from(first_bit)..u64::from(first_bit) + n)
                    .map(|i| bytes[(i / 8) as usize] >> (i % 8) & 1)
                    .collect(),
            )
        }
        8 => Samples::U8(bytes.to_vec()),
        16 => Samples::U16(
            bytes
                .as_chunks::<2>()
                .0
                .iter()
                .map(|b| u16::from_le_bytes(*b))
                .collect(),
        ),
        32 => Samples::U32(
            bytes
                .as_chunks::<4>()
                .0
                .iter()
                .map(|b| u32::from_le_bytes(*b))
                .collect(),
        ),
        other => return Err(DicomError::Unsupported(format!("{other} bits allocated"))),
    };
    let subsampled = image.photometric == Photometric::YbrFull422 && !full_422;
    let samples = match samples {
        s if !subsampled => s,
        Samples::U8(v) if image.columns.is_multiple_of(2) && !image.planar => {
            // PS3.3 C.7.6.3.1.2: Y1 Y2 Cb Cr for each pair of pixels.
            let mut out = Vec::with_capacity(v.len() / 2 * 3);
            for g in v.as_chunks::<4>().0 {
                out.extend_from_slice(&[g[0], g[2], g[3], g[1], g[2], g[3]]);
            }
            Samples::U8(out)
        }
        _ => {
            return Err(DicomError::Unsupported(
                "this layout of native YBR_FULL_422".into(),
            ));
        }
    };
    Ok(Decoded {
        samples,
        planar: image.planar && image.samples_per_pixel > 1,
        shift: image.high_bit + 1 - image.bits_stored,
        photometric: image.photometric,
    })
}

/// Floating point pixel data, which has no stored-bits interpretation.
pub(crate) fn float_values(bytes: &[u8], double: bool, rescale: &Rescale) -> Pixels {
    let scale = |v: f64| (v * rescale.slope + rescale.intercept) as f32;
    Pixels::Gray(if double {
        bytes
            .as_chunks::<8>()
            .0
            .iter()
            .map(|b| scale(f64::from_le_bytes(*b)))
            .collect()
    } else {
        bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|b| scale(f64::from(f32::from_le_bytes(*b))))
            .collect()
    })
}

/// Reads the stored bits of a cell.
#[derive(Clone, Copy)]
struct Cell {
    shift: u32,
    bits: u32,
    signed: bool,
}

impl Cell {
    fn raw(self, cell: u32) -> u32 {
        (cell >> self.shift) & (u32::MAX >> (32 - self.bits))
    }

    fn value(self, cell: u32) -> i64 {
        let raw = self.raw(cell);
        if self.signed {
            let unused = 32 - self.bits;
            i64::from((raw << unused) as i32 >> unused)
        } else {
            i64::from(raw)
        }
    }

    fn to_8_bits(self, cell: u32) -> u8 {
        let raw = self.raw(cell);
        if self.bits > 8 {
            (raw >> (self.bits - 8)) as u8
        } else {
            raw as u8
        }
    }
}

/// One frame of decompressed samples, before the modality LUT or rescale, the
/// palette, colour conversion and VOI. For writing uncompressed files.
#[derive(Clone, Debug)]
pub struct StoredFrame {
    /// Little-endian samples of `image.bits_allocated` bits, by pixel, without
    /// padding. The value sits in the low bits, sign- or zero-extended.
    pub data: Vec<u8>,
    /// Describes `data`, so it can differ from [`crate::DicomFile::image`]:
    /// the high bit is always `bits_stored - 1`, colours are never planar,
    /// chroma is not subsampled (YBR_FULL_422 becomes YBR_FULL), decoded
    /// JPEG 2000 is RGB, and 1-bit cells become bytes. `frames` still counts
    /// the frames of the file.
    pub image: ImageInfo,
    /// The header places an overlay plane in the unused bits of the pixel
    /// cells. `data` no longer has it, so a file written with the old header
    /// would lose the overlay.
    pub drops_overlay: bool,
}

pub(crate) fn to_stored(
    decoded: &Decoded,
    image: &ImageInfo,
    drops_overlay: bool,
) -> Result<StoredFrame> {
    let photometric = match decoded.photometric {
        Photometric::YbrFull422 => Photometric::YbrFull,
        Photometric::YbrJpeg2000 => return Err(jpeg_2000_colour()),
        Photometric::YbrPartial420 => return Err(partial_420()),
        other => other,
    };
    let bits_allocated = image.bits_allocated.max(8);
    let cell = Cell {
        shift: decoded.shift,
        bits: image.bits_stored,
        signed: image.signed,
    };
    let data = match &decoded.samples {
        Samples::U8(v) => stored_bytes(v, decoded.planar, cell, image, bits_allocated),
        Samples::U16(v) => stored_bytes(v, decoded.planar, cell, image, bits_allocated),
        Samples::U32(v) => stored_bytes(v, decoded.planar, cell, image, bits_allocated),
    }?;
    Ok(StoredFrame {
        data,
        image: ImageInfo {
            photometric,
            planar: false,
            bits_allocated,
            high_bit: image.bits_stored - 1,
            ..*image
        },
        drops_overlay,
    })
}

fn stored_bytes<T: Copy + Into<u32>>(
    cells: &[T],
    planar: bool,
    cell: Cell,
    image: &ImageInfo,
    bits_allocated: u32,
) -> Result<Vec<u8>> {
    let pixels = image.pixels() as usize;
    let components = image.samples_per_pixel as usize;
    let needed = pixels * components;
    let cells = checked(cells, needed)?;
    let size = (bits_allocated / 8) as usize;
    let mut out = Vec::with_capacity(needed * size);
    for i in 0..needed {
        let at = if planar {
            i / components + i % components * pixels
        } else {
            i
        };
        let value = cell.value(cells[at].into());
        out.extend_from_slice(&value.to_le_bytes()[..size]);
    }
    Ok(out)
}

fn checked<T>(cells: &[T], needed: usize) -> Result<&[T]> {
    cells.get(..needed).ok_or(DicomError::Truncated {
        needed: needed as u64,
        available: cells.len() as u64,
    })
}

fn jpeg_2000_colour() -> DicomError {
    DicomError::Unsupported("YBR_ICT and YBR_RCT outside JPEG 2000".into())
}

pub(crate) fn partial_420() -> DicomError {
    DicomError::Unsupported("YBR_PARTIAL_420 outside video".into())
}

/// How stored values become modality values or colours.
pub(crate) struct Tables {
    pub rescale: Rescale,
    /// Used instead of `rescale` when present.
    pub modality: Option<ModalityLut>,
    pub palette: Option<Palette>,
}

pub(crate) fn to_pixels(decoded: &Decoded, image: &ImageInfo, tables: &Tables) -> Result<Pixels> {
    match &decoded.samples {
        Samples::U8(v) => convert(v, decoded, image, tables),
        Samples::U16(v) => convert(v, decoded, image, tables),
        Samples::U32(v) => convert(v, decoded, image, tables),
    }
}

fn convert<T: Copy + Into<u32>>(
    cells: &[T],
    decoded: &Decoded,
    image: &ImageInfo,
    tables: &Tables,
) -> Result<Pixels> {
    let cell = Cell {
        shift: decoded.shift,
        bits: image.bits_stored,
        signed: image.signed,
    };
    let pixels = image.pixels() as usize;
    let cells = checked(cells, pixels * image.samples_per_pixel as usize)?;
    let rgb = match decoded.photometric {
        Photometric::Monochrome1 | Photometric::Monochrome2 => {
            if let Some(lut) = &tables.modality {
                let value = |c: &T| lut.value(cell.value((*c).into()));
                return Ok(Pixels::Gray(cells[..pixels].iter().map(value).collect()));
            }
            let (slope, intercept) = (tables.rescale.slope, tables.rescale.intercept);
            let values: Arc<[f32]> = cells[..pixels]
                .iter()
                .map(|c| (cell.value((*c).into()) as f64 * slope + intercept) as f32)
                .collect();
            return Ok(Pixels::Gray(values));
        }
        Photometric::Palette => {
            let palette = tables
                .palette
                .as_ref()
                .ok_or_else(|| DicomError::Unsupported("palette without tables".into()))?;
            let mut out = Vec::with_capacity(pixels * 4);
            for c in &cells[..pixels] {
                let [r, g, b] = palette.color(cell.value((*c).into()));
                out.extend_from_slice(&[r, g, b, 255]);
            }
            return Ok(Pixels::Rgba8(out.into()));
        }
        Photometric::Rgb => true,
        Photometric::YbrFull | Photometric::YbrFull422 => false,
        Photometric::YbrJpeg2000 => return Err(jpeg_2000_colour()),
        Photometric::YbrPartial420 => return Err(partial_420()),
    };
    let (pixel_step, plane_step) = if decoded.planar { (1, pixels) } else { (3, 1) };
    let mut out = Vec::with_capacity(pixels * 4);
    for i in 0..pixels {
        let stored = [0, 1, 2].map(|p| cells[i * pixel_step + p * plane_step].into());
        let [r, g, b] = if rgb {
            stored.map(|v| cell.to_8_bits(v))
        } else if cell.bits <= 8 {
            let [y, cb, cr] = stored.map(|v| cell.to_8_bits(v));
            ybr_to_rgb(y, cb, cr)
        } else {
            wide_ybr_to_rgb(stored.map(|v| cell.raw(v)), cell.bits)
        };
        out.extend_from_slice(&[r, g, b, 255]);
    }
    Ok(Pixels::Rgba8(out.into()))
}

/// Inverse of the YBR_FULL equations in PS3.3 C.7.6.3.1.2.
fn ybr_to_rgb(y: u8, cb: u8, cr: u8) -> [u8; 3] {
    let (y, cb, cr) = (f32::from(y), f32::from(cb) - 128.0, f32::from(cr) - 128.0);
    [
        y + 1.402 * cr,
        y - 0.344_136 * cb - 0.714_136 * cr,
        y + 1.772 * cb,
    ]
    .map(|v| v.round() as u8) // `as` saturates
}

/// The same for more than 8 bits, reduced to 8 only after the conversion.
fn wide_ybr_to_rgb([y, cb, cr]: [u32; 3], bits: u32) -> [u8; 3] {
    let half = f64::from(1u32 << (bits - 1));
    let (y, cb, cr) = (f64::from(y), f64::from(cb) - half, f64::from(cr) - half);
    [
        y + 1.402 * cr,
        y - 0.344_136 * cb - 0.714_136 * cr,
        y + 1.772 * cb,
    ]
    .map(|v| ((v.round() as u32).min(u32::MAX >> (32 - bits)) >> (bits - 8)) as u8)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cells_with_sign_and_high_bit() {
        // 12 bits stored at bits 2..=13, with other bits set around them.
        let cell = Cell {
            shift: 2,
            bits: 12,
            signed: true,
        };
        assert_eq!(cell.value(0xC003 | 0xFFF << 2), -1);
        assert_eq!(cell.value(0x800 << 2), -2048);
        assert_eq!(cell.value(0xC003 | 0x7FF << 2), 2047);
        let full = Cell {
            shift: 0,
            bits: 32,
            signed: true,
        };
        assert_eq!(full.value(u32::MAX), -1);
    }

    #[test]
    fn ybr_primaries() {
        assert_eq!(ybr_to_rgb(76, 85, 255), [254, 0, 0]);
        assert_eq!(ybr_to_rgb(255, 128, 128), [255, 255, 255]);
        assert_eq!(ybr_to_rgb(0, 128, 128), [0, 0, 0]);
        // 12 bits. The exact sums are 4081.1, 1.3 and 0.1, then out of range.
        assert_eq!(wide_ybr_to_rgb([1221, 1359, 4088], 12), [255, 0, 0]);
        assert_eq!(wide_ybr_to_rgb([4095, 2048, 4095], 12), [255, 164, 255]);
        assert_eq!(wide_ybr_to_rgb([0, 0, 0], 12), [0, 135, 0]);
        assert_eq!(wide_ybr_to_rgb([800, 2048, 2048], 12), [50, 50, 50]);
        // Reducing to 8 bits before the conversion would give 0.
        assert_eq!(wide_ybr_to_rgb([15, 2063, 2063], 12)[0], 2);
        assert_eq!(wide_ybr_to_rgb([u32::MAX, 1 << 31, 1 << 31], 32), [255; 3]);
    }
}
