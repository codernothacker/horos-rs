//! The stream as the reader of Windows can use it.
//!
//! Windows reads MP4 as it is. In a transport stream it holds back the last
//! picture of H.264 until another one begins, so a start without a picture is
//! put behind the end. It does not open every program stream, so the packets
//! of the video are given to it as a transport stream. Both are made while
//! reading, and no coded picture is changed.

use std::io;
use std::sync::{Mutex, PoisonError};

use viewer_dicom_core::EncodedStream;

use crate::probe::{Codec, Container};
use crate::{Result, VideoError};

const PACKET: usize = 188;
/// Of the video in the transport stream that is made here.
const VIDEO_PID: u16 = 0x100;
const PMT_PID: u16 = 0x1000;
/// How much of the start and of the end is searched for the video.
const SEARCH: usize = 1 << 20;
/// Packets of a program stream: a film of some hours has fewer.
const MAX_PACKETS: usize = 1 << 24;

/// One packet (PES) of the video in a program stream.
struct Part {
    /// Number of its first packet in the transport stream.
    first: u64,
    offset: u64,
    len: u32,
    /// The clock at this place, as 33 bits and a rest of 9 bits.
    clock: (u64, u16),
}

/// Room for the video in the first packet of a part, which has the clock.
const FIRST: usize = PACKET - 4 - 8;
const REST: usize = PACKET - 4;

fn packets_of(len: u32) -> u64 {
    1 + (len as usize).saturating_sub(FIRST).div_ceil(REST) as u64
}

pub(crate) struct FilmStream {
    data: EncodedStream,
    /// Only for a program stream.
    parts: Option<Vec<Part>>,
    codec: Codec,
    len: u64,
    tail: Vec<u8>,
    /// The part read last, as it is read in small pieces.
    last: Mutex<Option<(u64, Vec<u8>)>>,
}

impl FilmStream {
    pub fn new(data: EncodedStream, codec: Codec, container: Container) -> Result<Self> {
        let failed = |e: io::Error| VideoError::File(e.to_string());
        let mut out = Self {
            len: data.len(),
            data,
            parts: None,
            codec,
            tail: Vec::new(),
            last: Mutex::default(),
        };
        match container {
            Container::ProgramStream => {
                let parts = parts(&out.data).map_err(failed)??;
                let last = parts
                    .last()
                    .ok_or_else(|| VideoError::Damaged("it has no pictures".into()))?;
                let packets = 2 + last.first + packets_of(last.len);
                out.len = packets * PACKET as u64;
                out.parts = Some(parts);
                let counter = (packets - 2) as u8;
                out.tail = end(codec, VIDEO_PID, 0xE0, counter);
            }
            // The last picture of an incomplete file is not whole.
            Container::TransportStream if !out.data.is_cut_off() => {
                out.tail = tail(&out.data, codec).map_err(failed)?;
            }
            _ => {}
        }
        out.len += out.tail.len() as u64;
        Ok(out)
    }

    pub fn len(&self) -> u64 {
        self.len
    }

    /// Fill `out` from `offset` on. Gives fewer bytes only at the end.
    pub fn read_at(&self, offset: u64, out: &mut [u8]) -> io::Result<usize> {
        let room = usize::try_from(self.len.saturating_sub(offset)).unwrap_or(usize::MAX);
        let count = out.len().min(room);
        let out = &mut out[..count];
        let end = self.len - self.tail.len() as u64;
        let split = usize::try_from(end.saturating_sub(offset))
            .unwrap_or(usize::MAX)
            .min(count);
        let (body, tail) = out.split_at_mut(split);
        if !tail.is_empty() {
            let from = offset.saturating_sub(end) as usize;
            tail.copy_from_slice(&self.tail[from..from + tail.len()]);
        }
        match &self.parts {
            None => {
                if self.data.read_at(offset, body)? < body.len() {
                    return Err(io::ErrorKind::UnexpectedEof.into());
                }
            }
            Some(parts) => {
                let mut done = 0;
                while done < body.len() {
                    let at = offset + done as u64;
                    let packet = self.packet(parts, at / PACKET as u64)?;
                    let from = (at % PACKET as u64) as usize;
                    let n = (PACKET - from).min(body.len() - done);
                    body[done..done + n].copy_from_slice(&packet[from..from + n]);
                    done += n;
                }
            }
        }
        Ok(count)
    }

