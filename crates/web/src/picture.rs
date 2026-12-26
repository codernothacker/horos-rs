//! Pictures for browsers.

use std::io::Cursor;

use image::codecs::jpeg::JpegEncoder;
use image::{ExtendedColorType, ImageEncoder};
use viewer_dicom_core::Cover;
use viewer_engine::{
    CancelToken, DicomSource, FrameSource, LoadedFrame, ViewTransform, header_edge_labels,
};
use viewer_types::{Frame, FrameRef, Pixels, VoiFunction, Window};

/// Larger ones are not sent to a browser. A mammogram has 20 to 30 million pixels.
const MOST_PIXELS: u64 = 100_000_000;
const HEADER: usize = 52;

/// 8 bits for each colour, without alpha.
pub(crate) struct Rgb {
    pub size: [u32; 2],
    pub bytes: Vec<u8>,
}

impl Rgb {
    pub fn png(&self) -> Option<Vec<u8>> {
        let mut out = Vec::new();
        let mut encoder = png::Encoder::new(&mut out, self.size[0], self.size[1]);
        encoder.set_color(png::ColorType::Rgb);
        let mut writer = encoder.write_header().ok()?;
        writer.write_image_data(&self.bytes).ok()?;
        writer.finish().ok()?;
        Some(out)
    }

    pub fn jpeg(&self) -> Option<Vec<u8>> {
        let mut out = Cursor::new(Vec::new());
        let encoder = JpegEncoder::new_with_quality(&mut out, 90);
        let [width, height] = self.size;
        let kind = ExtendedColorType::Rgb8;
        encoder.write_image(&self.bytes, width, height, kind).ok()?;
        Some(out.into_inner())
    }

    pub fn of_rgba(size: [u32; 2], rgba: &[u8]) -> Self {
        let bytes = rgba
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|p| [p[0], p[1], p[2]]);
        Self {
            size,
            bytes: bytes.collect(),
        }
    }

    fn below(mut self, cover: Option<&Cover>) -> Self {
        if let Some(cover) = cover {
            for (i, p) in self.bytes.as_chunks_mut::<3>().0.iter_mut().enumerate() {
                if hides(cover, i) {
                    *p = [cover.gray; 3];
                }
            }
        }
        self
    }

    /// Not larger than this, by the mean of the pixels that become one.
    pub fn within(self, most: [u32; 2]) -> Self {
        let [w, h] = self.size;
        let factor = (f64::from(most[0]) / f64::from(w)).min(f64::from(most[1]) / f64::from(h));
        if factor >= 1.0 || w == 0 || h == 0 {
            return self;
        }
        let small = |n: u32| ((f64::from(n) * factor).round() as u32).max(1);
        let size = [small(w), small(h)];
        let mut bytes = Vec::with_capacity(size[0] as usize * size[1] as usize * 3);
        let part = |i: u32, of: u32, from: u32| {
            let at = |i: u32| (u64::from(i) * u64::from(from) / u64::from(of)) as usize;
            at(i)..at(i + 1).max(at(i) + 1)
        };
        for y in 0..size[1] {
            for x in 0..size[0] {
                let (rows, columns) = (part(y, size[1], h), part(x, size[0], w));
                let count = (rows.len() * columns.len()) as u64;
                let mut sum = [0u64; 3];
                for row in rows {
                    let line = row * w as usize;
                    let line = &self.bytes[(line + columns.start) * 3..(line + columns.end) * 3];
                    for p in line.as_chunks::<3>().0 {
                        (0..3).for_each(|c| sum[c] += u64::from(p[c]));
                    }
                }
                bytes.extend(sum.map(|s| ((s + count / 2) / count) as u8));
            }
        }
        Self { size, bytes }
    }
}

pub(crate) fn load(source: &DicomSource, frame: &FrameRef) -> Option<LoadedFrame> {
    let header = source.header(frame).ok()?;
    if u64::from(header.width) * u64::from(header.height) > MOST_PIXELS {
        return None;
    }
    source.decode(frame, &CancelToken::default()).ok()
}

/// What the shutter of the file covers.
fn cover(loaded: &LoadedFrame) -> Option<Cover> {
    let size = [loaded.frame.width, loaded.frame.height];
    let shutter = loaded.header.shutter.as_ref()?;
    Cover::new(shutter, size, loaded.header.pixel_aspect)
}

