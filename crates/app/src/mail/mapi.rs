//! A new message in the mail program of the user, by Simple MAPI. The program shows it as a
//! draft: whether it is sent, and to whom, is up to the user there.

use std::path::PathBuf;

/// What the message begins with. It names no patient.
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
pub struct Draft {
    pub subject: String,
    pub text: String,
    pub files: Vec<PathBuf>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The mail program has taken the message over. What became of it only the user knows.
    Handed,
    /// The user has closed the message without sending it.
    Closed,
    /// There is no mail program that takes files from others.
    NoProgram,
    /// It did not work, with the number of the mail program.
    Failed(u32),
}

/// Opens the draft, and comes back when the mail program lets it. That can be when the user has
/// closed the window, so this needs a thread of its own.
pub type Opener = fn(&Draft) -> Outcome;

/// What the numbers of MAPI mean.
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
fn outcome(code: u32) -> Outcome {
    match code {
        0 => Outcome::Handed,
        1 => Outcome::Closed,
        code => Outcome::Failed(code),
    }
}

impl Outcome {
    pub fn text(self) -> String {
        match self {
            Self::Handed => "Your mail program has taken the message. Look there.".into(),
            Self::Closed => "The message was closed without being sent.".into(),
            Self::NoProgram => "There is no mail program on this computer that takes files from \
                                other programs. Attach the files yourself: they are in this \
                                folder."
                .into(),
            Self::Failed(code) => {
                let why = match code {
                    3 => "nobody is logged in there",
                    5 => "there is not enough memory",
                    9 => "there are too many files",
                    11 | 12 => "it could not read the files",
                    26 => "it does not take messages from other programs",
                    _ => "it did not say why",
                };
                format!(
                    "The mail program did not open the message: {why} (MAPI {code}). Attach the \
                     files yourself: they are in this folder."
                )
            }
        }
    }
}

#[cfg(not(windows))]
pub fn open(_: &Draft) -> Outcome {
    Outcome::NoProgram
}

#[cfg(windows)]
pub use windows::open;

