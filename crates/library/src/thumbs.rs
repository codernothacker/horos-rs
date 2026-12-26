//! Thumbnails.
//!
//! Adapted from Ruthos64 (https://github.com/Ruthos/Ruthos64), commit
//! 2f9aaa5f5406aaca946a7130a56982a9808f4305, crates/ruthos-core/src/thumbs.rs,
//! Copyright The Ruthos contributors, LGPL-3.0-only. Changed: named by image
//! file and frame, so a cached picture never goes stale; pixel aspect ratio;
//! caller's thread instead of a worker pool; no colour flow marks.

use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::OptionalExtension;
use sha2::{Digest, Sha256};
use viewer_dicom_core::{Cover, DicomFile, is_video};
use viewer_types::{Frame, Pixels, Window};

use crate::error::{Error, Result};
use crate::import::FileProblem;
use crate::inner::Inner;
use crate::model::{
    FileId, FrameEntry, ImageId, LargePicture, SeriesId, SeriesThumbnail, Thumbnail,
};
use crate::{parse, store};

/// How many frames of a series are tried.
const TRIES: usize = 5;
/// After this a frame that failed is tried again: a newer version of the
/// program may read it.
const REMEMBERED: Duration = Duration::from_secs(24 * 60 * 60);

const SEGMENTATION: &str = "1.2.840.10008.5.1.4.1.1.66.4";

/// Why there is no picture of a video.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoPicture {
    /// Only this frame cannot be decoded.
    Frame,
    /// The video cannot be played here, which may change: a decoder can be
    /// installed.
    Video,
}

/// Decodes a frame of a video, for which the library has no decoder.
pub type Videos<'a> = &'a dyn Fn(&Path, &DicomFile, u32) -> Result<Frame, NoPicture>;

pub(crate) fn no_videos(_: &Path, _: &DicomFile, _: u32) -> Result<Frame, NoPicture> {
    Err(NoPicture::Video)
}

/// `frames` are those of the series, in display order.
pub(crate) fn series_thumbnail(
    library: &Inner,
    frames: &[FrameEntry],
    size: u32,
    videos: Videos,
) -> Result<SeriesThumbnail> {
    if frames.is_empty() {
        return Err(Error::NotFound("frame"));
    }
    let middle = frames.len() / 2;
    // The middle, then one after, one before, two after and so on.
    let outwards = (0..frames.len()).flat_map(|n| {
        let before = middle.checked_sub(n).filter(|_| n > 0);
        [Some(middle + n), before]
    });
    let tried = outwards.flatten().filter(|i| *i < frames.len());
    for index in tried.take(TRIES) {
        let (image, frame) = (frames[index].image, frames[index].source.frame);
        let known = file_of(library, image)?;
        if known.is_none_or(|file| failed_lately(library, file, frame)) {
            continue;
        }
        match thumbnail(library, image, frame, size, videos) {
            Ok(picture) => {
                return Ok(SeriesThumbnail {
                    picture,
                    image,
                    frame,
                    is_middle: index == middle,
                });
            }
            // Deleted meanwhile, damaged, or a video that cannot be played.
            Err(Error::NotFound(_) | Error::Decode) => {}
            Err(e) => return Err(e),
        }
    }
    Err(Error::Decode)
}

fn failed_lately(library: &Inner, file: FileId, frame: u32) -> bool {
    let note = library.no_thumbnail_path(file, frame).metadata();
    let age = note.and_then(|m| m.modified()).map(|t| t.elapsed());
    matches!(age, Ok(Ok(age)) if age < REMEMBERED)
}

fn file_of(library: &Inner, id: ImageId) -> Result<Option<FileId>> {
    let db = library.read();
    let mut query = db.prepare_cached("SELECT ifnull(file, id) FROM image WHERE id = ?1")?;
    Ok(query.query_row([id], |r| r.get(0)).optional()?)
}

pub(crate) fn thumbnail(
    library: &Inner,
    id: ImageId,
    frame: u32,
    size: u32,
    videos: Videos,
) -> Result<Thumbnail> {
    let file = file_of(library, id)?.ok_or(Error::NotFound("frame"))?;
    let cached = library.thumbnail_path(file, frame);
    if let Some(picture) = std::fs::read(&cached).ok().and_then(|b| read_png(&b, size)) {
        return Ok(picture);
    }
    for old in library.old_thumbnail_paths(file, frame) {
        if old.exists() {
            let _ = library.remove_file(&old);
        }
    }
    let (decoded, about) = decode(library, id, frame, videos)?;
    // Only a cache: made again next time if writing fails.
    let keep = |path: &Path, bytes: &[u8]| {
        let _ = library.write_cache(path, bytes);
        // The image may have been deleted or got another file meanwhile.
        if file_of(library, id).is_ok_and(|now| now != Some(file)) {
            let _ = library.remove_file(path);
        }
    };
    // A file that is not there or in use may be readable later.
    let for_now = matches!(&decoded, Err(e) if matches!(parse::problem(e), FileProblem::Io(_)));
    let Some(mut picture) = decoded
        .ok()
        .flatten()
        .and_then(|f| shrink(&f, about.cover.as_ref(), size))
    else {
        if !for_now {
            keep(&library.no_thumbnail_path(file, frame), b"");
        }
        return Err(Error::Decode);
    };
    if about.empty {
        cross_out(&mut picture);
    }
    if let Some(png) = write_png(&picture) {
        keep(&cached, &png);
    }
    Ok(picture)
}

