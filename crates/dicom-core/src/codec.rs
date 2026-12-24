//! Decoding of one encapsulated frame into samples.

use jpeg_decoder::{ColorTransform, PixelFormat};

use crate::error::{DicomError, Result, contain};
use crate::image::{ImageInfo, Photometric};
use crate::jpeg12;

/// Largest frame, in samples, that a compressed file may ask for. Compressed
/// data can expand without a useful limit, so the file size does not bound it.
pub(crate) const MAX_SAMPLES: u64 = 1 << 28;

/// Compressed formats, by transfer syntax.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Codec {
    Uncompressed,
    Rle,
    Jpeg,
    JpegLs,
    Jpeg2000,
}

impl Codec {
    /// `None` for native (not encapsulated) transfer syntaxes.
    pub fn from_uid(uid: &str) -> Result<Option<Self>> {
        Ok(Some(match uid {
            "1.2.840.10008.1.2"
            | "1.2.840.10008.1.2.1"
            | "1.2.840.10008.1.2.1.99"
            | "1.2.840.10008.1.2.2" => return Ok(None),
            "1.2.840.10008.1.2.1.98" => Self::Uncompressed,
            "1.2.840.10008.1.2.5" => Self::Rle,
            "1.2.840.10008.1.2.4.50"
            | "1.2.840.10008.1.2.4.51"
            | "1.2.840.10008.1.2.4.57"
            | "1.2.840.10008.1.2.4.70" => Self::Jpeg,
            "1.2.840.10008.1.2.4.80" | "1.2.840.10008.1.2.4.81" => Self::JpegLs,
            "1.2.840.10008.1.2.4.90"
            | "1.2.840.10008.1.2.4.91"
            | "1.2.840.10008.1.2.4.201"
            | "1.2.840.10008.1.2.4.202"
            | "1.2.840.10008.1.2.4.203" => Self::Jpeg2000,
            _ => return Err(DicomError::UnsupportedTransferSyntax(uid.to_owned())),
        }))
    }
}

/// Whether the pixel data of this transfer syntax is one film, and not one stream for each
/// frame.
pub fn is_video(transfer_syntax_uid: &str) -> bool {
    unsupported_name(transfer_syntax_uid).is_some_and(|n| n.ends_with("video"))
}

/// Whether this transfer syntax always loses something. JPEG 2000 and the like can do without,
/// and then only the file knows.
pub(crate) fn is_lossy(transfer_syntax_uid: &str) -> bool {
    let baseline = ["1.2.840.10008.1.2.4.50", "1.2.840.10008.1.2.4.51"];
    baseline.contains(&transfer_syntax_uid) || is_video(transfer_syntax_uid)
}

/// What a transfer syntax that is not decoded is called, for the user.
pub(crate) fn unsupported_name(uid: &str) -> Option<&'static str> {
    let number = uid.strip_prefix("1.2.840.10008.1.2.")?;
    // The video formats exist a second time, for streams in many fragments.
    let number = number
        .strip_suffix(".1")
        .filter(|n| n.len() == 5)
        .unwrap_or(number);
    Some(match number {
        "4.52" | "4.54" | "4.56" => "JPEG with arithmetic coding",
        "4.53" | "4.55" => "progressive JPEG",
        "4.58" => "lossless JPEG with arithmetic coding",
        "4.59" | "4.61" | "4.63" => "hierarchical JPEG",
        "4.60" | "4.62" | "4.64" => "hierarchical JPEG with arithmetic coding",
        "4.65" => "lossless hierarchical JPEG",
        "4.66" => "lossless hierarchical JPEG with arithmetic coding",
        "4.92" | "4.93" => "JPEG 2000 Part 2, multi-component",
        "4.94" | "4.95" => "JPIP, the image is on a server and not in the file",
        "4.204" | "4.205" => "JPIP with HTJ2K, the image is on a server and not in the file",
        "4.100" | "4.101" => "MPEG-2 video",
        "4.102" | "4.103" | "4.104" | "4.105" | "4.106" => "MPEG-4 AVC / H.264 video",
        "4.107" | "4.108" => "HEVC / H.265 video",
        "4.110" | "4.111" | "4.112" => "JPEG XL",
        "8.1" => "deflated image frames",
        _ => return None,
    })
}

pub(crate) enum Samples {
    U8(Vec<u8>),
    U16(Vec<u16>),
    U32(Vec<u32>),
}