#[cfg(windows)]
mod windows {
    use super::{Draft, Outcome, outcome};
    use std::ffi::{OsStr, c_void};
    use std::os::windows::ffi::OsStrExt;
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::Foundation::{ERROR_SUCCESS, FreeLibrary};
    use windows_sys::Win32::Globalization::{CP_ACP, WideCharToMultiByte};
    use windows_sys::Win32::System::LibraryLoader::{
        GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
    };
    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW,
    };

    const CLIENTS: &str = "Software\\Clients\\Mail";
    const LOGON_UI: u32 = 1;
    const DIALOG: u32 = 8;
    const NOT_SUPPORTED: u32 = 26;
    const UNICODE_NOT_SUPPORTED: u32 = 27;

    /// `MapiFileDesc` and `MapiFileDescW`: they differ in what the pointers lead to.
    #[repr(C)]
    struct File<T> {
        reserved: u32,
        flags: u32,
        position: u32,
        path: *const T,
        name: *const T,
        kind: *const c_void,
    }

    /// `MapiMessage` and `MapiMessageW`
    #[repr(C)]
    struct Message<T> {
        reserved: u32,
        subject: *const T,
        text: *const T,
        kind: *const T,
        received: *const T,
        conversation: *const T,
        flags: u32,
        from: *const c_void,
        to_count: u32,
        to: *const c_void,
        file_count: u32,
        files: *const File<T>,
    }

    type Send<T> = unsafe extern "system" fn(usize, usize, *const Message<T>, u32, u32) -> u32;

    fn wide(text: impl AsRef<OsStr>) -> Vec<u16> {
        text.as_ref().encode_wide().chain([0]).collect()
    }

    fn value(root: HKEY, key: &str, name: Option<&str>) -> Option<String> {
        let (key, name) = (wide(key), name.map(wide));
        let mut out = [0_u16; 1024];
        let mut size = size_of_val(&out) as u32;
        // SAFETY: both names end with a zero, and the size is that of the buffer.
        let done = unsafe {
            RegGetValueW(
                root,
                key.as_ptr(),
                name.as_ref().map_or(null(), |n| n.as_ptr()),
                RRF_RT_REG_SZ,
                null_mut(),
                out.as_mut_ptr().cast(),
                &raw mut size,
            )
        };
        let length = (size as usize / 2).checked_sub(1)?;
        let text = String::from_utf16_lossy(out.get(..length)?);
        (done == ERROR_SUCCESS && !text.is_empty()).then_some(text)
    }

    /// Windows itself shows a message of its own when there is none, so ask before.
    fn has_program() -> bool {
        let roots = [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE];
        let Some(client) = roots.iter().find_map(|r| value(*r, CLIENTS, None)) else {
            return false;
        };
        let key = format!("{CLIENTS}\\{client}");
        roots.iter().any(|root| {
            let has = |name| value(*root, &key, Some(name)).is_some();
            has("DLLPath") || has("DLLPathEx")
        })
    }

    /// In the code page of the computer. `None` when a sign is not in it.
    fn narrow(text: &[u16]) -> Option<Vec<u8>> {
        let mut out = vec![0_u8; text.len() * 4];
        let mut lost = 0;
        // SAFETY: the lengths are those of the buffers.
        let length = unsafe {
            WideCharToMultiByte(
                CP_ACP,
                0,
                text.as_ptr(),
                text.len() as i32,
                out.as_mut_ptr(),
                out.len() as i32,
                null(),
                &raw mut lost,
            )
        };
        out.truncate(usize::try_from(length).ok()?);
        (length > 0 && lost == 0).then_some(out)
    }

    fn send<T>(call: Send<T>, texts: &[Vec<T>; 2], files: &[Vec<T>]) -> u32 {
        let files: Vec<File<T>> = files
            .iter()
            .map(|path| File {
                reserved: 0,
                flags: 0,
                // Not at a place in the text.
                position: u32::MAX,
                path: path.as_ptr(),
                name: null(),
                kind: null(),
            })
            .collect();
        let message = Message {
            reserved: 0,
            subject: texts[0].as_ptr(),
            text: texts[1].as_ptr(),
            kind: null(),
            received: null(),
            conversation: null(),
            flags: 0,
            from: null(),
            to_count: 0,
            to: null(),
            file_count: files.len() as u32,
            files: files.as_ptr(),
        };
        // SAFETY: the message and all that it leads to live until the call is over. The dialog
        // is asked for, so nothing is sent without the user.
        unsafe { call(0, 0, &raw const message, LOGON_UI | DIALOG, 0) }
    }

    pub fn open(draft: &Draft) -> Outcome {
        if !has_program() {
            return Outcome::NoProgram;
        }
        let name = wide("mapi32.dll");
        // SAFETY: the name ends with a zero, and only the folder of Windows is looked at.
        let library =
            unsafe { LoadLibraryExW(name.as_ptr(), null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32) };
        if library.is_null() {
            return Outcome::NoProgram;
        }
        let texts = [wide(&draft.subject), wide(draft.text.replace('\n', "\r\n"))];
        let files: Vec<_> = draft.files.iter().map(wide).collect();
        // SAFETY: the library is loaded, and the names end with a zero.
        let [unicode, plain] = [c"MAPISendMailW", c"MAPISendMail"]
            .map(|n| unsafe { GetProcAddress(library, n.as_ptr().cast()) });
        let mut code = NOT_SUPPORTED;
        if let Some(call) = unicode {
            // SAFETY: this is the signature of the function in mapi.h.
            let call = unsafe {
                std::mem::transmute::<unsafe extern "system" fn() -> isize, Send<u16>>(call)
            };
            code = send(call, &texts, &files);
        }
        if let Some(call) = plain
            && [NOT_SUPPORTED, UNICODE_NOT_SUPPORTED].contains(&code)
        {
            let narrowed: Option<Vec<_>> = files.iter().map(|f| narrow(f)).collect();
            let both = narrow(&texts[0]).zip(narrow(&texts[1]));
            if let (Some(files), Some((subject, text))) = (narrowed, both) {
                // SAFETY: this is the signature of the function in mapi.h.
                let call = unsafe {
                    std::mem::transmute::<unsafe extern "system" fn() -> isize, Send<u8>>(call)
                };
                code = send(call, &[subject, text], &files);
            }
        }
        // SAFETY: nothing of it is used any more.
        unsafe { FreeLibrary(library) };
        outcome(code)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_of_the_mail_program() {
        assert_eq!(outcome(0), Outcome::Handed);
        assert_eq!(outcome(1), Outcome::Closed);
        assert!(outcome(2).text().contains("MAPI 2"));
        // It never says that something was sent.
        assert!(!Outcome::Handed.text().contains("sent"));
    }
}
