//! The bytes of a file after its File Meta group, compared and hashed.
//!
//! File Meta names the program that wrote or sent the file, so it differs
//! between copies of one object. Of it only the transfer syntax counts, because
//! the same bytes mean something else in another one.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

use sha2::{Digest, Sha256};
use viewer_dicom_core::bounded::{BoundedError, Encoding, Reader};

const BUFFER: usize = 1 << 17;

/// Where the data set begins, and the transfer syntax or "" when not given.
/// When the start is not as it should be, everything is data.
struct Start {
    at: u64,
    syntax: Vec<u8>,
}

fn start(file: &mut File) -> io::Result<Start> {
    let start = match file_meta(file) {
        Ok(start) => start,
        Err(BoundedError::Io(e)) if e.kind() != io::ErrorKind::UnexpectedEof => return Err(e),
        Err(_) => Start {
            at: 0,
            syntax: Vec::new(),
        },
    };
    file.seek(SeekFrom::Start(start.at))?;
    Ok(start)
}

/// Offset of the data set in the file.
pub(crate) fn data_set_start(path: &Path) -> io::Result<u64> {
    Ok(start(&mut File::open(path)?)?.at)
}

fn file_meta(file: &mut File) -> Result<Start, BoundedError> {
    const LE: Encoding = Encoding::ExplicitLe;
    let len = file.metadata()?.len();
    let mut reader = Reader::new(file, 0..len)?;
    let head: [u8; 132] = reader.array(len)?;
    reader.go_to(if head[128..] == *b"DICM" {
        132
    } else if head.starts_with(b"DICM") {
        4
    } else {
        0
    })?;
    let mut syntax = Vec::new();
    loop {
        let at = reader.position();
        let next: [u8; 8] = reader.array(len)?;
        if next[..2] != [2, 0] {
            return Ok(Start { at, syntax });
        }
        reader.go_to(at)?;
        let header = reader.header(LE, len)?;
        if header.tag.1 == 0x0010 {
            syntax = reader.value(header.len.into(), len)?;
            let used = syntax.iter().rposition(|b| !matches!(b, 0 | b' '));
            syntax.truncate(used.map_or(0, |i| i + 1));
        } else {
            reader.skip(header.len.into(), len)?;
        }
    }
}

/// SHA-256 of the transfer syntax and the data set, fed with the whole file.
pub(crate) struct Hasher {
    skip: u64,
    hash: Sha256,
}

impl Hasher {
    pub fn new(path: &Path) -> io::Result<Self> {
        let start = start(&mut File::open(path)?)?;
        let mut hash = Sha256::new();
        hash.update(&start.syntax);
        hash.update([0]);
        Ok(Self {
            skip: start.at,
            hash,
        })
    }

    pub fn update(&mut self, bytes: &[u8]) {
        let skip = self.skip.min(bytes.len() as u64);
        self.skip -= skip;
        self.hash.update(&bytes[skip as usize..]);
    }

    pub fn finish(self) -> Vec<u8> {
        self.hash.finalize().to_vec()
    }
}

pub(crate) fn hash(path: &Path) -> io::Result<Vec<u8>> {
    let mut hasher = Hasher::new(path)?;
    read_all(&mut File::open(path)?, |bytes| {
        hasher.update(bytes);
        Ok(())
    })?;
    Ok(hasher.finish())
}

/// Read to the end in pieces. Gives the size.
pub(crate) fn read_all(
    file: &mut File,
    mut each: impl FnMut(&[u8]) -> io::Result<()>,
) -> io::Result<u64> {
    let mut buffer = vec![0; BUFFER];
    let mut size = 0;
    loop {
        match file.read(&mut buffer) {
            Ok(0) => return Ok(size),
            Ok(n) => {
                each(&buffer[..n])?;
                size += n as u64;
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
}

/// Whether the transfer syntax and every byte of the data set are the same.
pub(crate) fn same(a: &Path, b: &Path) -> io::Result<bool> {
    let (mut a, mut b) = (File::open(a)?, File::open(b)?);
    let (start_a, start_b) = (start(&mut a)?, start(&mut b)?);
    let rest_a = a.metadata()?.len().checked_sub(start_a.at);
    let rest_b = b.metadata()?.len().checked_sub(start_b.at);
    if start_a.syntax != start_b.syntax || rest_a != rest_b {
        return Ok(false);
    }
    let mut other = vec![0; BUFFER];
    let mut equal = true;
    let read = read_all(&mut a, |bytes| {
        let other = &mut other[..bytes.len()];
        b.read_exact(other)?;
        equal = *other == *bytes;
        if equal {
            Ok(())
        } else {
            Err(io::ErrorKind::Other.into())
        }
    });
    if equal { read.map(|_| true) } else { Ok(false) }
}
