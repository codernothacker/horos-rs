//! LibreOffice, to make a PDF of a document. Never the one that the user has open: ours has a
//! folder of its own for its settings, and so is a program of its own.

use std::io;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::disk;
use crate::object::{MAX_PDF, check_pdf};

/// Long, since the first start makes the settings and may be looked at by a virus scanner.
pub const TIME_LIMIT: Duration = Duration::from_secs(180);

#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum OfficeError {
    #[error("LibreOffice could not be started: {}", .0.kind())]
    Start(#[source] io::Error),
    #[error("the files for LibreOffice could not be written or read: {}", .0.kind())]
    Io(#[from] io::Error),
    #[error("LibreOffice did not finish in time")]
    TooLong,
    #[error("cancelled")]
    Cancelled,
    #[error("LibreOffice could not make a PDF of this document")]
    NoPdf,
}

/// An installed LibreOffice.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Office {
    program: PathBuf,
}

/// No macros, and nothing is fetched from other files or the network.
const SETTINGS: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<oor:items xmlns:oor="http://openoffice.org/2001/registry" xmlns:xs="http://www.w3.org/2001/XMLSchema" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance">
<item oor:path="/org.openoffice.Office.Common/Security/Scripting"><prop oor:name="MacroSecurityLevel" oor:op="fuse"><value>3</value></prop></item>
<item oor:path="/org.openoffice.Office.Common/Security/Scripting"><prop oor:name="DisableMacrosExecution" oor:op="fuse"><value>true</value></prop></item>
<item oor:path="/org.openoffice.Office.Common/Security/Scripting"><prop oor:name="DisableActiveContent" oor:op="fuse"><value>true</value></prop></item>
<item oor:path="/org.openoffice.Office.Common/Security/Scripting"><prop oor:name="BlockUntrustedRefererLinks" oor:op="fuse"><value>true</value></prop></item>
<item oor:path="/org.openoffice.Office.Writer/Content/Update"><prop oor:name="Link" oor:op="fuse"><value>2</value></prop></item>
</oor:items>
"#;

impl Office {
    /// Where its installers put it.
    pub fn find() -> Option<Self> {
        let mut places = Vec::new();
        if cfg!(windows) {
            for folder in ["ProgramFiles", "ProgramW6432", "ProgramFiles(x86)"] {
                if let Some(folder) = std::env::var_os(folder) {
                    let program = Path::new(&folder).join("LibreOffice/program/soffice.exe");
                    places.push(program);
                }
            }
        } else if cfg!(target_os = "macos") {
            places.push("/Applications/LibreOffice.app/Contents/MacOS/soffice".into());
        } else {
            places.extend(["/usr/bin/soffice", "/usr/local/bin/soffice"].map(PathBuf::from));
        }
        places.into_iter().find_map(Self::at)
    }

    /// A program that takes the arguments of LibreOffice. `None` if there is no such file.
    pub fn at(program: impl Into<PathBuf>) -> Option<Self> {
        let program = program.into();
        program.is_file().then_some(Self { program })
    }

    /// The PDF of a document. `document` is not changed. `folder` must exist, and be for
    /// files that hold patient data; all that is made there is removed again. Waits until it is
    /// done, `cancel` is set or the time is up.
    pub fn convert(
        &self,
        document: &Path,
        folder: &Path,
        limit: Duration,
        cancel: &AtomicBool,
    ) -> Result<Vec<u8>, OfficeError> {
        let work = tempfile::Builder::new()
            .prefix(disk::UNFINISHED)
            .tempdir_in(folder)?;
        let result = self.convert_in(work.path(), document, limit, cancel);
        // A program that ended a moment ago may still hold a file.
        let path = work.keep();
        let _ = disk::retry(|| std::fs::remove_dir_all(&path));
        result
    }

