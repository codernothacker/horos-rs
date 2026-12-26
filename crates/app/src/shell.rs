//! Files and folders with the programs that the user has for them. Windows wants a thread with
//! a COM apartment that lives until the program has started, else it can do nothing and says
//! nothing.

use std::path::Path;

/// Opens it. The second one is called when Windows asks the user for a program, perhaps long
/// before this returns.
pub type Opener = fn(&Path, &mut dyn FnMut()) -> Result<(), String>;

pub const ASKS: &str = "Windows asks which program opens the file.";

/// `ERROR_NO_ASSOCIATION`
const NO_PROGRAM: u32 = 1155;
/// `ERROR_CANCELLED`
const CANCELLED: u32 = 1223;

/// What Windows does. The numbers are those of its errors.
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
trait System {
    /// Whether there is a program for this kind of file.
    fn knows(&self, file: &Path) -> bool;
    fn execute(&self, verb: Option<&str>, file: &Path) -> Result<(), u32>;
    /// The window in which the user chooses a program.
    fn choose(&self, file: &Path) -> Result<(), u32>;
    /// Its folder, with the file selected.
    fn select(&self, file: &Path) -> Result<(), u32>;
}

/// As the file manager opens it.
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
fn file_with(system: &impl System, file: &Path, asks: &mut dyn FnMut()) -> Result<(), String> {
    // Windows shows that window by itself then, and says that all went well.
    let known = system.knows(file);
    if !known {
        asks();
    }
    let done = match system.execute(None, file) {
        Err(NO_PROGRAM) => {
            if known {
                asks();
            }
            system.choose(file)
        }
        done => done,
    };
    done.map_err(|code| match code {
        CANCELLED => "The file was not opened, because no program was chosen.".into(),
        code => format!("The file could not be opened. {}", words(code)),
    })
}

#[cfg_attr(not(any(windows, test)), allow(dead_code))]
fn folder_with(system: &impl System, folder: &Path) -> Result<(), String> {
    // Ends with a separator, so that it cannot be taken for a program of the same name.
    let done = system.execute(Some("explore"), &folder.join(""));
    done.map_err(|code| format!("The folder could not be shown. {}", words(code)))
}

/// The file is only shown, whatever its name is.
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
fn selected_with(system: &impl System, file: &Path) -> Result<(), String> {
    if !file.is_file() {
        return Err("The file of this image is not there any more.".into());
    }
    let done = system.select(&as_explorer_wants(file));
    done.map_err(|code| format!("The folder could not be shown. {}", words(code)))
}

