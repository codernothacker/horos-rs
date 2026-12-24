//! Reports that are being written, in the word processor of the user.
//!
//! Each draft is a folder:
//! - `report.json`: which study it is about. Written once.
//! - `Report 1a2b3c4d.odt`: the document that the user edits. The other program owns it.
//! - `copies/0001.odt` and so on: each state that was saved, never changed again. One that
//!   cannot be read as a document has `-unreadable` in its name.
//! - `finished/0001 1.2.3.dcm`: a finished version that was made of copy 1 and waits for the
//!   library. When the library has it, there is `0001 1.2.3.done` instead.
//!
//! The document may be half written at any time, and may be gone for a moment, since word
//! processors save by writing another file and renaming it. So a state counts only when it has
//! not changed for a while and is whole: every part in it has the checksum that it should.
//! Finishing starts from a copy and never from the document itself.
//!
//! All files of ours appear under their names when they are complete. After a crash at any
//! moment there are at worst files with the prefix [`UNFINISHED`], which are removed.

use std::fs::OpenOptions;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::disk::{self, UNFINISHED, is_held, retry, sync_folder};
use crate::error::Error;
use crate::package;

const ABOUT: &str = "report.json";
const COPIES: &str = "copies";
const FINISHED: &str = "finished";
const DISCARDED: &str = "discarded";
const UNREADABLE: &str = "-unreadable";
const FORMAT: u32 = 1;

/// A document must be left alone for this time before it is read.
const SETTLE: Duration = Duration::from_millis(600);
/// One that is not whole after this time will not become so by itself.
const PATIENCE: Duration = Duration::from_secs(10);
/// Between two looks of a [`Watch`].
const EVERY: Duration = Duration::from_millis(300);
/// Larger documents are not read.
const MAX_DOCUMENT: u64 = 256 << 20;

/// Nothing of the patient is in the texts.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum DraftError {
    #[error("the report could not be read or written: {}", .0.kind())]
    Io(#[from] io::Error),
    #[error("the notes about this report are damaged")]
    About,
    #[error("a newer version of the viewer has written this report")]
    Newer,
    #[error("the system gave no random numbers")]
    NoRandomNumbers,
    #[error("the document is still open in another program")]
    Open,
    #[error("the document may still be open in another program, which has left a lock file")]
    PerhapsOpen,
    #[error("the document is not there")]
    Missing,
    #[error("the document cannot be used: {0}")]
    NotWhole(#[source] Error),
    #[error("there is no such copy")]
    NoCopy,
    #[error("a finished version has a name that cannot be used")]
    Uid,
}

type Result<T> = std::result::Result<T, DraftError>;

/// Which study a report is about. It identifies the patient, so `Debug` does not show it.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Subject {
    pub study_instance_uid: String,
    pub patient_id: String,
}

impl std::fmt::Debug for Subject {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Subject(..)")
    }
}

#[derive(Serialize, Deserialize)]
struct About {
    format: u32,
    subject: Subject,
    /// Seconds since 1970.
    created: u64,
    /// Finished reports that this one is to replace, by SOP Instance UID.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    replaces: Vec<String>,
    /// Reports that were begun before this was written down have none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    rois: Option<Rois>,
}

/// The ROIs that a report was made of.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rois {
    /// Only those on these images are in the document.
    pub images: Option<Vec<String>>,
    pub all: Vec<RoiMark>,
}

/// An ROI in a certain state. Both texts mean something to the caller only.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoiMark {
    pub image: String,
    pub state: String,
}

impl Rois {
    pub fn new(images: Option<Vec<String>>, all: Vec<RoiMark>) -> Self {
        let mut rois = Self { images, all };
        rois.all = rois.among(&rois.all).cloned().collect();
        rois
    }

    fn among<'a>(&'a self, all: &'a [RoiMark]) -> impl Iterator<Item = &'a RoiMark> {
        let here = |m: &&RoiMark| (self.images.as_ref()).is_none_or(|i| i.contains(&m.image));
        all.iter().filter(here)
    }

