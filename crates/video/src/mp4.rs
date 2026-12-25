//! The film as an MP4 file, the only container that Windows reads without a
//! doubt. MP4 stays as it is. From the others the pictures are taken as they
//! are coded and given a new head; they are put together when they are read.

use std::io;
use std::sync::{Mutex, PoisonError};

use viewer_dicom_core::EncodedStream;

use crate::decoder::Known;
use crate::demux::Demux;
use crate::film::FilmInfo;
use crate::probe::{Codec, Container};
use crate::units::{Unit, Units, scan, start_code, without_zeros};
use crate::{Result, VideoError};

pub struct FilmStream {
    data: EncodedStream,
    made: Option<Made>,
}

/// An MP4 file that does not exist as a whole.
struct Made {
    codec: Codec,
    track: crate::demux::Track,
    head: Vec<u8>,
    units: Vec<Unit>,
    /// Where each picture begins in the file, and the end of the last.
    places: Vec<u64>,
    /// The picture read last, as it is read in small pieces.
    last: Mutex<Option<(usize, Vec<u8>)>>,
    known: Known,
}

impl FilmStream {
    /// Reads the whole stream once, except for MP4.
    pub fn new(
        data: EncodedStream,
        info: &FilmInfo,
        alive: &dyn Fn() -> Result<()>,
    ) -> Result<Self> {
        if info.container == Container::Mp4 {
            return Ok(Self { data, made: None });
        }
        let track = Demux::find(&data, info.container)?;
        // Packets of a transport stream are whole when the film is.
        let odd = match track {
            crate::demux::Track::Transport { step, .. } => !data.len().is_multiple_of(step as u64),
            _ => false,
        };
        let film = scan(&data, track, info.codec, info.cut_off || odd, alive)?;
        let known = known(&film.units);
        let (head, places) = head(&film, info)?;
        let made = Made {
            codec: info.codec,
            track,
            head,
            units: film.units,
            places,
            last: Mutex::default(),
            known,
        };
        Ok(Self {
            data,
            made: Some(made),
        })
    }

    /// `None` for MP4, where only the reader of the system counts.
    pub fn known(&self) -> Option<Known> {
        self.made.as_ref().map(|m| m.known.clone())
    }

    pub fn len(&self) -> u64 {
        match &self.made {
            None => self.data.len(),
            Some(made) => made.places.last().copied().unwrap_or(0),
        }
    }

    /// Fill `out` from `offset` on. Gives fewer bytes only at the end.
    pub fn read_at(&self, offset: u64, out: &mut [u8]) -> io::Result<usize> {
        let Some(made) = &self.made else {
            return self.data.read_at(offset, out);
        };
        let mut done = 0;
        while done < out.len() {
            let at = offset.saturating_add(done as u64);
            if at >= self.len() {
                break;
            }
            let rest = &mut out[done..];
            if let Some(head) = made.head.get(at as usize..).filter(|h| !h.is_empty()) {
                let n = head.len().min(rest.len());
                rest[..n].copy_from_slice(&head[..n]);
                done += n;
                continue;
            }
            let number = made.places.partition_point(|p| *p <= at) - 1;
            let mut last = made.last.lock().unwrap_or_else(PoisonError::into_inner);
            if last.as_ref().is_none_or(|l| l.0 != number) {
                *last = Some((number, made.read(&self.data, number)?));
            }
            let from = (at - made.places[number]) as usize;
            let unit = last.as_ref().and_then(|l| l.1.get(from..)).unwrap_or(&[]);
            let n = unit.len().min(rest.len());
            if n == 0 {
                return Err(io::ErrorKind::InvalidData.into());
            }
            rest[..n].copy_from_slice(&unit[..n]);
            done += n;
        }
        Ok(done)
    }
}