    fn convert_in(
        &self,
        work: &Path,
        document: &Path,
        limit: Duration,
        cancel: &AtomicBool,
    ) -> Result<Vec<u8>, OfficeError> {
        let work = std::path::absolute(work)?;
        let user = work.join("profile/user");
        std::fs::create_dir_all(&user)?;
        std::fs::write(user.join("registrymodifications.xcu"), SETTINGS)?;
        std::fs::create_dir(work.join("out"))?;
        let copy = work.join("report.odt");
        std::fs::copy(document, &copy)?;
        let mut command = Command::new(&self.program);
        command
            .arg(format!(
                "-env:UserInstallation={}",
                url(&work.join("profile"))
            ))
            .args(["--headless", "--invisible", "--norestore", "--nodefault"])
            .args(["--nologo", "--nolockcheck", "--nofirststartwizard"])
            .args(["--convert-to", "pdf:writer_pdf_Export", "--outdir"])
            .arg(work.join("out"))
            .arg(&copy)
            .current_dir(&work)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let mut running = Running::start(&mut command).map_err(OfficeError::Start)?;
        let started = Instant::now();
        loop {
            if running.child.try_wait()?.is_some() {
                break;
            }
            if cancel.load(Ordering::Relaxed) {
                return Err(OfficeError::Cancelled);
            }
            if started.elapsed() > limit {
                return Err(OfficeError::TooLong);
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        drop(running);
        // Its exit code is 0 for many failures too.
        let pdf = work.join("out/report.pdf");
        match pdf.metadata() {
            Ok(meta) if meta.len() <= MAX_PDF as u64 => {}
            _ => return Err(OfficeError::NoPdf),
        }
        let pdf = disk::retry(|| std::fs::read(&pdf))?;
        check_pdf(&pdf).map_err(|_| OfficeError::NoPdf)?;
        Ok(pdf)
    }
}

/// `file:///C:/My%20folder`
fn url(path: &Path) -> String {
    let path = path.to_string_lossy().replace('\\', "/");
    // Of a long path in Windows' own notation.
    let path = path.strip_prefix("//?/").unwrap_or(&path);
    let mut out = String::from("file://");
    if !path.starts_with('/') {
        out.push('/');
    }
    for b in path.bytes() {
        match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'/' | b':' | b'-' | b'.' | b'_' => {
                out.push(b.into());
            }
            b => out += &format!("%{b:02X}"),
        }
    }
    out
}

/// A program with all the programs that it starts. They end with this value.
struct Running {
    child: Child,
    #[cfg(windows)]
    _job: job::Job,
}

impl Running {
    #[cfg(windows)]
    fn start(command: &mut Command) -> io::Result<Self> {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let job = job::Job::new()?;
        let mut child = command.creation_flags(CREATE_NO_WINDOW).spawn()?;
        if let Err(e) = job.add(&child) {
            let _ = child.kill();
            return Err(e);
        }
        Ok(Self { child, _job: job })
    }

    #[cfg(not(windows))]
    fn start(command: &mut Command) -> io::Result<Self> {
        use std::os::unix::process::CommandExt;
        let child = command.process_group(0).spawn()?;
        Ok(Self { child })
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        // The process has been waited for already when it ended by itself.
        let over = matches!(self.child.try_wait(), Ok(Some(_)));
        if cfg!(unix) {
            // All in its group. The number stays taken while one of them runs.
            let group = format!("-{}", self.child.id());
            let mut kill = Command::new("/bin/kill");
            kill.args(["-9", "--", &group]);
            let _ = kill.stdout(Stdio::null()).stderr(Stdio::null()).status();
        }
        if !over {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

#[cfg(windows)]
mod job {
    use std::io;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use std::process::Child;
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
        SetInformationJobObject,
    };

    /// Windows ends all programs in it when it is closed, also when we crash.
    pub struct Job(OwnedHandle);

    impl Job {
        pub fn new() -> io::Result<Self> {
            // SAFETY: both arguments may be null.
            let handle = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
            if handle.is_null() {
                return Err(io::Error::last_os_error());
            }
            // SAFETY: the handle is new and nobody else closes it.
            let job = Self(unsafe { OwnedHandle::from_raw_handle(handle) });
            let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            // SAFETY: the pointer and size are of a value of the kind that is named.
            let done = unsafe {
                SetInformationJobObject(
                    job.0.as_raw_handle(),
                    JobObjectExtendedLimitInformation,
                    (&raw const limits).cast(),
                    size_of_val(&limits) as u32,
                )
            };
            if done == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(job)
        }

        pub fn add(&self, child: &Child) -> io::Result<()> {
            // SAFETY: both handles are open.
            let done =
                unsafe { AssignProcessToJobObject(self.0.as_raw_handle(), child.as_raw_handle()) };
            match done {
                0 => Err(io::Error::last_os_error()),
                _ => Ok(()),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_as_urls() {
        assert_eq!(url(Path::new("/tmp/a b%ü")), "file:///tmp/a%20b%25%C3%BC");
        assert_eq!(url(Path::new("C:\\A b\\c")), "file:///C:/A%20b/c");
        assert_eq!(url(Path::new("\\\\?\\C:\\c")), "file:///C:/c");
    }
}
