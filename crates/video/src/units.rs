//! Finds every coded picture in a stream, so that the number of pictures does
//! not depend on what a reader of the system makes of it.

use std::collections::VecDeque;

use viewer_dicom_core::EncodedStream;

use crate::demux::{Demux, Track};
use crate::film::MAX_FRAMES;
use crate::probe::Codec;
use crate::{Result, VideoError};

/// The largest part of a coded picture that is taken.
const MAX_UNIT: usize = 64 << 20;

/// A coded picture, in the order of the stream.
#[derive(Clone, Debug)]
pub struct Unit {
    /// Where in the file to begin, how much of the video there to skip, and
    /// how much belongs to the picture.
    pub at: u64,
    pub skip: usize,
    pub len: usize,
    /// Bytes in the form of an MP4 file.
    pub size: usize,
    /// When it is shown, in 1/90000 s from the first.
    pub time: i64,
    /// Decoding can start here.
    pub key: bool,
    /// Data is missing, here or in a picture that this one needs.
    pub broken: bool,
}

/// All pictures of a film, and what a decoder has to know before the first.
#[derive(Debug, Default)]
pub struct Units {
    pub units: Vec<Unit>,
    /// Parameter sets of H.264 and HEVC, or the sequence header of MPEG-2.
    pub settings: Vec<Vec<u8>>,
}

fn unsupported(what: &str) -> VideoError {
    VideoError::Unsupported(what.into())
}

fn damaged(what: &str) -> VideoError {
    VideoError::Damaged(what.into())
}

/// Position of the next 00 00 01.
pub fn start_code(data: &[u8], from: usize) -> Option<usize> {
    let mut i = from + 2;
    while i < data.len() {
        match data[i] {
            0 => i += 1,
            1 if data[i - 1] == 0 && data[i - 2] == 0 => return Some(i - 2),
            _ => i += 3,
        }
    }
    None
}

/// Zeros behind a unit do not belong to it.
pub fn without_zeros(unit: &[u8]) -> &[u8] {
    let end = unit.iter().rposition(|b| *b != 0).map_or(0, |i| i + 1);
    &unit[..end]
}

/// A piece of the file, by its place in the video alone.
struct Mark {
    from: u64,
    at: u64,
    packet: u64,
    times: Option<(i64, i64)>,
}

/// A picture that is still being read.
struct Open {
    unit: Unit,
    from: u64,
    /// Where its last part ends.
    end: u64,
    times: Option<(i64, i64)>,
    /// It has a picture already, and not only things in front of one.
    picture: bool,
    /// MPEG-2: shown at once, and not when the next one like it comes.
    between: bool,
    field: Option<Field>,
}

/// One half of an interlaced picture, whose other half may follow.
#[derive(Clone, Copy, PartialEq)]
struct Field {
    bottom: bool,
    number: u32,
}

struct Scan {
    codec: Codec,
    marks: VecDeque<Mark>,
    /// Places in front of which something is missing.
    lost: Vec<u64>,
    used_packet: u64,
    open: Option<Open>,
    done: Vec<Open>,
    settings: Vec<Vec<u8>>,
    sps: Option<Sps>,
}

/// Read a film once from the beginning to the end. `alive` is called now and
/// then and can stop it. `incomplete`: the file ends before the film.
pub fn scan(
    data: &EncodedStream,
    track: Track,
    codec: Codec,
    incomplete: bool,
    alive: &dyn Fn() -> Result<()>,
) -> Result<Units> {
    let mut demux = Demux::new(data, track, 0);
    let mut scan = Scan {
        codec,
        marks: VecDeque::new(),
        lost: Vec::new(),
        used_packet: 0,
        open: None,
        done: Vec::new(),
        settings: Vec::new(),
        sps: None,
    };
    // `buffer` begins at the unit that is not complete yet.
    let (mut buffer, mut base) = (Vec::new(), 0_u64);
    let (mut packet, mut times) = (0, None);
    let mut current: Option<usize> = None;
    let mut searched = 0;
    loop {
        let before = buffer.len();
        let mut ended = false;
        while buffer.len() < before + (128 << 10) {
            let from = base + buffer.len() as u64;
            let Some(piece) = demux.next(&mut buffer)? else {
                ended = true;
                break;
            };
            if let Some(t) = piece.starts {
                (packet, times) = (packet + 1, t);
            }
            if piece.lost {
                scan.lost.push(from);
            }
            scan.marks.push_back(Mark {
                from,
                at: piece.at,
                packet,
                times,
            });
        }
        alive()?;
        while let Some(at) = start_code(&buffer, searched) {
            // The byte behind it tells what it is.
            if at + 3 >= buffer.len() {
                if ended {
                    buffer.truncate(at);
                }
                break;
            }
            if let Some(start) = current.replace(at) {
                scan.unit(&buffer[start + 3..at], base + start as u64)?;
            }
            searched = at + 3;
        }
        if ended {
            if let Some(start) = current {
                scan.unit(&buffer[start + 3..], base + start as u64)?;
            }
            break;
        }
        searched = searched.max(buffer.len().saturating_sub(3));
        let drop = current.unwrap_or(searched);
        buffer.drain(..drop);
        base += drop as u64;
        searched -= drop;
        current = current.map(|_| 0);
        while scan.marks.get(1).is_some_and(|m| m.from <= base) {
            scan.marks.pop_front();
        }
        if buffer.len() > MAX_UNIT {
            return Err(damaged("a picture is too large"));
        }
    }
    scan.close();
    finish(scan, incomplete)
}

