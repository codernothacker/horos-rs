//! TIFF files. Each page becomes an image of its own, as pages may have different sizes.

use image::metadata::Orientation;
use std::fs::File;
use std::io::BufReader;
use std::path::Path;
use tiff::decoder::{Decoder, DecodingResult, Limits};
use tiff::tags::{CompressionMethod, Tag};
use tiff::{ColorType, TiffError};

use crate::picture::{self, narrow, on_white, on_white_wide, turned_size};
use crate::{Error, MAX_VALUES, Page, Picture, Result, ValueKind};

/// Without a sum of the pages, files whose pages point at each other would not end.
const MAX_PAGES: usize = 10_000;
const FLIPPED: &str = "Black and white were turned round, as the file says that 0 is white.";
const FROM_YCC: &str = "Its colours (YCbCr) were converted to RGB.";
/// Bit of New Subfile Type for a smaller version of another page.
const SMALLER: u32 = 1;

type Tiff = Decoder<BufReader<File>>;

fn failed(e: TiffError) -> Error {
    match e {
        TiffError::IoError(e) => e.into(),
        TiffError::LimitsExceeded => Error::TooLarge("the picture"),
        TiffError::UnsupportedError(_) => Error::Unsupported("its colours or its compression"),
        _ => Error::Damaged,
    }
}

fn open(path: &Path) -> Result<Tiff> {
    let decoder = Decoder::new(BufReader::new(File::open(path)?)).map_err(failed)?;
    Ok(decoder.with_limits(limits(FIELD)))
}

/// Bytes in memory for what a field says. Places of the smallest tiles, 16 x 16 pixels, of the
/// largest picture need half of it.
const FIELD: usize = 64 << 20;

/// The library takes the limit for pictures for the fields, too, whatever `ifd_value_size` says,
/// and makes 32 bytes of each byte. So a file of some bytes could ask for 2 GB.
fn limits(decoded: usize) -> Limits {
    let mut limits = Limits::default();
    limits.decoding_buffer_size = decoded;
    limits.intermediate_buffer_size = MAX_VALUES as usize;
    limits.ifd_value_size = FIELD;
    limits
}

fn way(tiff: &mut Tiff) -> Result<Orientation> {
    let way: Option<u16> = tiff.find_tag_unsigned(Tag::Orientation).map_err(failed)?;
    let way = way.and_then(|w| Orientation::from_exif(w.try_into().ok()?));
    Ok(way.unwrap_or(Orientation::NoTransforms))
}

fn number(tiff: &mut Tiff, tag: Tag) -> Result<Option<u32>> {
    tiff.find_tag_unsigned(tag).map_err(failed)
}

fn samples(color: ColorType) -> Option<u64> {
    Some(match color {
        ColorType::Gray(1 | 2 | 4 | 8 | 16 | 32 | 64) => 1,
        ColorType::RGB(8 | 16) | ColorType::YCbCr(8) => 3,
        ColorType::RGBA(8 | 16) | ColorType::CMYK(8) => 4,
        _ => return None,
    })
}

fn page(tiff: &mut Tiff, index: usize) -> Result<Page> {
    let (width, height) = tiff.dimensions().map_err(failed)?;
    let color = tiff.colortype().map_err(failed)?;
    let values = samples(color).ok_or(Error::Unsupported("its colours"))?;
    picture::check(width, height, values)?;
    let (width, height) = turned_size(width, height, way(tiff)?);
    Ok(Page {
        width,
        height,
        index,
    })
}

/// All pages, and what a person should know.
pub fn pages(path: &Path) -> Result<(Vec<Page>, Option<String>)> {
    let mut tiff = open(path)?;
    let (mut out, mut left) = (Vec::new(), 0);
    for index in 0.. {
        if index >= MAX_PAGES {
            return Err(Error::TooLarge("a file may have 10000 pages"));
        }
        let wrong = |e| Error::Page(index + 1, Box::new(e));
        let small = number(&mut tiff, Tag::NewSubfileType).map_err(wrong)?;
        match small.is_some_and(|t| t & SMALLER != 0) {
            true => left += 1,
            false => out.push(page(&mut tiff, index).map_err(wrong)?),
        }
        if !tiff.more_images() {
            break;
        }
        tiff.next_image()
            .map_err(|e| Error::Page(index + 2, Box::new(failed(e))))?;
    }
    if out.is_empty() {
        return Err(Error::Damaged);
    }
    let note = (left > 0).then(|| match left {
        1 => "A small version of a page is left out.".into(),
        n => format!("{n} small versions of pages are left out."),
    });
    Ok((out, note))
}

