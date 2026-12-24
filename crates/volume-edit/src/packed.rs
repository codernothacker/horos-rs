//! A set of bits in little memory: runs, or the words themselves where runs would be longer.

use crate::EditError;

#[derive(Debug)]
pub(crate) enum Packed {
    /// For every run the distance from the end of the one before it, and its length. Seven
    /// bits per byte, the lowest first; the eighth says that more follow.
    Runs(Vec<u8>),
    /// All words from the first to the last one with a bit.
    Words { first: usize, words: Vec<u64> },
}

impl Packed {
    pub fn new(words: &[u64]) -> Result<Self, EditError> {
        let used = match words.iter().position(|w| *w != 0) {
            Some(first) => first..words.iter().rposition(|w| *w != 0).unwrap_or(first) + 1,
            None => 0..0,
        };
        let mut size = 0;
        encode(words, |n| size += length(n));
        if size > used.len() * 8 {
            let mut copy = reserved(used.len())?;
            copy.extend_from_slice(&words[used.clone()]);
            return Ok(Self::Words {
                first: used.start,
                words: copy,
            });
        }
        let mut bytes = reserved(size)?;
        encode(words, |mut n| {
            while n >= 0x80 {
                bytes.push(n as u8 | 0x80);
                n >>= 7;
            }
            bytes.push(n as u8);
        });
        Ok(Self::Runs(bytes))
    }

    pub fn bytes(&self) -> u64 {
        let content = match self {
            Self::Runs(bytes) => bytes.capacity(),
            Self::Words { words, .. } => words.capacity() * 8,
        };
        content as u64
    }

    pub fn runs_from(bytes: &[u8]) -> Result<Self, EditError> {
        let mut copy = reserved(bytes.len())?;
        copy.extend_from_slice(bytes);
        Ok(Self::Runs(copy))
    }

    pub fn words_from(first: usize, bytes: &[u8]) -> Result<Self, EditError> {
        let (parts, []) = bytes.as_chunks::<8>() else {
            return Err(EditError::Damaged);
        };
        let mut words = reserved(parts.len())?;
        words.extend(parts.iter().map(|part| u64::from_le_bytes(*part)));
        Ok(Self::Words { first, words })
    }

    /// Turns every bit of the set. `false`, after a part of it, if the set is damaged or
    /// larger than the target.
    #[must_use]
    pub fn flip(&self, target: &mut [u64]) -> bool {
        match self {
            Self::Words { first, words } => {
                let end = first.checked_add(words.len());
                let Some(part) = end.and_then(|end| target.get_mut(*first..end)) else {
                    return false;
                };
                part.iter_mut().zip(words).for_each(|(t, w)| *t ^= w);
            }
            Self::Runs(bytes) => {
                let mut rest = &bytes[..];
                let mut at = 0usize;
                while !rest.is_empty() {
                    let (Some(gap), Some(run)) = (number(&mut rest), number(&mut rest)) else {
                        return false;
                    };
                    let start = at.checked_add(gap);
                    let end = start.and_then(|start| start.checked_add(run));
                    match (start, end) {
                        (Some(start), Some(end)) if start < end && end <= target.len() * 64 => {
                            flip_run(target, start, end);
                            at = end;
                        }
                        _ => return false,
                    }
                }
            }
        }
        true
    }
}

/// `None` if it does not end or is too large.
fn number(bytes: &mut &[u8]) -> Option<usize> {
    let mut n = 0u64;
    // Nine times seven bits.
    for i in 0..9 {
        let (&b, rest) = bytes.split_first()?;
        *bytes = rest;
        n |= u64::from(b & 0x7F) << (7 * i);
        if b < 0x80 {
            return usize::try_from(n).ok();
        }
    }
    None
}

fn reserved<T>(n: usize) -> Result<Vec<T>, EditError> {
    let mut v = Vec::new();
    v.try_reserve_exact(n).map_err(|_| EditError::OutOfMemory)?;
    Ok(v)
}

/// Bytes for a number.
fn length(n: usize) -> usize {
    (usize::BITS - n.leading_zeros()).div_ceil(7).max(1) as usize
}

/// Gives distance, length, distance, length and so on.
fn encode(words: &[u64], mut out: impl FnMut(usize)) {
    // Where the current run, or the space between runs, began.
    let (mut inside, mut start) = (false, 0);
    for (i, &word) in words.iter().enumerate() {
        let mut at = 0;
        while at < 64 {
            let rest = if inside { !word } else { word } >> at;
            if rest == 0 {
                break;
            }
            at += rest.trailing_zeros();
            let end = i * 64 + at as usize;
            out(end - start);
            (inside, start) = (!inside, end);
        }
    }
    if inside {
        out(words.len() * 64 - start);
    }
}

fn flip_run(words: &mut [u64], start: usize, end: usize) {
    let (first, last) = (start / 64, (end - 1) / 64);
    let from = u64::MAX << (start % 64);
    let to = u64::MAX >> (63 - (end - 1) % 64);
    if first == last {
        words[first] ^= from & to;
    } else {
        words[first] ^= from;
        words[first + 1..last].iter_mut().for_each(|w| *w = !*w);
        words[last] ^= to;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runs_by_hand() {
        // Bits 2 to 4, 63 to 200 and 255.
        let mut words = [0b11100 | 1 << 63, u64::MAX, u64::MAX, 0x1FF];
        words[3] |= 1 << 63;
        let packed = Packed::new(&words).unwrap();
        let Packed::Runs(bytes) = &packed else {
            panic!("{packed:?}")
        };
        // 138 = 0b1_0001010, 54 = 255 - 201.
        assert_eq!(bytes[..], [2, 3, 58, 0x8A, 1, 54, 1]);
        let mut back = [0; 4];
        assert!(packed.flip(&mut back));
        assert_eq!(back, words);
        assert!(packed.flip(&mut back));
        assert_eq!(back, [0; 4]);
    }

    #[test]
    fn the_shorter_form_is_used() {
        // 32 runs of one voxel take 64 bytes, the word takes 8.
        let words = [0, 0x5555_5555_5555_5555, 0, 0];
        let packed = Packed::new(&words).unwrap();
        assert!(matches!(&packed, Packed::Words { first: 1, words } if words.len() == 1));
        assert_eq!(packed.bytes(), 8);
        let mut back = [0; 4];
        assert!(packed.flip(&mut back));
        assert_eq!(back, words);
        assert_eq!(Packed::new(&[0; 4]).unwrap().bytes(), 0);
        for damaged in [
            &[2][..],
            &[2, 0],
            &[200, 1, 57],
            &[0x80],
            &[0, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x7F],
            &[0, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 1],
        ] {
            let packed = Packed::runs_from(damaged).unwrap();
            assert!(!packed.flip(&mut [0; 4]), "{damaged:?}");
        }
        assert!(Packed::runs_from(&[200, 1, 56]).unwrap().flip(&mut [0; 4]));
        assert!(!Packed::words_from(4, &[1; 8]).unwrap().flip(&mut [0; 4]));
        assert!(
            !Packed::words_from(usize::MAX, &[1; 8])
                .unwrap()
                .flip(&mut [0; 4])
        );
        assert!(Packed::words_from(0, &[1; 9]).is_err());
        assert_eq!([0, 127, 128, 16384].map(length), [1, 1, 2, 3]);
    }
}