/// Integer samples of one frame before any interpretation of the values.
pub(crate) struct Decoded {
    pub samples: Samples,
    /// One plane per component instead of one group per pixel.
    pub planar: bool,
    /// How far the lowest stored bit is from bit 0.
    pub shift: u32,
    /// What the components mean, which can differ from the file header when
    /// the codec has converted the colours or the stream says otherwise.
    pub photometric: Photometric,
}

pub(crate) fn decode(codec: Codec, data: &[u8], image: &ImageInfo) -> Result<Decoded> {
    let samples = image.pixels() * u64::from(image.samples_per_pixel);
    if samples > MAX_SAMPLES {
        return Err(DicomError::TooLarge {
            needed: samples,
            limit: MAX_SAMPLES,
        });
    }
    match codec {
        Codec::Uncompressed => Err(DicomError::Unsupported("nested native data".into())),
        Codec::Rle => rle(data, image, samples as usize),
        Codec::Jpeg => jpeg(data, image),
        Codec::JpegLs => jpeg_ls(data, image, samples as usize),
        Codec::Jpeg2000 => contain("JPEG 2000", || jpeg_2000(data, image, samples as usize)),
    }
}

/// Codecs return right-aligned samples of the precision in the stream. Only a
/// stream that covers the whole cell still has the unused low bits.
fn codec_shift(precision: u32, image: &ImageInfo) -> u32 {
    if precision > image.high_bit {
        image.high_bit + 1 - image.bits_stored
    } else {
        0
    }
}

fn mismatch(
    codec: &'static str,
    what: &str,
    stream: impl ToString,
    file: impl ToString,
) -> DicomError {
    DicomError::CodestreamMismatch {
        codec,
        detail: format!(
            "{what} is {} in the image and {} in the header",
            stream.to_string(),
            file.to_string()
        ),
    }
}

fn check_layout(
    codec: &'static str,
    image: &ImageInfo,
    (width, height): (u32, u32),
    components: u32,
) -> Result<()> {
    if (width, height) != (image.columns, image.rows) {
        return Err(mismatch(
            codec,
            "the size",
            format!("{width}x{height}"),
            format!("{}x{}", image.columns, image.rows),
        ));
    }
    if components != image.samples_per_pixel {
        return Err(mismatch(
            codec,
            "the number of components",
            components,
            image.samples_per_pixel,
        ));
    }
    Ok(())
}

// ---------------------------------------------------------------- RLE

/// PS3.5 Annex G.
fn rle(data: &[u8], image: &ImageInfo, samples: usize) -> Result<Decoded> {
    const CODEC: &str = "RLE";
    let bytes = image.bits_allocated / 8;
    if bytes == 0 {
        return Err(DicomError::Unsupported("RLE with 1 bit allocated".into()));
    }
    // A run turns two bytes into at most 128.
    let needed = samples as u64 * u64::from(bytes);
    if needed > data.len() as u64 * 64 {
        return Err(DicomError::Truncated {
            needed: needed.div_ceil(64),
            available: data.len() as u64,
        });
    }
    let word = |i: usize| -> Option<usize> {
        let b = data.get(i * 4..i * 4 + 4)?;
        Some(u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize)
    };
    let segments = (image.samples_per_pixel * bytes) as usize;
    let found = word(0).unwrap_or(0);
    if found != segments {
        return Err(mismatch(CODEC, "the number of segments", found, segments));
    }
    let pixels = samples / image.samples_per_pixel as usize;
    let mut cells = vec![0u32; samples];
    let mut plane = Vec::with_capacity(pixels);
    for segment in 0..segments {
        let start = word(1 + segment).unwrap_or(0);
        let end = if segment + 1 < segments {
            word(2 + segment).unwrap_or(0)
        } else {
            data.len()
        };
        let source = data
            .get(start..end)
            .filter(|_| start >= 64)
            .ok_or_else(|| DicomError::codec(CODEC, "a segment offset is out of range"))?;
        plane.clear();
        unpack_bits(source, pixels, &mut plane);
        if plane.len() < pixels {
            return Err(DicomError::codec(CODEC, "a segment ends too early"));
        }
        // Most significant byte first; components follow each other.
        let component = segment / bytes as usize;
        for (cell, byte) in cells[component * pixels..].iter_mut().zip(&plane) {
            *cell = *cell << 8 | u32::from(*byte);
        }
    }
    Ok(Decoded {
        samples: match bytes {
            1 => Samples::U8(cells.into_iter().map(|c| c as u8).collect()),
            2 => Samples::U16(cells.into_iter().map(|c| c as u16).collect()),
            _ => Samples::U32(cells),
        },
        planar: true,
        shift: image.high_bit + 1 - image.bits_stored,
        photometric: image.photometric,
    })
}