impl Scan {
    /// One unit without its start code, from the place of its start code.
    fn unit(&mut self, all: &[u8], from: u64) -> Result<()> {
        let bytes = match self.codec {
            Codec::Mpeg2 => all,
            _ => without_zeros(all),
        };
        let Some(first) = bytes.first() else {
            return Ok(());
        };
        let end = from + 3 + bytes.len() as u64;
        match self.codec {
            Codec::Mpeg2 => match first {
                0xB3 => {
                    // Size, shape and rate.
                    let main = bytes.get(1..5).filter(|_| bytes.len() >= 8);
                    let main = main.ok_or_else(|| damaged("its settings"))?;
                    match self.settings.first() {
                        None => {
                            // Zeros can also belong to its fixed part.
                            let len = without_zeros(bytes).len().max(8);
                            self.settings.push([&[0, 0, 1], &bytes[..len]].concat());
                        }
                        Some(first) if first[4..8] == *main => {}
                        Some(_) => return Err(unsupported("a film whose settings change")),
                    }
                    self.begin_after_picture(from)?;
                }
                0xB8 => self.begin_after_picture(from)?,
                0x00 => {
                    self.begin_after_picture(from)?;
                    let kind = bytes.get(2).map_or(0, |b| b >> 3 & 7);
                    if !(1..=3).contains(&kind) {
                        return Err(damaged("the kind of a picture"));
                    }
                    self.picture(from)?;
                    let open = self.current(from)?;
                    open.unit.key = kind == 1;
                    open.between = kind == 3;
                }
                // The extension of the first sequence header.
                0xB5 if bytes.len() > 1 && bytes[1] >> 4 == 1 && self.settings.len() == 1 => {
                    self.settings
                        .push([&[0, 0, 1], without_zeros(bytes)].concat());
                }
                // The extension that every picture has.
                0xB5 if bytes.len() > 3 && bytes[1] >> 4 == 8 => {
                    let structure = bytes[3] & 3;
                    if structure != 3 {
                        let bottom = structure == 2;
                        self.half(Field { bottom, number: 0 });
                    }
                }
                _ => {}
            },
            Codec::H264 => match first & 31 {
                1 | 5 => {
                    let sps = self
                        .sps
                        .ok_or_else(|| damaged("its settings are missing"))?;
                    let slice =
                        Slice::read(bytes, &sps).ok_or_else(|| damaged("the head of a picture"))?;
                    let open = self.open.as_ref();
                    let other_half = open.and_then(|o| o.field).zip(slice.field);
                    let other_half = other_half
                        .is_some_and(|(a, b)| a.number == b.number && a.bottom != b.bottom);
                    let starts = slice.first_block == 0;
                    if other_half && starts {
                        // The third half would belong to the next picture.
                        self.current(from)?.field = None;
                    } else {
                        if starts {
                            self.begin_after_picture(from)?;
                        }
                        if !self.current(from)?.picture {
                            self.picture(from)?;
                            self.current(from)?.unit.key = bytes[0] & 31 == 5;
                            if let Some(field) = slice.field {
                                self.half(field);
                            }
                        }
                    }
                }
                2..=4 => return Err(unsupported("H.264 with data partitions")),
                20 => return Err(unsupported("H.264 Stereo High Profile (3D)")),
                kind @ (6..=9 | 14..=18) => {
                    self.begin_after_picture(from)?;
                    if kind == 7 {
                        let sps = Sps::read(bytes).ok_or_else(|| damaged("its settings"))?;
                        self.sps = Some(sps);
                    }
                    if matches!(kind, 7 | 8) {
                        self.setting(bytes)?;
                    }
                }
                _ => {}
            },
            Codec::Hevc => match first >> 1 & 63 {
                kind @ 0..=31 => {
                    // The first slice of a picture says so.
                    let starts = bytes.get(2).is_some_and(|b| b & 0x80 != 0);
                    if starts {
                        self.begin_after_picture(from)?;
                    }
                    if !self.current(from)?.picture {
                        self.picture(from)?;
                        self.current(from)?.unit.key = (16..=21).contains(&kind);
                    }
                }
                kind @ (32..=35 | 39 | 41..=44 | 48..=55) => {
                    self.begin_after_picture(from)?;
                    if kind <= 34 {
                        self.setting(bytes)?;
                    }
                }
                _ => {}
            },
        }
        let mp4 = 4 + bytes.len();
        let mpeg2 = self.codec == Codec::Mpeg2;
        let open = self.current(from)?;
        open.end = end;
        open.unit.size += mp4;
        open.unit.len = (end - open.from) as usize;
        if mpeg2 {
            open.unit.size = open.unit.len;
        }
        Ok(())
    }