    /// A packet of the transport stream that stands for a program stream.
    fn packet(&self, parts: &[Part], number: u64) -> io::Result<[u8; PACKET]> {
        let number = match number {
            0 => return Ok(programs()),
            1 => return Ok(program(self.codec)),
            n => n - 2,
        };
        let part = &parts[parts.partition_point(|p| p.first <= number) - 1];
        let inside = (number - part.first) as usize;
        let mut head = vec![0x47, (VIDEO_PID >> 8) as u8, VIDEO_PID as u8, 0];
        let skip = if inside == 0 {
            head[1] |= 0x40;
            let (base, rest) = part.clock;
            let clock = base << 15 | 0x7E00 | u64::from(rest);
            head.extend([7, 0x10]);
            head.extend(&clock.to_be_bytes()[2..]);
            0
        } else {
            FIRST + (inside - 1) * REST
        };
        let left = part.len as usize - skip;
        stuff(&mut head, left);
        head[3] |= 0x10 | (number % 16) as u8;
        let mut packet = [0; PACKET];
        packet[..head.len()].copy_from_slice(&head);
        let mut last = self.last.lock().unwrap_or_else(PoisonError::into_inner);
        if last.as_ref().is_none_or(|l| l.0 != part.offset) {
            let mut bytes = vec![0; part.len as usize];
            if self.data.read_at(part.offset, &mut bytes)? < bytes.len() {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            *last = Some((part.offset, bytes));
        }
        let bytes = last.as_ref().map_or(&[][..], |l| &l.1);
        let body = &mut packet[head.len()..];
        body.copy_from_slice(&bytes[skip..skip + body.len()]);
        Ok(packet)
    }
}

/// Fill up a header, which may have an adaptation field already, so that
/// `left` bytes end with the packet. Sets the bit that says there is a field.
fn stuff(head: &mut Vec<u8>, left: usize) {
    let filling = (PACKET - head.len()).saturating_sub(left);
    if head.len() == 4 && filling > 0 {
        head.push(filling as u8 - 1);
        if filling > 1 {
            head.push(0);
            head.resize(4 + filling, 0xFF);
        }
    } else if filling > 0 {
        head[4] += filling as u8;
        head.resize(head.len() + filling, 0xFF);
    }
    if head.len() > 4 {
        head[3] |= 0x20;
    }
}

/// The packet that says which program there is.
fn programs() -> [u8; PACKET] {
    let pmt = 0xE000 | PMT_PID;
    let [high, low] = pmt.to_be_bytes();
    table(0, &[0x00, 0xB0, 13, 0, 1, 0xC1, 0, 0, 0, 1, high, low])
}

/// The packet that says where the video of the program is.
fn program(codec: Codec) -> [u8; PACKET] {
    let kind = match codec {
        Codec::Mpeg2 => 0x02,
        Codec::H264 => 0x1B,
        Codec::Hevc => 0x24,
    };
    let [high, low] = (0xE000 | VIDEO_PID).to_be_bytes();
    table(
        PMT_PID,
        &[
            0x02, 0xB0, 18, 0, 1, 0xC1, 0, 0, high, low, 0xF0, 0, kind, high, low, 0xF0, 0,
        ],
    )
}

fn table(pid: u16, content: &[u8]) -> [u8; PACKET] {
    let mut packet = [0xFF; PACKET];
    let [high, low] = pid.to_be_bytes();
    packet[..5].copy_from_slice(&[0x47, 0x40 | high, low, 0x10, 0]);
    let end = 5 + content.len();
    packet[5..end].copy_from_slice(content);
    packet[end..end + 4].copy_from_slice(&crc(content).to_be_bytes());
    packet
}

/// CRC-32 of MPEG-2 tables.
fn crc(data: &[u8]) -> u32 {
    data.iter().fold(u32::MAX, |crc, byte| {
        (0..8).fold(crc ^ u32::from(*byte) << 24, |c, _| {
            c << 1 ^ if c >> 31 == 1 { 0x04C1_1DB7 } else { 0 }
        })
    })
}

/// A packet that ends the last picture without starting one that would be
/// shown: an access unit delimiter, or the end code of MPEG-2.
fn end(codec: Codec, pid: u16, stream: u8, counter: u8) -> Vec<u8> {
    let mut data = vec![0, 0, 1, stream, 0, 0, 0x80, 0, 0];
    data.extend_from_slice(match codec {
        Codec::Mpeg2 => &[0, 0, 1, 0xB7],
        Codec::H264 => &[0, 0, 0, 1, 0x09, 0xF0],
        Codec::Hevc => &[0, 0, 0, 1, 0x46, 0x01, 0x50],
    });
    // Its length, which a program stream always gives.
    data[5] = (data.len() - 6) as u8;
    let [high, low] = pid.to_be_bytes();
    let mut packet = vec![0x47, 0x40 | high, low, 0x10 | counter & 15];
    stuff(&mut packet, data.len());
    packet.extend(data);
    packet
}

/// What to put behind a transport stream. Nothing when it is not clear.
fn tail(data: &EncodedStream, codec: Codec) -> io::Result<Vec<u8>> {
    // With MPEG-2 the last picture comes without it.
    if codec == Codec::Mpeg2 {
        return Ok(Vec::new());
    }
    let mut head = vec![0; SEARCH];
    let read = data.read_at(0, &mut head)?;
    head.truncate(read);
    let (step, first) = if head.first() == Some(&0x47) {
        (PACKET, 0)
    } else {
        (PACKET + 4, 4)
    };
    if !data.len().is_multiple_of(step as u64) {
        return Ok(Vec::new());
    }
    let pid = |p: &[u8]| u16::from_be_bytes([p[1] & 0x1F, p[2]]);
    let video = head.chunks_exact(step).find_map(|p| {
        let p = &p[first..];
        let start = p.get(payload(p)?..)?;
        let starts = p[1] & 0x40 != 0 && start.starts_with(&[0, 0, 1]);
        let stream = *start.get(3)?;
        (starts && stream & 0xF0 == 0xE0).then(|| (pid(p), stream))
    });
    let Some((video, stream)) = video else {
        return Ok(Vec::new());
    };
    let length = data.len().min((SEARCH / step * step) as u64);
    let mut last = vec![0; length as usize];
    data.read_at(data.len() - length, &mut last)?;
    let last = last.chunks_exact(step).rev().find(|p| {
        let p = &p[first..];
        p[0] == 0x47 && pid(p) == video && payload(p).is_some()
    });
    let Some(last) = last else {
        return Ok(Vec::new());
    };
    let counter = (last[first + 3] & 15) + 1;
    let mut out = last[..first].to_vec();
    out.extend(end(codec, video, stream, counter));
    Ok(out)
}

/// Where the content of a transport packet begins.
fn payload(p: &[u8]) -> Option<usize> {
    match p[3] >> 4 & 3 {
        1 => Some(4),
        3 => Some(5 + usize::from(p[4])),
        _ => None,
    }
}

/// Finds the packets of the first video in a program stream.
fn parts(data: &EncodedStream) -> io::Result<Result<Vec<Part>>> {
    let mut parts: Vec<Part> = Vec::new();
    let (mut at, mut next, mut clock, mut video) = (0, 0, None, None);
    let bad = |what: &str| Ok(Err(VideoError::Damaged(what.into())));
    loop {
        let mut head = [0; 14];
        let read = data.read_at(at, &mut head)?;
        let end = data.len();
        if read < 4 || head[..4] == [0, 0, 1, 0xB9] {
            break;
        }
        // Zeros may fill the end up.
        if head == [0; 14] {
            break;
        }
        if head[..3] != [0, 0, 1] || head[3] < 0xBA {
            return bad("the packets of the program stream");
        }
        if head[3] == 0xBA {
            if read < 14 {
                break;
            }
            if head[4] >> 6 != 1 {
                let what = "a program stream of MPEG-1".into();
                return Ok(Err(VideoError::Unsupported(what)));
            }
            let b = |i: usize| u64::from(head[i]);
            let base = (b(4) >> 3 & 7) << 30
                | (b(4) & 3) << 28
                | b(5) << 20
                | (b(6) >> 3) << 15
                | (b(6) & 3) << 13
                | b(7) << 5
                | b(8) >> 3;
            clock = Some((base, (head[8] as u16 & 3) << 7 | head[9] as u16 >> 1));
            at += 14 + u64::from(head[13] & 7);
            continue;
        }
        if read < 6 {
            break;
        }
        let len = 6 + u32::from(u16::from_be_bytes([head[4], head[5]]));
        let whole = at + u64::from(len) <= end;
        if !whole {
            break;
        }
        if head[3] & 0xF0 == 0xE0 && *video.get_or_insert(head[3]) == head[3] {
            let Some(clock) = clock else {
                return bad("the clock of the program stream");
            };
            if parts.len() >= MAX_PACKETS {
                return bad("too many packets");
            }
            parts.push(Part {
                first: next,
                offset: at,
                len,
                clock,
            });
            next += packets_of(len);
        }
        at += u64::from(len);
    }
    Ok(Ok(parts))
}

#[cfg(test)]
mod tests {
    use super::*;