fn unpack_bits(mut source: &[u8], limit: usize, out: &mut Vec<u8>) {
    while let Some((&control, rest)) = source.split_first() {
        let room = limit - out.len();
        if room == 0 {
            return;
        }
        source = rest;
        match control as i8 {
            n @ 0.. => {
                let count = (n as usize + 1).min(source.len());
                let (run, rest) = source.split_at(count);
                out.extend_from_slice(&run[..count.min(room)]);
                source = rest;
            }
            -128 => {}
            n => {
                let Some((&value, rest)) = source.split_first() else {
                    return;
                };
                let count = 1 - isize::from(n);
                out.extend(std::iter::repeat_n(value, (count as usize).min(room)));
                source = rest;
            }
        }
    }
}

// --------------------------------------------------------------- JPEG

/// What the marker segments before the first scan say. Works for JPEG and
/// JPEG-LS, whose frame headers have the same layout.
#[derive(Debug, Default)]
struct JpegHeader {
    /// Low byte of the SOF marker.
    process: u8,
    precision: u32,
    width: u32,
    height: u32,
    /// Identifier and sampling factors of each component.
    components: Vec<(u8, u8)>,
    adobe_transform: Option<u8>,
    /// A JFIF marker, which means YCbCr.
    jfif: bool,
    /// Number of components in the first scan, and the offset of its Ss byte.
    scan_components: usize,
    scan_parameters: usize,
}

fn jpeg_header(data: &[u8]) -> Option<JpegHeader> {
    let mut h = JpegHeader::default();
    if data.get(..2)? != [0xFF, 0xD8] {
        return None;
    }
    let mut at = 2;
    loop {
        if *data.get(at)? != 0xFF {
            return None;
        }
        let marker = *data.get(at + 1)?;
        if marker == 0xFF {
            at += 1;
            continue;
        }
        at += 2;
        let len = usize::from(u16::from_be_bytes([*data.get(at)?, *data.get(at + 1)?]));
        let body = data.get(at + 2..at + len.max(2))?;
        match marker {
            0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF | 0xF7 => {
                h.process = marker;
                h.precision = u32::from(*body.first()?);
                h.height = u32::from(u16::from_be_bytes([*body.get(1)?, *body.get(2)?]));
                h.width = u32::from(u16::from_be_bytes([*body.get(3)?, *body.get(4)?]));
                h.components = body
                    .get(6..)?
                    .as_chunks::<3>()
                    .0
                    .iter()
                    .map(|c| (c[0], c[1]))
                    .collect();
                if h.components.len() != usize::from(body[5]) {
                    return None;
                }
            }
            0xEE if body.starts_with(b"Adobe") => h.adobe_transform = body.get(11).copied(),
            0xE0 if body.starts_with(b"JFIF\0") => h.jfif = true,
            0xDA => {
                h.scan_components = usize::from(*body.first()?);
                h.scan_parameters = at + 3 + h.scan_components * 2;
                return (h.process != 0 && h.scan_parameters + 3 <= at + len).then_some(h);
            }
            _ => {}
        }
        at += len.max(2);
    }
}