#[derive(Default)]
struct About {
    /// It is one of a segmentation in which nothing is marked.
    empty: bool,
    /// The shutter of its file.
    cover: Option<Cover>,
}

type Decoded = (Result<Option<Frame>, viewer_dicom_core::DicomError>, About);

fn decode(library: &Inner, id: ImageId, frame: u32, videos: Videos) -> Result<Decoded> {
    let source = {
        let db = library.read();
        let managed = |id| library.file_path(id);
        let images = store::images_where(&db, "id", id.0, &managed)?;
        let images: Vec<_> = images.iter().collect();
        let mut frames = store::entries(&images, &Default::default()).into_iter();
        let found = frames.find(|f| f.source.frame == frame);
        found.ok_or(Error::NotFound("frame"))?.source
    };
    let mut about = About::default();
    let decoded = match DicomFile::open(&source.path) {
        Ok(f) if is_video(&f.metadata().transfer_syntax_uid) => {
            match videos(&source.path, &f, frame) {
                Ok(frame) => Ok(Some(frame)),
                Err(NoPicture::Frame) => Ok(None),
                // Not remembered, and the other frames would fail too.
                Err(NoPicture::Video) => return Err(Error::Video),
            }
        }
        file => file.and_then(|f| {
            let picture = f.decode_frame(frame)?;
            about.empty = is_blank(&picture) && is_empty_segmentation(&f);
            let shutter = f.shutter(frame).ok().flatten();
            let size = [picture.width, picture.height];
            about.cover = shutter.and_then(|s| Cover::new(&s, size, aspect(&picture)));
            Ok(Some(picture))
        }),
    };
    Ok((decoded, about))
}

pub(crate) fn frame_picture(
    library: &Inner,
    id: ImageId,
    frame: u32,
    size: u32,
    videos: Videos,
) -> Result<Thumbnail> {
    let (decoded, about) = decode(library, id, frame, videos)?;
    let cover = about.cover.as_ref();
    let picture = decoded.ok().flatten().and_then(|f| shrink(&f, cover, size));
    let mut picture = picture.ok_or(Error::Decode)?;
    if about.empty {
        cross_out(&mut picture);
    }
    Ok(picture)
}

// Large pictures of series

/// Which files a series has.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SeriesContent {
    first: FileId,
    /// Of all of them.
    hash: String,
}

/// No picture is larger.
const LARGEST: u32 = 4096;

pub(crate) fn content_of(library: &Inner, series: SeriesId) -> Result<SeriesContent> {
    let db = library.read();
    let mut query =
        db.prepare_cached("SELECT ifnull(file, id) FROM image WHERE series = ?1 ORDER BY 1")?;
    let files = query.query_map([series], |r| r.get(0))?;
    let files: Vec<FileId> = files.collect::<rusqlite::Result<_>>()?;
    let mut hash = Sha256::new();
    files.iter().for_each(|f| hash.update(f.0.to_le_bytes()));
    let hash = hash.finalize();
    Ok(SeriesContent {
        first: *files.first().ok_or(Error::NotFound("series"))?,
        hash: hash[..8].iter().map(|b| format!("{b:02x}")).collect(),
    })
}

fn large_path(library: &Inner, content: &SeriesContent, version: u32) -> PathBuf {
    let (folder, name) = library.large_picture_place(content.first);
    folder.join(format!("{name}{version}-{}.png", content.hash))
}

pub(crate) fn large_picture(
    library: &Inner,
    series: SeriesId,
    version: u32,
) -> Result<Option<LargePicture>> {
    let path = large_path(library, &content_of(library, series)?, version);
    if path.with_extension("none").exists() {
        return Ok(Some(LargePicture::Impossible));
    }
    let picture = std::fs::read(path).ok().and_then(|b| read_png(&b, LARGEST));
    Ok(picture.map(LargePicture::Picture))
}