/// Whether it hides a pixel, counted row by row.
fn hides(cover: &Cover, pixel: usize) -> bool {
    let width = cover.size()[0] as usize;
    cover.hides([(pixel % width) as f64, (pixel / width) as f64])
}

/// The window that a program shows at first.
fn first_window(loaded: &LoadedFrame) -> Window {
    let range = |[a, b]: [f64; 2]| Window {
        center: (a + b) / 2.0,
        width: (b - a).max(1e-6),
    };
    loaded.frame.default_window.unwrap_or_else(|| {
        let whole = loaded.range.unwrap_or_default().map(f64::from);
        range(loaded.usual.unwrap_or(whole))
    })
}

fn function(frame: &Frame) -> VoiFunction {
    match frame.default_window {
        // The range of the pixels, ends included.
        None if frame.voi_function != VoiFunction::Lut => VoiFunction::LinearExact,
        _ => frame.voi_function,
    }
}

/// As a picture, at `window` or as it is shown at first, below the shutter of its file.
pub(crate) fn shown(loaded: &LoadedFrame, window: Option<(Window, VoiFunction)>) -> Rgb {
    let frame = &loaded.frame;
    let size = [frame.width, frame.height];
    let values = match &frame.pixels {
        Pixels::Rgba8(rgba) => return Rgb::of_rgba(size, rgba).below(cover(loaded).as_ref()),
        Pixels::Gray(values) => values,
    };
    let lut = frame.voi_lut.as_ref();
    let (window, function, lut) = match window {
        Some((window, function)) => (window, function, None),
        None => {
            let function = function(frame);
            let lut = lut.filter(|_| function == VoiFunction::Lut);
            (first_window(loaded), function, lut)
        }
    };
    let mut bytes = Vec::with_capacity(values.len() * 3);
    for v in values.iter() {
        let v = f64::from(*v);
        let part = match lut {
            Some(lut) => lut.fraction(v),
            None => window
                .apply(function, v)
                .unwrap_or_else(|| window.linear_exact(v)),
        };
        let part = if part.is_nan() { 0.0 } else { part };
        let grey = (part * 255.0).round() as u8;
        let grey = if frame.inverted { 255 - grey } else { grey };
        bytes.extend([grey; 3]);
    }
    Rgb { size, bytes }.below(cover(loaded).as_ref())
}