fn jpeg(data: &[u8], image: &ImageInfo) -> Result<Decoded> {
    const CODEC: &str = "JPEG";
    let header =
        jpeg_header(data).ok_or_else(|| DicomError::codec(CODEC, "the header is damaged"))?;
    let components = header.components.len() as u32;
    check_layout(CODEC, image, (header.width, header.height), components)?;

    // Some encoders write a wrong spectral range for sequential images, which
    // decoders reject although it has only one legal value.
    let mut repaired;
    let mut data = data;
    if matches!(header.process, 0xC0 | 0xC1) {
        let at = header.scan_parameters;
        if data.get(at..at + 3) != Some(&[0, 63, 0]) {
            repaired = data.to_vec();
            repaired[at..at + 3].copy_from_slice(&[0, 63, 0]);
            data = &repaired;
        }
    }

    let lossless = header.process == 0xC3;
    let kind = match header.process {
        0xC0..=0xC3 => None,
        0xC5..=0xC7 => Some("hierarchical JPEG"),
        0xC9..=0xCB => Some("JPEG with arithmetic coding"),
        0xCD..=0xCF => Some("hierarchical JPEG with arithmetic coding"),
        _ => Some("JPEG-LS in a transfer syntax for JPEG"),
    };
    if let Some(kind) = kind {
        return Err(DicomError::Unsupported(kind.into()));
    }
    let samples = if header.precision > 8 && !lossless {
        if header.precision != 12 || !matches!(components, 1 | 3) {
            return Err(DicomError::Unsupported(format!(
                "{}-bit DCT JPEG with {components} components",
                header.precision
            )));
        }
        if components == 3 {
            check_colour_12(data, &header, image)?;
            repaired = jpeg12::raw_colour(data)
                .ok_or_else(|| DicomError::codec(CODEC, "the header is damaged"))?;
            data = &repaired;
        }
        Samples::U16(jpeg12::decode(
            data,
            header.width,
            header.height,
            components,
        )?)
    } else {
        contain(CODEC, || {
            let mut decoder = jpeg_decoder::Decoder::new(data);
            // RGB leaves the components as they are, one group per pixel. The
            // transform called None panics or mixes up lines in version 0.3.2.
            decoder.set_color_transform(ColorTransform::RGB);
            let bytes = decoder.decode().map_err(|e| DicomError::codec(CODEC, e))?;
            let info = decoder
                .info()
                .ok_or_else(|| DicomError::codec(CODEC, "no image"))?;
            let wide = match info.pixel_format {
                PixelFormat::L16 => true,
                // Multi-component lossless output is 16-bit unless the
                // precision is exactly 8, which the format does not tell.
                _ => lossless && header.precision != 8,
            };
            Ok(if wide {
                Samples::U16(native_u16(&bytes))
            } else {
                Samples::U8(bytes)
            })
        })?
    };
    let decoded = Decoded {
        samples,
        planar: false,
        shift: codec_shift(header.precision, image),
        photometric: jpeg_photometric(&header, image.photometric),
    };
    check_length(CODEC, &decoded, image)?;
    Ok(decoded)
}

/// 12-bit colour is rare, so anything in it that is unusual or that contradicts
/// itself is refused and not guessed.
fn check_colour_12(data: &[u8], header: &JpegHeader, image: &ImageInfo) -> Result<()> {
    const CODEC: &str = "JPEG 12-bit";
    let refuse = |what: &str| {
        Err(DicomError::Unsupported(format!(
            "12-bit colour JPEG {what}"
        )))
    };
    if header.process != 0xC1 {
        return refuse("that is not sequential");
    }
    // Where the chroma zero is depends on the number of bits.
    if image.bits_stored != 12 {
        return Err(mismatch(CODEC, "Bits Stored", 12, image.bits_stored));
    }
    if image.signed {
        return refuse("with signed samples");
    }
    let sampling = |i: usize| (header.components[i].1 >> 4, header.components[i].1 & 15);
    let (y, c) = (sampling(0), sampling(1));
    let ratio = |a: u8, b: u8| (b != 0 && a.is_multiple_of(b)).then(|| a / b);
    let subsampled = match (ratio(y.0, c.0), ratio(y.1, c.1)) {
        _ if c != sampling(2) => return refuse("with an unusual subsampling"),
        (Some(1), Some(1)) => false,
        (Some(2), Some(1 | 2)) => true,
        _ => return refuse("with a subsampling other than 4:4:4, 4:2:2 and 4:2:0"),
    };
    let ids: Vec<u8> = header.components.iter().map(|c| c.0).collect();
    match header.adobe_transform {
        Some(0) if subsampled => return refuse("with subsampled RGB"),
        Some(0 | 1) => {}
        Some(_) => return refuse("with an unknown Adobe colour transform"),
        // Without that marker the other signs must not speak against the
        // file header.
        None if subsampled && ids != *b"RGB" => {}
        None => {
            let ybr = match image.photometric {
                Photometric::Rgb => false,
                Photometric::YbrFull | Photometric::YbrFull422 => true,
                _ => return refuse("with this Photometric Interpretation"),
            };
            if (ids == *b"RGB" && ybr) || (header.jfif && !ybr) {
                return refuse("whose colour space is not the one in the file header");
            }
        }
    }
    let mut scanned =
        jpeg12::scanned_components(data).ok_or_else(|| DicomError::codec(CODEC, "cut short"))?;
    let mut expected = ids;
    scanned.sort_unstable();
    expected.sort_unstable();
    expected.dedup();
    if scanned != expected || expected.len() != 3 {
        return Err(DicomError::codec(
            CODEC,
            "a colour component is missing or comes twice",
        ));
    }
    Ok(())
}

