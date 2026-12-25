//! The folder for passwords, the access log and the key of the certificate: for this user alone,
//! wherever the library is. On a second disk of Windows everybody may read and change files.

use std::path::{Path, PathBuf};

use crate::error::{Error, Result};

/// In the folder of the library.
pub(crate) fn folder(root: &Path) -> PathBuf {
    root.join("web")
}

/// Makes the folder when it is missing, and closes it to others, with each file in it. Fails
/// where the disk knows no rights, and when somebody else has made something of it: accounts
/// that are in such a file are not ours.
pub(crate) fn close(folder: &Path) -> Result<()> {
    std::fs::create_dir_all(folder.parent().unwrap_or(folder))?;
    match std::fs::create_dir(folder) {
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => own(folder, true)?,
        made => made?,
    }
    can_limit(folder)?;
    limit(folder, true).map_err(|_| Error::Open)?;
    // Nobody else can change what is in it now.
    for entry in std::fs::read_dir(folder)? {
        let path = entry?.path();
        match own(&path, false) {
            // The database removes files of its own at its end.
            Err(Error::File(e)) if e.kind() == std::io::ErrorKind::NotFound => continue,
            seen => seen?,
        }
        limit(&path, false).map_err(|_| Error::Open)?;
    }
    Ok(())
}

/// Not a link to elsewhere, and of the expected kind.
fn own(path: &Path, is_folder: bool) -> Result<()> {
    let found = std::fs::symlink_metadata(path)?;
    #[cfg(windows)]
    let leads_away = {
        use std::os::windows::fs::MetadataExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        found.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    };
    #[cfg(not(windows))]
    let leads_away = found.is_symlink();
    if leads_away || found.is_dir() != is_folder || !is_ours(path)? {
        return Err(Error::Foreign);
    }
    Ok(())
}

#[cfg(unix)]
fn is_ours(_: &Path) -> Result<bool> {
    // To change the rights of somebody else's file fails.
    Ok(true)
}

#[cfg(unix)]
fn can_limit(_: &Path) -> Result<()> {
    Ok(())
}

#[cfg(unix)]
fn limit(path: &Path, is_folder: bool) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let mode = if is_folder { 0o700 } else { 0o600 };
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
}

#[cfg(windows)]
use windows::{can_limit, is_ours, limit};

