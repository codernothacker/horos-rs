//! Answers of several files in one, `multipart/related` (RFC 2046, 5.1 and RFC 2387).
//!
//! They are taken apart as they arrive, so that a study of any size needs little memory.

use std::io;

/// Longest boundary of RFC 2046.
const LONGEST: usize = 70;
/// Of all lines before the content of a part, and of what is before the first one.
const HEAD: usize = 16 << 10;

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Cannot {
    #[error("the answer is not divided in a way that is understood")]
    Divided,
    #[error("the answer has too many parts")]
    Parts,
    #[error("a part of the answer is too large")]
    Large,
}

impl From<Cannot> for io::Error {
    fn from(e: Cannot) -> Self {
        Self::other(e)
    }
}

/// Takes the parts one after the other.
pub trait Parts {
    /// `kind` is the `Content-Type` of the part, or empty.
    fn begin(&mut self, kind: &str) -> io::Result<()>;
    fn bytes(&mut self, bytes: &[u8]) -> io::Result<()>;
    /// The part is whole.
    fn end(&mut self) -> io::Result<()>;
}

/// The boundary of a `Content-Type`, and `None` when it is not of several parts.
pub fn boundary(kind: &str) -> Option<String> {
    let (name, rest) = kind.split_once(';')?;
    if !name.trim().to_ascii_lowercase().starts_with("multipart/") {
        return None;
    }
    let mut rest = rest.trim_start();
    while !rest.is_empty() {
        let (name, value) = rest.split_once('=')?;
        let value = value.trim_start();
        let (value, after) = match value.strip_prefix('"') {
            Some(quoted) => {
                let end = quoted.find('"')?;
                (&quoted[..end], quoted[end + 1..].trim_start())
            }
            None => {
                let end = value.find(';').unwrap_or(value.len());
                (value[..end].trim_end(), &value[end..])
            }
        };
        if name.trim().eq_ignore_ascii_case("boundary") {
            let fine = |b: u8| (b' '..=b'~').contains(&b) && b != b'"' && b != b'\\';
            let good = (1..=LONGEST).contains(&value.len()) && value.bytes().all(fine);
            return good.then(|| value.to_owned());
        }
        rest = after.trim_start_matches(';').trim_start();
    }
    None
}

#[derive(Clone, Copy, PartialEq)]
enum At {
    /// Before the first boundary.
    Before,
    /// Behind a boundary, on its line.
    Line,
    Head,
    Content,
    /// Behind the last boundary: whatever comes there does not count.
    End,
}

/// Finds the parts in what is written to it.
pub struct Split {
    /// Two hyphens and the boundary, with the end of the line before them.
    mark: Vec<u8>,
    /// Arrived, and not yet understood.
    held: Vec<u8>,
    at: At,
    parts: u32,
    most_parts: u32,
    /// Bytes of this part, and the most that one may have.
    size: u64,
    most: u64,
}

impl Split {
    pub fn new(boundary: &str, most_parts: u32, most: u64) -> Self {
        Self {
            mark: format!("\r\n--{boundary}").into_bytes(),
            // The first boundary may be the very first line.
            held: b"\r\n".to_vec(),
            at: At::Before,
            parts: 0,
            most_parts,
            size: 0,
            most,
        }
    }

    /// Whole parts so far.
    pub fn parts(&self) -> u32 {
        self.parts
    }

    /// The last boundary was there: nothing is missing.
    pub fn is_whole(&self) -> bool {
        self.at == At::End
    }

    pub fn take(&mut self, bytes: &[u8], to: &mut dyn Parts) -> io::Result<()> {
        if self.at == At::End {
            return Ok(());
        }
        self.held.extend_from_slice(bytes);
        // Counted from the front, and cut off once at the end.
        let mut done = 0;
        let result = loop {
            match self.step(done, to) {
                Ok(Some(n)) => done += n,
                Ok(None) => break Ok(()),
                Err(e) => break Err(e),
            }
        };
        self.held.drain(..done);
        result
    }

    /// How many bytes from `from` on are done with. `None` when more have to arrive.
    fn step(&mut self, from: usize, to: &mut dyn Parts) -> io::Result<Option<usize>> {
        let held = &self.held[from..];
        match self.at {
            At::Before | At::Content => {
                let found = find(held, &self.mark);
                // The beginning of a boundary may be at the end.
                let n = found.unwrap_or(held.len().saturating_sub(self.mark.len() - 1));
                self.size += n as u64;
                if self.at == At::Before {
                    if self.size > HEAD as u64 {
                        return Err(Cannot::Divided.into());
                    }
                } else {
                    if self.size > self.most {
                        return Err(Cannot::Large.into());
                    }
                    if n > 0 {
                        to.bytes(&held[..n])?;
                    }
                    if found.is_some() {
                        to.end()?;
                        self.parts += 1;
                    }
                }
                if found.is_some() {
                    self.at = At::Line;
                    return Ok(Some(n + self.mark.len()));
                }
                Ok((n > 0).then_some(n))
            }
            At::Line if held.starts_with(b"--") => {
                self.at = At::End;
                Ok(Some(held.len()))
            }
            At::Line => {
                let Some(end) = within(held, b"\r\n")? else {
                    return Ok(None);
                };
                if held[..end].iter().any(|b| !matches!(b, b' ' | b'\t')) {
                    return Err(Cannot::Divided.into());
                }
                if self.parts >= self.most_parts {
                    return Err(Cannot::Parts.into());
                }
                self.at = At::Head;
                // The end of this line stays: a part need not have lines before its content.
                Ok(Some(end))
            }
            At::Head => {
                let Some(end) = within(held, b"\r\n\r\n")? else {
                    return Ok(None);
                };
                let text = String::from_utf8_lossy(&held[..end]);
                let kind = text.split("\r\n").find_map(|line| {
                    let (name, value) = line.split_once(':')?;
                    let same = name.trim().eq_ignore_ascii_case("content-type");
                    same.then(|| value.trim().to_owned())
                });
                to.begin(&kind.unwrap_or_default())?;
                (self.at, self.size) = (At::Content, 0);
                Ok(Some(end + 4))
            }
            At::End => Ok(None),
        }
    }
}