    /// How many are not as they were. One that was changed is counted once.
    pub fn changed(&self, now: &[RoiMark]) -> usize {
        let mut left: Vec<&RoiMark> = self.among(now).collect();
        let count = left.len().max(self.all.len());
        let mut kept = 0;
        for mark in &self.all {
            if let Some(i) = left.iter().position(|m| *m == mark) {
                left.swap_remove(i);
                kept += 1;
            }
        }
        count - kept
    }
}

/// A version of the report that cannot be changed any more.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Finished {
    /// The number of the copy that it was made of.
    pub copy: u32,
    /// SOP Instance UID.
    pub uid: String,
    /// The object, as long as the library may not have it.
    pub waits: Option<PathBuf>,
}

/// A state that was saved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Kept {
    pub number: u32,
    /// It could be read as a document.
    pub whole: bool,
    pub path: PathBuf,
}

/// What a look at the document has found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    /// Something happens to it, or has not been looked at for long enough.
    Changing,
    /// The last state is this copy.
    Kept(Kept),
    /// The user or a program has moved or deleted it. The copies are there.
    Missing,
    /// It could not be read or no copy could be made. This is tried again.
    Trouble(String),
}

/// Whether another program has the document open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InUse {
    No,
    Yes,
    /// There is a lock file, but nothing else speaks for it. Programs leave them behind when
    /// they crash.
    Perhaps,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Stamp {
    len: u64,
    modified: Option<SystemTime>,
}

#[derive(Debug)]
pub struct Draft {
    rois: Option<Rois>,
    folder: PathBuf,
    name: String,
    subject: Subject,
    created: u64,
    replaces: Vec<String>,
    kept: Vec<Kept>,
    finished: Vec<Finished>,
    /// Of the document, and since when.
    seen: Option<(Option<Stamp>, Instant)>,
    /// The document with this stamp is dealt with.
    done: Option<Stamp>,
}

impl std::fmt::Debug for Stamp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} bytes", self.len)
    }
}

/// The folder with all drafts of a library.
#[derive(Clone, Debug)]
pub struct Drafts {
    root: PathBuf,
}

#[derive(Debug, Default)]
pub struct Listed {
    /// The oldest first.
    pub drafts: Vec<Draft>,
    /// The folders of those that cannot be read.
    pub bad: Vec<(PathBuf, DraftError)>,
}

impl Drafts {
    /// The folder is made when it is needed. Only one program at a time may use it.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// Starts a report with a filled document.
    pub fn create(&self, subject: Subject, odt: &[u8]) -> Result<Draft> {
        self.create_after(subject, odt, Vec::new(), None)
    }

    /// The same for a new version of reports that are finished.
    pub fn create_after(
        &self,
        subject: Subject,
        odt: &[u8],
        replaces: Vec<String>,
        rois: Option<Rois>,
    ) -> Result<Draft> {
        package::whole(odt).map_err(DraftError::NotWhole)?;
        let mut random = [0; 4];
        getrandom::fill(&mut random).map_err(|_| DraftError::NoRandomNumbers)?;
        // Word does not open two files with one name. The name says nothing about the patient,
        // since it is seen in titles of windows and lists of recent files.
        let id = format!("{:08x}", u32::from_be_bytes(random));
        let created = SystemTime::now().duration_since(UNIX_EPOCH);
        let about = About {
            format: FORMAT,
            subject,
            created: created.map_or(0, |d| d.as_secs()),
            replaces,
            rois,
        };
        let (new, folder) = (
            self.root.join(format!("{UNFINISHED}{id}")),
            self.root.join(&id),
        );
        if folder.symlink_metadata().is_ok() {
            return Err(io::Error::from(io::ErrorKind::AlreadyExists).into());
        }
        std::fs::create_dir_all(new.join(COPIES))?;
        disk::write_synced(&new.join(COPIES).join("0001.odt"), odt)?;
        disk::write_synced(&new.join(document(&id)), odt)?;
        let json = serde_json::to_vec_pretty(&about).map_err(io::Error::from)?;
        disk::write_synced(&new.join(ABOUT), &json)?;
        sync_folder(&new.join(COPIES))?;
        sync_folder(&new)?;
        // The whole report appears at once.
        retry(|| std::fs::rename(&new, &folder))?;
        sync_folder(&self.root)?;
        Draft::open(&folder)
    }

