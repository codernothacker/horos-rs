//! Whom Windows gives addresses such as `dicom-viewer://…` to.
//!
//! Only for the user who is logged in, and only those that the user has switched on. What
//! another program has registered stays with it. Ours have a mark that says what Windows starts,
//! by which they are known again when they are to be removed, also by the program that uninstalls
//! this one. When something else is started by now, they are not ours any more.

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

/// The mark: a value beside those that Windows knows. It holds the command that was registered.
#[cfg(windows)]
const MARK: &str = "ViewerLink";

/// `mark` and `command` are those of the user, and `taken` says whether anybody has it.
#[cfg_attr(not(windows), allow(dead_code))]
fn whose(mark: Option<&str>, command: Option<&str>, taken: bool) -> Owner {
    match (mark, command) {
        // Registering ended before the command was written.
        (Some(_), None) => Owner::Ours,
        (Some(mark), Some(command)) if mark == command => Owner::Ours,
        // Whatever is started here is of somebody else.
        (_, Some(_)) => Owner::Other,
        (None, None) if taken => Owner::Other,
        (None, None) => Owner::Nobody,
    }
}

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
    use super::{MARK, Owner, whose};
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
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

    /// A text of the user. One that is too long for a command of ours is cut off, and so is
    /// different from it.
    fn text(key: &str, name: &str) -> Option<String> {
        let (key, name) = (wide(key), wide(name));
        let mut text = vec![0u16; 4096];
        let mut size = size_of_val(&text[..]) as u32;
        // SAFETY: both names end with a zero, and the size is that of the buffer.
        let done = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                key.as_ptr(),
                name.as_ptr(),
                RRF_RT_REG_SZ,
                null_mut(),
                text.as_mut_ptr().cast(),
                &mut size,
            )
        };
        match done {
            ERROR_SUCCESS => {
                let end = text.iter().position(|c| *c == 0).unwrap_or(text.len());
                Some(String::from_utf16_lossy(&text[..end]))
            }
            ERROR_FILE_NOT_FOUND => None,
            // There is something, but nothing that we have written.
            _ => Some(String::new()),
        }
    }

    pub fn owner(scheme: &str) -> Owner {
        let key = own(scheme);
        let (mark, command) = (text(&key, MARK), text(&started(&key), ""));
        // Of the user and of the whole computer together.
        let taken = has(HKEY_CLASSES_ROOT, scheme, "URL Protocol");
        whose(mark.as_deref(), command.as_deref(), taken)
    }

    fn started(key: &str) -> String {
        format!("{key}\\shell\\open\\command")
    }

    pub(super) fn put(key: &str, name: &str, value: &str) -> bool {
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
        // The mark comes first and the command last, so that whatever is written is known as
        // ours at any time.
        put(&key, MARK, command)
            && put(&key, "", "URL:DICOM viewer")
            && put(&key, "URL Protocol", "")
            && put(&started(&key), "", command)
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
        (Some(command), _) => {
            if before == Owner::Ours {
                system::remove(scheme);
            }
            system::register(scheme, command);
        }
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

    #[test]
    fn known_by_mark_and_command() {
        let (ours, other) = (Some("\"x\" --address \"%1\""), Some("\"y\" \"%1\""));
        assert_eq!(whose(None, None, false), Owner::Nobody);
        assert_eq!(whose(None, None, true), Owner::Other);
        for taken in [false, true] {
            assert_eq!(whose(ours, ours, taken), Owner::Ours);
            assert_eq!(whose(ours, None, taken), Owner::Ours);
            // Another program has put its command where ours was.
            assert_eq!(whose(ours, other, taken), Owner::Other);
            assert_eq!(whose(None, ours, taken), Owner::Other);
        }
    }

    #[cfg(windows)]
    #[test]
    fn registered_and_removed() {
        // Nobody else has this one.
        let scheme = format!("viewer-test-{}", std::process::id());
        assert_eq!(owner(&scheme), Owner::Nobody);
        assert_eq!(set(&scheme, Some("\"x\" --address \"%1\"")), Owner::Ours);
        assert_eq!(set(&scheme, Some("\"y\" --address \"%1\"")), Owner::Ours);
        // Another program takes it over, and keeps it.
        let command = format!("Software\\Classes\\{scheme}\\shell\\open\\command");
        assert!(system::put(&command, "", "\"z\" \"%1\""));
        assert_eq!(set(&scheme, None), Owner::Other);
        assert_eq!(set(&scheme, Some("\"x\" --address \"%1\"")), Owner::Other);
        assert!(system::put(&command, "", "\"y\" --address \"%1\""));
        assert_eq!(set(&scheme, None), Owner::Nobody);
        // `http` belongs to the system.
        assert_eq!(set("http", None), Owner::Other);
    }
}
