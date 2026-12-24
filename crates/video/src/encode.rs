//! Films made of pictures: H.264 in an MP4 file, coded by Windows.
//!
//! What was written is read again by [`written`], which knows nothing of Windows.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

use crate::picture::Matrix;
use crate::{Result, VideoError};

/// Shorter and longer sides are refused by the encoder of Windows.
pub const SIDES: [u32; 2] = [64, 4096];
/// Rows and columns together: level 5.1 of H.264.
const MOST_PIXELS: u32 = 4096 * 2304;
/// Pictures in a second.
pub const RATES: [f64; 2] = [0.5, 120.0];

/// What a film is to be like.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shape {
    /// Both sides are even, because two pixels share a colour.
    pub width: u32,
    pub height: u32,
    /// Pictures in a second.
    pub rate: f64,
}

impl Shape {
    pub fn check(&self) -> Result<()> {
        let side = |n: u32| n.is_multiple_of(2) && (SIDES[0]..=SIDES[1]).contains(&n);
        if !side(self.width) || !side(self.height) || self.width * self.height > MOST_PIXELS {
            return Err(VideoError::Unsupported(format!(
                "a video of {} x {} pixels",
                self.width, self.height
            )));
        }
        if !(RATES[0]..=RATES[1]).contains(&self.rate) {
            return Err(VideoError::Unsupported(format!(
                "a video of {} images per second",
                self.rate
            )));
        }
        Ok(())
    }

    /// Four bits a pixel, as Horos has it, within what players can take.
    #[cfg(windows)]
    pub(crate) fn bits_per_second(&self) -> u32 {
        let pixels = f64::from(self.width) * f64::from(self.height);
        (pixels * self.rate * 4.0).clamp(2e6, 100e6) as u32
    }

    /// When a picture begins, in units of 100 ns.
    #[cfg(windows)]
    pub(crate) fn time(&self, picture: u32) -> i64 {
        (f64::from(picture) * 1e7 / self.rate).round() as i64
    }
}

/// Whether this computer can write films, and otherwise why not.
pub fn can_encode() -> Result<()> {
    #[cfg(windows)]
    return crate::mf_encode::available();
    #[cfg(not(windows))]
    Err(VideoError::NoEncoder)
}

/// Writes a film picture by picture. It has to stay on the thread that has made it. A file
/// that was not finished is of no use.
pub struct Encoder {
    shape: Shape,
    nv12: Vec<u8>,
    #[cfg(windows)]
    writer: crate::mf_encode::Writer,
}

impl Encoder {
    /// `path` ends with `.mp4`. What is there already is written over.
    pub fn create(path: &Path, shape: Shape) -> Result<Self> {
        shape.check()?;
        #[cfg(windows)]
        return Ok(Self {
            shape,
            nv12: Vec::new(),
            writer: crate::mf_encode::Writer::create(path, shape)?,
        });
        #[cfg(not(windows))]
        {
            let _ = path;
            Err(VideoError::NoEncoder)
        }
    }

    /// Red, green and blue of each pixel, row by row.
    pub fn picture(&mut self, rgb: &[u8]) -> Result<()> {
        to_nv12(rgb, &self.shape, &mut self.nv12)?;
        #[cfg(windows)]
        self.writer.picture(&self.nv12)?;
        Ok(())
    }

    pub fn finish(self) -> Result<()> {
        #[cfg(windows)]
        self.writer.finish()?;
        Ok(())
    }
}

/// Weights of red and blue for the brightness.
pub(crate) fn weights(matrix: Matrix) -> [f64; 2] {
    match matrix {
        Matrix::Bt601 => [0.299, 0.114],
        Matrix::Bt709 => [0.2126, 0.0722],
    }
}

