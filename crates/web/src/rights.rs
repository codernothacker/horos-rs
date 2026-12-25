//! The folder for passwords, the access log and the key of the certificate: for this user alone,
//! wherever the library is. On a second disk of Windows everybody may read and change files.

use std::path::{Path, PathBuf};

use crate::error::{Error, Result};

/// In the folder of the library.
pub(crate) fn folder(root: &Path) -> PathBuf {
    root.join("web")
}

/// Makes the folder when it is missing, and closes it to others: also what is in it already, and
/// what will be made there. Fails where the disk knows no rights.
pub(crate) fn close(folder: &Path) -> Result<()> {
    std::fs::create_dir_all(folder)?;
    limit(folder).map_err(|_| Error::Open)
}

#[cfg(unix)]
fn limit(folder: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o700))
}

/// This user, the system and administrators may do everything, and nobody else anything. The user
/// becomes the owner, as an owner can always change the rights.
#[cfg(windows)]
fn limit(folder: &Path) -> std::io::Result<()> {
    use std::io;
    use std::os::windows::ffi::OsStrExt;
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, LocalFree};
    use windows_sys::Win32::Security::Authorization::{
        ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
        SDDL_REVISION_1, SE_FILE_OBJECT, SetNamedSecurityInfoW,
    };
    use windows_sys::Win32::Security::{
        ACL, DACL_SECURITY_INFORMATION, GetSecurityDescriptorDacl, GetTokenInformation,
        OWNER_SECURITY_INFORMATION, PROTECTED_DACL_SECURITY_INFORMATION, TOKEN_QUERY, TOKEN_USER,
        TokenUser,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    struct Token(HANDLE);
    impl Drop for Token {
        fn drop(&mut self) {
            // SAFETY: the handle was opened below and is closed once.
            unsafe { CloseHandle(self.0) };
        }
    }
    /// Memory that a function of Windows has allocated.
    struct Local<T>(*mut T);
    impl<T> Drop for Local<T> {
        fn drop(&mut self) {
            // SAFETY: from a function that says to free it like this, or null.
            unsafe { LocalFree(self.0.cast()) };
        }
    }
    let done = |code: i32| match code {
        0 => Err(io::Error::last_os_error()),
        _ => Ok(()),
    };

    let mut token = null_mut();
    // SAFETY: `token` is a valid place for a handle.
    done(unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) })?;
    let token = Token(token);
    // Aligned for the structure at its start. An SID has up to 68 bytes after that.
    let mut user = [0u64; 32];
    let (size, mut used) = (size_of_val(&user) as u32, 0);
    // SAFETY: the buffer has `size` bytes.
    done(unsafe {
        GetTokenInformation(
            token.0,
            TokenUser,
            user.as_mut_ptr().cast(),
            size,
            &mut used,
        )
    })?;
    // SAFETY: filled in by the call above. The SID that it points to is in the same buffer.
    let sid = unsafe { (*user.as_ptr().cast::<TOKEN_USER>()).User.Sid };

    let mut text = null_mut();
    // SAFETY: a valid SID, and a place for a pointer.
    done(unsafe { ConvertSidToStringSidW(sid, &mut text) })?;
    let text = Local(text);
    let mut length = 0;
    // SAFETY: the text ends with a zero.
    while unsafe { *text.0.add(length) } != 0 {
        length += 1;
    }
    // SAFETY: so many characters were read just now.
    let name = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(text.0, length) });

    // Not inherited from above (P); passed on to files and folders in it (OI, CI).
    let rights = format!("D:P(A;OICI;FA;;;{name})(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)\0");
    let rights: Vec<u16> = rights.encode_utf16().collect();
    let mut descriptor = null_mut();
    // SAFETY: a text with a zero at its end, and a place for a pointer.
    done(unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            rights.as_ptr(),
            SDDL_REVISION_1,
            &mut descriptor,
            null_mut(),
        )
    })?;
    let descriptor = Local(descriptor);
    let (mut present, mut acl, mut by_default) = (0, null_mut::<ACL>(), 0);
    // SAFETY: a valid descriptor, which lives longer than the list it gives out.
    done(unsafe {
        GetSecurityDescriptorDacl(descriptor.0, &mut present, &mut acl, &mut by_default)
    })?;
    let path: Vec<u16> = folder.as_os_str().encode_wide().chain([0]).collect();
    let what = OWNER_SECURITY_INFORMATION
        | DACL_SECURITY_INFORMATION
        | PROTECTED_DACL_SECURITY_INFORMATION;
    // SAFETY: the path ends with a zero; SID and list are valid until the end of the call.
    let code = unsafe {
        SetNamedSecurityInfoW(
            path.as_ptr(),
            SE_FILE_OBJECT,
            what,
            sid,
            null_mut(),
            acl,
            null(),
        )
    };
    match code {
        0 => Ok(()),
        code => Err(io::Error::from_raw_os_error(code as i32)),
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::process::Command;

    /// Lines of `icacls` for a path, one for each right.
    fn rights(path: &Path) -> Vec<String> {
        let out = Command::new("icacls").arg(path).output().unwrap();
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        let lines = text.lines().filter(|l| l.contains(":("));
        lines.map(str::to_owned).collect()
    }

    #[test]
    fn a_folder_that_everybody_can_read_does_not_open_ours() {
        let dir = tempfile::tempdir().unwrap();
        let grant = ["/grant", "*S-1-1-0:(OI)(CI)F"];
        let given = Command::new("icacls").arg(dir.path()).args(grant).output();
        assert!(given.unwrap().status.success());
        let folder = folder(dir.path());
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(folder.join("old"), "a").unwrap();
        let everybody = |path: &Path| rights(path).iter().any(|l| l.contains("Everyone"));
        assert!(
            everybody(&folder.join("old")),
            "{:?}",
            rights(&folder.join("old"))
        );

        close(&folder).unwrap();
        std::fs::write(folder.join("new"), "a").unwrap();
        for path in [folder.clone(), folder.join("old"), folder.join("new")] {
            let rights = rights(&path);
            assert_eq!(rights.len(), 3, "{rights:?}");
            assert!(!everybody(&path), "{rights:?}");
        }
        // Again, as at every start.
        close(&folder).unwrap();
        assert_eq!(std::fs::read(folder.join("new")).unwrap(), b"a");
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn a_folder_that_everybody_can_read_does_not_open_ours() {
        let dir = tempfile::tempdir().unwrap();
        let folder = folder(dir.path());
        std::fs::create_dir(&folder).unwrap();
        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o777)).unwrap();
        close(&folder).unwrap();
        let mode = std::fs::metadata(&folder).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700);
    }
}
