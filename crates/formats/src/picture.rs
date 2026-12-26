//! JPEG and PNG, and what they have in common with the pages of a TIFF file.

use image::codecs::{jpeg::JpegDecoder, png::PngDecoder};
use image::metadata::Orientation;
use image::{ColorType, ImageDecoder, ImageError, Limits};
use std::fs::File;
use std::io::BufReader;
use std::path::Path;

use crate::{Error, Kind, MAX_VALUES, PREVIEW, Page, Picture, Preview, Result, ValueKind, sizes};

pub const TURNED: &str = "Turned upright as the file says.";
pub const ON_WHITE: &str = "Transparent parts were put on white.";
pub const EIGHT_BITS: &str = "Colours with 16 bits were rounded to 8 bits.";
pub const FROM_CMYK: &str = "Colours for printing (CMYK) were converted to RGB.";

/// For the decoders, beside the picture itself.
const WORK: u64 = 256 << 20;

fn failed(e: ImageError) -> Error {
    match e {
        ImageError::IoError(e) => e.into(),
        ImageError::Limits(_) => Error::TooLarge("the picture"),
        ImageError::Unsupported(_) => {
            Error::Unsupported("a way of storing pictures that is rarely used")
        }
        _ => Error::Damaged,
    }
}

type Decoder = Box<dyn ImageDecoder>;

fn open(path: &Path, kind: Kind) -> Result<Decoder> {
    let file = BufReader::new(File::open(path)?);
    let mut decoder: Decoder = match kind {
        Kind::Png => {
            let mut limits = Limits::no_limits();
            limits.max_alloc = Some(WORK);
            Box::new(PngDecoder::with_limits(file, limits).map_err(failed)?)
        }
        _ => Box::new(JpegDecoder::new(file).map_err(failed)?),
    };
    let (width, height) = decoder.dimensions();
    check(width, height, decoder.color_type().channel_count().into())?;
    let mut limits = Limits::no_limits();
    limits.max_alloc = Some(decoder.total_bytes() + WORK);
    decoder.set_limits(limits).map_err(failed)?;
    Ok(decoder)
}

/// DICOM has 16 bits for each side.
pub fn check(width: u32, height: u32, values: u64) -> Result<()> {
    let side = |n: u32| (1..=65_535).contains(&n);
    if width == 0 || height == 0 {
        return Err(Error::Damaged);
    }
    let all = u64::from(width) * u64::from(height) * values.max(1);
    match side(width) && side(height) && all <= MAX_VALUES {
        true => Ok(()),
        false => Err(Error::TooLarge(
            "a side may have 65535 pixels, and an image 268 million values",
        )),
    }
}

/// Of the picture when it is upright.
pub fn size(path: &Path, kind: Kind) -> Result<Page> {
    let mut decoder = open(path, kind)?;
    let (width, height) = decoder.dimensions();
    let way = decoder.orientation().map_err(failed)?;
    let (width, height) = turned_size(width, height, way);
    Ok(Page {
        width,
        height,
        index: 0,
    })
}

pub fn turned_size(width: u32, height: u32, way: Orientation) -> (u32, u32) {
    match way {
        Orientation::Rotate90
        | Orientation::Rotate270
        | Orientation::Rotate90FlipH
        | Orientation::Rotate270FlipH => (height, width),
        _ => (width, height),
    }
}

