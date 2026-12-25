//! A piece of a picture that lies over an image and can be moved on it.

use crate::Point;
use std::fmt;
use std::sync::Arc;

/// Pixels of one picture: 4096 x 4096, larger than any image it is cut out of.
const MAX_PIXELS: u64 = 1 << 24;

/// 8 bits each of red, green, blue and alpha. Alpha is not multiplied into the colours.
#[derive(Clone, PartialEq, Eq)]
pub struct Picture {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

impl Picture {
    /// Row by row. `None` for a picture without pixels, one that is too large, and when the
    /// number of bytes is another one.
    pub fn new(width: u32, height: u32, rgba: Vec<u8>) -> Option<Self> {
        let pixels = u64::from(width) * u64::from(height);
        let ok = (1..=MAX_PIXELS).contains(&pixels) && rgba.len() as u64 == 4 * pixels;
        ok.then_some(Picture {
            width,
            height,
            rgba,
        })
    }

    pub fn size(&self) -> [u32; 2] {
        [self.width, self.height]
    }

    pub fn rgba(&self) -> &[u8] {
        &self.rgba
    }

    /// The input is not trusted. Animations give their first picture, 16 bits become 8.
    pub fn from_png(data: &[u8]) -> Result<Self, PictureError> {
        if !data.starts_with(b"\x89PNG\r\n\x1a\n") {
            return Err(PictureError::OtherFormat);
        }
        let limits = png::Limits {
            bytes: 4 * MAX_PIXELS as usize,
        };
        let mut decoder = png::Decoder::new_with_limits(std::io::Cursor::new(data), limits);
        // Texts in it can be large, and nobody reads them.
        decoder.set_ignore_text_chunk(true);
        decoder.set_transformations(png::Transformations::normalize_to_color8());
        let mut reader = decoder.read_info().map_err(|_| PictureError::Damaged)?;
        let info = reader.info();
        let (width, height) = (info.width, info.height);
        if u64::from(width) * u64::from(height) > MAX_PIXELS {
            return Err(PictureError::TooLarge);
        }
        let size = reader.output_buffer_size();
        let mut bytes = vec![0; size.ok_or(PictureError::TooLarge)?];
        let frame = reader
            .next_frame(&mut bytes)
            .map_err(|_| PictureError::Damaged)?;
        bytes.truncate(frame.buffer_size());
        let rgba: Vec<u8> = match frame.color_type {
            png::ColorType::Rgba => bytes,
            png::ColorType::Rgb => {
                let (pixels, _) = bytes.as_chunks::<3>();
                pixels
                    .iter()
                    .flat_map(|&[r, g, b]| [r, g, b, 255])
                    .collect()
            }
            png::ColorType::Grayscale => bytes.iter().flat_map(|&v| [v, v, v, 255]).collect(),
            png::ColorType::GrayscaleAlpha => {
                let (pixels, _) = bytes.as_chunks::<2>();
                pixels.iter().flat_map(|&[v, a]| [v, v, v, a]).collect()
            }
            png::ColorType::Indexed => return Err(PictureError::Damaged),
        };
        Picture::new(width, height, rgba).ok_or(PictureError::Damaged)
    }

    pub fn to_png(&self) -> Result<Vec<u8>, PictureError> {
        let mut out = Vec::new();
        let mut encoder = png::Encoder::new(&mut out, self.width, self.height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder
            .write_header()
            .map_err(|_| PictureError::NotWritten)?;
        writer
            .write_image_data(&self.rgba)
            .and_then(|()| writer.finish())
            .map_err(|_| PictureError::NotWritten)?;
        Ok(out)
    }

    /// The brighter, the less can be seen through it.
    pub(crate) fn brightness_as_alpha(mut self) -> Self {
        for [r, g, b, a] in self.rgba.as_chunks_mut::<4>().0 {
            *a = ((u16::from(*r) + u16::from(*g) + u16::from(*b)) / 3) as u8;
        }
        self
    }
}

/// Without the pixels.
impl fmt::Debug for Picture {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Picture({} x {})", self.width, self.height)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PictureError {
    /// Not PNG. Old versions of OsiriX wrote JPEG 2000.
    OtherFormat,
    Damaged,
    TooLarge,
    NotWritten,
}

impl fmt::Display for PictureError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            PictureError::OtherFormat => "its picture is not a PNG picture",
            PictureError::Damaged => "its picture is damaged",
            PictureError::TooLarge => "its picture is too large",
            PictureError::NotWritten => "its picture could not be written",
        })
    }
}

impl std::error::Error for PictureError {}

/// A [`Picture`] and where it lies. It is no measurement: its values are those of a screen.
#[derive(Clone, Debug, PartialEq)]
pub struct Layer {
    /// Where the corners of the picture are: upper left, upper right, lower right, lower left.
    /// They are corners, so those of a picture of 1 pixel that lies on pixel 0 are at -0.5 and
    /// 0.5.
    pub corners: [Point; 4],
    pub picture: Arc<Picture>,
}

impl Layer {
    /// Each pixel of the picture on one of the image, the first one on this column and row.
    pub fn on_pixels(picture: Arc<Picture>, column: i32, row: i32) -> Self {
        let [w, h] = picture.size().map(f64::from);
        let (x, y) = (f64::from(column) - 0.5, f64::from(row) - 0.5);
        Layer {
            corners: [
                Point::new(x, y),
                Point::new(x + w, y),
                Point::new(x + w, y + h),
                Point::new(x, y + h),
            ],
            picture,
        }
    }
}