    /// Changes nothing in the folders. What a crash has left of an unfinished one is removed.
    pub fn list(&self) -> Result<Listed> {
        let entries = match self.root.read_dir() {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Listed::default()),
            entries => entries?,
        };
        let Listed {
            mut drafts,
            mut bad,
        } = Listed::default();
        for entry in entries {
            let entry = entry?;
            let name = entry.file_name();
            // Links are not followed.
            if !entry.file_type()?.is_dir() || name == DISCARDED {
                continue;
            }
            if name.to_string_lossy().starts_with(UNFINISHED) {
                // Nobody has seen it yet, so no text of a user is in it.
                let _ = std::fs::remove_dir_all(entry.path());
                continue;
            }
            match Draft::open(&entry.path()) {
                Ok(draft) => drafts.push(draft),
                Err(e) => bad.push((entry.path(), e)),
            }
        }
        drafts.sort_by(|a, b| (a.created, &a.folder).cmp(&(b.created, &b.folder)));
        Ok(Listed { drafts, bad })
    }
}

/// The document in the folder of a draft.
fn document(id: &str) -> String {
    format!("Report {id}.odt")
}

impl Draft {
    pub fn open(folder: &Path) -> Result<Self> {
        let id = folder.file_name().and_then(|n| n.to_str());
        let id = id.ok_or(DraftError::About)?;
        let about = std::fs::read(folder.join(ABOUT))?;
        // The rest of a newer format is not known.
        #[derive(Deserialize)]
        struct Format {
            format: u32,
        }
        let format: Format = serde_json::from_slice(&about).map_err(|_| DraftError::About)?;
        if format.format > FORMAT {
            return Err(DraftError::Newer);
        }
        let about: About = serde_json::from_slice(&about).map_err(|_| DraftError::About)?;
        let mut draft = Self {
            name: document(id),
            folder: folder.to_owned(),
            subject: about.subject,
            created: about.created,
            replaces: about.replaces,
            rois: about.rois,
            kept: Vec::new(),
            finished: finished(&folder.join(FINISHED))?,
            seen: None,
            done: None,
        };
        let copies = folder.join(COPIES);
        std::fs::create_dir_all(&copies)?;
        for entry in copies.read_dir()? {
            let entry = entry?;
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            if name.starts_with(UNFINISHED) {
                // The document that it was copied from is still there.
                let _ = std::fs::remove_file(entry.path());
                continue;
            }
            let Some(stem) = name.strip_suffix(".odt") else {
                continue;
            };
            let number = stem.strip_suffix(UNREADABLE).unwrap_or(stem);
            if let Ok(number) = number.parse() {
                draft.kept.push(Kept {
                    number,
                    whole: !stem.ends_with(UNREADABLE),
                    path: entry.path(),
                });
            }
        }
        draft.kept.sort_by_key(|k| k.number);
        Ok(draft)
    }

    /// The name of its folder.
    pub fn id(&self) -> &str {
        let id = self.folder.file_name().and_then(|n| n.to_str());
        id.unwrap_or_default()
    }

    /// What the user edits. Open it in another program, and leave it alone otherwise.
    pub fn document(&self) -> PathBuf {
        self.folder.join(&self.name)
    }

    pub fn folder(&self) -> &Path {
        &self.folder
    }

    pub fn subject(&self) -> &Subject {
        &self.subject
    }

