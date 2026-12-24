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

pub type Opener = fn(&Path) -> Result<(), String>;

#[cfg(windows)]
pub fn open(folder: &Path) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    use windows_sys::w;

    // Ends with a separator, so that it cannot be taken for a program of the same name.
    let folder = folder.join("");
    let name: Vec<u16> = folder.as_os_str().encode_wide().chain([0]).collect();
    let null = std::ptr::null();
    // SAFETY: the texts end with 0 and live until the call returns.
    let done = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            w!("explore"),
            name.as_ptr(),
            null,
            null,
            SW_SHOWNORMAL,
        )
    };
    match done as isize {
        33.. => Ok(()),
        code => Err(format!("The folder could not be shown (error {code}).")),
    }
}

#[cfg(not(windows))]
pub fn open(folder: &Path) -> Result<(), String> {
    // Marks it in the folder above, as macOS would start a folder that is a program.
    let done = std::process::Command::new("/usr/bin/open")
        .arg("-R")
        .arg(folder)
        .status();
    match done {
        Ok(status) if status.success() => Ok(()),
        _ => Err("The folder could not be shown.".into()),
    }
}
