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

    /// Turns every bit of the set.
    pub fn flip(&self, target: &mut [u64]) {
        match self {
            Self::Words { first, words } => {
                for (t, w) in target[*first..].iter_mut().zip(words) {
                    *t ^= w;
                }
            }
            Self::Runs(bytes) => {
                let mut bytes = bytes.iter();
                let mut next = || {
                    let (mut n, mut shift) = (0usize, 0);
                    loop {
                        let b = *bytes.next()?;
                        n |= usize::from(b & 0x7F) << shift;
                        shift += 7;
                        if b < 0x80 {
                            return Some(n);
                        }
                    }
                };
                let mut at = 0;
                while let (Some(gap), Some(run)) = (next(), next()) {
                    flip_run(target, at + gap, at + gap + run);
                    at += gap + run;
                }
            }
        }
    }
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
        packed.flip(&mut back);
        assert_eq!(back, words);
        packed.flip(&mut back);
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
        packed.flip(&mut back);
        assert_eq!(back, words);
        assert_eq!(Packed::new(&[0; 4]).unwrap().bytes(), 0);
        assert_eq!([0, 127, 128, 16384].map(length), [1, 1, 2, 3]);
    }
}
