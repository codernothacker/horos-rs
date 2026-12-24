//! The coded pictures inside a transport or program stream, without what is
//! around them.

use viewer_dicom_core::EncodedStream;

use crate::probe::Container;
use crate::{Result, VideoError};

const PACKET: usize = 188;
const WINDOW: usize = 256 << 10;
/// How much of a transport stream is searched for the video.
const SEARCH: u64 = 4 << 20;

fn damaged(what: &str) -> VideoError {
    VideoError::Damaged(what.into())
}

/// Reads a file in larger pieces.
struct Window<'a> {
    data: &'a EncodedStream,
    start: u64,
    bytes: Vec<u8>,
    size: usize,
}

impl Window<'_> {
    /// Up to `count` bytes from `at`, fewer only at the end.
    fn get(&mut self, at: u64, count: usize) -> Result<&[u8]> {
        let end = self.start + self.bytes.len() as u64;
        let there = at >= self.start && at + count as u64 <= end;
        if !there {
            self.bytes.resize(self.size.max(count), 0);
            let read = self.data.read_at(at, &mut self.bytes);
            let read = read.map_err(|e| VideoError::File(e.to_string()))?;
            self.bytes.truncate(read);
            self.start = at;
        }
        let from = ((at - self.start) as usize).min(self.bytes.len());
        let to = (from + count).min(self.bytes.len());
        Ok(&self.bytes[from..to])
    }
}

/// A piece of the video that lies in one place of the file.
#[derive(Clone, Copy, Debug)]
pub struct Piece {
    /// Where to begin again to get this piece.
    pub at: u64,
    /// A packet (PES) begins here, with the time that a picture in it is
    /// shown and the time that it is decoded, in 1/90000 s.
    pub starts: Option<Option<(i64, i64)>>,
    /// Something in front of it is missing.
    pub lost: bool,
}

/// Which part of the file is the video.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Track {
    Transport {
        /// 188 bytes, or 192 with 4 in front.
        step: usize,
        pid: u16,
    },
    Program {
        stream: u8,
    },
    /// All of it.
    Whole,
}

pub struct Demux<'a> {
    window: Window<'a>,
    track: Track,
    at: u64,
    counter: Option<u8>,
    lost: bool,
}

impl<'a> Demux<'a> {
    /// From a place that a [`Piece`] had, or 0.
    pub fn new(data: &'a EncodedStream, track: Track, at: u64) -> Self {
        let window = Window {
            data,
            start: 0,
            bytes: Vec::new(),
            size: WINDOW,
        };
        Self {
            window,
            track,
            at,
            counter: None,
            lost: false,
        }
    }

    /// Not more than about `bytes` are wanted.
    pub fn small(mut self, bytes: usize) -> Self {
        self.window.size = bytes.clamp(4 << 10, WINDOW);
        self
    }

    /// The first video in the stream.
    pub fn find(data: &'a EncodedStream, container: Container) -> Result<Track> {
        let none = || damaged("it has no pictures");
        match container {
            Container::Mp4 | Container::Elementary => Ok(Track::Whole),
            Container::ProgramStream => {
                let mut all = Self::new(data, Track::Program { stream: 0 }, 0);
                loop {
                    let (id, _, len) = all.program_packet()?.ok_or_else(none)?;
                    if id & 0xF0 == 0xE0 {
                        return Ok(Track::Program { stream: id });
                    }
                    all.at += len as u64;
                }
            }
            Container::TransportStream => {
                let mut all = Self::new(data, Track::Whole, 0);
                let step = if all.window.get(0, 1)? == [0x47] {
                    PACKET
                } else {
                    PACKET + 4
                };
                while all.at < SEARCH {
                    let packet = all.window.get(all.at, step)?;
                    if packet.len() < step {
                        break;
                    }
                    let p = &packet[step - PACKET..];
                    let start = payload(p).and_then(|i| p.get(i..i + 4));
                    if p[1] & 0x40 != 0
                        && let Some([0, 0, 1, 0xE0..=0xEF]) = start
                    {
                        return Ok(Track::Transport { step, pid: pid(p) });
                    }
                    all.at += step as u64;
                }
                Err(none())
            }
        }
    }

    /// Puts the next piece behind `out`. `None` at the end.
    pub fn next(&mut self, out: &mut Vec<u8>) -> Result<Option<Piece>> {
        match self.track {
            Track::Whole => {
                let at = self.at;
                let size = self.window.size;
                let bytes = self.window.get(at, size)?;
                out.extend_from_slice(bytes);
                let len = bytes.len();
                self.at += len as u64;
                Ok((len > 0).then_some(Piece {
                    at,
                    starts: (at == 0).then_some(None),
                    lost: false,
                }))
            }
            Track::Program { stream } => self.next_program(stream, out),
            Track::Transport { step, pid } => self.next_transport(step, pid, out),
        }
    }