/// PS3.5 8.2.1 makes the DICOM header decide how colours are stored. It is
/// overruled only where the stream proves it wrong: an Adobe marker that names
/// the transform, or subsampled chroma, which RGB cannot have.
fn jpeg_photometric(header: &JpegHeader, declared: Photometric) -> Photometric {
    if header.components.len() != 3 {
        return declared;
    }
    match header.adobe_transform {
        Some(0) => return Photometric::Rgb,
        Some(1) => return Photometric::YbrFull,
        _ => {}
    }
    let first = header.components[0].1;
    if header.components.iter().any(|c| c.1 != first) {
        return Photometric::YbrFull;
    }
    declared
}

fn native_u16(bytes: &[u8]) -> Vec<u16> {
    bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|b| u16::from_ne_bytes(*b))
        .collect()
}

fn check_length(codec: &'static str, decoded: &Decoded, image: &ImageInfo) -> Result<()> {
    let found = match &decoded.samples {
        Samples::U8(v) => v.len(),
        Samples::U16(v) => v.len(),
        Samples::U32(v) => v.len(),
    } as u64;
    let expected = image.pixels() * u64::from(image.samples_per_pixel);
    if found == expected {
        Ok(())
    } else {
        Err(mismatch(codec, "the number of samples", found, expected))
    }
}

// ------------------------------------------------------------ JPEG-LS

fn jpeg_ls(data: &[u8], image: &ImageInfo, samples: usize) -> Result<Decoded> {
    const CODEC: &str = "JPEG-LS";
    let header = jpeg_header(data)
        .filter(|h| h.process == 0xF7)
        .ok_or_else(|| DicomError::codec(CODEC, "the header is damaged"))?;
    let components = header.components.len();
    check_layout(
        CODEC,
        image,
        (header.width, header.height),
        components as u32,
    )?;
    // CharLS 2.4.5 reads zeros without end behind data that stops inside a
    // scan. With an end marker there it notices. More bytes than the picture
    // needs do no harm.
    let mut ended = Vec::with_capacity(data.len() + 2);
    ended.extend_from_slice(data);
    ended.extend_from_slice(&[0xFF, 0xD9]);
    let bytes = charls::CharLS::default()
        .decode(&ended)
        .map_err(|e| DicomError::codec(CODEC, e))?;
    let samples = if header.precision <= 8 {
        Samples::U8(bytes)
    } else if bytes.len() == samples * 2 {
        Samples::U16(native_u16(&bytes))
    } else {
        return Err(DicomError::codec(CODEC, "unexpected output size"));
    };
    let decoded = Decoded {
        samples,
        // Components in separate scans come out as separate planes.
        planar: components > 1 && header.scan_components == 1,
        shift: codec_shift(header.precision, image),
        photometric: image.photometric,
    };
    check_length(CODEC, &decoded, image)?;
    Ok(decoded)
}

// ---------------------------------------------------------- JPEG 2000

/// Whether every tile-part of a JPEG 2000 codestream is there in full.
fn codestream_is_complete(data: &[u8]) -> bool {
    let Some(start) = data.windows(4).position(|w| w == [0xFF, 0x4F, 0xFF, 0x51]) else {
        return false;
    };
    let mut rest = &data[start + 2..];
    loop {
        match *rest {
            // Start of tile-part: Lsot, Isot, then the length Psot.
            [0xFF, 0x90, _, _, _, _, a, b, c, d, ..] => {
                let len = u32::from_be_bytes([a, b, c, d]) as usize;
                if len == 0 {
                    // The last tile-part, up to the end of the codestream.
                    return rest.windows(2).any(|w| w == [0xFF, 0xD9]);
                }
                match rest.get(len..) {
                    Some(r) if len >= 12 => rest = r,
                    _ => return false,
                }
                // Some writers leave out the end marker.
                if rest.len() < 2 {
                    return true;
                }
            }
            [0xFF, 0xD9, ..] => return true,
            [0xFF, _, a, b, ..] => match rest.get(2 + usize::from(u16::from_be_bytes([a, b]))..) {
                Some(r) => rest = r,
                None => return false,
            },
            _ => return false,
        }
    }
}