/// The values themselves for our own viewer, which has the window in the browser.
///
/// 52 bytes, all little-endian: `HWF1`, width, height (u32); kind (0 grey, 1 colour),
/// function (0 linear, 1 linear exact, 2 sigmoid, 3 a table that is applied already), inverted,
/// flags (1 compressed with loss, 2 values are rounded, 4 a shutter covers a part, 8 the file has
/// a shutter that cannot be used) (u8); slope, intercept, centre, width,
/// height / width of a pixel, frames per second or 0 (f32); the letters of the left, right, upper
/// and lower side of the patient, three bytes each with zeros at the end. Then u16 for each pixel,
/// or three bytes for a coloured one. With a shutter a bit for each pixel follows, the lowest of
/// a byte first, 1 where it is covered, and at the end the grey of what is covered. The pixels
/// below it are 0 then.
pub(crate) fn values(loaded: &LoadedFrame) -> Vec<u8> {
    let frame = &loaded.frame;
    let window = first_window(loaded);
    let function = function(frame);
    let (mut slope, mut intercept, mut kind, mut rounded) = (1.0f32, 0.0f32, 0u8, false);
    let mut shown = [window.center as f32, window.width as f32];
    let mut code = match function {
        VoiFunction::Linear => 0u8,
        VoiFunction::LinearExact => 1,
        VoiFunction::Sigmoid => 2,
        VoiFunction::Lut => 1,
    };
    let mut pixels: Vec<u8>;
    match (&frame.pixels, &frame.voi_lut) {
        (Pixels::Rgba8(rgba), _) => {
            kind = 1;
            pixels = Rgb::of_rgba([frame.width, frame.height], rgba).bytes;
        }
        (Pixels::Gray(all), Some(lut)) if function == VoiFunction::Lut => {
            // What the table gives, from 0 to 65535. The browser needs no tables then.
            code = 3;
            shown = [32767.5, 65535.0];
            pixels = Vec::with_capacity(all.len() * 2);
            for v in all.iter() {
                let v = (lut.fraction(f64::from(*v)) * 65535.0).round() as u16;
                pixels.extend(v.to_le_bytes());
            }
        }
        (Pixels::Gray(all), _) => {
            let [low, high] = loaded.range.unwrap_or_default();
            let range = f64::from(high) - f64::from(low);
            intercept = low;
            if loaded.fractional || range > 65535.0 {
                slope = ((range / 65535.0) as f32).max(f32::MIN_POSITIVE);
                rounded = true;
            }
            pixels = Vec::with_capacity(all.len() * 2);
            for v in all.iter() {
                let v = (f64::from(*v) - f64::from(low)) / f64::from(slope);
                pixels.extend((v.round() as u16).to_le_bytes());
            }
        }
    }
    let cover = cover(loaded);
    let mut covered = Vec::new();
    if let Some(cover) = &cover {
        let one = if kind == 1 { 3 } else { 2 };
        covered = vec![0; (pixels.len() / one).div_ceil(8)];
        for (i, pixel) in pixels.chunks_exact_mut(one).enumerate() {
            if hides(cover, i) {
                pixel.fill(0);
                covered[i / 8] |= 1 << (i % 8);
            }
        }
        covered.push(cover.gray);
    }
    let mut out = Vec::with_capacity(HEADER + pixels.len() + covered.len());
    out.extend(b"HWF1");
    out.extend(frame.width.to_le_bytes());
    out.extend(frame.height.to_le_bytes());
    let flags = [
        loaded.header.file.lossy,
        rounded,
        cover.is_some(),
        loaded.header.shutter_fault,
    ];
    let flags = (0..).zip(flags).map(|(i, on)| u8::from(on) << i).sum();
    out.extend([kind, code, u8::from(frame.inverted), flags]);
    let rate = loaded.header.file.cine.rate.unwrap_or(0.0) as f32;
    let aspect = loaded.header.pixel_aspect as f32;
    for v in [slope, intercept, shown[0], shown[1], aspect, rate] {
        out.extend(v.to_le_bytes());
    }
    let view = ViewTransform {
        center: [0.0; 2],
        zoom: 1.0,
        rotation: 0.0,
        flip_h: false,
        flip_v: false,
        pixel_aspect: loaded.header.pixel_aspect,
    };
    let sides = header_edge_labels(&loaded.header, &view);
    for side in [sides.left, sides.right, sides.top, sides.bottom] {
        let mut letters = [0; 3];
        if side.len() <= letters.len() && side.is_ascii() {
            letters[..side.len()].copy_from_slice(side.as_bytes());
        }
        out.extend(letters);
    }
    debug_assert_eq!(out.len(), HEADER);
    out.append(&mut pixels);
    out.append(&mut covered);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use viewer_engine::{FrameHeader, ImageSides};

    fn loaded(values: &[f32], window: Option<Window>) -> LoadedFrame {
        let frame = Frame {
            width: values.len() as u32,
            height: 1,
            pixels: Pixels::Gray(values.into()),
            inverted: false,
            geometry: None,
            pixel_spacing: None,
            default_window: window,
            voi_function: VoiFunction::Linear,
            voi_lut: None,
        };
        LoadedFrame::new(frame, Arc::new(FrameHeader::default()))
    }

    fn u16s(bytes: &[u8]) -> Vec<u16> {
        let pairs = bytes[HEADER..].as_chunks::<2>().0;
        pairs.iter().map(|b| u16::from_le_bytes(*b)).collect()
    }

    fn f32_at(bytes: &[u8], at: usize) -> f32 {
        f32::from_le_bytes(bytes[at..at + 4].try_into().unwrap())
    }

    #[test]
    fn whole_numbers_stay_exact() {
        let window = Window {
            center: 40.0,
            width: 400.0,
        };
        let out = values(&loaded(&[-1024.0, 0.0, 3071.0], Some(window)));
        assert_eq!(&out[..4], b"HWF1");
        assert_eq!(out[12..16], [0, 0, 0, 0]);
        assert_eq!((f32_at(&out, 16), f32_at(&out, 20)), (1.0, -1024.0));
        assert_eq!((f32_at(&out, 24), f32_at(&out, 28)), (40.0, 400.0));
        assert_eq!(u16s(&out), [0, 1024, 4095]);
        // 0.25 and 100000: within half a step.
        let out = values(&loaded(&[0.25, 100_000.0, 50_000.0], None));
        assert_eq!(out[15], 2);
        let (slope, intercept) = (f32_at(&out, 16), f32_at(&out, 20));
        for (v, wanted) in u16s(&out).iter().zip([0.25, 100_000.0, 50_000.0]) {
            let got = f32::from(*v) * slope + intercept;
            assert!((got - wanted).abs() < 1.0, "{got} {wanted}");
        }
        // Not a number is not a crash.
        assert_eq!(u16s(&values(&loaded(&[f32::NAN, 1.0], None))).len(), 2);
    }

    #[test]
    fn the_sides_of_the_patient_go_along() {
        let mut image = loaded(&[1.0], None);
        assert_eq!(values(&image)[40..HEADER], [0; 12]);
        // A sagittal image: rows run to the back, columns to the feet.
        let header = FrameHeader {
            sides: Some(ImageSides::Vectors([[0.0, 1.0, 0.0], [0.0, 0.0, -1.0]])),
            ..FrameHeader::default()
        };
        image.header = Arc::new(header);
        assert_eq!(&values(&image)[40..HEADER], b"A\0\0P\0\0H\0\0F\0\0");
    }

    #[test]
    fn windows_by_the_formula_of_the_standard() {
        let frame = loaded(&[-160.0, 40.0, 240.0, 1000.0], None);
        let window = Window {
            center: 40.0,
            width: 400.0,
        };
        let rgb = shown(&frame, Some((window, VoiFunction::Linear)));
        // PS3.3 C.11.2.1.2.1: ((40 - 39.5) / 399 + 0.5) * 255 = 127.8
        let grey: Vec<u8> = rgb.bytes.iter().step_by(3).copied().collect();
        assert_eq!(grey, [0, 128, 255, 255]);
        assert_eq!(&rgb.png().unwrap()[..4], b"\x89PNG");
        assert_eq!(&rgb.jpeg().unwrap()[..2], b"\xFF\xD8");
    }

    /// Of three rows with three pixels the shutter leaves the middle of the second one.
    #[test]
    fn a_shutter_covers_grey_and_coloured_pixels() {
        use viewer_dicom_core::{Shutter, ShutterShape};
        let mut image = loaded(&[900.0; 9], None);
        image.frame.width = 3;
        image.frame.height = 3;
        let shutter = Shutter {
            shapes: vec![ShutterShape::Rectangle {
                columns: [1.0, 1.0],
                rows: [1.0, 1.0],
            }],
            gray: 80,
        };
        image.header = Arc::new(FrameHeader {
            shutter: Some(Arc::new(shutter)),
            ..FrameHeader::default()
        });
        let window = Window {
            center: 500.0,
            width: 100.0,
        };
        let wanted = |free: [u8; 3]| {
            let mut all = [[80; 3]; 9];
            all[4] = free;
            all.concat()
        };
        let rgb = shown(&image, Some((window, VoiFunction::Linear)));
        assert_eq!(rgb.bytes, wanted([255; 3]));
        let covered = [0b1110_1111, 1, 80];
        let out = values(&image);
        assert_eq!((out[15], &out[HEADER + 18..]), (4, &covered[..]));
        // The range is from 900 to 900, so all pixels are 0 here.
        assert_eq!(out[HEADER..HEADER + 18], [0; 18]);

        image.frame.pixels = Pixels::Rgba8([7, 8, 9, 255].repeat(9).into());
        assert_eq!(shown(&image, None).bytes, wanted([7, 8, 9]));
        let out = values(&image);
        let mut pixels = [0; 27];
        pixels[12..15].copy_from_slice(&[7, 8, 9]);
        assert_eq!((out[12], out[15]), (1, 4));
        assert_eq!(out[HEADER..HEADER + 27], pixels);
        assert_eq!(out[HEADER + 27..], covered);
    }

    #[test]
    fn smaller_ones_are_means() {
        let bytes = [0, 0, 0, 100, 100, 100, 10, 10, 10, 30, 30, 30];
        let rgb = Rgb {
            size: [4, 1],
            bytes: bytes.to_vec(),
        };
        let small = rgb.within([2, 2]);
        assert_eq!(
            (small.size, small.bytes),
            ([2, 1], vec![50, 50, 50, 20, 20, 20])
        );
    }
}