    /// The present picture is only every second row. When the one before it is
    /// the other half, the two are one.
    fn half(&mut self, field: Field) {
        let Some(open) = &mut self.open else {
            return;
        };
        open.field = Some(field);
        let waits = self.done.last().and_then(|d| d.field);
        if waits.is_some_and(|f| f.number == field.number && f.bottom != field.bottom)
            && let (Some(second), Some(mut first)) = (self.open.take(), self.done.pop())
        {
            first.field = None;
            first.end = second.end;
            first.unit.len = (second.end - first.from) as usize;
            first.unit.size += second.unit.size;
            self.open = Some(first);
        }
    }

    /// Parameter sets go to the head of the MP4 file, so there can be only
    /// one with each number.
    fn setting(&mut self, bytes: &[u8]) -> Result<()> {
        if self.settings.iter().any(|s| s == bytes) {
            return Ok(());
        }
        let name = |s: &[u8]| match self.codec {
            Codec::H264 => {
                let skip = if s[0] & 31 == 7 { 4 } else { 1 };
                let mut bits = Bits::new(s.get(skip..)?);
                Some((s[0] & 31, bits.number()?))
            }
            _ => Some((s[0] >> 1 & 63, 0)),
        };
        let new = name(bytes).ok_or_else(|| damaged("its settings"))?;
        if self.settings.iter().any(|s| name(s) == Some(new)) {
            return Err(unsupported("a film whose settings change"));
        }
        self.settings.push(bytes.to_vec());
        Ok(())
    }

    fn begin_after_picture(&mut self, from: u64) -> Result<()> {
        if self.open.as_ref().is_some_and(|o| o.picture) {
            self.close();
        }
        self.current(from).map(|_| ())
    }

    fn mark(&self, from: u64) -> Result<&Mark> {
        let i = self.marks.partition_point(|m| m.from <= from);
        let mark = i.checked_sub(1).and_then(|i| self.marks.get(i));
        mark.ok_or_else(|| damaged("the order of the packets"))
    }

    fn current(&mut self, from: u64) -> Result<&mut Open> {
        if self.open.is_none() {
            if self.done.len() >= MAX_FRAMES {
                return Err(unsupported("so many frames"));
            }
            let mark = self.mark(from)?;
            let unit = Unit {
                at: mark.at,
                skip: (from - mark.from) as usize,
                len: 0,
                size: 0,
                time: 0,
                key: false,
                broken: false,
            };
            self.open = Some(Open {
                unit,
                from,
                end: from,
                times: None,
                picture: false,
                between: false,
                field: None,
            });
            self.take_times(from)?;
        }
        self.open.as_mut().ok_or_else(|| damaged("a picture"))
    }

    fn picture(&mut self, from: u64) -> Result<()> {
        self.current(from)?.picture = true;
        // With MPEG-2 a sequence header can lie in one packet and its picture
        // in the next. By the standard the time of the second is that of this
        // picture, but some programs mean the picture after it. It is not
        // used then, as the neighbours say enough.
        if self.codec == Codec::Mpeg2 {
            self.used_packet = self.mark(from)?.packet;
        }
        Ok(())
    }

    /// The times of a packet belong to the first picture that begins in it.
    fn take_times(&mut self, from: u64) -> Result<()> {
        let mark = self.mark(from)?;
        let (packet, times) = (mark.packet, mark.times);
        if packet != self.used_packet {
            self.used_packet = packet;
            if let Some(open) = &mut self.open {
                open.times = times;
            }
        }
        Ok(())
    }