/// Where `what` is, which has to be near.
fn within(held: &[u8], what: &[u8]) -> io::Result<Option<usize>> {
    match find(held, what) {
        Some(at) if at <= HEAD => Ok(Some(at)),
        None if held.len() <= HEAD => Ok(None),
        _ => Err(Cannot::Divided.into()),
    }
}

fn find(all: &[u8], what: &[u8]) -> Option<usize> {
    let mut at = 0;
    while let Some(n) = all[at..].iter().position(|b| *b == what[0]) {
        at += n;
        if all[at..].starts_with(what) {
            return Some(at);
        }
        at += 1;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct All(Vec<(String, Vec<u8>, bool)>);

    impl Parts for All {
        fn begin(&mut self, kind: &str) -> io::Result<()> {
            self.0.push((kind.to_owned(), Vec::new(), false));
            Ok(())
        }

        fn bytes(&mut self, bytes: &[u8]) -> io::Result<()> {
            self.0.last_mut().unwrap().1.extend(bytes);
            Ok(())
        }

        fn end(&mut self) -> io::Result<()> {
            self.0.last_mut().unwrap().2 = true;
            Ok(())
        }
    }

    /// Written in pieces of this size.
    fn split(text: &[u8], piece: usize) -> (io::Result<bool>, All) {
        let (mut split, mut all) = (Split::new("a b", 3, 100), All::default());
        for bytes in text.chunks(piece) {
            if let Err(e) = split.take(bytes, &mut all) {
                return (Err(e), all);
            }
        }
        (Ok(split.is_whole()), all)
    }

    #[test]
    fn boundaries() {
        for (kind, expected) in [
            ("multipart/related; boundary=x", Some("x")),
            (
                "Multipart/Related; type=\"application/dicom; a=b\"; Boundary=\"a b;=\"; start=1",
                Some("a b;="),
            ),
            ("multipart/related;type=a;boundary=--x ;c=d", Some("--x")),
            ("application/dicom; boundary=x", None),
            ("multipart/related", None),
            ("multipart/related; boundary=", None),
            ("multipart/related; boundary=\"x", None),
            ("multipart/related; type", None),
        ] {
            assert_eq!(boundary(kind).as_deref(), expected, "{kind}");
        }
        let long = "x".repeat(71);
        assert_eq!(boundary(&format!("multipart/x; boundary={long}")), None);
    }

    /// Written by hand after RFC 2046, 5.1.1: with a preamble, an epilogue, white space behind
    /// a boundary, a part without a head and one that looks as if it had a boundary in it.
    #[test]
    fn divided() {
        let text = b"before\r\n--a b  \r\nContent-Type: application/dicom\r\nX: y\r\n\r\none\r\n\
            --a c\r\n--a \r\n--a b\r\n\r\ntwo\r\n\r\n--a b\r\ncontent-type:c\r\n\r\n\r\n--a b--\r\nend";
        for piece in 1..text.len() + 1 {
            let (whole, all) = split(text, piece);
            assert!(whole.unwrap(), "{piece}");
            let expected: [(&str, &[u8]); 3] = [
                ("application/dicom", b"one\r\n--a c\r\n--a "),
                ("", b"two\r\n"),
                ("c", b""),
            ];
            assert_eq!(all.0.len(), 3);
            for (found, (kind, bytes)) in all.0.iter().zip(expected) {
                assert_eq!(
                    (found.0.as_str(), &found.1[..], found.2),
                    (kind, bytes, true)
                );
            }
        }
        // Whatever is cut off is noticed, and no part counts that is not whole.
        let last = text.len() - b"--\r\nend".len();
        for end in 0..last + 1 {
            let (whole, all) = split(&text[..end], 7);
            assert!(!whole.unwrap(), "{end}");
            assert!(all.0.iter().all(|p| !p.2 || p.1.len() < 20));
        }
    }

    #[test]
    fn limits() {
        let cannot = |text: &[u8]| {
            let e = split(text, 1000).0.unwrap_err().into_inner().unwrap();
            *e.downcast::<Cannot>().unwrap()
        };
        let part = b"\r\n--a b\r\n\r\nx";
        assert_eq!(cannot(&part.repeat(5)), Cannot::Parts);
        assert_eq!(cannot(&[&part[..], &[b'x'; 200]].concat()), Cannot::Large);
        assert_eq!(cannot(&[b'x'; 20_000]), Cannot::Divided);
        assert_eq!(cannot(b"--a bc\r\n\r\nx"), Cannot::Divided);
        let head = [b"--a b\r\nA: ".to_vec(), vec![b'x'; 40_000]].concat();
        assert_eq!(cannot(&head), Cannot::Divided);
    }
}
