//! The file operations that change the disk, behind a trait so that tests can
//! make them fail or stop at any step.

use std::fs::{File, OpenOptions};
use std::io;
use std::path::Path;

pub(crate) trait FileSystem: Send + Sync {
    /// Copy to a new file and flush it to the disk. Gives the size.
    fn copy(&self, from: &Path, to: &Path) -> io::Result<u64>;
    fn rename(&self, from: &Path, to: &Path) -> io::Result<()>;
    fn remove(&self, path: &Path) -> io::Result<()>;
    /// Make a folder and its parents.
    fn create_dir(&self, path: &Path) -> io::Result<()>;
    /// Make renames in a folder durable.
    fn sync_dir(&self, path: &Path) -> io::Result<()>;
    fn available_space(&self, path: &Path) -> io::Result<u64>;
}

pub(crate) struct RealFs;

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

impl FileSystem for RealFs {
    fn copy(&self, from: &Path, to: &Path) -> io::Result<u64> {
        let mut source = File::open(from)?;
        // Not `fs::copy`, which would take over a read-only flag.
        let mut target = OpenOptions::new().write(true).create_new(true).open(to)?;
        let size = io::copy(&mut source, &mut target)?;
        target.sync_all()?;
        Ok(size)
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