/// Brightness of all pixels, then colours of each 2 x 2 of them. The matrix is the one that
/// players take for this height when a file does not say it.
fn to_nv12(rgb: &[u8], shape: &Shape, out: &mut Vec<u8>) -> Result<()> {
    let (width, height) = (shape.width as usize, shape.height as usize);
    if rgb.len() != width * height * 3 {
        return Err(VideoError::Unsupported("a picture of another size".into()));
    }
    let [red, blue] = weights(Matrix::assumed(shape.height));
    let green = 1.0 - red - blue;
    let light = |p: &[u8; 3]| {
        (red * f64::from(p[0]) + green * f64::from(p[1]) + blue * f64::from(p[2])) / 255.0
    };
    out.clear();
    out.reserve(width * height * 3 / 2);
    let y = |p: &[u8; 3]| (16.0 + 219.0 * light(p)).round() as u8;
    out.extend(rgb.as_chunks::<3>().0.iter().map(y));
    for rows in rgb.chunks_exact(width * 3 * 2) {
        let (above, below) = rows.split_at(width * 3);
        let (above, below) = (above.as_chunks::<6>().0, below.as_chunks::<6>().0);
        for (a, b) in above.iter().zip(below) {
            let mean = |i: usize| {
                let sum = [a[i], a[i + 3], b[i], b[i + 3]].map(f64::from);
                sum.iter().sum::<f64>() / 4.0 / 255.0
            };
            let [r, g, b] = [mean(0), mean(1), mean(2)];
            let y = red * r + green * g + blue * b;
            let u = 128.0 + 224.0 * (b - y) / (2.0 * (1.0 - blue));
            let v = 128.0 + 224.0 * (r - y) / (2.0 * (1.0 - red));
            out.extend([u.round() as u8, v.round() as u8]);
        }
    }
    Ok(())
}

/// What an MP4 file says about its film.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Written {
    pub pictures: u32,
    pub width: u32,
    pub height: u32,
    /// From the first picture to the end of the last.
    pub seconds: f64,
    /// When the first picture comes, which should be at once.
    pub start: f64,
    /// How long the picture is shown that is shown for the shortest time, and for the longest.
    pub each: [f64; 2],
    /// Pictures that need no other one.
    pub whole: u32,
}

impl Written {
    /// The first picture is there at once, and all of them are shown for the same time.
    pub fn is_even(&self, rate: f64) -> bool {
        let same = |seconds: f64| (seconds - 1.0 / rate).abs() < 0.0005;
        self.start.abs() < 0.001 && self.each.into_iter().all(same)
    }
}

/// Reads the tables of an MP4 file with one video, for a look at what was written.
pub fn written(path: &Path) -> Result<Written> {
    let failed = |e: io::Error| VideoError::File(e.kind().to_string());
    let mut file = File::open(path).map_err(failed)?;
    let moov = find_moov(&mut file).map_err(failed)?.ok_or_else(broken)?;
    let mut tracks = boxes(&moov).filter(|b| &b.0 == b"trak");
    let (media, edits) = tracks
        .find_map(|(_, track)| {
            let media = inside(track, b"mdia")?;
            // The kind of the track.
            let edits = inside(track, b"edts").and_then(|e| inside(e, b"elst"));
            (inside(media, b"hdlr")?.get(8..12)? == b"vide").then_some((media, edits))
        })
        .ok_or_else(broken)?;
    let units = inside(&moov, b"mvhd").and_then(units);
    read_track(media, edits, units.unwrap_or(0)).ok_or_else(broken)
}

fn broken() -> VideoError {
    VideoError::Damaged("the tables of the file".into())
}

/// The part of the file with the tables. Films of hours have some megabytes of them.
fn find_moov(file: &mut File) -> io::Result<Option<Vec<u8>>> {
    const MOST: u64 = 256 << 20;
    let end = file.metadata()?.len();
    let mut at = 0;
    while at + 8 <= end {
        file.seek(SeekFrom::Start(at))?;
        let mut head = [0; 16];
        file.read_exact(&mut head[..8])?;
        let mut size = u64::from(u32::from_be_bytes([head[0], head[1], head[2], head[3]]));
        let mut begin = 8;
        match size {
            0 => size = end - at,
            1 => {
                file.read_exact(&mut head[8..])?;
                size = u64::from_be_bytes(head[8..].try_into().unwrap_or_default());
                begin = 16;
            }
            _ => {}
        }
        if size < begin || size > end - at {
            return Ok(None);
        }
        if &head[4..8] == b"moov" {
            if size > MOST {
                return Ok(None);
            }
            let mut content = vec![0; (size - begin) as usize];
            file.read_exact(&mut content)?;
            return Ok(Some(content));
        }
        at += size;
    }
    Ok(None)
}

