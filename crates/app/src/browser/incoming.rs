//! Files that the program has made or fetched itself, on their way into the library: "Import
//! Pictures, PDF or NIfTI", "Import Raw Data" and "Import from URL". They wait in a folder beside the database. Under the name
//! `ID.part` it is not finished, and a start of the program throws it away. Under `ID` it is,
//! and the normal import takes it, also after the program was killed in between.

use super::dialog::Dialog;
use super::{Activity, Browser, Report, Request, words};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;
use viewer_library::{FileIssue, Library, MADE as FOLDER, StopReason};

/// Stays free on the drive, as with an import.
pub const MIN_FREE: u64 = 1 << 30;

/// Gone with everything in it, unless it is finished.
pub struct Coming(Option<PathBuf>);

impl Coming {
    pub fn begin(library: &Library) -> io::Result<Self> {
        let id = crate::volume3d::save::new_uid().map_err(io::Error::other)?;
        let folder = library.root().join(FOLDER).join(format!("{id}.part"));
        std::fs::create_dir_all(&folder)?;
        Ok(Self(Some(folder)))
    }

    pub fn path(&self) -> &Path {
        self.0.as_deref().unwrap_or(Path::new(""))
    }

    /// Everything in it is whole. Gives its place for the import.
    pub fn finish(mut self) -> io::Result<PathBuf> {
        let ready = self.path().with_extension("");
        // On Windows a virus scanner may have one of the new files open for a moment.
        let mut tries = 0;
        while let Err(e) = std::fs::rename(self.path(), &ready) {
            tries += 1;
            if e.kind() != io::ErrorKind::PermissionDenied || tries > 40 {
                return Err(e);
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        self.0 = None;
        Ok(ready)
    }
}

impl Drop for Coming {
    fn drop(&mut self) {
        if let Some(folder) = &self.0 {
            let _ = std::fs::remove_dir_all(folder);
        }
    }
}

fn all(root: &Path) -> Vec<PathBuf> {
    let folder = std::fs::read_dir(root.join(FOLDER));
    let all = folder.into_iter().flatten().flatten();
    all.map(|e| e.path()).collect()
}

/// At the start of the program: what still has to be imported.
pub fn left_over(root: &Path) -> Vec<PathBuf> {
    let (parts, ready): (Vec<_>, _) = all(root)
        .into_iter()
        .partition(|p| p.extension().is_some_and(|e| e == "part"));
    for part in parts {
        let _ = std::fs::remove_dir_all(part);
    }
    ready
}

/// Those among the sources of an import that are such folders.
pub fn among(root: &Path, sources: &[PathBuf]) -> Vec<PathBuf> {
    let folder = root.join(FOLDER);
    let ours = |p: &&PathBuf| p.parent() == Some(&folder);
    sources.iter().filter(ours).cloned().collect()
}

/// Which of them can be thrown away after the import: where the library has taken everything, or
/// where no second try would change what is left. A folder with anything else stays for the next
/// start of the program, and so do all of them when the import was stopped: by a full disk or
/// the end of the program. When the user has cancelled it, none is asked for again.
pub fn done(mut made: Vec<PathBuf>, report: &Report, given_up: bool) -> Vec<PathBuf> {
    match report.summary.stopped {
        None => {}
        Some(StopReason::Cancelled) if given_up => return made,
        Some(_) => return Vec::new(),
    }
    // Not all of them are listed.
    let listed = report.issues.len() as u64 == report.summary.failed;
    let again = |i: &&FileIssue| !i.problem.is_final();
    made.retain(|folder| {
        let mut issues = report.issues.iter().filter(again);
        listed && !issues.any(|i| i.path.starts_with(folder))
    });
    made
}

/// How far the making or fetching is. Shared with the thread that does it.
#[derive(Default)]
pub struct Progress {
    pub done: AtomicU64,
    /// 0 when nobody knows.
    pub all: AtomicU64,
    /// A zip file is unpacked.
    pub unpacks: AtomicBool,
    pub cancel: AtomicBool,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Raw,
    Formats,
    Url,
}

/// One at a time.
pub struct Incoming {
    pub kind: Kind,
    pub progress: Arc<Progress>,
}

impl Incoming {
    pub fn stop(&self) {
        self.progress.cancel.store(true, Ordering::Relaxed);
    }

    pub fn activity(&self) -> Activity {
        let get = |n: &AtomicU64| n.load(Ordering::Relaxed);
        let (done, all) = (get(&self.progress.done), get(&self.progress.all));
        let known = all > 0;
        let detail = match self.kind {
            _ if self.progress.cancel.load(Ordering::Relaxed) => "Stopping".into(),
            Kind::Raw | Kind::Formats => format!("{done} of {all} images"),
            Kind::Url if self.progress.unpacks.load(Ordering::Relaxed) => {
                format!("Unpacking, {}", words::size(done))
            }
            Kind::Url if known => format!("{} of {}", words::size(done), words::size(all)),
            Kind::Url if done == 0 => "Asking the server".into(),
            Kind::Url => words::size(done),
        };
        Activity {
            title: match self.kind {
                Kind::Raw | Kind::Formats => "Making DICOM files".into(),
                Kind::Url => "Fetching from a web address".into(),
            },
            detail,
            part: known.then(|| done as f32 / all as f32),
            tab: None,
        }
    }
}

impl Browser {
    pub(super) fn begin_incoming(&mut self, kind: Kind) -> Arc<Progress> {
        let progress = Arc::<Progress>::default();
        self.incoming = Some(Incoming {
            kind,
            progress: Arc::clone(&progress),
        });
        progress
    }

    /// The files are there, or why not. `None` when it was cancelled.
    pub(super) fn came_in(&mut self, result: Option<Result<PathBuf, String>>) {
        let Some(incoming) = self.incoming.take() else {
            return;
        };
        let error = match result {
            Some(Ok(folder)) => {
                self.outbox.push(Request::Import(folder));
                None
            }
            Some(Err(e)) => Some(e),
            None => None,
        };
        let failed = error.is_some();
        let taken = match &mut self.dialog {
            Some(Dialog::Raw(d)) if incoming.kind == Kind::Raw && d.runs() => {
                d.ended(error.clone());
                true
            }
            Some(Dialog::Formats(d)) if incoming.kind == Kind::Formats && d.runs() => {
                d.ended(error.clone());
                true
            }
            Some(Dialog::Url(d)) if incoming.kind == Kind::Url && d.runs() => {
                d.ended(error.clone());
                true
            }
            _ => false,
        };
        match error {
            Some(e) if !taken => self.say(format!("Nothing was imported: {e}"), true),
            // The import says the rest itself.
            _ if taken && !failed => self.close_dialog(),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use viewer_library::{FileProblem, ImportSummary};

    #[test]
    fn only_what_an_import_has_taken_is_thrown_away() {
        let root = tempfile::tempdir().unwrap();
        let place = root.path().join(FOLDER);
        let folders = ["1", "2", "3.part"].map(|name| place.join(name));
        let outside = root.path().join("of the user");
        // The second one was finished meanwhile, and its import has not begun.
        let sources = [folders[0].clone(), outside];
        let taken = || among(root.path(), &sources);
        assert_eq!(taken(), [folders[0].clone()]);
        let report = |stopped, problem: Option<FileProblem>, failed| Report {
            others: Default::default(),
            summary: ImportSummary {
                stopped,
                failed,
                ..ImportSummary::default()
            },
            issues: problem
                .into_iter()
                .map(|problem| FileIssue {
                    path: folders[0].join("a"),
                    problem,
                })
                .collect(),
        };
        let locked = FileProblem::Io(io::ErrorKind::PermissionDenied);
        for kept in [
            report(Some(StopReason::Cancelled), None, 0),
            report(Some(StopReason::DiskFull), None, 0),
            report(None, Some(locked), 1),
            report(None, None, 5),
        ] {
            assert!(done(taken(), &kept, false).is_empty());
        }
        // Damaged for ever, and the user is told.
        for ended in [
            report(None, Some(FileProblem::Damaged), 1),
            report(None, None, 0),
        ] {
            assert_eq!(done(taken(), &ended, false), folders[..1]);
        }
        let cancelled = report(Some(StopReason::Cancelled), None, 0);
        assert_eq!(done(taken(), &cancelled, true), folders[..1]);
        // It had ended for another reason before.
        let full = report(Some(StopReason::DiskFull), None, 0);
        assert!(done(taken(), &full, true).is_empty());
    }
}