/// Values with less than 8 bits, several in a byte. Rows begin with a new byte.
fn spread(packed: &[u8], bits: u8, width: usize) -> Vec<u8> {
    let most = (1_u16 << bits) - 1;
    let row = (width * usize::from(bits)).div_ceil(8);
    let each = 8 / usize::from(bits);
    let mut out = Vec::new();
    for row in packed.chunks_exact(row) {
        out.extend((0..width).map(|x| {
            let shift = 8 - usize::from(bits) * (x % each + 1);
            let value = u16::from(row[x / each]) >> shift & most;
            (value * 255 / most) as u8
        }));
    }
    out
}

/// Colours as they are in JPEG files (ITU-R BT.601, all 256 values).
fn from_ycc(bytes: &[u8]) -> Vec<u8> {
    let one = |p: &[u8; 3]| {
        let [y, b, r] = p.map(f32::from);
        let (b, r) = (b - 128.0, r - 128.0);
        [
            y + 1.402 * r,
            y - 0.344_136 * b - 0.714_136 * r,
            y + 1.772 * b,
        ]
        .map(|v| v.round().clamp(0.0, 255.0) as u8)
    };
    bytes.as_chunks::<3>().0.iter().flat_map(one).collect()
}

fn from_cmyk(bytes: &[u8]) -> Vec<u8> {
    let one = |p: &[u8; 4]| {
        let [c, m, y, k] = p.map(|v| 255 - u32::from(v));
        [c, m, y].map(|v| ((v * k + 127) / 255) as u8)
    };
    bytes.as_chunks::<4>().0.iter().flat_map(one).collect()
}

/// The colours of a pixel one after the other, when they are stored in planes.
fn mixed<T: Copy>(all: Vec<T>, planes: usize) -> Vec<T> {
    if planes < 2 {
        return all;
    }
    let one = all.len() / planes;
    let pixel = |i| (0..planes).map(move |p| p * one + i);
    (0..one).flat_map(pixel).map(|i| all[i]).collect()
}