fn word(data: &[u8], at: usize) -> Option<u32> {
    let bytes = data.get(at..at.checked_add(4)?)?;
    Some(u32::from_be_bytes(bytes.try_into().ok()?))
}

/// Name and content of each box, as long as they make sense.
fn boxes(mut data: &[u8]) -> impl Iterator<Item = ([u8; 4], &[u8])> {
    std::iter::from_fn(move || {
        let size = word(data, 0)? as usize;
        let name = data.get(4..8)?.try_into().ok()?;
        let content = data.get(8..size)?;
        data = &data[size..];
        Some((name, content))
    })
}

fn inside<'a>(data: &'a [u8], name: &[u8; 4]) -> Option<&'a [u8]> {
    boxes(data).find(|b| &b.0 == name).map(|b| b.1)
}

/// In a second, from the head of the film or of a track.
fn units(head: &[u8]) -> Option<u32> {
    let units = match head.first()? {
        0 => word(head, 12)?,
        _ => word(head, 20)?,
    };
    (units > 0).then_some(units)
}

/// Seconds until the time `first` of a track comes, by its list of edits.
fn begins(first: i64, units: u32, edits: Option<&[u8]>, film_units: u32) -> Option<f64> {
    let (mut wait, mut from) = (0.0, 0);
    if let Some(edits) = edits {
        let long = *edits.first()? == 1;
        let value = |at: usize| {
            let high = word(edits, at)?;
            Some(match long {
                true => i64::from(high as i32) << 32 | i64::from(word(edits, at + 4)?),
                false => i64::from(high as i32),
            })
        };
        let (each, second) = if long { (20, 8) } else { (12, 4) };
        for i in 0..word(edits, 4)? as usize {
            let at = 8 + i.checked_mul(each)?;
            match value(at + second)? {
                // Nothing is shown for a while.
                -1 if film_units > 0 => wait += value(at)? as f64 / f64::from(film_units),
                time => {
                    from = time;
                    break;
                }
            }
        }
    }
    Some(wait + first.saturating_sub(from) as f64 / f64::from(units))
}

/// More than a film of any use has. Damaged tables can say any number.
const MOST_PICTURES: usize = 1 << 24;

