//! What a stream says it is. Only what is recognised here, and what the
//! transfer syntax promised, gets to the decoder of the system.

use std::fmt;

use crate::{Result, VideoError};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Codec {
    Mpeg2,
    H264,
    Hevc,
}

impl fmt::Display for Codec {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(match self {
            Self::Mpeg2 => "MPEG-2",
            Self::H264 => "H.264",
            Self::Hevc => "HEVC (H.265)",
        })
    }
}

impl Codec {
    /// `None` when the transfer syntax is not one for video. An error for
    /// those whose pictures would not be shown as they are meant.
    pub fn of_syntax(uid: &str) -> Option<Result<Self>> {
        let number = uid.strip_prefix("1.2.840.10008.1.2.4.")?;
        // A second set of syntaxes allows the stream to be in many fragments.
        let number = number.strip_suffix(".1").unwrap_or(number);
        let refuse = |what: &str| Some(Err(VideoError::Unsupported(what.into())));
        match number {
            "100" | "101" => Some(Ok(Self::Mpeg2)),
            "102" | "103" | "104" | "105" => Some(Ok(Self::H264)),
            // The decoder of Windows gives one eye only, without saying so.
            "106" => refuse("H.264 Stereo High Profile (3D)"),
            "107" => Some(Ok(Self::Hevc)),
            "108" => refuse("HEVC with 10 bits"),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Container {
    Mp4,
    TransportStream,
    ProgramStream,
    /// The coded pictures alone.
    Elementary,
}

impl fmt::Display for Container {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(match self {
            Self::Mp4 => "MP4",
            Self::TransportStream => "MPEG transport stream",
            Self::ProgramStream => "MPEG program stream",
            Self::Elementary => "elementary stream",
        })
    }
}

impl Container {
    /// Bytes that [`Self::sniff`] wants, when there are as many.
    pub const HEAD: usize = 4 + 192 * 4;

    pub fn sniff(head: &[u8]) -> Option<Self> {
        let sync = |first: usize, step: usize| {
            let mut at = (first..head.len()).step_by(step).peekable();
            at.peek().is_some() && at.all(|i| head[i] == 0x47)
        };
        if head.get(4..8) == Some(b"ftyp") {
            return Some(Self::Mp4);
        }
        // Packets of 188 bytes, or 192 with a time in front.
        if head.len() >= 188 && (sync(0, 188) || sync(4, 192)) {
            return Some(Self::TransportStream);
        }
        match head {
            [0, 0, 1, 0xBA, ..] => Some(Self::ProgramStream),
            // MPEG-2 sequence header; else an H.264 or HEVC unit, whose first
            // bit is always 0.
            [0, 0, 1, 0xB3 | 0..=0x7F, ..] | [0, 0, 0, 1, 0xB3 | 0..=0x7F, ..] => {
                Some(Self::Elementary)
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn syntaxes() {
        let of = |n: &str| Codec::of_syntax(&format!("1.2.840.10008.1.2.4.{n}"));
        assert_eq!(of("100"), Some(Ok(Codec::Mpeg2)));
        assert_eq!(of("101.1"), Some(Ok(Codec::Mpeg2)));
        for n in ["102", "103", "104.1", "105"] {
            assert_eq!(of(n), Some(Ok(Codec::H264)));
        }
        assert_eq!(of("107"), Some(Ok(Codec::Hevc)));
        for n in ["106", "106.1", "108"] {
            assert!(matches!(of(n), Some(Err(VideoError::Unsupported(_)))));
        }
        for n in ["50", "90", "110", "1001", "10", ""] {
            assert_eq!(of(n), None, "{n}");
        }
        assert_eq!(Codec::of_syntax("1.2.840.10008.1.2.1"), None);
    }

    #[test]
    fn containers() {
        let mut packets = vec![0; 188 * 5];
        packets.iter_mut().step_by(188).for_each(|b| *b = 0x47);
        assert_eq!(
            Container::sniff(&packets[..Container::HEAD]),
            Some(Container::TransportStream)
        );
        packets[188] = 0;
        assert_eq!(Container::sniff(&packets[..Container::HEAD]), None);
        for (head, expected) in [
            (&b"\0\0\0\x20ftypisom"[..], Some(Container::Mp4)),
            (b"\0\0\x01\xBA", Some(Container::ProgramStream)),
            (b"\0\0\x01\xB3", Some(Container::Elementary)),
            (b"\0\0\0\x01\x67", Some(Container::Elementary)),
            (b"RIFF\0\0\0\0AVI ", None),
            (b"\x1A\x45\xDF\xA3", None),
            (b"\0\0\x01", None),
            (b"G", None),
            (b"", None),
        ] {
            assert_eq!(Container::sniff(head), expected, "{head:?}");
        }
    }
}
