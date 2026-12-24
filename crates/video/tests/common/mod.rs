//! The films of this crate as DICOM files, and how to check what is decoded.
#![allow(dead_code)]

use std::sync::Arc;
use std::time::Duration;

use viewer_dicom_core::DicomFile;
use viewer_video::{Film, Limits, VideoError};

pub const WIDTH: usize = 160;
pub const HEIGHT: usize = 90;
pub const FRAMES: u32 = 60;
/// Allowed difference from ffmpeg for the mean colour of a field, of 255.
pub const TOLERANCE: u8 = 4;

pub struct Example {
    pub name: &'static str,
    pub syntax: &'static str,
    pub rate: f64,
    pub stream: &'static [u8],
    /// See films/make_films.py.
    pub grid: &'static [u8],
}

macro_rules! example {
    ($name:literal, $syntax:literal, $rate:expr) => {
        Example {
            name: $name,
            syntax: concat!("1.2.840.10008.1.2.4.", $syntax),
            rate: $rate,
            stream: include_bytes!(concat!("../../films/", $name)),
            grid: include_bytes!(concat!("../../films/", $name, ".grid")),
        }
    };
}

pub const EXAMPLES: [Example; 7] = [
    example!("h264_25.mp4", "102", 25.0),
    example!("h264_29.mp4", "104", 30_000.0 / 1001.0),
    example!("h264_25.ts", "102.1", 25.0),
    example!("mpeg2_25.ts", "100", 25.0),
    example!("mpeg2_29.mpg", "101", 30_000.0 / 1001.0),
    example!("hevc_25.mp4", "107", 25.0),
    example!("hevc_25.ts", "107.1", 25.0),
];

/// A DICOM file around a stream, in fragments of at most `part` bytes.
pub fn dicom(syntax: &str, stream: &[u8], part: usize, frames: &str) -> Vec<u8> {
    let mut out = vec![0; 128];
    out.extend(b"DICM");
    let element = |out: &mut Vec<u8>, group: u16, number: u16, vr: &str, value: &[u8]| {
        out.extend(group.to_le_bytes());
        out.extend(number.to_le_bytes());
        out.extend(vr.as_bytes());
        let pad = value.len() % 2;
        out.extend(((value.len() + pad) as u16).to_le_bytes());
        out.extend(value);
        if pad == 1 {
            out.push(if vr == "UI" { 0 } else { b' ' });
        }
    };
    element(&mut out, 2, 0x10, "UI", syntax.as_bytes());
    element(&mut out, 8, 0x16, "UI", b"1.2.840.10008.5.1.4.1.1.77.1.4.1");
    element(&mut out, 8, 0x18, "UI", b"1.2.3.4");
    let us = |out: &mut Vec<u8>, number, v: usize| {
        element(out, 0x28, number, "US", &(v as u16).to_le_bytes());
    };
    us(&mut out, 2, 3);
    element(&mut out, 0x28, 4, "CS", b"YBR_PARTIAL_420");
    us(&mut out, 6, 0);
    element(&mut out, 0x28, 8, "IS", frames.as_bytes());
    us(&mut out, 0x10, HEIGHT);
    us(&mut out, 0x11, WIDTH);
    us(&mut out, 0x100, 8);
    us(&mut out, 0x101, 8);
    us(&mut out, 0x102, 7);
    us(&mut out, 0x103, 0);
    out.extend([
        0xE0, 0x7F, 0x10, 0, b'O', b'B', 0, 0, 0xFF, 0xFF, 0xFF, 0xFF,
    ]);
    out.extend([0xFE, 0xFF, 0, 0xE0, 0, 0, 0, 0]);
    for fragment in stream.chunks(part) {
        out.extend([0xFE, 0xFF, 0, 0xE0]);
        out.extend((fragment.len().next_multiple_of(2) as u32).to_le_bytes());
        out.extend(fragment);
        out.resize(out.len().next_multiple_of(2), 0);
    }
    out.extend([0xFE, 0xFF, 0xDD, 0xE0, 0, 0, 0, 0]);
    out
}

pub fn open(bytes: Vec<u8>) -> Result<Film, VideoError> {
    Film::open(&DicomFile::from_bytes(bytes).unwrap(), Limits::default())
}

/// Mean colours of 8 x 5 fields, as in the .grid files.
pub fn grid(rgba: &[u8]) -> Vec<u8> {
    let (w, h) = (WIDTH / 8, HEIGHT / 5);
    let mut out = Vec::new();
    for field in 0..40 {
        for channel in 0..3 {
            let sum: usize = (0..w * h)
                .map(|i| {
                    let x = field % 8 * w + i % w;
                    let y = field / 8 * h + i / w;
                    usize::from(rgba[(y * WIDTH + x) * 4 + channel])
                })
                .sum();
            out.push(((sum + w * h / 2) / (w * h)) as u8);
        }
    }
    out
}

/// The number that the picture shows.
pub fn number(grid: &[u8]) -> u32 {
    (0..8).fold(0, |n, i| n << 1 | u32::from(grid[i * 3 + 1] > 128))
}

