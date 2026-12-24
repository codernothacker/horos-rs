//! Files that are there as a whole or not at all, also when the computer stops in between.

use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::Path;
use std::time::Duration;

/// Names of files and folders that are not complete yet.
pub(crate) const UNFINISHED: &str = ".new-";

/// Another program has the file open in a way that keeps us out. Only Windows does that.
pub(crate) fn is_held(e: &io::Error) -> bool {
    cfg!(windows) && matches!(e.raw_os_error(), Some(32 | 33))
}

/// Virus scanners and indexers on Windows hold new files for a moment.
pub(crate) fn retry<T>(mut f: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    let tries = if cfg!(windows) { 10 } else { 1 };
    for _ in 1..tries {
        match f() {
            Err(e) if is_held(&e) || e.kind() == io::ErrorKind::PermissionDenied => {
                std::thread::sleep(Duration::from_millis(50));
            }
            done => return done,
        }
    }
    f()
}

/// Makes new names in a folder last.
pub(crate) fn sync_folder(folder: &Path) -> io::Result<()> {
    // Windows has no such call, and its file system keeps a log of names.
    if cfg!(unix) {
        File::open(folder)?.sync_all()?;
    }
    Ok(())
}

pub(crate) fn write_synced(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

/// Makes `folder/name`. What is there with this name is only replaced when `replace` is set.
pub(crate) fn write(folder: &Path, name: &str, bytes: &[u8], replace: bool) -> io::Result<()> {
    let (new, to) = (
        folder.join(format!("{UNFINISHED}{name}")),
        folder.join(name),
    );
    if !replace && to.symlink_metadata().is_ok() {
        return Err(io::ErrorKind::AlreadyExists.into());
    }
    retry(|| write_synced(&new, bytes))?;
    let renamed = retry(|| std::fs::rename(&new, &to));
    if renamed.is_err() {
        let _ = std::fs::remove_file(&new);
    }
    renamed?;
    sync_folder(folder)
}
