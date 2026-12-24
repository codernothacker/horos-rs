//! From the pictures of a video decoder to RGBA.

use std::sync::Arc;

use crate::{Result, VideoError};

/// How luma and chroma make colours.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Matrix {
    Bt601,
    Bt709,
}

impl Matrix {
    /// When the stream does not say: BT.601 for the sizes of old television
    /// and BT.709 for high definition, as every player does.
    pub fn assumed(rows: u32) -> Self {
        if rows >= 720 {
            Self::Bt709
        } else {
            Self::Bt601
        }
    }
}

/// Where the picture is in the buffer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    /// Bytes from one row to the next.
    pub stride: usize,
    /// Rows of luma in the buffer.
    pub coded_height: u32,
    pub left: u32,
    pub top: u32,
    pub width: u32,
    pub height: u32,
    pub matrix: Matrix,
    /// 0 to 255 instead of 16 to 235.
    pub full_range: bool,
}

impl Layout {
    /// The number of rows that a buffer of `bytes` really has. Some decoders
    /// name only the visible ones and fill up to a multiple of 16.
    pub fn with_rows_of(self, bytes: usize) -> Self {
        let rows = bytes / 3 * 2 / self.stride.max(1);
        match u32::try_from(rows) {
            Ok(rows) if rows > self.coded_height && rows - self.coded_height < 16 => Self {
                coded_height: rows,
                ..self
            },
            _ => self,
        }
    }

    /// Codecs work in blocks of 16 pixels. Take away what a decoder has added
    /// at the right and at the bottom without telling.
    pub fn without_padding(self, width: u32, height: u32) -> Self {
        let padded = |have: u32, want: u32| have >= want && have - want < 16;
        if (self.left, self.top) == (0, 0)
            && padded(self.width, width)
            && padded(self.height, height)
        {
            Self {
                width,
                height,
                ..self
            }
        } else {
            self
        }
    }
}

/// One picture, cut to its visible part. Takes 12 bits for each pixel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Picture {
    width: u32,
    height: u32,
    luma: Vec<u8>,
    /// Pairs of Cb and Cr, half as many in both directions.
    chroma: Vec<u8>,
    matrix: Matrix,
    full_range: bool,
}

impl Picture {
    /// `data` is an NV12 buffer as described by `l`.
    pub fn from_nv12(data: &[u8], l: &Layout) -> Result<Self> {
        let bad = |what: &str| VideoError::Damaged(format!("{what} of a decoded picture"));
        if !l.left.is_multiple_of(2)
            || !l.top.is_multiple_of(2)
            || !l.coded_height.is_multiple_of(2)
        {
            return Err(bad("the position"));
        }
        let [left, top, width, height, coded] =
            [l.left, l.top, l.width, l.height, l.coded_height].map(|v| v as usize);
        // Otherwise the chroma is not where it is looked for.
        if l.stride.checked_mul(coded + coded / 2) != Some(data.len()) {
            return Err(bad("the length"));
        }
        let even = width.next_multiple_of(2);
        if width == 0 || height == 0 || left + even > l.stride || top + height > coded {
            return Err(bad("the size"));
        }
        let rows = |first: usize, count: usize, width: usize| -> Option<Vec<u8>> {
            let mut out = Vec::with_capacity(width * count);
            for row in first..first + count {
                let at = row.checked_mul(l.stride)? + left;
                out.extend_from_slice(data.get(at..at + width)?);
            }
            Some(out)
        };
        let luma = rows(top, height, width);
        let chroma = rows(coded + top / 2, height.div_ceil(2), even);
        let (Some(luma), Some(chroma)) = (luma, chroma) else {
            return Err(bad("the length"));
        };
        Ok(Self {
            width: l.width,
            height: l.height,
            luma,
            chroma,
            matrix: l.matrix,
            full_range: l.full_range,
        })
    }

    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// Bytes in memory.
    pub fn bytes(&self) -> usize {
        self.luma.len() + self.chroma.len()
    }

    /// 8-bit RGBA by rows. Chroma is interpolated: it is measured at every
    /// second column, and half way between two rows, as MPEG-2, H.264 and HEVC
    /// have it unless they say otherwise.
    pub fn to_rgba(&self) -> Arc<[u8]> {
        // R = Y + a Cr, G = Y - b Cb - c Cr, B = Y + d Cb, from Kr and Kb.
        let (kr, kb) = match self.matrix {
            Matrix::Bt601 => (0.299, 0.114),
            Matrix::Bt709 => (0.2126, 0.0722),
        };
        let kg = 1.0 - kr - kb;
        let (black, y_scale, c_scale) = if self.full_range {
            (0, 1.0, 1.0)
        } else {
            (16, 255.0 / 219.0, 255.0 / 224.0)
        };
        // Chroma sums have 8 times their value, so luma gets that too.
        let fixed = |v: f64| (v * f64::from(1 << 16) / 8.0).round() as i32;
        let y_factor = fixed(y_scale);
        let red = fixed(2.0 * (1.0 - kr) * c_scale);
        let blue = fixed(2.0 * (1.0 - kb) * c_scale);
        let green_blue = fixed(2.0 * (1.0 - kb) * kb / kg * c_scale);
        let green_red = fixed(2.0 * (1.0 - kr) * kr / kg * c_scale);
        let channel = |v: i32| ((v + (1 << 15)) >> 16).clamp(0, 255) as u8;

        let (width, height) = (self.width as usize, self.height as usize);
        let (pairs, chroma_rows) = (width.div_ceil(2), height.div_ceil(2));
        let mut out = Vec::with_capacity(width * height * 4);
        // Cb and Cr of a row, already 4 times their value.
        let mut row = vec![[0i32; 2]; pairs + 1];
        for y in 0..height {
            let near = y / 2;
            let far = if y % 2 == 0 {
                near.saturating_sub(1)
            } else {
                (near + 1).min(chroma_rows - 1)
            };
            let [near, far] = [near, far].map(|r| &self.chroma[r * pairs * 2..][..pairs * 2]);
            for (i, c) in row[..pairs].iter_mut().enumerate() {
                *c = [0, 1]
                    .map(|p| 3 * i32::from(near[2 * i + p]) + i32::from(far[2 * i + p]) - 4 * 128);
            }
            row[pairs] = row[pairs - 1];
            for (x, luma) in self.luma[y * width..][..width].iter().enumerate() {
                let (a, b) = (row[x / 2], row[x / 2 + x % 2]);
                let (cb, cr) = (a[0] + b[0], a[1] + b[1]);
                let luma = (i32::from(*luma) - black) * 8 * y_factor;
                out.extend_from_slice(&[
                    channel(luma + red * cr),
                    channel(luma - green_blue * cb - green_red * cr),
                    channel(luma + blue * cb),
                    255,
                ]);
            }
        }
        out.into()
    }
}