    fn close(&mut self) {
        if let Some(mut open) = self.open.take().filter(|o| o.picture) {
            // Zeros can lie between the end and a place where data is missing.
            // What is missing in front of a picture belongs to the one before.
            let room = open.from + 1..=open.end + 4;
            open.unit.broken |= self.lost.iter().any(|l| room.contains(l));
            self.lost.retain(|l| *l + 4 >= open.end);
            self.done.push(open);
        }
    }
}

/// Bring the times in order, and find what depends on missing data.
fn finish(scan: Scan, incomplete: bool) -> Result<Units> {
    let mut open = scan.done;
    if open.is_empty() {
        return Err(damaged("it has no pictures"));
    }
    if incomplete && let Some(last) = open.last_mut() {
        last.unit.broken = true;
    }
    // Times have 33 bits and may begin anew where recordings were joined.
    const TURN: i64 = 1 << 33;
    let (mut last, mut step, mut shift) = (None::<i64>, 3600, 0);
    for o in &mut open {
        let Some((shown, decoded)) = &mut o.times else {
            continue;
        };
        let ahead = (*shown - *decoded).rem_euclid(TURN);
        if ahead > 90_000 * 10 {
            return Err(damaged("the times of the pictures"));
        }
        if let Some(last) = last {
            let near = |t: i64| last + (t - last + TURN / 2).rem_euclid(TURN) - TURN / 2;
            let mut now = near(*decoded + shift);
            // A little back: only the time of showing was given.
            if now <= last - 90_000 {
                shift += last + step - now;
                now = last + step;
            } else if now > last && now - last < 90_000 {
                step = now - last;
            }
            *decoded = now;
        }
        *shown = *decoded + ahead;
        last = last.max(Some(*decoded));
    }
    let times = if scan.codec == Codec::Mpeg2 {
        mpeg2_times(&open, &scan.settings)?
    } else {
        let times = open.iter().map(|o| o.times.map(|t| t.0));
        times
            .collect::<Option<Vec<_>>>()
            .ok_or_else(|| unsupported("a film that does not say when each picture is shown"))?
    };
    let mut sorted = times.clone();
    sorted.sort_unstable();
    if sorted.windows(2).any(|w| w[1] - w[0] < 90) {
        return Err(damaged("the times of the pictures"));
    }
    // After a start nothing comes that belongs before the end of what was there.
    let mut latest = i64::MIN;
    for (o, time) in open.iter().zip(&times) {
        if o.unit.key && *time <= latest {
            return Err(damaged("the times of the pictures"));
        }
        latest = latest.max(*time);
    }
    let mut units: Vec<Unit> = open.into_iter().map(|o| o.unit).collect();
    // From missing data up to the next start, and what is shown before that
    // start although it comes later.
    let (mut broken, mut start) = (true, i64::MIN);
    for (unit, time) in units.iter_mut().zip(times) {
        if unit.broken {
            broken = true;
        } else if unit.key {
            if broken {
                start = time;
            }
            broken = false;
        }
        unit.broken |= broken || time < start;
        unit.time = time - sorted[0];
    }
    Ok(Units {
        units,
        settings: scan.settings,
    })
}

/// A picture between others is shown at once, any other when the next one of
/// that kind comes. Not every picture has a time; those without get theirs
/// from their neighbours.
fn mpeg2_times(open: &[Open], settings: &[Vec<u8>]) -> Result<Vec<i64>> {
    let mut order = Vec::with_capacity(open.len());
    let mut waits = None;
    for (i, o) in open.iter().enumerate() {
        if o.between {
            order.push(i);
        } else {
            order.extend(waits.replace(i));
        }
    }
    order.extend(waits);
    let rate = settings.first().and_then(|s| s.get(7)).map(|b| b & 15);
    let step = match rate {
        Some(1) => 3753.75,
        Some(2) => 3750.0,
        Some(3) => 3600.0,
        Some(4) => 3003.0,
        Some(5) => 3000.0,
        Some(6) => 1800.0,
        Some(7) => 1501.5,
        Some(8) => 1500.0,
        _ => return Err(damaged("its settings are missing")),
    };
    let known: Vec<(usize, i64)> = (0..)
        .zip(&order)
        .filter_map(|(n, i)| Some((n, open[*i].times?.0)))
        .collect();
    let mut times = vec![0; open.len()];
    for (n, i) in order.iter().enumerate() {
        let after = known.partition_point(|k| k.0 < n);
        let after_time = known.get(after);
        let before = after.checked_sub(1).map(|b| known[b]);
        let away = |k: (usize, i64)| k.1 + ((n as f64 - k.0 as f64) * step).round() as i64;
        times[*i] = match (before, after_time.copied()) {
            (_, Some(k)) if k.0 == n => k.1,
            (Some(a), Some(b)) => {
                let part = (n - a.0) as f64 / (b.0 - a.0) as f64;
                a.1 + ((b.1 - a.1) as f64 * part).round() as i64
            }
            (Some(k), None) | (None, Some(k)) => away(k),
            (None, None) => (n as f64 * step).round() as i64,
        };
    }
    // The order of showing is certain, so the times must follow it.
    if order.windows(2).any(|w| times[w[0]] >= times[w[1]]) {
        return Err(damaged("the times of the pictures"));
    }
    Ok(times)
}