    const PS: &[u8] = include_bytes!("../films/mpeg2_29.mpg");
    const TS: &[u8] = include_bytes!("../films/h264_25.ts");

    fn all(s: &FilmStream) -> Vec<u8> {
        let mut out = vec![0; s.len() as usize + 5];
        let n = s.read_at(0, &mut out).unwrap();
        assert_eq!(n as u64, s.len());
        out.truncate(n);
        // The same in any pieces.
        for step in [1, 187, 188, 1000] {
            let mut pieces: Vec<u8> = Vec::new();
            loop {
                let mut piece = vec![0; step];
                let n = s.read_at(pieces.len() as u64, &mut piece).unwrap();
                pieces.extend(&piece[..n]);
                if n < step {
                    break;
                }
            }
            assert!(pieces == out, "{step}");
        }
        assert_eq!(s.read_at(u64::MAX, &mut [0; 4]).unwrap(), 0);
        out
    }

    /// The content of a stream's packets joined, with the rules checked that
    /// a reader depends on.
    fn content(stream: &[u8], wanted: u16) -> Vec<u8> {
        let mut out = Vec::new();
        let mut counter = None;
        for p in stream.chunks(PACKET) {
            assert_eq!((p.len(), p[0]), (PACKET, 0x47));
            if u16::from_be_bytes([p[1] & 0x1F, p[2]]) != wanted {
                continue;
            }
            let Some(from) = payload(p) else { continue };
            assert!(counter.is_none_or(|c: u8| (c + 1) & 15 == p[3] & 15));
            counter = Some(p[3] & 15);
            out.extend(&p[from..]);
        }
        out
    }