    /// Seconds since 1970.
    pub fn created(&self) -> u64 {
        self.created
    }

    /// All states, the oldest first.
    pub fn kept(&self) -> &[Kept] {
        &self.kept
    }

    pub fn replaces(&self) -> &[String] {
        &self.replaces
    }

    pub fn rois(&self) -> Option<&Rois> {
        self.rois.as_ref()
    }

    /// The oldest first.
    pub fn finished(&self) -> &[Finished] {
        &self.finished
    }

    /// Something was saved that is in no finished version.
    pub fn is_open(&self) -> bool {
        let last = self.finished.last().map_or(0, |f| f.copy);
        self.kept.last().is_none_or(|k| k.number > last)
    }

    /// Notes that a version was made of this copy, together with its object for the library.
    /// From here on the version exists. Call [`Self::taken`] when the library has it, and give
    /// it those that still wait after the next start.
    pub fn finish(&mut self, copy: u32, uid: &str, object: &[u8]) -> Result<PathBuf> {
        let good = !uid.is_empty()
            && uid.len() <= 64
            && uid.bytes().all(|b| b.is_ascii_digit() || b == b'.');
        if !good || self.finished.iter().any(|f| f.uid == uid) {
            return Err(DraftError::Uid);
        }
        if !self.kept.iter().any(|k| k.number == copy) {
            return Err(DraftError::NoCopy);
        }
        let folder = self.folder.join(FINISHED);
        std::fs::create_dir_all(&folder)?;
        sync_folder(&self.folder)?;
        let name = format!("{copy:04} {uid}.dcm");
        disk::write(&folder, &name, object, false)?;
        let path = folder.join(name);
        self.finished.push(Finished {
            copy,
            uid: uid.to_owned(),
            waits: Some(path.clone()),
        });
        Ok(path)
    }

