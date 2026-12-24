//! The encapsulated pixel data as one stream of bytes, for video.

use std::io::{self, Read, Seek, SeekFrom};
use std::sync::{Mutex, PoisonError};

use crate::layout::{Fragment, ReadSeek};

/// All fragments of a file joined, read from disk where they are needed.
pub struct EncodedStream {
    source: Mutex<Box<dyn ReadSeek + Send>>,
    /// Where each fragment starts in the stream and in the file.
    parts: Vec<(u64, u64)>,
    len: u64,
    cut_off: bool,
}

impl EncodedStream {
    /// `declared` is Encapsulated Pixel Data Value Total Length (7FE0,0003),
    /// which does not count the byte that makes the last fragment even.
    pub(crate) fn new(
        source: Box<dyn ReadSeek + Send>,
        fragments: &[Fragment],
        truncated: bool,
        declared: Option<u64>,
    ) -> Self {
        let mut parts = Vec::with_capacity(fragments.len());
        let mut len = 0;
        for f in fragments.iter().filter(|f| f.len > 0) {
            parts.push((len, f.offset));
            len += u64::from(f.len);
        }
        let padded = len > 0 && declared == Some(len - 1);
        Self {
            source: Mutex::new(source),
            parts,
            len: len - u64::from(padded),
            cut_off: truncated || declared.is_some_and(|d| d > len),
        }
    }

    /// A stream that is already in memory.
    pub fn from_bytes(bytes: Vec<u8>) -> Self {
        Self {
            len: bytes.len() as u64,
            parts: vec![(0, 0)],
            source: Mutex::new(Box::new(io::Cursor::new(bytes))),
            cut_off: false,
        }
    }

    pub fn len(&self) -> u64 {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// The file ends too early, so the end of the stream is missing.
    pub fn is_cut_off(&self) -> bool {
        self.cut_off
    }

    /// Fill `out` from `offset` on. Gives fewer bytes only at the end.
    pub fn read_at(&self, offset: u64, out: &mut [u8]) -> io::Result<usize> {
        let mut source = self.source.lock().unwrap_or_else(PoisonError::into_inner);
        let mut done = 0;
        while done < out.len() {
            let at = offset.saturating_add(done as u64);
            if at >= self.len {
                break;
            }
            let part = self.parts.partition_point(|p| p.0 <= at) - 1;
            let end = self.parts.get(part + 1).map_or(self.len, |p| p.0);
            let (start, in_file) = self.parts[part];
            let room = (out.len() - done).min(usize::try_from(end - at).unwrap_or(usize::MAX));
            source.seek(SeekFrom::Start(in_file + (at - start)))?;
            source.read_exact(&mut out[done..done + room])?;
            done += room;
        }
        Ok(done)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_across_fragments() {
        let file: Vec<u8> = (0..100).collect();
        let fragment = |offset, len| Fragment {
            offset,
            len,
            item_offset: 0,
            magic: [0; 4],
        };
        let fragments = [
            fragment(10, 4),
            fragment(20, 0),
            fragment(30, 6),
            fragment(50, 2),
        ];
        let new = |truncated, declared| {
            let source = Box::new(io::Cursor::new(file.clone()));
            EncodedStream::new(source, &fragments, truncated, declared)
        };
        let all = [10, 11, 12, 13, 30, 31, 32, 33, 34, 35, 50, 51];
        let stream = new(false, None);
        assert_eq!((stream.len(), stream.is_cut_off()), (12, false));
        for from in 0..14 {
            for count in 0..14 {
                let mut out = vec![0; count];
                let n = stream.read_at(from as u64, &mut out).unwrap();
                let expected = &all[from.min(12)..(from + count).min(12)];
                assert_eq!(&out[..n], expected, "{from} {count}");
            }
        }
        assert_eq!(stream.read_at(u64::MAX, &mut [0; 3]).unwrap(), 0);
        // One byte of padding, more than there is, and nonsense.
        assert_eq!(new(false, Some(11)).len(), 11);
        assert!(new(false, Some(13)).is_cut_off());
        assert!(!new(false, Some(5)).is_cut_off());
        assert_eq!(new(false, Some(5)).len(), 12);
        assert!(new(true, None).is_cut_off());
    }
}