/// Largest difference.
pub fn difference(a: &[u8], b: &[u8]) -> u8 {
    assert_eq!(a.len(), b.len());
    a.iter().zip(b).map(|(a, b)| a.abs_diff(*b)).max().unwrap()
}

/// Print also when the test passes, whose output is hidden otherwise.
pub fn say(text: &str) {
    use std::io::Write;
    let _ = writeln!(std::io::stderr(), "{text}");
}

/// FNV-1a, only to see whether two runs or two computers give the same.
pub fn hash(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xCBF2_9CE4_8422_2325, |h, b| {
        (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01B3)
    })
}

/// What was seen of one picture.
pub struct Seen {
    pub frame: u32,
    pub time: Duration,
    pub shows: u32,
    pub difference: u8,
    pub hash: u64,
}

pub fn look(film: &Film, example: &Example, frame: u32) -> Result<Seen, VideoError> {
    let never = || false;
    let rgba: Arc<[u8]> = film.picture(frame, &never)?.to_rgba();
    let grid = grid(&rgba);
    let expected = &example.grid[frame as usize * 120..][..120];
    Ok(Seen {
        frame,
        time: film.time(frame, &never)?,
        shows: number(&grid),
        difference: difference(&grid, expected),
        hash: hash(&rgba),
    })
}

/// Play one of the films in every way. `Ok(None)` when this computer has no
/// decoder for it, and the reason was said as it should be.
pub fn play(example: &Example, print: bool) -> Result<Option<()>, String> {
    play_with(example, print, &open)
}

pub type Open<'a> = &'a dyn Fn(Vec<u8>) -> Result<Film, VideoError>;

pub fn play_with(example: &Example, print: bool, open: Open) -> Result<Option<()>, String> {
    let name = example.name;
    // Fragments whose borders lie anywhere, and a wrong number of frames.
    let film = open(dicom(example.syntax, example.stream, 4094, "61"));
    let film = match film {
        Ok(film) => film,
        Err(e) => return no_decoder(name, e),
    };
    let info = film.info().clone();
    let text = |e: VideoError| format!("{name}: {e}");
    let count = match film.frame_count(&|| false) {
        Ok(count) => count,
        Err(e) => return no_decoder(name, e),
    };
    let rate = film.rate(&|| false).map_err(text)?.unwrap_or(0.0);
    println!(
        "{name}: {}, {}, {} x {}, {count} frames, {rate:.4} per second, notes {:?}",
        info.codec,
        info.container,
        info.width,
        info.height,
        film.notes(&|| false).map_err(text)?
    );
    let mut problems = Vec::new();
    let mut note = |bad: bool, what: String| {
        if bad {
            println!("  WRONG {what}");
            problems.push(what);
        }
    };
    note(count != FRAMES, format!("{count} frames, not {FRAMES}"));
    note((rate - example.rate).abs() > 0.01, format!("rate {rate}"));
    let mut hashes = Vec::new();
    for frame in 0..count.min(FRAMES) {
        let seen = look(&film, example, frame).map_err(text)?;
        if print {
            println!(
                "  frame {frame:2}  time {:8.4} s  shows {:2}  difference {}  hash {:016x}",
                seen.time.as_secs_f64(),
                seen.shows,
                seen.difference,
                seen.hash
            );
        }
        let time = f64::from(frame) / example.rate;
        let off = (seen.time.as_secs_f64() - time).abs();
        note(off > 0.002, format!("frame {frame} is {off} s off"));
        note(
            seen.shows != frame,
            format!("frame {frame} shows {}", seen.shows),
        );
        note(
            seen.difference > TOLERANCE,
            format!("frame {frame} differs by {}", seen.difference),
        );
        hashes.push(seen.hash);
    }
    // Jumps, and backwards, with a new film so that nothing is kept.
    let film = open(dicom(example.syntax, example.stream, usize::MAX - 1, "60")).map_err(text)?;
    let order = [47, 3, 59, 0, 24, 23, 25, 58, 11, 12, 13];
    for frame in order.into_iter().chain((0..count.min(FRAMES)).rev()) {
        let seen = look(&film, example, frame).map_err(text)?;
        note(
            seen.hash != hashes[frame as usize],
            format!(
                "frame {frame} is another one after a jump, it shows {}",
                seen.shows
            ),
        );
    }
    if problems.is_empty() {
        println!("{name}: ok");
        Ok(Some(()))
    } else {
        Err(format!("{name}: {} problems: {problems:?}", problems.len()))
    }
}

fn no_decoder(name: &str, e: VideoError) -> Result<Option<()>, String> {
    let text = e.to_string();
    let expected = match e {
        VideoError::OnlyWindows(_) => text.contains("only on Windows"),
        VideoError::NoMediaFoundation => text.contains("Media Feature Pack"),
        VideoError::NoDecoder(_) => text.to_lowercase().contains("install"),
        _ => false,
    };
    if expected {
        say(&format!("{name}: PLAYING WAS NOT TESTED: {text}"));
        Ok(None)
    } else {
        Err(format!("{name}: {text}"))
    }
}