pub(crate) fn keep_large_picture(
    library: &Inner,
    series: SeriesId,
    version: u32,
    content: &SeriesContent,
    picture: &LargePicture,
) {
    // The images may have been deleted or got others beside them meanwhile.
    let current = || content_of(library, series).is_ok_and(|now| now == *content);
    let path = large_path(library, content, version);
    let (path, bytes) = match picture {
        LargePicture::Picture(picture) => match write_png(picture) {
            Some(png) => (path, png),
            None => return,
        },
        LargePicture::Impossible => (path.with_extension("none"), Vec::new()),
    };
    if !current() {
        return;
    }
    let (folder, name) = library.large_picture_place(content.first);
    let old = folder.read_dir().into_iter().flatten().flatten();
    for file in old.filter(|f| f.file_name().to_str().is_some_and(|n| n.starts_with(&name))) {
        let _ = library.remove_file(&file.path());
    }
    let _ = library.write_cache(&path, &bytes);
    if !current() {
        let _ = library.remove_file(&path);
    }
}

fn is_blank(frame: &Frame) -> bool {
    matches!(&frame.pixels, Pixels::Gray(values) if values.iter().all(|v| *v == 0.0))
}

/// Whether no pixel of any frame is set.
fn is_empty_segmentation(file: &DicomFile) -> bool {
    let blank = |frame| file.decode_frame(frame).is_ok_and(|f| is_blank(&f));
    file.metadata().sop_class_uid.as_deref() == Some(SEGMENTATION)
        && (0..file.frame_count()).all(blank)
}

/// A grey ring with a stroke through it, for what holds nothing.
fn cross_out(picture: &mut Thumbnail) {
    let (w, h) = (f64::from(picture.width), f64::from(picture.height));
    let radius = w.min(h) * 0.3;
    let half = (radius * 0.07).max(0.75);
    let places = (0..picture.height).flat_map(|y| (0..picture.width).map(move |x| (x, y)));
    for (pixel, (x, y)) in picture.rgba.as_chunks_mut::<4>().0.iter_mut().zip(places) {
        let (x, y) = (f64::from(x) + 0.5 - w / 2.0, f64::from(y) + 0.5 - h / 2.0);
        let from_middle = x.hypot(y);
        let ring = (from_middle - radius).abs() <= half;
        let stroke = (x + y).abs() / 2f64.sqrt() <= half && from_middle <= radius * 1.3;
        pixel.copy_from_slice(if ring || stroke {
            &[150, 150, 150, 255]
        } else {
            &[0, 0, 0, 255]
        });
    }
}

/// The height of a pixel, with its width as the unit.
fn aspect(frame: &Frame) -> f64 {
    let aspect = frame
        .geometry
        .map_or(1.0, |g| g.row_spacing / g.col_spacing);
    if (0.05..=20.0).contains(&aspect) {
        aspect
    } else {
        1.0
    }
}

/// Average the pixels under each pixel of the small picture, after the window and the shutter.
fn shrink(frame: &Frame, cover: Option<&Cover>, size: u32) -> Option<Thumbnail> {
    let (w, h) = (frame.width as usize, frame.height as usize);
    if w == 0 || h == 0 {
        return None;
    }
    let aspect = aspect(frame);
    let (width, height) = (w as f64, h as f64 * aspect);
    let scale = f64::from(size) / width.max(height);
    // Small images are not enlarged, but keep their aspect ratio.
    let scale = scale.min(1.0);
    let fit = |v: f64| ((v * scale).round() as u32).clamp(1, size);
    let (out_w, out_h) = (fit(width), fit(height));

    let window = match &frame.pixels {
        Pixels::Gray(values) => frame.default_window.unwrap_or_else(|| full_range(values)),
        Pixels::Rgba8(_) => Window {
            center: 0.0,
            width: 1.0,
        },
    };
    let pixel = |i: usize| -> Option<[f64; 4]> {
        match &frame.pixels {
            Pixels::Gray(values) => {
                let v = f64::from(*values.get(i)?);
                let v = window
                    .apply(frame.voi_function, v)
                    .or_else(|| Some(frame.voi_lut.as_ref()?.fraction(v)))?;
                let v = if frame.inverted { 1.0 - v } else { v };
                Some([v * 255.0, v * 255.0, v * 255.0, 255.0])
            }
            Pixels::Rgba8(bytes) => {
                let p = bytes.get(i * 4..i * 4 + 4)?;
                Some(std::array::from_fn(|c| f64::from(p[c])))
            }
        }
    };
    let span = |i: u32, out: u32, full: usize| {
        let at = |i: u32| (u64::from(i) * full as u64 / u64::from(out)) as usize;
        at(i)..at(i + 1).max(at(i) + 1).min(full)
    };
    let mut rgba = Vec::with_capacity((out_w * out_h * 4) as usize);
    for y in 0..out_h {
        for x in 0..out_w {
            let mut sum = [0.0; 4];
            let mut count = 0.0;
            for row in span(y, out_h, h) {
                for column in span(x, out_w, w) {
                    let p = match cover {
                        Some(c) if c.hides([column as f64, row as f64]) => {
                            let gray = f64::from(c.gray);
                            [gray, gray, gray, 255.0]
                        }
                        _ => pixel(row * w + column)?,
                    };
                    // Padding can be NaN; it is shown black.
                    (0..4).for_each(|c| sum[c] += if p[c].is_nan() { 0.0 } else { p[c] });
                    count += 1.0;
                }
            }
            rgba.extend(sum.map(|s| (s / count).round() as u8));
        }
    }
    Some(Thumbnail {
        width: out_w,
        height: out_h,
        rgba,
    })
}