#[cfg(windows)]
mod windows {
    use super::{Error, Path, Result};
    use std::io;
    use std::os::windows::ffi::OsStrExt;
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, LocalFree};
    use windows_sys::Win32::Security::Authorization::{
        ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
        GetNamedSecurityInfoW, SDDL_REVISION_1, SE_FILE_OBJECT, SetNamedSecurityInfoW,
    };
    use windows_sys::Win32::Security::{
        ACL, DACL_SECURITY_INFORMATION, EqualSid, GetSecurityDescriptorDacl, GetTokenInformation,
        IsWellKnownSid, OBJECT_SECURITY_INFORMATION, OWNER_SECURITY_INFORMATION,
        PROTECTED_DACL_SECURITY_INFORMATION, PSID, TOKEN_QUERY, TOKEN_USER, TokenUser,
        WinBuiltinAdministratorsSid, WinLocalSystemSid,
    };
    use windows_sys::Win32::Storage::FileSystem::{GetVolumeInformationW, GetVolumePathNameW};
    use windows_sys::Win32::System::SystemServices::FILE_PERSISTENT_ACLS;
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

    fn done(code: i32) -> io::Result<()> {
        match code {
            0 => Err(io::Error::last_os_error()),
            _ => Ok(()),
        }
    }

    fn wide(path: &Path) -> Vec<u16> {
        path.as_os_str().encode_wide().chain([0]).collect()
    }

    /// The user that this program runs as.
    struct User(Box<[u64; 32]>);

    impl User {
        fn now() -> io::Result<Self> {
            let mut token = null_mut();
            // SAFETY: `token` is a valid place for a handle.
            done(unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) })?;
            let token = Token(token);
            // Aligned for the structure at its start. An SID has up to 68 bytes after that.
            let mut user = Box::new([0u64; 32]);
            let (size, mut used) = (size_of_val(&*user) as u32, 0);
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
            Ok(Self(user))
        }

        fn sid(&self) -> PSID {
            // SAFETY: filled in by `now`. The SID that it points to is in the same buffer,
            // which stays where it is.
            unsafe { (*self.0.as_ptr().cast::<TOKEN_USER>()).User.Sid }
        }

        fn name(&self) -> io::Result<String> {
            let mut text = null_mut();
            // SAFETY: a valid SID, and a place for a pointer.
            done(unsafe { ConvertSidToStringSidW(self.sid(), &mut text) })?;
            let text = Local(text);
            let mut length = 0;
            // SAFETY: the text ends with a zero.
            while unsafe { *text.0.add(length) } != 0 {
                length += 1;
            }
            // SAFETY: so many characters were read just now.
            let text = unsafe { std::slice::from_raw_parts(text.0, length) };
            Ok(String::from_utf16_lossy(text))
        }
    }

    /// Of this user. Also of administrators and the system, who can do everything anyway: files
    /// of a program that runs as an administrator belong to them all.
    pub fn is_ours(path: &Path) -> Result<bool> {
        let (path, user) = (wide(path), User::now()?);
        let (mut owner, mut descriptor): (PSID, _) = (null_mut(), null_mut());
        // SAFETY: the path ends with a zero, and there are places for two pointers.
        let code = unsafe {
            GetNamedSecurityInfoW(
                path.as_ptr(),
                SE_FILE_OBJECT,
                OWNER_SECURITY_INFORMATION,
                &mut owner,
                null_mut(),
                null_mut(),
                null_mut(),
                &mut descriptor,
            )
        };
        let _descriptor = Local(descriptor);
        if code != 0 || owner.is_null() {
            return Err(Error::Open);
        }
        // SAFETY: two valid SIDs; the one of the file lives as long as its descriptor.
        Ok(unsafe {
            EqualSid(owner, user.sid()) != 0
                || IsWellKnownSid(owner, WinBuiltinAdministratorsSid) != 0
                || IsWellKnownSid(owner, WinLocalSystemSid) != 0
        })
    }

    /// FAT and exFAT accept rights without a word and forget them.
    pub fn can_limit(folder: &Path) -> Result<()> {
        let path = wide(folder);
        let mut volume = vec![0u16; path.len().max(260) + 1];
        let mut flags = 0;
        // SAFETY: the path ends with a zero, and the buffer is as long as it says.
        let found = unsafe {
            GetVolumePathNameW(path.as_ptr(), volume.as_mut_ptr(), volume.len() as u32) != 0
                && GetVolumeInformationW(
                    volume.as_ptr(),
                    null_mut(),
                    0,
                    null_mut(),
                    null_mut(),
                    &mut flags,
                    null_mut(),
                    0,
                ) != 0
        };
        match found && flags & FILE_PERSISTENT_ACLS != 0 {
            true => Ok(()),
            false => Err(Error::Open),
        }
    }

    /// This user, the system and administrators may do everything, and nobody else anything.
    /// The user becomes the owner, as an owner can always change the rights. That comes second:
    /// on a disk where users may only change files, an owner can give rights, but needs those
    /// that are given here to name an owner.
    pub fn limit(path: &Path, is_folder: bool) -> io::Result<()> {
        let user = User::now()?;
        // Not inherited from above (P); passed on to files and folders in it (OI, CI).
        let on = if is_folder { "OICI" } else { "" };
        let rights = format!(
            "D:P(A;{on};FA;;;{})(A;{on};FA;;;SY)(A;{on};FA;;;BA)",
            user.name()?
        );
        give(path, &rights)?;
        set(path, OWNER_SECURITY_INFORMATION, user.sid(), null_mut())
    }

    /// These rights, in the language of Windows for them, and none from above.
    pub(super) fn give(path: &Path, rights: &str) -> io::Result<()> {
        let rights: Vec<u16> = rights.encode_utf16().chain([0]).collect();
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
        let what = DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION;
        set(path, what, null_mut(), acl)
    }

    /// The owner or the list of rights must be valid when `what` names it, and may be null when
    /// it does not.
    fn set(
        path: &Path,
        what: OBJECT_SECURITY_INFORMATION,
        owner: PSID,
        acl: *const ACL,
    ) -> io::Result<()> {
        let path = wide(path);
        // SAFETY: the path ends with a zero; SID and list are valid until the end of the call.
        let code = unsafe {
            SetNamedSecurityInfoW(
                path.as_ptr(),
                SE_FILE_OBJECT,
                what,
                owner,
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
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::process::Command;

    fn run(program: &str, args: &[&str]) -> bool {
        let out = Command::new(program).args(args).output().unwrap();
        out.status.success()
    }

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
        let root = dir.path().to_str().unwrap();
        assert!(run("icacls", &[root, "/grant", "*S-1-1-0:(OI)(CI)F"]));
        let folder = folder(dir.path());
        std::fs::create_dir(&folder).unwrap();
        for name in ["old", "own"] {
            std::fs::write(folder.join(name), "a").unwrap();
        }
        // Rights of the file itself, which stay when only those of the folder change.
        let own = folder.join("own");
        let own_text = own.to_str().unwrap();
        assert!(run("icacls", &[own_text, "/grant", "*S-1-1-0:F"]));
        let everybody = |path: &Path| rights(path).iter().any(|l| l.contains("Everyone"));
        assert!(everybody(&folder.join("old")) && everybody(&own));

        close(&folder).unwrap();
        std::fs::write(folder.join("new"), "a").unwrap();
        for name in ["", "old", "own", "new"] {
            let path = match name {
                "" => folder.clone(),
                name => folder.join(name),
            };
            let rights = rights(&path);
            assert_eq!(rights.len(), 3, "{rights:?}");
            assert!(!everybody(&path), "{rights:?}");
        }
        // Again, as at every start.
        close(&folder).unwrap();
        assert_eq!(std::fs::read(folder.join("new")).unwrap(), b"a");
    }

    /// As on a second disk, or beside the folders of Windows: users can change files there, but
    /// neither their rights nor their owner, except for what is their own.
    #[test]
    fn where_users_may_only_change_files() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("disk");
        std::fs::create_dir(&root).unwrap();
        // Everybody may read, write, start and delete, also what is in it.
        super::windows::give(&root, "D:P(A;OICI;0x1301bf;;;WD)").unwrap();
        let folder = folder(&root);
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(folder.join("old"), "a").unwrap();
        for path in [folder.clone(), folder.join("old")] {
            let rights = rights(&path);
            assert!(rights.iter().all(|l| l.contains("Everyone")), "{rights:?}");
        }
        close(&folder).unwrap();
        for path in [folder.clone(), folder.join("old")] {
            let rights = rights(&path);
            assert_eq!(rights.len(), 3, "{rights:?}");
            assert!(!rights.iter().any(|l| l.contains("Everyone")), "{rights:?}");
        }
        close(&folder).unwrap();
    }

    #[test]
    fn what_somebody_else_has_put_there_is_not_used() {
        let dir = tempfile::tempdir().unwrap();
        let web = folder(dir.path());
        std::fs::create_dir(&web).unwrap();
        std::fs::write(web.join("web.sqlite"), "a").unwrap();
        close(&web).unwrap();
        // The group of all users, as somebody without special rights.
        let give = |path: &Path| {
            let args = [path.to_str().unwrap(), "/setowner", "*S-1-5-32-545"];
            assert!(run("icacls", &args), "needs an administrator");
        };
        give(&web.join("web.sqlite"));
        assert!(matches!(close(&web), Err(Error::Foreign)));
        std::fs::remove_file(web.join("web.sqlite")).unwrap();
        close(&web).unwrap();
        give(&web);
        assert!(matches!(close(&web), Err(Error::Foreign)));

        // A junction, which nobody needs special rights for.
        let (away, link) = (dir.path().join("away"), dir.path().join("link"));
        std::fs::create_dir(&away).unwrap();
        // So that changed rights would look different.
        assert!(run(
            "icacls",
            &[away.to_str().unwrap(), "/grant", "*S-1-1-0:F"]
        ));
        let before = rights(&away);
        let (from, to) = (link.to_str().unwrap(), away.to_str().unwrap());
        assert!(run("cmd", &["/c", "mklink", "/J", from, to]));
        assert!(matches!(close(&link), Err(Error::Foreign)));
        assert_eq!(rights(&away), before);
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};

    #[test]
    fn a_folder_that_everybody_can_read_does_not_open_ours() {
        let dir = tempfile::tempdir().unwrap();
        let folder = folder(dir.path());
        std::fs::create_dir(&folder).unwrap();
        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o777)).unwrap();
        std::fs::write(folder.join("old"), "a").unwrap();
        close(&folder).unwrap();
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!((mode(&folder), mode(&folder.join("old"))), (0o700, 0o600));
        symlink(dir.path().join("elsewhere"), folder.join("web.sqlite")).unwrap();
        assert!(matches!(close(&folder), Err(Error::Foreign)));
        let link = dir.path().join("link");
        symlink(&folder, &link).unwrap();
        assert!(matches!(close(&link), Err(Error::Foreign)));
    }
}