    /// The library has this version.
    pub fn taken(&mut self, uid: &str) -> Result<()> {
        let folder = self.folder.join(FINISHED);
        let Some(version) = self.finished.iter_mut().find(|f| f.uid == uid) else {
            return Err(DraftError::Uid);
        };
        if let Some(path) = &version.waits {
            let note = format!("{:04} {uid}.done", version.copy);
            disk::write(&folder, &note, b"", true)?;
            match retry(|| std::fs::remove_file(path)) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e.into()),
                _ => version.waits = None,
            }
        }
        Ok(())
    }

    fn stamp(&self) -> io::Result<Option<Stamp>> {
        match std::fs::metadata(self.document()) {
            Ok(meta) if !meta.is_file() => Err(io::ErrorKind::InvalidData.into()),
            Ok(meta) => Ok(Some(Stamp {
                len: meta.len(),
                modified: meta.modified().ok(),
            })),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// The document, or `None` when it has changed meanwhile.
    fn read(&self, stamp: Stamp) -> io::Result<Option<Vec<u8>>> {
        if stamp.len > MAX_DOCUMENT {
            return Err(io::Error::new(
                io::ErrorKind::FileTooLarge,
                "the document is larger than 256 MB",
            ));
        }
        let mut bytes = Vec::new();
        let file = std::fs::File::open(self.document())?;
        file.take(MAX_DOCUMENT + 1).read_to_end(&mut bytes)?;
        let same = bytes.len() as u64 == stamp.len && self.stamp()? == Some(stamp);
        Ok(same.then_some(bytes))
    }

    /// Looks whether the user has saved, and keeps a copy of what is new. To be called again
    /// and again, see [`Watch`].
    pub fn look(&mut self, now: Instant) -> State {
        self.try_look(now)
            .unwrap_or_else(|e| State::Trouble(e.to_string()))
    }

    fn try_look(&mut self, now: Instant) -> Result<State> {
        let stamp = self.stamp()?;
        let since = match self.seen {
            Some((seen, since)) if seen == stamp => since,
            _ => {
                self.seen = Some((stamp, now));
                now
            }
        };
        let waited = now.saturating_duration_since(since);
        if waited < SETTLE {
            return Ok(State::Changing);
        }
        let Some(stamp) = stamp else {
            return Ok(State::Missing);
        };
        if self.done != Some(stamp) {
            let bytes = match self.read(stamp) {
                // It is being saved.
                Err(e) if waited < PATIENCE && is_passing(&e) => return Ok(State::Changing),
                bytes => bytes?,
            };
            let Some(bytes) = bytes else {
                self.seen = None;
                return Ok(State::Changing);
            };
            let whole = package::whole(&bytes).is_ok();
            if !whole && waited < PATIENCE {
                return Ok(State::Changing);
            }
            self.keep(&bytes, whole)?;
            self.done = Some(stamp);
        }
        Ok(match self.kept.last() {
            Some(last) => State::Kept(last.clone()),
            None => State::Changing,
        })
    }

    /// For the end of the program: keeps the document if it is whole, without waiting. Another
    /// one stays where it is, and is looked at after the next start. Always reads it, since two
    /// states may have the same size and time.
    pub fn look_last(&mut self) -> Result<()> {
        if let Some(stamp) = self.stamp()?
            && let Some(bytes) = self.read(stamp)?
            && package::whole(&bytes).is_ok()
        {
            self.keep(&bytes, true)?;
            self.done = Some(stamp);
        }
        Ok(())
    }

    /// Unless the last copy is the same.
    fn keep(&mut self, bytes: &[u8], whole: bool) -> Result<Kept> {
        if let Some(last) = self.kept.last()
            && last
                .path
                .metadata()
                .is_ok_and(|m| m.len() == bytes.len() as u64)
            && std::fs::read(&last.path).is_ok_and(|b| b == bytes)
        {
            return Ok(last.clone());
        }
        let number = self.kept.last().map_or(0, |k| k.number) + 1;
        let mark = if whole { "" } else { UNREADABLE };
        let name = format!("{number:04}{mark}.odt");
        let copies = self.folder.join(COPIES);
        disk::write(&copies, &name, bytes, false)?;
        let kept = Kept {
            number,
            whole,
            path: copies.join(name),
        };
        self.kept.push(kept.clone());
        Ok(kept)
    }

    /// Whether another program has the document open. This may disturb a program that saves in
    /// the same moment, so ask only when the user wants to do something with it.
    pub fn in_use(&self) -> Result<InUse> {
        if self.is_held()? {
            return Ok(InUse::Yes);
        }
        let there = |name: String| self.folder.join(name).symlink_metadata().is_ok();
        // LibreOffice, and Word, which writes over the first letters of longer names.
        let word = |skip: usize| format!("~${}", &self.name[skip..]);
        let locked = there(format!(".~lock.{}#", self.name)) || (0..=2).any(|n| there(word(n)));
        Ok(if locked { InUse::Perhaps } else { InUse::No })
    }

    /// On Windows, a file that nobody else has open can be opened for us alone.
    #[cfg(windows)]
    fn is_held(&self) -> Result<bool> {
        use std::os::windows::fs::OpenOptionsExt;
        let mut alone = OpenOptions::new();
        alone.read(true).write(true).share_mode(0);
        match retry(|| alone.open(self.document())) {
            Ok(_) => Ok(false),
            Err(e) if is_held(&e) => Ok(true),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Err(DraftError::Missing),
            Err(e) => Err(e.into()),
        }
    }

    #[cfg(not(windows))]
    fn is_held(&self) -> Result<bool> {
        match OpenOptions::new().read(true).open(self.document()) {
            Ok(_) => Ok(false),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Err(DraftError::Missing),
            Err(e) => Err(e.into()),
        }
    }

    /// The copy to finish the report from. Refuses a document that is open, half written or
    /// damaged. With `is_closed` the user has said that a lock file means nothing.
    pub fn ready(&mut self, is_closed: bool) -> Result<Kept> {
        let check = |in_use| match in_use {
            InUse::Yes => Err(DraftError::Open),
            InUse::Perhaps if !is_closed => Err(DraftError::PerhapsOpen),
            _ => Ok(()),
        };
        check(self.in_use()?)?;
        let stamp = self.stamp()?.ok_or(DraftError::Missing)?;
        // It changed while it was read, so somebody writes.
        let bytes = self.read(stamp)?.ok_or(DraftError::Open)?;
        package::whole(&bytes).map_err(DraftError::NotWhole)?;
        check(self.in_use()?)?;
        let kept = self.keep(&bytes, true)?;
        self.done = Some(stamp);
        Ok(kept)
    }

    /// Makes an earlier state the document again. What the document is now is kept before.
    pub fn go_back(&mut self, number: u32, is_closed: bool) -> Result<()> {
        let old = self.kept.iter().find(|k| k.number == number && k.whole);
        let old = std::fs::read(&old.ok_or(DraftError::NoCopy)?.path)?;
        package::whole(&old).map_err(DraftError::NotWhole)?;
        if let Some(stamp) = self.stamp()? {
            match self.in_use()? {
                InUse::Yes => return Err(DraftError::Open),
                InUse::Perhaps if !is_closed => return Err(DraftError::PerhapsOpen),
                _ => {}
            }
            let bytes = self.read(stamp)?.ok_or(DraftError::Open)?;
            self.keep(&bytes, package::whole(&bytes).is_ok())?;
        }
        disk::write(&self.folder, &self.name, &old, true)?;
        self.seen = None;
        self.done = None;
        self.keep(&old, true)?;
        Ok(())
    }

    /// Takes the report out of the list. Its folder is moved and not deleted. Gives its new
    /// place.
    pub fn discard(&self) -> Result<PathBuf> {
        if self.stamp()?.is_some() && self.is_held()? {
            return Err(DraftError::Open);
        }
        let root = self.folder.parent().ok_or(DraftError::About)?;
        let name = self.folder.file_name().ok_or(DraftError::About)?;
        std::fs::create_dir_all(root.join(DISCARDED))?;
        let to = root.join(DISCARDED).join(name);
        if to.symlink_metadata().is_ok() {
            return Err(io::Error::from(io::ErrorKind::AlreadyExists).into());
        }
        retry(|| std::fs::rename(&self.folder, &to))?;
        sync_folder(root)?;
        Ok(to)
    }
}

fn finished(folder: &Path) -> io::Result<Vec<Finished>> {
    let entries = match folder.read_dir() {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        entries => entries?,
    };
    let mut found: Vec<Finished> = Vec::new();
    for entry in entries {
        let entry = entry?;
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if name.starts_with(UNFINISHED) {
            let _ = std::fs::remove_file(entry.path());
            continue;
        }
        let done = name.strip_suffix(".done");
        let Some(stem) = done.or(name.strip_suffix(".dcm")) else {
            continue;
        };
        let Some((copy, uid)) = stem.split_once(' ') else {
            continue;
        };
        let Ok(copy) = copy.parse() else {
            continue;
        };
        let waits = done.is_none().then(|| entry.path());
        match found.iter_mut().find(|f| f.uid == uid) {
            // Both are there: the library has it.
            Some(known) => known.waits = None,
            None => found.push(Finished {
                copy,
                uid: uid.to_owned(),
                waits,
            }),
        }
    }
    found.sort_by(|a, b| (a.copy, &a.uid).cmp(&(b.copy, &b.uid)));
    Ok(found)
}

/// What happens while another program saves.
fn is_passing(e: &io::Error) -> bool {
    use io::ErrorKind::{NotFound, PermissionDenied};
    is_held(e) || matches!(e.kind(), NotFound | PermissionDenied)
}

/// Those that nothing has happened to for this time are looked at only now and then.
const AWAKE: Duration = Duration::from_secs(600);
/// For these, how many looks at the others lie between two looks.
const SELDOM: u32 = 16;

/// A draft that is watched, and may be used on any thread.
#[derive(Clone)]
pub struct Shared(Arc<Mutex<Draft>>);

impl Shared {
    /// Waits for a look that goes on, so not for the UI thread.
    pub fn lock(&self) -> MutexGuard<'_, Draft> {
        // Nothing is half done in a draft after a panic: its files are the truth.
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

struct Watched {
    draft: Shared,
    until: Instant,
    told: Option<State>,
}

type List = Arc<Mutex<Vec<Watched>>>;

/// Looks at drafts on a thread of its own.
pub struct Watch {
    list: List,
    stop: Option<Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

fn locked(list: &List) -> MutexGuard<'_, Vec<Watched>> {
    list.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Watch {
    /// `tell` hears of each new state, on the thread.
    pub fn start(tell: impl FnMut(&Draft, State) + Send + 'static) -> io::Result<Self> {
        let list = List::default();
        let (stop, stopped) = channel();
        let watched = Arc::clone(&list);
        let thread = std::thread::Builder::new()
            .name("reports".into())
            .spawn(move || watch(&watched, &stopped, tell))?;
        Ok(Self {
            list,
            stop: Some(stop),
            thread: Some(thread),
        })
    }

    /// Never waits long.
    pub fn add(&self, draft: Draft) -> Shared {
        let draft = Shared(Arc::new(Mutex::new(draft)));
        locked(&self.list).push(Watched {
            draft: draft.clone(),
            until: Instant::now() + AWAKE,
            told: None,
        });
        draft
    }

    /// The user is about to work with it.
    pub fn wake(&self, draft: &Shared) {
        for watched in locked(&self.list).iter_mut() {
            if Arc::ptr_eq(&watched.draft.0, &draft.0) {
                watched.until = Instant::now() + AWAKE;
            }
        }
    }

    /// Before it is discarded.
    pub fn remove(&self, draft: &Shared) {
        locked(&self.list).retain(|w| !Arc::ptr_eq(&w.draft.0, &draft.0));
    }

    /// Ends after a last look, which [`Self::has_ended`] tells.
    pub fn end(&mut self) {
        self.stop = None;
    }

    pub fn has_ended(&self) -> bool {
        self.thread.as_ref().is_none_or(JoinHandle::is_finished)
    }
}

fn watch(list: &List, stop: &Receiver<()>, mut tell: impl FnMut(&Draft, State)) {
    for round in (0..SELDOM).cycle() {
        // Files are read without the list, since others may want to add to it.
        let now = Instant::now();
        let due = |w: &&Watched| round == 0 || w.until > now;
        let drafts: Vec<Shared> = locked(list)
            .iter()
            .filter(due)
            .map(|w| w.draft.clone())
            .collect();
        for shared in drafts {
            let mut draft = shared.lock();
            let state = draft.look(Instant::now());
            let news = {
                let mut list = locked(list);
                let found = list.iter_mut().find(|w| Arc::ptr_eq(&w.draft.0, &shared.0));
                found.is_some_and(|w| {
                    let news = w.told.as_ref() != Some(&state);
                    if news && w.told.replace(state.clone()).is_some() {
                        w.until = Instant::now() + AWAKE;
                    }
                    news
                })
            };
            if news {
                tell(&draft, state);
            }
        }
        if stop.recv_timeout(EVERY) != Err(RecvTimeoutError::Timeout) {
            break;
        }
    }
    let now = Instant::now();
    for watched in locked(list).iter() {
        let mut draft = watched.draft.lock();
        // Reading them all could take long.
        if watched.until > now || draft.stamp().is_ok_and(|s| s != draft.done) {
            // Nobody is there for an error; the document itself stays.
            let _ = draft.look_last();
        }
    }
}