    fn next_transport(
        &mut self,
        step: usize,
        wanted: u16,
        out: &mut Vec<u8>,
    ) -> Result<Option<Piece>> {
        loop {
            let at = self.at;
            let packet = self.window.get(at, step)?;
            if packet.len() < step {
                return Ok(None);
            }
            self.at += step as u64;
            let p = &packet[step - PACKET..];
            if p[0] != 0x47 {
                return Err(damaged("the packets of the transport stream"));
            }
            if pid(p) != wanted {
                continue;
            }
            // The error bit: its content is not to be trusted.
            if p[1] & 0x80 != 0 {
                self.lost = true;
                continue;
            }
            let Some(from) = payload(p) else { continue };
            if p[3] & 0xC0 != 0 {
                return Err(VideoError::Unsupported("an encrypted stream".into()));
            }
            let counter = p[3] & 15;
            let told = p[3] & 0x20 != 0 && p[4] > 0 && p[5] & 0x80 != 0;
            match self.counter {
                // Sent twice.
                Some(last) if last == counter && !told => continue,
                Some(last) if (last + 1) & 15 != counter && !told => self.lost = true,
                _ => {}
            }
            self.counter = Some(counter);
            let content = p.get(from..).unwrap_or(&[]);
            let (starts, content) = if p[1] & 0x40 != 0 {
                let (times, skip) = packet_head(content)?;
                (Some(times), content.get(skip..).unwrap_or(&[]))
            } else {
                (None, content)
            };
            out.extend_from_slice(content);
            return Ok(Some(Piece {
                at,
                starts,
                lost: std::mem::take(&mut self.lost),
            }));
        }
    }

    fn next_program(&mut self, wanted: u8, out: &mut Vec<u8>) -> Result<Option<Piece>> {
        loop {
            let Some((id, at, len)) = self.program_packet()? else {
                return Ok(None);
            };
            self.at = at + len as u64;
            if id != wanted {
                continue;
            }
            let content = self.window.get(at, len)?;
            let (times, skip) = packet_head(content)?;
            let content = content.get(skip..).unwrap_or(&[]);
            out.extend_from_slice(content);
            return Ok(Some(Piece {
                at,
                starts: Some(times),
                lost: false,
            }));
        }
    }

    /// Kind, place and length of the next whole packet of a program stream.
    fn program_packet(&mut self) -> Result<Option<(u8, u64, usize)>> {
        loop {
            let at = self.at;
            let head = self.window.get(at, 14)?;
            // The end code, or zeros that fill up the end.
            if head.len() < 6 || head[..4] == [0, 0, 1, 0xB9] || head.iter().all(|b| *b == 0) {
                return Ok(None);
            }
            let [0, 0, 1, id @ 0xBA..=0xFF] = head[..4] else {
                return Err(damaged("the packets of the program stream"));
            };
            if id == 0xBA {
                if head[4] >> 6 != 1 {
                    let what = "a program stream of MPEG-1";
                    return Err(VideoError::Unsupported(what.into()));
                }
                let Some(more) = head.get(13) else {
                    return Ok(None);
                };
                self.at += 14 + u64::from(more & 7);
                continue;
            }
            let len = 6 + usize::from(u16::from_be_bytes([head[4], head[5]]));
            let whole = self.window.get(at, len)?.len() == len;
            return Ok(whole.then_some((id, at, len)));
        }
    }
}

fn pid(p: &[u8]) -> u16 {
    u16::from_be_bytes([p[1] & 0x1F, p[2]])
}

/// Where the content of a transport packet begins.
fn payload(p: &[u8]) -> Option<usize> {
    match p[3] >> 4 & 3 {
        1 => Some(4),
        3 => Some(5 + usize::from(p[4])),
        _ => None,
    }
}

/// The times in the head of a packet (PES), and its length.
fn packet_head(p: &[u8]) -> Result<(Option<(i64, i64)>, usize)> {
    let bad = || damaged("the head of a packet");
    let [0, 0, 1, _, _, _, 0x80..=0xBF, flags, more, rest @ ..] = p else {
        return Err(bad());
    };
    let time = |i: usize| -> Option<i64> {
        let t = rest.get(i..i + 5)?;
        let b = |i: usize| i64::from(t[i]);
        // Marker bits stand between the parts.
        Some((b(0) >> 1 & 7) << 30 | b(1) << 22 | (b(2) >> 1) << 15 | b(3) << 7 | b(4) >> 1)
    };
    let times = match flags >> 6 {
        2 => {
            let shown = time(0).ok_or_else(bad)?;
            Some((shown, shown))
        }
        3 => Some((time(0).ok_or_else(bad)?, time(5).ok_or_else(bad)?)),
        _ => None,
    };
    let skip = 9 + usize::from(*more);
    if skip > p.len() {
        return Err(bad());
    }
    Ok((times, skip))
}