impl Made {
    fn read(&self, data: &EncodedStream, number: usize) -> io::Result<Vec<u8>> {
        let unit = &self.units[number];
        let wanted = unit.skip + unit.len;
        let mut demux = Demux::new(data, self.track, unit.at).small(wanted + wanted / 8);
        let mut bytes = Vec::new();
        while bytes.len() < unit.skip + unit.len {
            let piece = demux.next(&mut bytes).map_err(io::Error::other)?;
            if piece.is_none() {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
        }
        let bytes = &bytes[unit.skip..unit.skip + unit.len];
        if self.codec == Codec::Mpeg2 {
            return Ok(bytes.to_vec());
        }
        // Lengths in place of start codes.
        let mut out = Vec::with_capacity(unit.size);
        let mut start = start_code(bytes, 0);
        while let Some(at) = start {
            start = start_code(bytes, at + 3);
            let part = without_zeros(&bytes[at + 3..start.unwrap_or(bytes.len())]);
            if !part.is_empty() {
                out.extend((part.len() as u32).to_be_bytes());
                out.extend_from_slice(part);
            }
        }
        // Its place in the file was reckoned from this.
        if out.len() != unit.size {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(out)
    }
}

/// Numbers in the order of showing.
fn known(units: &[Unit]) -> Known {
    let mut order: Vec<_> = units.iter().map(|u| (u.time, u.broken)).collect();
    order.sort_unstable();
    let mut broken: Vec<(u32, u32)> = Vec::new();
    for (n, _) in (0..).zip(&order).filter(|(_, u)| u.1) {
        match broken.last_mut() {
            Some(last) if last.1 + 1 == n => last.1 = n,
            _ => broken.push((n, n)),
        }
    }
    Known {
        count: units.len() as u32,
        broken,
    }
}

fn atom(name: &[u8; 4], parts: &[&[u8]]) -> Vec<u8> {
    let len = 8 + parts.iter().map(|p| p.len()).sum::<usize>();
    let mut out = Vec::with_capacity(len);
    out.extend((len as u32).to_be_bytes());
    out.extend(name);
    parts.iter().for_each(|p| out.extend_from_slice(p));
    out
}

fn words(values: impl IntoIterator<Item = u32>) -> Vec<u8> {
    values.into_iter().flat_map(u32::to_be_bytes).collect()
}

/// Equal values in a row with their count.
fn runs(values: impl Iterator<Item = u32>) -> Vec<u8> {
    let mut runs: Vec<(u32, u32)> = Vec::new();
    for v in values {
        match runs.last_mut() {
            Some(r) if r.1 == v => r.0 += 1,
            _ => runs.push((1, v)),
        }
    }
    let count = runs.len() as u32;
    words(
        [0, count]
            .into_iter()
            .chain(runs.iter().flat_map(|r| [r.0, r.1])),
    )
}

const UNITY: [u32; 9] = [0x1_0000, 0, 0, 0, 0x1_0000, 0, 0, 0, 0x4000_0000];

/// Everything before the first picture, and the place of each picture.
fn head(film: &Units, info: &FilmInfo) -> Result<(Vec<u8>, Vec<u64>)> {
    let units = &film.units;
    let count = units.len() as u32;
    let mut sorted: Vec<i64> = units.iter().map(|u| u.time).collect();
    sorted.sort_unstable();
    // Decoding takes the same steps as showing, only earlier by `delay`.
    let delay = sorted.iter().zip(units).map(|(s, u)| s - u.time).max();
    let delay = delay.unwrap_or(0).max(0);
    let end = |n: usize| match sorted.get(n + 1) {
        Some(next) => next - sorted[n],
        None if n > 0 => sorted[n] - sorted[n - 1],
        None => 3600,
    };
    let length = sorted.last().unwrap_or(&0) + end(units.len() - 1);
    let small = |v: i64| {
        u32::try_from(v).map_err(|_| VideoError::Unsupported("a film of so many hours".into()))
    };
    let (length, delay_word) = (small(length)?, small(delay)?);
    small(i64::from(length) + delay)?;

    let steps = runs((0..units.len()).map(|n| end(n) as u32));
    let shown = units.iter().zip(&sorted);
    let offsets = runs(shown.map(|(u, s)| (u.time + delay - s) as u32));
    let keys: Vec<u32> = (1..).zip(units).filter(|u| u.1.key).map(|u| u.0).collect();
    let keys = words([0, keys.len() as u32].into_iter().chain(keys));
    let sizes = words(
        [0, 0, count]
            .into_iter()
            .chain(units.iter().map(|u| u.size as u32)),
    );

    let size = info.width << 16 | info.height;
    let mut entry = words([0, 1, 0, 0, 0, 0, size, 0x48_0000, 0x48_0000, 0]);
    entry.extend([0, 1]);
    entry.extend([0; 32]);
    entry.extend([0, 0x18, 0xFF, 0xFF]);
    let (name, settings) = match info.codec {
        Codec::H264 => (b"avc1", atom(b"avcC", &[&h264_settings(&film.settings)?])),
        Codec::Hevc => (b"hvc1", atom(b"hvcC", &[&hevc_settings(&film.settings)?])),
        Codec::Mpeg2 => (b"mp4v", atom(b"esds", &[&mpeg2_settings(&film.settings)])),
    };
    let entry = atom(name, &[&entry, &settings]);

    let matrix = words(UNITY);
    let movie = words([0, 0, 0, 90_000, length, 0x1_0000, 0x100_0000, 0, 0]);
    let track = words([7, 0, 0, 1, 0, length, 0, 0, 0, 0]);
    let track_size = words([info.width << 16, info.height << 16]);
    let edit = words([0, 1, length, delay_word, 0x1_0000]);
    let build = |first: u64| {
        let mut place = first;
        let mut places = words([0, count]);
        for u in units {
            places.extend(place.to_be_bytes());
            place += u.size as u64;
        }
        let table = atom(
            b"stbl",
            &[
                &atom(b"stsd", &[&words([0, 1]), &entry]),
                &atom(b"stts", &[&steps]),
                &atom(b"ctts", &[&offsets]),
                &atom(b"stss", &[&keys]),
                &atom(b"stsc", &[&words([0, 1, 1, 1, 1])]),
                &atom(b"stsz", &[&sizes]),
                &atom(b"co64", &[&places]),
            ],
        );
        let here = atom(b"url ", &[&words([1])]);
        let info = atom(
            b"minf",
            &[
                &atom(b"vmhd", &[&words([1, 0, 0])]),
                &atom(b"dinf", &[&atom(b"dref", &[&words([0, 1]), &here])]),
                &table,
            ],
        );
        let media = atom(
            b"mdia",
            &[
                &atom(b"mdhd", &[&words([0, 0, 0, 90_000, length, 0x55C4_0000])]),
                &atom(b"hdlr", &[&words([0, 0]), b"vide", &[0; 13]]),
                &info,
            ],
        );
        let track = atom(
            b"trak",
            &[
                &atom(b"tkhd", &[&track, &matrix, &track_size]),
                &atom(b"edts", &[&atom(b"elst", &[&edit])]),
                &media,
            ],
        );
        let movie = atom(b"mvhd", &[&movie, &matrix, &words([0, 0, 0, 0, 0, 0, 2])]);
        let mut out = atom(b"ftyp", &[b"isom", &words([0x200]), b"isommp41"]);
        out.extend(atom(b"moov", &[&movie, &track]));
        // A length of 64 bits.
        out.extend(words([1]));
        out.extend(b"mdat");
        out.extend((16 + place - first).to_be_bytes());
        out
    };
    // Its length does not depend on the values.
    let first = build(0).len() as u64;
    let mut places = vec![first];
    for u in units {
        places.push(places[places.len() - 1] + u.size as u64);
    }
    Ok((build(first), places))
}

fn missing() -> VideoError {
    VideoError::Damaged("its settings are missing".into())
}

fn with_length(out: &mut Vec<u8>, set: &[u8]) {
    out.extend((set.len() as u16).to_be_bytes());
    out.extend(set);
}

fn h264_settings(sets: &[Vec<u8>]) -> Result<Vec<u8>> {
    let of = |kind: u8| sets.iter().filter(move |s| s[0] & 31 == kind);
    let first = of(7).next().filter(|s| s.len() > 4).ok_or_else(missing)?;
    if of(8).next().is_none() || sets.iter().any(|s| s.len() > 0xFFFF) {
        return Err(missing());
    }
    // There is no room for more, and no more numbers for them in the standard.
    if of(7).count() > 31 || of(8).count() > 255 {
        return Err(VideoError::Unsupported(
            "a film with this many settings".into(),
        ));
    }
    let mut out = vec![1, first[1], first[2], first[3], 0xFF];
    out.push(0xE0 | of(7).count() as u8);
    of(7).for_each(|s| with_length(&mut out, s));
    out.push(of(8).count() as u8);
    of(8).for_each(|s| with_length(&mut out, s));
    if matches!(first[1], 100 | 110 | 122 | 144) {
        // 4:2:0 with 8 bits, the only kind that DICOM allows here.
        out.extend([0xFD, 0xF8, 0xF8, 0]);
    }
    Ok(out)
}

fn hevc_settings(sets: &[Vec<u8>]) -> Result<Vec<u8>> {
    let of = |kind: u8| sets.iter().filter(move |s| s[0] >> 1 & 63 == kind);
    let sps = of(33).next().ok_or_else(missing)?;
    // Without the bytes that keep start codes out.
    let mut plain: Vec<u8> = Vec::new();
    let mut zeros = 0;
    for b in sps {
        if *b == 3 && zeros >= 2 {
            zeros = 0;
            continue;
        }
        zeros = if *b == 0 { zeros + 1 } else { 0 };
        plain.push(*b);
    }
    let general = plain.get(2..15).ok_or_else(missing)?;
    if of(32).next().is_none() || of(34).next().is_none() || sets.iter().any(|s| s.len() > 0xFFFF) {
        return Err(missing());
    }
    // Main profile: 4:2:0 with 8 bits.
    if general[1] & 31 != 1 {
        return Err(VideoError::Unsupported("this profile of HEVC".into()));
    }
    let mut out = vec![1];
    out.extend(&general[1..]);
    out.extend([0xF0, 0, 0xFC, 0xFD, 0xF8, 0xF8, 0, 0]);
    let layers = (general[0] >> 1 & 7) + 1;
    out.push(layers << 3 | (general[0] & 1) << 2 | 3);
    out.push(3);
    for kind in [32, 33, 34] {
        out.push(0x80 | kind);
        out.extend((of(kind).count() as u16).to_be_bytes());
        of(kind).for_each(|s| with_length(&mut out, s));
    }
    Ok(out)
}

fn mpeg2_settings(sets: &[Vec<u8>]) -> Vec<u8> {
    let field = |tag: u8, parts: &[&[u8]]| {
        let len = parts.iter().map(|p| p.len()).sum::<usize>() as u32;
        let mut out = vec![tag];
        out.extend([21, 14, 7].map(|s| 0x80 | (len >> s & 127) as u8));
        out.push((len & 127) as u8);
        parts.iter().for_each(|p| out.extend_from_slice(p));
        out
    };
    // 0x61: MPEG-2 video, Main Profile.
    let mut decoder = vec![0x61, 0x11, 0, 0, 0];
    decoder.extend([0; 8]);
    let decoder = field(4, &[&decoder, &field(5, &[&sets.concat()])]);
    let mut out = vec![0; 4];
    out.extend(field(3, &[&[0, 1, 0], &decoder, &field(6, &[&[2]])]));
    out
}

#[cfg(test)]
#[path = "mp4_tests.rs"]
mod tests;