pub fn read(path: &Path, kind: Kind) -> Result<Picture> {
    let mut decoder = open(path, kind)?;
    let (width, height) = decoder.dimensions();
    let color = decoder.color_type();
    let way = decoder.orientation().map_err(failed)?;
    let mut bytes = vec![0; decoder.total_bytes() as usize];
    decoder.read_image_boxed(&mut bytes).map_err(failed)?;
    // The decoders give 16 bits in the order of this computer.
    let wide = |bytes: Vec<u8>| -> Vec<u16> {
        let pairs = bytes.as_chunks::<2>().0;
        pairs.iter().map(|b| u16::from_ne_bytes(*b)).collect()
    };
    let gray = |v: &[u16]| v.iter().flat_map(|v| v.to_le_bytes()).collect();
    let mut changes = Vec::new();
    let (kind_of, bytes) = match color {
        ColorType::L8 => (ValueKind::U8, bytes),
        ColorType::L16 => (ValueKind::U16, gray(&wide(bytes))),
        ColorType::Rgb8 => (ValueKind::Rgb8, bytes),
        ColorType::La8 => (ValueKind::U8, on_white::<2>(&bytes, false, &mut changes)),
        ColorType::Rgba8 => (ValueKind::Rgb8, on_white::<4>(&bytes, false, &mut changes)),
        ColorType::La16 => {
            let all = on_white_wide::<2>(&wide(bytes), false, &mut changes);
            (ValueKind::U16, gray(&all))
        }
        ColorType::Rgb16 => (ValueKind::Rgb8, narrow(&wide(bytes), &mut changes)),
        ColorType::Rgba16 => {
            let all = on_white_wide::<4>(&wide(bytes), false, &mut changes);
            (ValueKind::Rgb8, narrow(&all, &mut changes))
        }
        _ => return Err(Error::Unsupported("the kind of its colours")),
    };
    let mut picture = Picture {
        width,
        height,
        kind: kind_of,
        bytes,
        changes,
        lossy: None,
    };
    if kind == Kind::Jpeg {
        let stored = std::fs::metadata(path)?.len().max(1);
        picture.lossy = Some(picture.bytes.len() as f64 / stored as f64);
    }
    turn(&mut picture, way);
    Ok(picture)
}

/// What is seen of a value before white, rounded.
fn over(value: u32, alpha: u32, most: u32, mixed: bool) -> u32 {
    if mixed {
        return (value + most - alpha).min(most);
    }
    let [value, alpha, most] = [value, alpha, most].map(u64::from);
    ((value * alpha + most * (most - alpha) + most / 2) / most) as u32
}

/// Without the last of `N` values, which says how much is seen of the pixel:
/// colours in front of white. With `mixed` they were multiplied with how much is seen of them.
pub fn on_white<const N: usize>(
    bytes: &[u8],
    mixed: bool,
    changes: &mut Vec<&'static str>,
) -> Vec<u8> {
    let pixels = bytes.as_chunks::<N>().0;
    if pixels.iter().any(|p| p[N - 1] < 255) {
        changes.push(ON_WHITE);
    }
    let one = |p: &[u8; N]| {
        let p = *p;
        (0..N - 1).map(move |i| over(p[i].into(), p[N - 1].into(), 255, mixed) as u8)
    };
    pixels.iter().flat_map(one).collect()
}

pub fn on_white_wide<const N: usize>(
    all: &[u16],
    mixed: bool,
    changes: &mut Vec<&'static str>,
) -> Vec<u16> {
    let pixels = all.as_chunks::<N>().0;
    if pixels.iter().any(|p| p[N - 1] < u16::MAX) {
        changes.push(ON_WHITE);
    }
    let one = |p: &[u16; N]| {
        let p = *p;
        (0..N - 1).map(move |i| over(p[i].into(), p[N - 1].into(), 65_535, mixed) as u16)
    };
    pixels.iter().flat_map(one).collect()
}

/// Each colour to the nearest of 8 bits.
pub fn narrow(all: &[u16], changes: &mut Vec<&'static str>) -> Vec<u8> {
    changes.push(EIGHT_BITS);
    let near = |v: &u16| ((u32::from(*v) * 255 + 32_767) / 65_535) as u8;
    all.iter().map(near).collect()
}

