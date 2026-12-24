//! Shows where an export is, in the file manager of the system. Only ever opens a folder:
//! never a file, which could start a program.

use std::path::{Path, PathBuf};

/// The export itself when it is a folder, else the folder that it is in.
pub fn folder_of(made: &Path) -> Option<PathBuf> {
    let kind = made.symlink_metadata().ok()?.file_type();
    let folder = match () {
        _ if kind.is_dir() => made,
        _ if kind.is_file() => made.parent()?,
        _ => return None,
    };
    std::path::absolute(folder).ok()
}