    #[test]
    fn a_program_stream_as_a_transport_stream() {
        let data = EncodedStream::from_bytes(PS.to_vec());
        let s = FilmStream::new(data, Codec::Mpeg2, Container::ProgramStream).unwrap();
        let ts = all(&s);
        if let Some(path) = std::env::var_os("VIEWER_KEEP_TS") {
            std::fs::write(path, &ts).unwrap();
        }
        // All packets of the video, bit for bit, and the end code.
        let mut expected = Vec::new();
        for p in s.parts.as_ref().unwrap() {
            expected.extend(&PS[p.offset as usize..][..p.len as usize]);
        }
        assert!(expected.len() > 25_000);
        let found = content(&ts, VIDEO_PID);
        assert!(found.starts_with(&expected));
        assert_eq!(found[found.len() - 4..], [0, 0, 1, 0xB7]);
        assert_eq!(found.len(), expected.len() + 13);
        // Known value: the CRC of the usual table for one program.
        assert_eq!(
            ts[..21],
            [
                0x47, 0x40, 0, 0x10, 0, 0, 0xB0, 13, 0, 1, 0xC1, 0, 0, 0, 1, 0xF0, 0, 0x2A, 0xB1,
                0x04, 0xB2
            ]
        );
    }

    /// Packets of every length, so that each way of filling up occurs.
    #[test]
    fn packets_of_every_length() {
        let mut ps = vec![0, 0, 1, 0xBA, 0x44, 0, 4, 0, 4, 1, 1, 0x89, 0xC3, 0xF8];
        let mut expected = Vec::new();
        for len in 0..600_u16 {
            let mut p = vec![0, 0, 1, 0xE0];
            p.extend(len.to_be_bytes());
            p.extend((0..len).map(|i| (i ^ len) as u8));
            ps.extend(&p);
            expected.extend(&p);
            // Sound, which is left out.
            ps.extend([0, 0, 1, 0xC0, 0, 2, 5, 5]);
        }
        let new = |ps: &[u8]| {
            let data = EncodedStream::from_bytes(ps.to_vec());
            FilmStream::new(data, Codec::Mpeg2, Container::ProgramStream)
        };
        let ts = all(&new(&ps).unwrap());
        assert!(content(&ts, VIDEO_PID).starts_with(&expected));

        // Cut anywhere, or changed: an error or a shorter stream, no crash.
        for cut in (0..ps.len()).step_by(97) {
            if let Ok(s) = new(&ps[..cut]) {
                assert!(
                    expected.starts_with(
                        content(&all_once(&s), VIDEO_PID)
                            .split_last_chunk::<13>()
                            .unwrap()
                            .0
                    )
                );
            }
        }
        for i in 0..200 {
            let mut bad = ps.clone();
            bad[i] ^= 0xFF;
            if let Ok(s) = new(&bad) {
                all_once(&s);
            }
        }
        // MPEG-1 has other packets.
        ps[4] = 0x21;
        assert!(matches!(new(&ps), Err(VideoError::Unsupported(_))));
        assert!(matches!(new(b"\0\0\x01\xBA"), Err(VideoError::Damaged(_))));
    }

