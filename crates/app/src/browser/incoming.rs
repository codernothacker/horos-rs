//! Files that the program has made or fetched itself, on their way into the library: "Import Raw
//! Data" and "Import from URL". They wait in a folder beside the database. Under the name
//! `ID.part` it is not finished, and a start of the program throws it away. Under `ID` it is,
//! and the normal import takes it, also after the program was killed in between.

use super::dialog::Dialog;
use super::{Activity, Browser, Request, words};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;
use viewer_library::{Library, MADE as FOLDER};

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

/// After an import: the library has its own files now. `waiting` are not imported yet.
pub fn forget(root: &Path, waiting: &[PathBuf]) {
    for folder in all(root) {
        let part = folder.extension().is_some_and(|e| e == "part");
        if !part && !waiting.contains(&folder) {
            let _ = std::fs::remove_dir_all(folder);
        }
    }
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
    Url,
}

/// One at a time.
pub struct Incoming {
    pub kind: Kind,
    pub progress: Arc<Progress>,
}

impl Incoming {
    pub fn activity(&self) -> Activity {
        let get = |n: &AtomicU64| n.load(Ordering::Relaxed);
        let (done, all) = (get(&self.progress.done), get(&self.progress.all));
        let known = all > 0;
        let detail = match self.kind {
            _ if self.progress.cancel.load(Ordering::Relaxed) => "Stopping".into(),
            Kind::Raw => format!("{done} of {all} images"),
            Kind::Url if self.progress.unpacks.load(Ordering::Relaxed) => {
                format!("Unpacking, {}", words::size(done))
            }
            Kind::Url if known => format!("{} of {}", words::size(done), words::size(all)),
            Kind::Url if done == 0 => "Asking the server".into(),
            Kind::Url => words::size(done),
        };
        Activity {
            title: match self.kind {
                Kind::Raw => "Making DICOM files".into(),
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
