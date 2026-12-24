//! The file operations of an export, behind a trait so that tests can make
//! them fail at any step.

use std::fs::{File, OpenOptions};
use std::io::{self, Read, Seek, Write};
use std::path::Path;
use std::time::Duration;

use sha2::{Digest, Sha256};
use tempfile::TempPath;

use crate::error::{Error, Result};

pub(crate) type Hash = [u8; 32];
/// Bytes between two looks at whether to go on.
pub(crate) const CHUNK: usize = 1 << 20;

pub(crate) trait Output: Write + Seek {
    fn sync(&mut self) -> io::Result<()>;
}

impl Output for File {
    fn sync(&mut self) -> io::Result<()> {
        self.sync_all()
    }
}

pub(crate) trait Disk {
    fn available(&self, folder: &Path) -> io::Result<u64>;
    fn create(&self, path: &Path) -> io::Result<Box<dyn Output>>;
}

pub(crate) struct RealDisk;

impl Disk for RealDisk {
    fn available(&self, folder: &Path) -> io::Result<u64> {
        fs4::available_space(folder)
    }

    fn create(&self, path: &Path) -> io::Result<Box<dyn Output>> {
        let file = OpenOptions::new().write(true).create_new(true).open(path)?;
        Ok(Box::new(file))
    }
}

/// Hash everything of a source, and hand it on.
pub(crate) fn pump(
    source: &mut dyn Read,
    buffer: &mut Vec<u8>,
    hasher: &mut Sha256,
    each: &mut dyn FnMut(&[u8]) -> Result<()>,
) -> Result<u64> {
    buffer.resize(CHUNK, 0);
    let mut total = 0;
    loop {
        let n = match source.read(buffer) {
            Ok(0) => return Ok(total),
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(Error::io("read a file")(e)),
        };
        hasher.update(&buffer[..n]);
        each(&buffer[..n])?;
        total += n as u64;
    }
}

/// Give a file or folder its final name, never in place of something else.
/// Both names have to be on the same volume.
pub(crate) fn rename(from: &Path, to: &Path) -> Result<()> {
    let failed = Error::io("give the export its name");
    let mut from = TempPath::try_from_path(from).map_err(&failed)?;
    // Virus scanners and indexers on Windows hold new files for a moment.
    let mut tries = if cfg!(windows) { 60 } else { 1 };
    loop {
        // Not `fs::rename`, which replaces files.
        let Err(e) = from.persist_noclobber(to) else {
            return Ok(());
        };
        tries -= 1;
        let taken = to.symlink_metadata().is_ok();
        if taken || e.error.kind() == io::ErrorKind::AlreadyExists {
            return Err(Error::TargetExists);
        }
        let held = e.error.kind() == io::ErrorKind::PermissionDenied
            || matches!(e.error.raw_os_error(), Some(32 | 33));
        if tries == 0 || !held {
            return Err(failed(e.error));
        }
        from = e.path;
        std::thread::sleep(Duration::from_millis(50));
    }
}