fn jpeg_2000(data: &[u8], image: &ImageInfo, samples: usize) -> Result<Decoded> {
    const CODEC: &str = "JPEG 2000";
    if !codestream_is_complete(data) {
        return Err(DicomError::codec(CODEC, "the codestream is cut short"));
    }
    let limits = openjp2::DecodeLimits {
        max_image_width: image.columns,
        max_image_height: image.rows,
        max_mem_alloc: samples as u64 * 16 + (64 << 20),
        ..openjp2::DecodeLimits::new()
    };
    // Not strict: in openjp2 0.7.2 strict mode silently gives wrong pixels for
    // some valid files (GDCMJ2K_TextGBR.dcm of the GDCM test data).
    let parameters = openjp2::DecodeParameters::new().limits(limits);
    let decoded = openjp2::Image::from_bytes_with(data, parameters)
        .map_err(|e| DicomError::codec(CODEC, e))?;
    let components = decoded.components();
    check_layout(
        CODEC,
        image,
        (decoded.width(), decoded.height()),
        components.len() as u32,
    )?;
    let pixels = image.pixels() as usize;
    let planes: Option<Vec<&[i32]>> = components
        .iter()
        .map(|c| c.data().filter(|d| d.len() == pixels))
        .collect();
    let planes = planes.ok_or_else(|| {
        DicomError::Unsupported("JPEG 2000 with subsampled or missing components".into())
    })?;
    let precision = components.iter().map(|c| c.precision()).max().unwrap_or(0);
    // Signed samples keep their two's complement bits; the header's Pixel
    // Representation and Bits Stored decide how they are read.
    fn collect<T>(planes: &[&[i32]], convert: impl Fn(i32) -> T) -> Vec<T> {
        planes
            .iter()
            .flat_map(|p| p.iter().map(|v| convert(*v)))
            .collect()
    }
    let samples = if precision <= 8 && image.bits_stored <= 8 {
        Samples::U8(collect(&planes, |v| v as u8))
    } else if precision <= 16 && image.bits_stored <= 16 {
        Samples::U16(collect(&planes, |v| v as u16))
    } else {
        Samples::U32(collect(&planes, |v| v as u32))
    };
    Ok(Decoded {
        samples,
        planar: true,
        shift: codec_shift(precision, image),
        photometric: match image.photometric {
            // The decoder has already undone the component transform.
            Photometric::YbrJpeg2000 => Photometric::Rgb,
            other => other,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_of_unsupported_formats() {
        let name = |n: &str| unsupported_name(&format!("1.2.840.10008.1.2.{n}")).unwrap();
        for n in 100..=108 {
            assert!(name(&format!("4.{n}")).ends_with("video"));
        }
        assert_eq!(name("4.103.1"), name("4.103"));
        for (n, video) in [("100", true), ("106.1", true), ("108", true), ("90", false)] {
            assert_eq!(is_video(&format!("1.2.840.10008.1.2.4.{n}")), video, "{n}");
        }
        assert_eq!(name("4.110"), "JPEG XL");
        assert_eq!(unsupported_name("1.2.840.10008.1.2.4.1"), None);
        assert_eq!(unsupported_name("1.2.3"), None);
        // No name for what is decoded.
        for n in [
            "", ".1", ".1.98", ".1.99", ".2", ".5", ".4.50", ".4.51", ".4.57", ".4.70", ".4.80",
            ".4.81", ".4.90", ".4.91", ".4.201", ".4.202", ".4.203",
        ] {
            let uid = format!("1.2.840.10008.1.2{n}");
            assert!(Codec::from_uid(&uid).is_ok() && unsupported_name(&uid).is_none());
        }
    }

    #[test]
    fn pack_bits_example() {
        // Literal of 3, run of 4, no-op, run cut off by the limit.
        let source = [2, 1, 2, 3, 0xFD, 9, 0x80, 0x81, 7];
        let mut out = Vec::new();
        unpack_bits(&source, 10, &mut out);
        assert_eq!(out, [1, 2, 3, 9, 9, 9, 9, 7, 7, 7]);
    }

    #[test]
    fn jpeg_header_never_panics_on_prefixes() {
        let mut full = vec![
            0xFF, 0xD8, 0xFF, 0xC1, 0, 11, 12, 0, 16, 0, 32, 1, 1, 0x11, 0,
        ];
        full.extend([0xFF, 0xDA, 0, 8, 1, 1, 0, 0, 63, 0]);
        for n in 0..full.len() {
            assert!(jpeg_header(&full[..n]).is_none());
        }
        let h = jpeg_header(&full).unwrap();
        assert_eq!((h.width, h.height, h.precision), (32, 16, 12));
        assert_eq!(full[h.scan_parameters..], [0, 63, 0]);
    }
}