fn full_range(values: &[f32]) -> Window {
    let finite = values.iter().copied().filter(|v| v.is_finite());
    let (low, high) = finite.fold((f32::MAX, f32::MIN), |(l, h), v| (l.min(v), h.max(v)));
    let (low, high) = (f64::from(low), f64::from(high));
    if low > high {
        return Window {
            center: 0.0,
            width: 1.0,
        };
    }
    // Nothing is black, not white.
    if low == 0.0 && high == 0.0 {
        return Window {
            center: 1.0,
            width: 1.0,
        };
    }
    Window {
        center: (low + high) / 2.0,
        width: (high - low).max(1.0),
    }
}

fn write_png(t: &Thumbnail) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, t.width, t.height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().ok()?;
    writer.write_image_data(&t.rgba).ok()?;
    writer.finish().ok()?;
    Some(out)
}

fn read_png(bytes: &[u8], size: u32) -> Option<Thumbnail> {
    let mut reader = png::Decoder::new(std::io::Cursor::new(bytes))
        .read_info()
        .ok()?;
    let info = reader.info();
    let (width, height) = (info.width, info.height);
    let plain = info.color_type == png::ColorType::Rgba && info.bit_depth == png::BitDepth::Eight;
    if !plain || width > size || height > size {
        return None;
    }
    let mut rgba = vec![0; (width * height * 4) as usize];
    reader.next_frame(&mut rgba).ok()?;
    Some(Thumbnail {
        width,
        height,
        rgba,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picture_is_windowed_shrunk_and_cached_without_loss() {
        // Left half dark, right half bright.
        let values: Vec<f32> = (0..400 * 200)
            .map(|i| if i % 400 < 200 { 0.0 } else { 100.0 })
            .collect();
        let mut frame = Frame {
            pixel_spacing: None,
            voi_lut: None,
            width: 400,
            height: 200,
            pixels: Pixels::Gray(values.into()),
            inverted: false,
            geometry: None,
            default_window: None,
            voi_function: Default::default(),
        };
        let small = shrink(&frame, None, 100).unwrap();
        assert_eq!((small.width, small.height), (100, 50));
        assert_eq!(small.rgba[..4], [0, 0, 0, 255]);
        assert_eq!(small.rgba[396..400], [255; 4]);
        assert_eq!(read_png(&write_png(&small).unwrap(), 100), Some(small));
        let lut = viewer_types::VoiLut::new(0, vec![255u16, 0], 8, None).unwrap();
        let by_lut = Frame {
            voi_function: viewer_types::VoiFunction::Lut,
            voi_lut: Some(lut.into()),
            ..frame.clone()
        };
        let reversed = shrink(&by_lut, None, 100).unwrap();
        assert_eq!(reversed.rgba[..4], [255; 4]);
        assert_eq!(reversed.rgba[396..400], [0, 0, 0, 255]);
        frame.inverted = true;
        assert_eq!(shrink(&frame, None, 100).unwrap().rgba[..4], [255; 4]);
        frame.pixels = Pixels::Rgba8(vec![7; 4 * 400 * 200].into());
        assert_eq!(shrink(&frame, None, 100).unwrap().rgba[..4], [7; 4]);
        // Free are the columns 100 to 199: a quarter, of which the first half is dark.
        let shutter = viewer_dicom_core::Shutter {
            shapes: vec![viewer_dicom_core::ShutterShape::Rectangle {
                columns: [100.0, 199.0],
                rows: [0.0, 199.0],
            }],
            gray: 0,
        };
        let cover = Cover::new(&shutter, [400, 200], 1.0).unwrap();
        let covered = shrink(&frame, Some(&cover), 100).unwrap();
        let row: Vec<u8> = covered.rgba[..400].iter().step_by(4).copied().collect();
        assert_eq!(row[..25], [0; 25]);
        assert_eq!(row[25..50], [7; 25]);
        assert_eq!(row[50..], [0; 50]);
        // Shorter than declared.
        frame.pixels = Pixels::Gray(vec![0.0; 5].into());
        assert_eq!(shrink(&frame, None, 100), None);
    }
}