/// Turns or mirrors the pixels.
pub fn turn(picture: &mut Picture, way: Orientation) {
    // Which pixel of the file comes to x, y.
    type From = fn(usize, usize, usize, usize) -> (usize, usize);
    let from: From = match way {
        Orientation::NoTransforms => return,
        Orientation::FlipHorizontal => |x, y, w, _| (w - 1 - x, y),
        Orientation::Rotate180 => |x, y, w, h| (w - 1 - x, h - 1 - y),
        Orientation::FlipVertical => |x, y, _, h| (x, h - 1 - y),
        // The others lie: rows of the file become columns. Exif 5 to 8.
        Orientation::Rotate90FlipH => |x, y, _, _| (y, x),
        Orientation::Rotate90 => |x, y, _, h| (y, h - 1 - x),
        Orientation::Rotate270FlipH => |x, y, w, h| (w - 1 - y, h - 1 - x),
        Orientation::Rotate270 => |x, y, w, _| (w - 1 - y, x),
    };
    let (w, h) = (picture.width as usize, picture.height as usize);
    let (wide, high) = turned_size(picture.width, picture.height, way);
    let [sample, samples] = sizes(picture.kind);
    let pixel = sample * samples;
    let mut out = Vec::with_capacity(picture.bytes.len());
    for y in 0..high as usize {
        for x in 0..wide as usize {
            let (x, y) = from(x, y, w, h);
            let at = (y * w + x) * pixel;
            out.extend_from_slice(&picture.bytes[at..at + pixel]);
        }
    }
    (picture.bytes, picture.width, picture.height) = (out, wide, high);
    picture.changes.push(TURNED);
}

/// Greys from the least to the greatest value of what is shown.
pub fn small(picture: &Picture) -> Preview {
    let (w, h) = (picture.width as usize, picture.height as usize);
    let step = w.max(h).div_ceil(PREVIEW).max(1);
    let [sample, samples] = sizes(picture.kind);
    let rows = picture.bytes.chunks_exact(w * sample * samples);
    let mut values = Vec::new();
    for row in rows.step_by(step) {
        for pixel in row.chunks_exact(sample * samples).step_by(step) {
            values.extend(pixel.chunks_exact(sample).map(|v| value(picture.kind, v)));
        }
    }
    let known = values.iter().filter(|v| v.is_finite());
    let range = known.fold([f64::INFINITY, f64::NEG_INFINITY], |[a, b], v| {
        [a.min(*v), b.max(*v)]
    });
    let colour = picture.kind == ValueKind::Rgb8;
    let [low, high] = if colour { [0.0, 255.0] } else { range };
    // Halves, because the whole distance may be more than there are numbers.
    let wide = high / 2.0 - low / 2.0;
    let shade = |v: f64| match () {
        _ if !v.is_finite() => 0,
        _ if wide > 0.0 => ((v / 2.0 - low / 2.0) / wide * 255.0).round() as u8,
        _ => 128,
    };
    let rgb = match colour {
        true => values.into_iter().map(shade).collect(),
        false => values.into_iter().flat_map(|v| [shade(v); 3]).collect(),
    };
    Preview {
        size: [w.div_ceil(step) as u32, h.div_ceil(step) as u32],
        rgb,
        range,
    }
}

/// One value, little endian.
pub fn value(kind: ValueKind, b: &[u8]) -> f64 {
    match (kind, b) {
        (ValueKind::U8 | ValueKind::Rgb8, [a, ..]) => (*a).into(),
        (ValueKind::I8, [a, ..]) => (*a as i8).into(),
        (ValueKind::U16, [a, b, ..]) => u16::from_le_bytes([*a, *b]).into(),
        (ValueKind::I16, [a, b, ..]) => i16::from_le_bytes([*a, *b]).into(),
        (ValueKind::U32, [a, b, c, d, ..]) => u32::from_le_bytes([*a, *b, *c, *d]).into(),
        (ValueKind::I32, [a, b, c, d, ..]) => i32::from_le_bytes([*a, *b, *c, *d]).into(),
        (ValueKind::F32, [a, b, c, d, ..]) => f32::from_le_bytes([*a, *b, *c, *d]).into(),
        (ValueKind::F64, _) => b.first_chunk().map_or(f64::NAN, |b| f64::from_le_bytes(*b)),
        _ => f64::NAN,
    }
}