/// The shell knows no paths that begin with `\\?\`.
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
fn as_explorer_wants(file: &Path) -> std::borrow::Cow<'_, Path> {
    let rest = file.to_str().and_then(|f| f.strip_prefix(r"\\?\"));
    match rest {
        Some(rest) => match rest.strip_prefix(r"UNC\") {
            Some(share) => Path::new(&format!(r"\\{share}")).to_owned().into(),
            None => Path::new(rest).into(),
        },
        None => file.into(),
    }
}

#[cfg_attr(not(any(windows, test)), allow(dead_code))]
fn words(code: u32) -> String {
    let known = match code {
        2 | 3 => "It is not there any more.",
        5 => "Windows does not allow it.",
        8 | 14 => "There is not enough memory.",
        32 => "Another program is using it.",
        NO_PROGRAM => "There is no program for this kind of file on this computer.",
        1156 | 1157 => "The program for this kind of file does not start.",
        // Settings of an administrator.
        1260 => "This computer is set up not to allow it.",
        code => {
            let text = std::io::Error::from_raw_os_error(code.cast_signed()).to_string();
            return format!("Windows says: {text}.");
        }
    };
    format!("{known} (error {code})")
}

#[cfg(windows)]
pub use windows::{open_file, open_folder, show_file};

#[cfg(windows)]
mod windows {
    use super::System;
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;
    use std::ptr::{null, null_mut};
    use std::sync::mpsc;
    use windows_sys::Win32::Foundation::{ERROR_NO_ASSOCIATION, GetLastError};
    use windows_sys::Win32::System::Com::{
        COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize,
    };
    use windows_sys::Win32::UI::Shell::{
        ASSOCF_NONE, ASSOCSTR_EXECUTABLE, AssocQueryStringW, ILCreateFromPathW, ILFree,
        OAIF_ALLOW_REGISTRATION, OAIF_EXEC, OPENASINFO, SE_ERR_NOASSOC, SEE_MASK_NOASYNC,
        SHELLEXECUTEINFOW, SHOpenFolderAndSelectItems, SHOpenWithDialog, ShellExecuteExW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    /// It returns when the program has started, and not while this thread still has to help.
    /// Without `SEE_MASK_FLAG_NO_UI`, so that Windows itself can ask and tell.
    pub(super) const MASK: u32 = SEE_MASK_NOASYNC;
    pub(super) const APARTMENT: u32 = (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32;

    struct Real;

    fn wide(text: &std::ffi::OsStr) -> Vec<u16> {
        text.encode_wide().chain([0]).collect()
    }

    impl System for Real {
        fn knows(&self, file: &Path) -> bool {
            let Some(ending) = file.extension() else {
                return false;
            };
            let mut dot = std::ffi::OsString::from(".");
            dot.push(ending);
            let dot = wide(&dot);
            let mut program = [0_u16; 1024];
            let mut length = program.len() as u32;
            // SAFETY: the name ends with 0, and `length` is that of the room for the answer.
            let found = unsafe {
                AssocQueryStringW(
                    ASSOCF_NONE,
                    ASSOCSTR_EXECUTABLE,
                    dot.as_ptr(),
                    null(),
                    program.as_mut_ptr(),
                    &raw mut length,
                )
            };
            let end = program.iter().position(|c| *c == 0).unwrap_or(0);
            let program = String::from_utf16_lossy(&program[..end]).to_ascii_lowercase();
            // This is the one that asks.
            found == 0 && !program.ends_with("openwith.exe")
        }

        fn execute(&self, verb: Option<&str>, file: &Path) -> Result<(), u32> {
            let file = wide(file.as_os_str());
            let verb = verb.map(|v| wide(v.as_ref()));
            let mut info = SHELLEXECUTEINFOW {
                cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
                fMask: MASK,
                hwnd: crate::desktop::owner(),
                lpVerb: verb.as_ref().map_or(null(), |v| v.as_ptr()),
                lpFile: file.as_ptr(),
                nShow: SW_SHOWNORMAL,
                ..Default::default()
            };
            // SAFETY: the texts end with 0 and live until the call returns.
            unsafe {
                if ShellExecuteExW(&raw mut info) != 0 {
                    return Ok(());
                }
                let code = GetLastError();
                match info.hInstApp as usize == SE_ERR_NOASSOC as usize {
                    true => Err(ERROR_NO_ASSOCIATION),
                    false => Err(code),
                }
            }
        }

        fn choose(&self, file: &Path) -> Result<(), u32> {
            let file = wide(file.as_os_str());
            let info = OPENASINFO {
                pcszFile: file.as_ptr(),
                pcszClass: null(),
                oaifInFlags: OAIF_EXEC | OAIF_ALLOW_REGISTRATION,
            };
            // SAFETY: the name ends with 0 and lives until the call returns.
            match unsafe { SHOpenWithDialog(crate::desktop::owner(), &raw const info) } {
                0.. => Ok(()),
                // The number of Windows is the lower half.
                error => Err(error.cast_unsigned() & 0xffff),
            }
        }

        fn select(&self, file: &Path) -> Result<(), u32> {
            let file = wide(file.as_os_str());
            // SAFETY: the name ends with 0. Without a list of items the first argument is what
            // is to be selected; it belongs to this function and is given back once.
            unsafe {
                let item = ILCreateFromPathW(file.as_ptr());
                if item.is_null() {
                    return Err(match GetLastError() {
                        0 => 2,
                        code => code,
                    });
                }
                let done = SHOpenFolderAndSelectItems(item, 0, null(), 0);
                ILFree(item);
                match done {
                    0.. => Ok(()),
                    error => Err(error.cast_unsigned() & 0xffff),
                }
            }
        }
    }

    enum Said {
        Asks,
        Done(Result<(), String>),
    }

    /// On its own thread, as nothing else there may have chosen another kind of COM.
    fn apart(
        asks: &mut dyn FnMut(),
        work: impl FnOnce(&mut dyn FnMut()) -> Result<(), String> + Send + 'static,
    ) -> Result<(), String> {
        let (send, said) = mpsc::channel();
        let run = move || {
            // SAFETY: plain system calls. The apartment ends on the thread that made it, and
            // only when it was made.
            let made = unsafe { CoInitializeEx(null_mut(), APARTMENT) };
            let done = work(&mut || {
                let _ = send.send(Said::Asks);
            });
            let _ = send.send(Said::Done(done));
            if made >= 0 {
                // SAFETY: as above.
                unsafe { CoUninitialize() };
            }
        };
        let thread = std::thread::Builder::new().name("open".into()).spawn(run);
        thread.map_err(|e| format!("A thread could not be started: {}.", e.kind()))?;
        loop {
            match said.recv() {
                Ok(Said::Asks) => asks(),
                Ok(Said::Done(done)) => return done,
                Err(_) => return Err("Windows did not open it.".into()),
            }
        }
    }

    pub fn open_file(file: &Path, asks: &mut dyn FnMut()) -> Result<(), String> {
        let file = file.to_owned();
        apart(asks, move |asks| super::file_with(&Real, &file, asks))
    }

    pub fn open_folder(folder: &Path, asks: &mut dyn FnMut()) -> Result<(), String> {
        let folder = folder.to_owned();
        apart(asks, move |_| super::folder_with(&Real, &folder))
    }

    pub fn show_file(file: &Path) -> Result<(), String> {
        let file = file.to_owned();
        apart(&mut || {}, move |_| super::selected_with(&Real, &file))
    }
}

#[cfg(not(windows))]
pub fn open_file(file: &Path, _: &mut dyn FnMut()) -> Result<(), String> {
    match std::process::Command::new("open").arg(file).status() {
        Ok(status) if status.success() => Ok(()),
        _ => Err("No program for this kind of file could be started.".into()),
    }
}

#[cfg(not(windows))]
pub fn open_folder(folder: &Path, _: &mut dyn FnMut()) -> Result<(), String> {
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

#[cfg(not(windows))]
pub fn show_file(file: &Path) -> Result<(), String> {
    if !file.is_file() {
        return Err("The file of this image is not there any more.".into());
    }
    open_folder(file, &mut || {})
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    /// Made up, with a list of what was called.
    struct Fake {
        known: bool,
        execute: Result<(), u32>,
        choose: Result<(), u32>,
        calls: RefCell<Vec<String>>,
    }

    impl System for Fake {
        fn knows(&self, _: &Path) -> bool {
            self.known
        }

        fn execute(&self, verb: Option<&str>, file: &Path) -> Result<(), u32> {
            let call = format!("{verb:?} {}", file.display());
            self.calls.borrow_mut().push(call);
            self.execute
        }

        fn choose(&self, _: &Path) -> Result<(), u32> {
            self.calls.borrow_mut().push("choose".into());
            self.choose
        }

        fn select(&self, file: &Path) -> Result<(), u32> {
            let call = format!("select {}", file.display());
            self.calls.borrow_mut().push(call);
            self.execute
        }
    }

    fn open(
        known: bool,
        execute: Result<(), u32>,
        choose: Result<(), u32>,
    ) -> (Result<(), String>, u32, usize) {
        let calls = RefCell::default();
        let fake = Fake {
            known,
            execute,
            choose,
            calls,
        };
        let mut asked = 0;
        let done = file_with(&fake, Path::new("report.odt"), &mut || asked += 1);
        let calls = fake.calls.into_inner();
        assert_eq!(calls[0], "None report.odt");
        (done, asked, calls.len())
    }

    #[test]
    fn who_has_no_program_is_asked_for_one() {
        assert_eq!(open(true, Ok(()), Ok(())), (Ok(()), 0, 1));
        // Windows asks by itself.
        assert_eq!(open(false, Ok(()), Ok(())), (Ok(()), 1, 1));
        // It does not, and what is known about the kind of file may be old.
        for known in [true, false] {
            assert_eq!(open(known, Err(NO_PROGRAM), Ok(())), (Ok(()), 1, 2));
        }
        let (done, asked, _) = open(false, Err(NO_PROGRAM), Err(CANCELLED));
        assert_eq!(asked, 1);
        assert!(done.unwrap_err().contains("no program was chosen"));
        // Other errors ask nobody.
        let (done, asked, calls) = open(true, Err(5), Ok(()));
        assert_eq!((asked, calls), (0, 1));
        assert!(done.unwrap_err().contains("does not allow it. (error 5)"));
    }

    #[test]
    fn every_error_has_words_without_the_name_of_the_file() {
        for code in [2, 3, 5, 8, 14, 32, NO_PROGRAM, 1156, 1157, 1260, 1784] {
            let text = open(true, Err(code), Err(code)).0.unwrap_err();
            assert!(text.contains(&code.to_string()), "{text}");
            assert!(!text.contains("report.odt") && text.len() > 45, "{text}");
        }
    }

    #[test]
    fn a_folder_is_only_ever_shown() {
        let fake = Fake {
            known: false,
            execute: Err(2),
            choose: Ok(()),
            calls: RefCell::default(),
        };
        let folder = Path::new("export.exe");
        assert!(folder_with(&fake, folder).unwrap_err().contains("folder"));
        let wanted = format!("Some(\"explore\") {}", folder.join("").display());
        assert_eq!(fake.calls.into_inner(), [wanted]);
    }

    #[test]
    fn a_file_is_selected_and_never_opened() {
        let folder = tempfile::tempdir().unwrap();
        // Everything that a command line would take for something else.
        let file = folder.path().join("a & b ^ %PATH% ,select 'c'.exe");
        let fake = |execute| Fake {
            known: true,
            execute,
            choose: Ok(()),
            calls: RefCell::default(),
        };
        let system = fake(Ok(()));
        let gone = selected_with(&system, &file).unwrap_err();
        assert!(gone.contains("not there any more"), "{gone}");
        assert_eq!(system.calls.borrow().len(), 0);
        std::fs::write(&file, "x").unwrap();
        selected_with(&system, &file).unwrap();
        let wanted = format!("select {}", file.display());
        assert_eq!(system.calls.into_inner(), [wanted]);
        let refused = selected_with(&fake(Err(5)), &file).unwrap_err();
        assert!(refused.contains("(error 5)") && !refused.contains("PATH"));
    }

    #[test]
    fn long_forms_of_paths_become_those_of_the_shell() {
        for (long, short) in [
            (r"\\?\D:\data\1.dcm", r"D:\data\1.dcm"),
            (r"\\?\UNC\server\share\1.dcm", r"\\server\share\1.dcm"),
            (r"D:\data\1.dcm", r"D:\data\1.dcm"),
            ("/data/1.dcm", "/data/1.dcm"),
        ] {
            assert_eq!(&*as_explorer_wants(Path::new(long)), Path::new(short));
        }
    }

    #[cfg(windows)]
    #[test]
    fn windows_may_ask_and_tell() {
        use windows_sys::Win32::UI::Shell::{SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC};
        assert_ne!(windows::MASK & SEE_MASK_NOASYNC, 0);
        assert_eq!(windows::MASK & SEE_MASK_FLAG_NO_UI, 0);
        // Apartment threaded, and without the old way to talk to programs.
        assert_eq!(windows::APARTMENT, 0x2 | 0x4);
    }
}
