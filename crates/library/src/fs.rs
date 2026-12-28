//! The file operations that change the disk, behind a trait so that tests can
//! make them fail or stop at any step.

use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use crate::content;

pub(crate) trait FileSystem: Send + Sync {
    /// Copy to a new file and hand it to the disk, which may still have it in its cache only:
    /// it is durable after [`FileSystem::settle`]. Gives the size and the hash, see
    /// `content.rs`.
    fn begin_copy(&self, from: &Path, to: &Path) -> io::Result<(u64, Vec<u8>)>;
    /// Make files from `begin_copy` durable, all of them at once. They are on one volume.
    fn settle(&self, files: &[PathBuf]) -> io::Result<()>;
    /// A copy that is durable.
    fn copy(&self, from: &Path, to: &Path) -> io::Result<(u64, Vec<u8>)> {
        let copied = self.begin_copy(from, to)?;
        self.settle(&[to.to_owned()])?;
        Ok(copied)
    }
    fn rename(&self, from: &Path, to: &Path) -> io::Result<()>;
    fn remove(&self, path: &Path) -> io::Result<()>;
    /// Make a folder and its parents.
    fn create_dir(&self, path: &Path) -> io::Result<()>;
    /// Make renames in a folder durable.
    fn sync_dir(&self, path: &Path) -> io::Result<()>;
    fn available_space(&self, path: &Path) -> io::Result<u64>;
}

pub(crate) struct RealFs;

/// Refuses everything that changes something.
pub(crate) struct ReadOnly(pub Box<dyn FileSystem>);

impl FileSystem for ReadOnly {
    fn begin_copy(&self, _: &Path, _: &Path) -> io::Result<(u64, Vec<u8>)> {
        Err(io::ErrorKind::PermissionDenied.into())
    }
    fn settle(&self, _: &[PathBuf]) -> io::Result<()> {
        Err(io::ErrorKind::PermissionDenied.into())
    }
    fn rename(&self, _: &Path, _: &Path) -> io::Result<()> {
        Err(io::ErrorKind::PermissionDenied.into())
    }
    fn remove(&self, _: &Path) -> io::Result<()> {
        Err(io::ErrorKind::PermissionDenied.into())
    }
    fn create_dir(&self, _: &Path) -> io::Result<()> {
        Err(io::ErrorKind::PermissionDenied.into())
    }
    fn sync_dir(&self, _: &Path) -> io::Result<()> {
        Err(io::ErrorKind::PermissionDenied.into())
    }
    fn available_space(&self, path: &Path) -> io::Result<u64> {
        self.0.available_space(path)
    }
}

/// Virus scanners and indexers on Windows hold new files for a moment.
fn retry(mut f: impl FnMut() -> io::Result<()>) -> io::Result<()> {
    let tries = if cfg!(windows) { 5 } else { 1 };
    for _ in 1..tries {
        match f() {
            Err(e)
                if e.kind() == io::ErrorKind::PermissionDenied
                    || matches!(e.raw_os_error(), Some(32 | 33)) =>
            {
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            other => return other,
        }
    }
    f()
}

/// Write what the system has of the file to the disk.
///
/// `File::sync_all` also makes the disk empty its cache on macOS, which takes some milliseconds
/// however little there is in it. Without that, one such call after many files is enough.
#[cfg(target_os = "macos")]
fn hand_over(file: &File) -> io::Result<()> {
    Ok(rustix::fs::fsync(file)?)
}

/// There is no such difference in what the standard library offers elsewhere.
#[cfg(not(target_os = "macos"))]
fn hand_over(file: &File) -> io::Result<()> {
    file.sync_all()
}

impl FileSystem for RealFs {
    fn begin_copy(&self, from: &Path, to: &Path) -> io::Result<(u64, Vec<u8>)> {
        let mut hasher = content::Hasher::new(from)?;
        let mut source = File::open(from)?;
        // Not `fs::copy`, which would take over a read-only flag.
        let mut target = OpenOptions::new().write(true).create_new(true).open(to)?;
        let size = content::read_all(&mut source, |bytes| {
            hasher.update(bytes);
            target.write_all(bytes)
        })?;
        hand_over(&target)?;
        Ok((size, hasher.finish()))
    }

    /// Empties the cache of the disk, which has all of them.
    #[cfg(target_os = "macos")]
    fn settle(&self, files: &[PathBuf]) -> io::Result<()> {
        files
            .last()
            .map_or(Ok(()), |file| File::open(file)?.sync_all())
    }

    /// Each one is durable already, see `hand_over`.
    #[cfg(not(target_os = "macos"))]
    fn settle(&self, _: &[PathBuf]) -> io::Result<()> {
        Ok(())
    }

    fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        retry(|| std::fs::rename(from, to))
    }

    fn remove(&self, path: &Path) -> io::Result<()> {
        retry(|| std::fs::remove_file(path))
    }

    fn create_dir(&self, path: &Path) -> io::Result<()> {
        std::fs::create_dir_all(path)
    }

    #[cfg(unix)]
    fn sync_dir(&self, path: &Path) -> io::Result<()> {
        File::open(path)?.sync_all()
    }

    /// NTFS journals renames; a folder cannot be flushed there.
    #[cfg(not(unix))]
    fn sync_dir(&self, _: &Path) -> io::Result<()> {
        Ok(())
    }

    fn available_space(&self, path: &Path) -> io::Result<u64> {
        fs4::available_space(path)
    }
}