    fn all_once(s: &FilmStream) -> Vec<u8> {
        let mut out = vec![0; s.len() as usize];
        assert_eq!(s.read_at(0, &mut out).unwrap(), out.len());
        out
    }

    #[test]
    fn the_end_of_a_transport_stream() {
        let new = |b: Vec<u8>| {
            let data = EncodedStream::from_bytes(b);
            FilmStream::new(data, Codec::H264, Container::TransportStream).unwrap()
        };
        let s = new(TS.to_vec());
        let ts = all(&s);
        assert!(ts.starts_with(TS));
        assert_eq!(ts.len(), TS.len() + PACKET);
        let found = content(&ts, VIDEO_PID);
        assert!(found.ends_with(&[0, 0, 0, 1, 0x09, 0xF0]));
        // Packets of 192 bytes.
        let long = TS.chunks(PACKET).flat_map(|p| [&[1, 2, 3, 4], p].concat());
        let long: Vec<u8> = long.collect();
        let s = all(&new(long.clone()));
        assert_eq!(s.len(), long.len() + 192);
        assert_eq!(s[long.len() + 4..], ts[TS.len()..]);
        // Not whole packets, or no video: as it is.
        assert_eq!(new(TS[..TS.len() - 1].to_vec()).tail, []);
        let empty = [&[0x47, 0x1F, 0xFF, 0x10][..], &[0xFF; 184]].concat();
        assert_eq!(new(empty.repeat(20)).tail, []);
        let bare = [&[0x47, 0x40, 0, 0x30, 255][..], &[0xFF; 183]].concat();
        assert_eq!(new(bare.repeat(20)).tail, []);
        // Other containers stay as they are.
        let data = EncodedStream::from_bytes(TS.to_vec());
        let same = FilmStream::new(data, Codec::H264, Container::Mp4).unwrap();
        assert_eq!(all(&same), TS);
    }
}