fn read_track(media: &[u8], edits: Option<&[u8]>, film_units: u32) -> Option<Written> {
    let units = units(inside(media, b"mdhd")?)?;
    let table = inside(inside(media, b"minf")?, b"stbl")?;
    let pictures = word(inside(table, b"stsz")?, 8)?;
    let times = inside(table, b"stts")?;
    let runs = times.get(8..)?.as_chunks::<8>().0;
    let runs = runs.iter().take(word(times, 4)? as usize);
    // When each is decoded, and then when it is shown.
    let mut shown = Vec::new();
    let mut length = 0i64;
    for run in runs {
        let (n, each) = (word(run, 0)?, word(run, 4)?);
        if shown.len() + n as usize > MOST_PICTURES {
            return None;
        }
        for _ in 0..n {
            shown.push(length);
            length += i64::from(each);
        }
    }
    if let Some(offsets) = inside(table, b"ctts") {
        let runs = offsets.get(8..)?.as_chunks::<8>().0;
        let runs = runs.iter().take(word(offsets, 4)? as usize);
        let mut left = shown.iter_mut();
        for run in runs {
            let (n, offset) = (word(run, 0)?, word(run, 4)? as i32);
            for time in left.by_ref().take(n as usize) {
                *time += i64::from(offset);
            }
        }
        shown.sort_unstable();
    }
    let first = *shown.first()?;
    // The last one is shown until the end.
    let ends = shown.iter().skip(1).copied().chain([first + length]);
    let each = shown.iter().zip(ends).map(|(from, to)| to - from);
    let (shortest, longest) = (each.clone().min()?, each.max()?);
    let start = begins(first, units, edits, film_units)?;
    // Without this table all of them are.
    let whole = match inside(table, b"stss") {
        Some(list) => word(list, 4)?,
        None => pictures,
    };
    let format = inside(table, b"stsd")?;
    let (name, format) = boxes(format.get(8..)?).next()?;
    let size = word(format, 24)?;
    (shown.len() == pictures as usize && &name == b"avc1").then_some(Written {
        pictures,
        width: size >> 16,
        height: size & 0xFFFF,
        seconds: length as f64 / f64::from(units),
        start,
        whole,
        each: [shortest, longest].map(|n| n as f64 / f64::from(units)),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::picture::{Layout, Picture};

    #[test]
    fn the_tables_of_a_film_that_others_have_made() {
        let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/films/");
        let film = written(Path::new(&format!("{folder}h264_25.mp4"))).unwrap();
        assert_eq!((film.pictures, film.width, film.height), (60, 160, 90));
        assert!((film.seconds - 2.4).abs() < 0.001, "{}", film.seconds);
        // Its pictures are not in the order in which they are shown.
        assert!(film.is_even(25.0), "{film:?}");
        assert!(!film.is_even(24.0));
        for other in ["hevc_25.mp4", "h264_25.ts"] {
            assert!(written(Path::new(&format!("{folder}{other}"))).is_err());
        }
    }

    #[test]
    fn cut_tables_do_no_harm() {
        let whole = include_bytes!("../films/h264_25.mp4");
        let file = tempfile();
        for end in (0..whole.len()).step_by(37) {
            std::fs::write(&file, &whole[..end]).unwrap();
            let _ = written(&file);
        }
        std::fs::remove_file(&file).unwrap();
    }

    fn tempfile() -> std::path::PathBuf {
        std::env::temp_dir().join(format!("viewer-video-{}.mp4", std::process::id()))
    }

    /// Through the same formulas as a film that is played.
    #[test]
    fn colours_come_back() {
        for height in [64, 720] {
            let shape = Shape {
                width: 64,
                height,
                rate: 10.0,
            };
            let colours = [[0, 0, 0], [255; 3], [128; 3], [255, 0, 0], [0, 200, 40]];
            for colour in colours {
                let rgb = colour.repeat(64 * height as usize);
                let mut nv12 = Vec::new();
                to_nv12(&rgb, &shape, &mut nv12).unwrap();
                let layout = Layout {
                    stride: 64,
                    coded_height: height,
                    left: 0,
                    top: 0,
                    width: 64,
                    height,
                    matrix: Matrix::assumed(height),
                    full_range: false,
                };
                let back = Picture::from_nv12(&nv12, &layout).unwrap().to_rgba();
                for (a, b) in back.iter().zip(&colour) {
                    assert!(a.abs_diff(*b) <= 2, "{colour:?} {:?}", &back[..4]);
                }
            }
        }
    }

    #[test]
    fn sizes_that_cannot_be_are_refused() {
        let shape = |width, height, rate| Shape {
            width,
            height,
            rate,
        };
        assert!(shape(512, 512, 10.0).check().is_ok());
        for bad in [
            shape(511, 512, 10.0),
            shape(32, 512, 10.0),
            shape(4096, 4096, 10.0),
            shape(512, 512, 0.0),
            shape(512, 512, f64::NAN),
        ] {
            assert!(bad.check().is_err(), "{bad:?}");
        }
    }

    #[cfg(not(windows))]
    #[test]
    fn elsewhere_only_the_message() {
        assert_eq!(can_encode(), Err(VideoError::NoEncoder));
    }
}
