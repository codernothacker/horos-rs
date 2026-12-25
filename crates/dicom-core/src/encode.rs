//! Compression without loss: JPEG 2000 with the reversible transforms, for
//! 1.2.840.10008.1.2.4.90.

use crate::error::{DicomError, Result};
use crate::image::Photometric;
use crate::pixel::StoredFrame;

const CODEC: &str = "JPEG 2000";
/// The code stream says how many bits a sample has; more than these no decoder can be
/// expected to give back.
const MOST_BITS: u32 = 16;
/// Where the SIZ segment says what the first component is like: after SOC, the marker, its
/// length, the capabilities, eight sizes and the number of components.
const COMPONENTS: usize = 2 + 2 + 2 + 2 + 8 * 4 + 2;
const SIGNED: u8 = 0x80;

/// One frame as a JPEG 2000 code stream that gives back every sample. RGB is stored with the
/// reversible colour transform, so its Photometric Interpretation is YBR_RCT in the file; that
/// of all others stays.
///
/// The caller compares what [`crate::DicomFile::decode_stored`] makes of it, as with any other
/// codec.
pub fn encode_jpeg_2000(frame: &StoredFrame) -> Result<Vec<u8>> {
    let image = &frame.image;
    let refuse = |why: &str| Err(DicomError::Unsupported(format!("{CODEC} for {why}")));
    if image.bits_stored == 0 || image.bits_stored > MOST_BITS {
        return refuse("more than 16 bits");
    }
    if !matches!(image.samples_per_pixel, 1 | 3) || frame.drops_overlay {
        return refuse("this kind of pixels");
    }
    let bytes = (image.bits_allocated / 8) as usize;
    let components = image.samples_per_pixel as usize;
    let pixels = usize::try_from(image.pixels()).unwrap_or(usize::MAX);
    let needed = pixels.checked_mul(components * bytes);
    if !matches!(bytes, 1 | 2) || pixels == 0 || needed != Some(frame.data.len()) {
        return refuse("this layout");
    }
    // openjp2 0.7.2 loses the sign of what it compresses. Unsigned samples are moved down by
    // half their range before the transform, so signed ones that are moved up by as much give
    // the very same code. Only the header has to say then that they are signed.
    let up = if image.signed {
        1 << (image.bits_stored - 1)
    } else {
        0
    };
    let stored = |at: &[u8]| match (bytes, image.signed) {
        (1, false) => i32::from(at[0]),
        (1, true) => i32::from(at[0] as i8),
        (_, false) => i32::from(u16::from_le_bytes([at[0], at[1]])),
        (_, true) => i32::from(i16::from_le_bytes([at[0], at[1]])),
    };
    let sample = |i: usize| {
        let at = &frame.data[i * bytes..];
        up + stored(at)
    };
    let planes = (0..components).map(|c| openjp2::CoreImageComp {
        dx: 1,
        dy: 1,
        w: image.columns,
        h: image.rows,
        prec: image.bits_stored,
        bpp: image.bits_stored,
        data: (0..pixels).map(|p| sample(p * components + c)).collect(),
        ..Default::default()
    });
    let rgb = image.photometric == Photometric::Rgb;
    let core = openjp2::CoreImage {
        x1: image.columns,
        y1: image.rows,
        numcomps: components as u32,
        color_space: match components {
            1 => openjp2::ColorSpace::Gray,
            _ if rgb => openjp2::ColorSpace::Srgb,
            _ => openjp2::ColorSpace::Unknown,
        },
        comps: planes.collect(),
        ..Default::default()
    };
    // A resolution halves the image, and none may be smaller than one pixel.
    let halves = image.rows.min(image.columns).ilog2();
    let mut how = openjp2::EncodeParameters::new()
        .num_resolutions(halves.min(5) + 1)
        .irreversible(false);
    how.low_level().tcp_mct = u8::from(rgb) as _;
    let mut code = openjp2::Image::from_core_image(core)
        .encode(how)
        .map_err(|e| DicomError::codec(CODEC, e))?;
    for n in 0..components {
        let depth = code.get_mut(COMPONENTS + 3 * n);
        let depth = depth.filter(|d| u32::from(**d) + 1 == image.bits_stored);
        let depth = depth.ok_or_else(|| DicomError::codec(CODEC, "another header"))?;
        *depth |= if image.signed { SIGNED } else { 0 };
    }
    Ok(code)
}