pub fn read(path: &Path, index: usize) -> Result<Picture> {
    let mut tiff = open(path)?;
    tiff.seek_to_image(index).map_err(failed)?;
    page(&mut tiff, index)?;
    let (width, height) = tiff.dimensions().map_err(failed)?;
    let color = tiff.colortype().map_err(failed)?;
    let way = way(&mut tiff)?;
    let [photometric, compression] = {
        let photometric = number(&mut tiff, Tag::PhotometricInterpretation)?;
        [photometric, number(&mut tiff, Tag::Compression)?]
    };
    // Associated alpha.
    let extra: Option<Vec<u16>> = tiff
        .find_tag_unsigned_vec(Tag::ExtraSamples)
        .map_err(failed)?;
    let multiplied = extra.is_some_and(|e| e.first() == Some(&1));
    let jpeg = compression == Some(CompressionMethod::ModernJPEG.to_u16().into());
    let mut data = DecodingResult::U8(Vec::new());
    // The size of the page was compared with MAX_VALUES. A value may have 8 bytes.
    let mut tiff = tiff.with_limits(limits(MAX_VALUES as usize * 8));
    let layout = tiff.read_image_to_buffer(&mut data).map_err(failed)?;
    let mut tiff = tiff.with_limits(limits(FIELD));
    if data.as_buffer(0).as_bytes().len() < layout.complete_len {
        return Err(Error::TooLarge("the picture"));
    }
    let planes = layout.planes;
    let mut changes = Vec::new();
    let c = &mut changes;
    use DecodingResult as D;
    use ValueKind as K;
    /// Little endian.
    macro_rules! bytes {
        ($all:expr) => {
            $all.iter().flat_map(|v| v.to_le_bytes()).collect()
        };
    }
    let wrong = || Error::Unsupported("the kind of its numbers");
    let (kind, bytes): (K, Vec<u8>) = match (color, data) {
        (ColorType::Gray(bits @ (1 | 2 | 4)), D::U8(v)) => {
            (K::U8, spread(&v, bits, width as usize))
        }
        (ColorType::Gray(8), D::U8(v)) => (K::U8, v),
        (ColorType::Gray(_), D::I8(v)) => (K::I8, bytes!(v)),
        (ColorType::Gray(_), D::U16(v)) => (K::U16, bytes!(v)),
        (ColorType::Gray(_), D::I16(v)) => (K::I16, bytes!(v)),
        (ColorType::Gray(_), D::U32(v)) => (K::U32, bytes!(v)),
        (ColorType::Gray(_), D::I32(v)) => (K::I32, bytes!(v)),
        (ColorType::Gray(_), D::F16(v)) => {
            let all: Vec<f32> = v.iter().map(|v| v.to_f32()).collect();
            (K::F32, bytes!(all))
        }
        (ColorType::Gray(_), D::F32(v)) => (K::F32, bytes!(v)),
        (ColorType::Gray(_), D::F64(v)) => (K::F64, bytes!(v)),
        (ColorType::RGB(8), D::U8(v)) => (K::Rgb8, mixed(v, planes)),
        (ColorType::RGB(16), D::U16(v)) => (K::Rgb8, narrow(&mixed(v, planes), c)),
        (ColorType::RGBA(8), D::U8(v)) => {
            (K::Rgb8, on_white::<4>(&mixed(v, planes), multiplied, c))
        }
        (ColorType::RGBA(16), D::U16(v)) => {
            let all = on_white_wide::<4>(&mixed(v, planes), multiplied, c);
            (K::Rgb8, narrow(&all, c))
        }
        (ColorType::CMYK(8), D::U8(v)) => {
            c.push(picture::FROM_CMYK);
            (K::Rgb8, from_cmyk(&mixed(v, planes)))
        }
        // Without JPEG, the colours may be stored for blocks of pixels.
        (ColorType::YCbCr(8), D::U8(v)) if jpeg && planes < 2 => {
            c.push(FROM_YCC);
            (K::Rgb8, from_ycc(&v))
        }
        _ => return Err(wrong()),
    };
    if photometric == Some(0) {
        // The decoder calculates 1 - value for them, which nobody has asked for.
        if matches!(kind, K::F32 | K::F64 | K::I8 | K::I16 | K::I32) {
            return Err(wrong());
        }
        c.push(FLIPPED);
    }
    let [sample, samples] = crate::sizes(kind);
    if bytes.len() != width as usize * height as usize * sample * samples {
        return Err(Error::Damaged);
    }
    let lossy = match jpeg {
        true => {
            let stored: Option<Vec<u64>> = tiff
                .find_tag_unsigned_vec(Tag::StripByteCounts)
                .map_err(failed)?;
            let tiles = tiff
                .find_tag_unsigned_vec(Tag::TileByteCounts)
                .map_err(failed)?;
            let all = stored.or(tiles).unwrap_or_default();
            let stored = all.iter().fold(0_u64, |a, b| a.saturating_add(*b)).max(1);
            Some(bytes.len() as f64 / stored as f64)
        }
        false => None,
    };
    let mut picture = Picture {
        width,
        height,
        kind,
        bytes,
        changes,
        lossy,
    };
    picture::turn(&mut picture, way);
    Ok(picture)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_values_and_planes() {
        assert_eq!(
            spread(&[0b1010_0000, 0b0100_0000], 1, 3),
            [255, 0, 255, 0, 255, 0]
        );
        assert_eq!(
            spread(&[0b00_01_10_11, 0b11_000000], 2, 5),
            [0, 85, 170, 255, 255]
        );
        assert_eq!(spread(&[0x0F, 0x10], 4, 3), [0, 255, 17]);
        assert_eq!(mixed(vec![1, 2, 3, 4, 5, 6], 3), [1, 3, 5, 2, 4, 6]);
    }
}
