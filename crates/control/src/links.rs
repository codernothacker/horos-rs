//! Whom Windows gives addresses such as `dicom-viewer://…` to.
//!
//! Only for the user who is logged in, and only those that the user has switched on. What
//! another program has registered stays with it. Ours have a mark, by which they are known again
//! when they are to be removed, also by the program that uninstalls this one.

use std::ffi::OsString;
use std::path::Path;

/// Who gets the addresses with one beginning.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Owner {
    Nobody,
    /// This program, or another copy of it.
    Ours,
    Other,
}

/// The mark: a value beside those that Windows knows.
#[cfg(windows)]
const MARK: &str = "ViewerLink";

/// What Windows is to start. `None` when a path has a sign that would change its meaning.
///
/// The address can be anything. Everything after `--address` that is more than one argument
/// makes the program refuse all of it, so nobody can add options by a quotation mark.
pub fn command(program: &Path, library: Option<&Path>) -> Option<String> {
    let quoted = |path: &Path| {
        let text = path.to_str()?;
        if text.contains(['"', '%']) || text.chars().any(char::is_control) {
            return None;
        }
        // A backslash before the quotation mark would hide it.
        let more = if text.ends_with('\\') { "\\" } else { "" };
        Some(format!("\"{text}{more}\""))
    };
    let library = match library {
        Some(folder) => format!(" --library {}", quoted(folder)?),
        None => String::new(),
    };
    Some(format!("{}{library} --address \"%1\"", quoted(program)?))
}

/// The one address behind `--address`.
pub fn only_address(mut rest: impl Iterator<Item = OsString>) -> Option<String> {
    let address = rest.next()?.into_string().ok()?;
    match rest.next() {
        Some(_) => None,
        None => (address.len() <= crate::order::LONGEST).then_some(address),
    }
}

#[cfg(windows)]
mod system {
    use super::{MARK, Owner};
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::Foundation::ERROR_SUCCESS;
    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_CLASSES_ROOT, HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ, RegDeleteTreeW,
        RegGetValueW, RegSetKeyValueW,
    };

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain([0]).collect()
    }

    fn own(scheme: &str) -> String {
        format!("Software\\Classes\\{scheme}")
    }

    fn has(root: HKEY, key: &str, name: &str) -> bool {
        let (key, name) = (wide(key), wide(name));
        // SAFETY: both names end with a zero, and nothing is written.
        let done = unsafe {
            RegGetValueW(
                root,
                key.as_ptr(),
                name.as_ptr(),
                RRF_RT_REG_SZ,
                null_mut(),
                null_mut(),
                null_mut(),
            )
        };
        done == ERROR_SUCCESS
    }

    pub fn owner(scheme: &str) -> Owner {
        match () {
            _ if has(HKEY_CURRENT_USER, &own(scheme), MARK) => Owner::Ours,
            // Of the user and of the whole computer together.
            _ if has(HKEY_CLASSES_ROOT, scheme, "URL Protocol") => Owner::Other,
            _ => Owner::Nobody,
        }
    }

    fn put(key: &str, name: &str, value: &str) -> bool {
        let (key, name, value) = (wide(key), wide(name), wide(value));
        let name = if name.len() > 1 {
            name.as_ptr()
        } else {
            null()
        };
        // SAFETY: all texts end with a zero, and the size is that of the value.
        let done = unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                key.as_ptr(),
                name,
                REG_SZ,
                value.as_ptr().cast(),
                size_of_val(&value[..]) as u32,
            )
        };
        done == ERROR_SUCCESS
    }

    pub fn register(scheme: &str, command: &str) -> bool {
        let key = own(scheme);
        // The mark comes first, so that whatever is written can be removed.
        put(&key, MARK, "1")
            && put(&key, "", "URL:DICOM viewer")
            && put(&key, "URL Protocol", "")
            && put(&format!("{key}\\shell\\open\\command"), "", command)
    }

    pub fn remove(scheme: &str) -> bool {
        let key = wide(&own(scheme));
        // SAFETY: the name ends with a zero.
        unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, key.as_ptr()) == ERROR_SUCCESS }
    }
}

#[cfg(not(windows))]
mod system {
    use super::Owner;

    pub fn owner(_: &str) -> Owner {
        Owner::Nobody
    }

    pub fn register(_: &str, _: &str) -> bool {
        false
    }

    pub fn remove(_: &str) -> bool {
        false
    }
}

pub fn owner(scheme: &str) -> Owner {
    system::owner(scheme)
}

/// Registers one beginning for the user, or removes it. What belongs to another program stays
/// as it is. The result is who has it now.
pub fn set(scheme: &str, command: Option<&str>) -> Owner {
    debug_assert!(crate::SCHEMES.contains(&scheme) || cfg!(test));
    let before = system::owner(scheme);
    match (command, before) {
        (_, Owner::Other) => return before,
        (Some(command), _) => drop(system::register(scheme, command)),
        (None, Owner::Ours) => drop(system::remove(scheme)),
        (None, Owner::Nobody) => {}
    }
    system::owner(scheme)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_windows_starts() {
        let program = Path::new(r"C:\Program Files\Viewer\viewer.exe");
        let plain = r#""C:\Program Files\Viewer\viewer.exe" --address "%1""#;
        assert_eq!(command(program, None).as_deref(), Some(plain));
        let with = command(program, Some(Path::new(r"D:\"))).unwrap();
        assert!(with.ends_with(r#"--library "D:\\" --address "%1""#));
        for bad in [r"C:\100%1\library", "C:\\a\"b", "C:\\a\nb"] {
            assert_eq!(command(program, Some(Path::new(bad))), None);
        }
    }

    #[test]
    fn one_address_and_nothing_else() {
        let of = |all: &[&str]| only_address(all.iter().map(OsString::from));
        assert_eq!(of(&["horos://?x"]).as_deref(), Some("horos://?x"));
        assert_eq!(of(&[]), None);
        // `horos://" --import \\server\share "`
        assert_eq!(of(&["horos://", "--import", r"\\server\share"]), None);
        assert_eq!(of(&["horos://", ""]), None);
        assert_eq!(of(&[&"x".repeat(4000)]), None);
    }

    #[cfg(windows)]
    #[test]
    fn registered_and_removed() {
        // Nobody else has this one.
        let scheme = format!("viewer-test-{}", std::process::id());
        assert_eq!(owner(&scheme), Owner::Nobody);
        assert_eq!(set(&scheme, Some("\"x\" --address \"%1\"")), Owner::Ours);
        assert_eq!(set(&scheme, Some("\"y\" --address \"%1\"")), Owner::Ours);
        assert_eq!(set(&scheme, None), Owner::Nobody);
        // `http` belongs to the system.
        assert_eq!(set("http", None), Owner::Other);
    }
}
