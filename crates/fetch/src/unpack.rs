//! A zip file that somebody else has made. Its files get names of our own, so a name can lead
//! nowhere, and what it says about sizes is not believed.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use zip::ZipArchive;
use zip::result::ZipError;

use crate::{Error, Limits, Result};

/// Of the names and notes in the list of a zip file. They are held in memory.
const LIST: u64 = 64 << 20;
const PIECE: usize = 1 << 20;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Unpacked {
    pub files: u64,
    /// The list of a DICOM medium, and what macOS and Windows add on their own.
    pub skipped: u64,
}

pub fn is_zip(file: &mut (impl Read + Seek)) -> io::Result<bool> {
    let mut four = [0; 4];
    file.seek(SeekFrom::Start(0))?;
    let read = file.read_exact(&mut four);
    file.seek(SeekFrom::Start(0))?;
    match read {
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => Ok(false),
        Err(e) => Err(e),
        Ok(()) => Ok(matches!(&four, b"PK\x03\x04" | b"PK\x05\x06")),
    }
}

/// Before the list is read into memory: how many entries it can have at most, by their
/// signatures, and how long they are.
fn check_list(file: &mut (impl Read + Seek), limits: &Limits, cancel: &AtomicBool) -> Result<()> {
    const HEADER: usize = 46;
    file.seek(SeekFrom::Start(0)).map_err(Error::disk)?;
    let mut buffer = vec![0; PIECE + HEADER];
    let (mut kept, mut entries, mut bytes) = (0, 0_u64, 0_u64);
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(Error::Cancelled);
        }
        let n = file.read(&mut buffer[kept..]).map_err(Error::disk)?;
        if n == 0 {
            return Ok(());
        }
        let there = kept + n;
        let ready = there.saturating_sub(HEADER - 1);
        for at in 0..ready {
            if buffer[at] == b'P' && buffer[at..].starts_with(b"PK\x01\x02") {
                let length =
                    |i| u64::from(u16::from_le_bytes([buffer[at + i], buffer[at + i + 1]]));
                entries += 1;
                bytes += length(28) + length(30) + length(32);
            }
        }
        if entries > limits.files || bytes > LIST {
            return Err(Error::ZipFiles);
        }
        buffer.copy_within(ready..there, 0);
        kept = there - ready;
    }
}

fn zip_error(e: ZipError) -> Error {
    match e {
        ZipError::Io(e) if e.kind() == io::ErrorKind::Other => Error::Zip,
        ZipError::Io(_) => Error::Zip,
        ZipError::UnsupportedArchive(ZipError::PASSWORD_REQUIRED) => Error::ZipPassword,
        ZipError::UnsupportedArchive(_) => Error::ZipMethod,
        _ => Error::Zip,
    }
}

/// Whether an entry is not worth a try: no program would have an image in it.
fn is_known_extra(name: &str) -> bool {
    let mut parts = name.rsplit(['/', '\\']);
    let last = parts.next().unwrap_or_default();
    let extra = ["DICOMDIR", ".DS_Store", "Thumbs.db", "desktop.ini"];
    extra.iter().any(|e| e.eq_ignore_ascii_case(last)) || name.starts_with("__MACOSX/")
}

/// Into `folder`, which has to be there and empty.
pub fn unpack(
    file: File,
    folder: &Path,
    limits: &Limits,
    free: &dyn Fn() -> io::Result<u64>,
    cancel: &AtomicBool,
    progress: &dyn Fn(u64),
) -> Result<Unpacked> {
    let mut file = file;
    check_list(&mut file, limits, cancel)?;
    file.seek(SeekFrom::Start(0)).map_err(Error::disk)?;
    let mut archive = ZipArchive::new(io::BufReader::new(file)).map_err(zip_error)?;
    if archive.len() as u64 > limits.files {
        return Err(Error::ZipFiles);
    }
    let mut done = Unpacked::default();
    let (mut total, mut look) = (0_u64, 0_u64);
    let mut piece = vec![0; PIECE];
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).map_err(zip_error)?;
        if entry.is_dir() || entry.is_symlink() {
            continue;
        }
        if entry.name().is_ok_and(|n| is_known_extra(&n)) {
            done.skipped += 1;
            continue;
        }
        let path = folder.join(format!("{:06}", done.files));
        let mut out = File::create_new(path).map_err(Error::disk)?;
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err(Error::Cancelled);
            }
            // It also compares the checksum, at the end.
            let n = match entry.read(&mut piece) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => return Err(Error::Zip),
            };
            total += n as u64;
            if total > limits.unpacked {
                return Err(Error::ZipTooLarge(limits.unpacked));
            }
            if total >= look {
                look = total + (64 << 20);
                if free().map_err(Error::disk)? < limits.free + (64 << 20) {
                    return Err(Error::DiskFull);
                }
            }
            out.write_all(&piece[..n]).map_err(Error::disk)?;
            progress(total);
        }
        done.files += 1;
    }
    match done.files {
        0 => Err(Error::Empty),
        _ => Ok(done),
    }
}