// ------------------------------------------------------------- H.264

/// Bits without the bytes that keep start codes out.
struct Bits {
    data: Vec<u8>,
    at: usize,
}

impl Bits {
    fn new(unit: &[u8]) -> Self {
        let mut out = Vec::with_capacity(unit.len());
        let mut zeros = 0;
        for b in unit {
            if *b == 3 && zeros >= 2 {
                zeros = 0;
                continue;
            }
            zeros = if *b == 0 { zeros + 1 } else { 0 };
            out.push(*b);
        }
        Self { data: out, at: 0 }
    }

    fn bits(&mut self, count: u32) -> Option<u32> {
        let mut out = 0;
        for _ in 0..count {
            let byte = self.data.get(self.at / 8)?;
            out = out << 1 | u32::from(byte >> (7 - self.at % 8) & 1);
            self.at += 1;
        }
        Some(out)
    }

    /// Exp-Golomb, without a sign.
    fn number(&mut self) -> Option<u32> {
        let mut zeros = 0;
        while self.bits(1)? == 0 {
            zeros += 1;
            if zeros > 31 {
                return None;
            }
        }
        Some((1 << zeros) - 1 + self.bits(zeros)?)
    }

    fn signed(&mut self) -> Option<i32> {
        let n = self.number()?;
        let half = n.div_ceil(2) as i32;
        Some(if n % 2 == 1 { half } else { -half })
    }
}

/// What is needed to read the head of a slice.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Sps {
    planes: bool,
    number_bits: u32,
    frames_only: bool,
}

impl Sps {
    fn read(unit: &[u8]) -> Option<Self> {
        let profile = *unit.get(1)?;
        let mut b = Bits::new(unit.get(4..)?);
        b.number()?;
        let mut planes = false;
        if [100, 110, 122, 244, 44, 83, 86, 118, 128, 138, 139, 134, 135].contains(&profile) {
            let chroma = b.number()?;
            if chroma == 3 {
                planes = b.bits(1)? == 1;
            }
            b.number()?;
            b.number()?;
            b.bits(1)?;
            if b.bits(1)? == 1 {
                for list in 0..if chroma == 3 { 12 } else { 8 } {
                    if b.bits(1)? == 1 {
                        let (mut last, mut next) = (8, 8);
                        for _ in 0..if list < 6 { 16 } else { 64 } {
                            if next != 0 {
                                // Further apart than the standard allows is not a list.
                                let step = b.signed().filter(|s| (-128..128).contains(s))?;
                                next = (last + step + 256) % 256;
                            }
                            last = if next == 0 { last } else { next };
                        }
                    }
                }
            }
        }
        let number_bits = b.number()?.checked_add(4).filter(|n| *n <= 16)?;
        match b.number()? {
            0 => {
                b.number()?;
            }
            1 => {
                b.bits(1)?;
                b.signed()?;
                b.signed()?;
                for _ in 0..b.number()?.min(256) {
                    b.signed()?;
                }
            }
            2 => {}
            _ => return None,
        }
        b.number()?;
        b.bits(1)?;
        b.number()?;
        b.number()?;
        let frames_only = b.bits(1)? == 1;
        Some(Self {
            planes,
            number_bits,
            frames_only,
        })
    }
}

struct Slice {
    first_block: u32,
    field: Option<Field>,
}

impl Slice {
    fn read(unit: &[u8], sps: &Sps) -> Option<Self> {
        let mut b = Bits::new(unit.get(1..unit.len().min(40))?);
        let first_block = b.number()?;
        b.number()?;
        b.number()?;
        if sps.planes {
            b.bits(2)?;
        }
        let number = b.bits(sps.number_bits)?;
        let mut field = None;
        if !sps.frames_only && b.bits(1)? == 1 {
            let bottom = b.bits(1)? == 1;
            field = Some(Field { bottom, number });
        }
        Some(Self { first_block, field })
    }
}
