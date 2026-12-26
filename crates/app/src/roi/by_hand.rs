//! What people have set about the images of a library, beside the files, which stay as they
//! are: pixel sizes calibrated by hand, and pixel values changed by hand. [`crate::films`]
//! gives every image to all parts of the program with both of them, so nothing shows or
//! measures an image without them.
//!
//! The sizes are kept in a file of their own in the folder of the library. They are not in its
//! database, so a copy of the database that is taken back leaves them as they are. The program
//! puts a copy of the file beside the copies of the database. Changed pixel values are only in
//! memory, until the program ends. A new series can be made of them.

use super::images::Place;
use crate::settings::write_whole;
use crate::tasks::lock;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use viewer_engine::{Adjustment, FrameHeader, HandSpacing, ValueChange};
use viewer_types::FrameRef;

const FILE: &str = "calibrations.json";
/// The last one that was good.
const BEFORE: &str = "calibrations.before.json";
/// Put aside, for somebody who can still read something in it.
const DAMAGED: &str = "calibrations.damaged.json";
const BACKUPS: &str = "backups";
const VERSION: u32 = 1;

/// SOP Instance UID, and the frame in the file from 0.
pub type Key = (String, u32);
pub type Values = Arc<[ValueChange]>;

/// A size of pixels that somebody has given.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Calibration {
    /// Between columns, between rows, in mm.
    pub spacing: [f64; 2],
    /// Not the size in the patient.
    pub at_detector: bool,
    /// The line that it was made with, `None` when the size was typed.
    pub line: Option<Line>,
    /// Date and time of this computer.
    pub when: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Line {
    pub mm: f64,
    /// Columns and rows from one end to the other.
    pub pixels: [f64; 2],
}

impl Calibration {
    fn is_possible(&self) -> bool {
        self.spacing.iter().all(|v| v.is_finite() && *v > 0.0)
    }
}

type Sizes = HashMap<Key, Arc<Calibration>>;

/// The file.
#[derive(Serialize, Deserialize)]
struct Written {
    version: u32,
    calibrations: Vec<Entry>,
}

#[derive(Serialize, Deserialize)]
struct Entry {
    #[serde(flatten)]
    is: Calibration,
    /// The frames of each image.
    images: BTreeMap<String, Vec<u32>>,
}

fn written(sizes: &Sizes) -> Written {
    let mut calibrations: Vec<Entry> = Vec::new();
    let mut all: Vec<_> = sizes.iter().collect();
    all.sort_by(|a, b| a.0.cmp(b.0));
    for ((image, frame), is) in all {
        let same = calibrations.iter().position(|e| e.is == **is);
        let at = same.unwrap_or_else(|| {
            calibrations.push(Entry {
                is: Calibration::clone(is),
                images: BTreeMap::new(),
            });
            calibrations.len() - 1
        });
        let images = &mut calibrations[at].images;
        images.entry(image.clone()).or_default().push(*frame);
    }
    Written {
        version: VERSION,
        calibrations,
    }
}

enum Fault {
    /// Of a newer version of the program, or the disk does not give it.
    Closed(&'static str),
    Damaged,
}

/// `None` when there is no such file.
fn read(path: &Path) -> Result<Option<Sizes>, Fault> {
    #[derive(Deserialize)]
    struct Version {
        version: u32,
    }
    let text = match std::fs::read(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(Fault::Closed("cannot be read")),
    };
    let version: Version = serde_json::from_slice(&text).map_err(|_| Fault::Damaged)?;
    if version.version > VERSION {
        return Err(Fault::Closed("are of a newer version of the program"));
    }
    let file: Written = serde_json::from_slice(&text).map_err(|_| Fault::Damaged)?;
    let mut sizes = Sizes::new();
    for entry in file.calibrations {
        if !entry.is.is_possible() {
            return Err(Fault::Damaged);
        }
        let is = Arc::new(entry.is);
        for (image, frames) in entry.images {
            let keys = frames.into_iter().map(|f| (image.clone(), f));
            sizes.extend(keys.map(|key| (key, Arc::clone(&is))));
        }
    }
    Ok(Some(sizes))
}

/// Sizes of images, and none where that of the file counts.
pub type Before = Vec<(Key, Option<Arc<Calibration>>)>;

/// All that is set by hand in one library.
pub struct Book {
    root: PathBuf,
    sizes: Mutex<Sizes>,
    values: Mutex<HashMap<Key, Values>>,
    /// Raised with every change.
    revision: AtomicU64,
    /// What went wrong when the file was read.
    pub trouble: Option<String>,
    /// The file must not be written.
    closed: bool,
    /// The program has left the library, and somebody else can have it open.
    ended: AtomicBool,
}

static BOOKS: Mutex<Vec<Arc<Book>>> = Mutex::new(Vec::new());

/// Files that a library uses where they are lie outside its folder: they belong to the library
/// that was opened last, which is the one that the program shows.
fn book_of<'a>(books: &'a [Arc<Book>], path: &Path) -> Option<&'a Arc<Book>> {
    let inside = books.iter().find(|b| path.starts_with(&b.root));
    inside.or(books.last())
}

/// Another number after each change in a library.
pub fn revision(root: &Path) -> u64 {
    let books = lock(&BOOKS);
    book_of(&books, root).map_or(0, |book| book.revision())
}

/// What the image of a file becomes. `header` is as the file has it.
pub fn adjustment(frame: &FrameRef, header: &FrameHeader) -> Adjustment {
    let Some(uid) = &header.file.instance_uid else {
        return Adjustment::default();
    };
    let books = lock(&BOOKS);
    let Some(book) = book_of(&books, &frame.path).map(Arc::clone) else {
        return Adjustment::default();
    };
    drop(books);
    let key = (uid.clone(), frame.frame);
    let spacing = book.calibration(&key).map(|c| HandSpacing {
        spacing: c.spacing,
        at_detector: c.at_detector,
    });
    Adjustment {
        spacing,
        values: book.values(&key),
    }
}

/// A copy of the sizes beside those of the database.
pub fn back_up(root: &Path) {
    let folder = root.join(BACKUPS);
    if let Ok(text) = std::fs::read(root.join(FILE))
        && serde_json::from_slice::<Written>(&text).is_ok()
        && std::fs::create_dir_all(&folder).is_ok()
    {
        // The next one is tried soon, and the file itself is still there.
        let _ = write_whole(&folder.join(FILE), &text);
    }
}

/// The moment at which something was made of the images, such as a volume.
pub struct AsOf(Arc<Book>, u64);

impl AsOf {
    /// In the library with this folder.
    pub fn now(root: &Path) -> Self {
        let book = Book::open(root);
        let revision = book.revision();
        Self(book, revision)
    }

    /// Whether nothing was set by hand since then.
    pub fn is_current(&self) -> bool {
        self.0.revision() == self.1
    }
}

impl Book {
    /// For a library that was opened now. After [`Self::end`] the file is read again, as another
    /// copy of the program can have changed it.
    pub fn begin(root: &Path) -> Arc<Self> {
        let mut books = lock(&BOOKS);
        if let Some(at) = books.iter().position(|b| b.root == root)
            && books[at].ended.load(Ordering::Acquire)
        {
            let new = Self::read(root);
            // Changed pixel values are in no file and stay until the program ends.
            *lock(&new.values) = lock(&books[at].values).clone();
            books[at] = Arc::new(new);
        }
        drop(books);
        Self::open(root)
    }

    /// The program leaves the library, before its lock ends. Nothing is written for it from now
    /// on. What still reads its images goes on with the sizes as they are.
    pub fn end(root: &Path) {
        let book = lock(&BOOKS).iter().find(|b| b.root == root).cloned();
        if let Some(book) = book {
            // A change that has begun is finished first.
            let _sizes = lock(&book.sizes);
            book.ended.store(true, Ordering::Release);
        }
    }

    /// That of a library that is open.
    pub fn open(root: &Path) -> Arc<Self> {
        let mut books = lock(&BOOKS);
        let place = books.iter().position(|b| b.root == root);
        let book = place.map(|i| books.remove(i));
        let book = book.unwrap_or_else(|| Arc::new(Self::read(root)));
        books.push(Arc::clone(&book));
        book
    }

    fn read(root: &Path) -> Self {
        let mut trouble = None;
        let mut closed = false;
        let sizes = match read(&root.join(FILE)) {
            Ok(sizes) => sizes.unwrap_or_default(),
            Err(Fault::Closed(why)) => {
                closed = true;
                trouble = Some(format!(
                    "The pixel sizes calibrated by hand {why}. The images are shown with the \
                     sizes in their files, and nothing can be calibrated."
                ));
                Sizes::new()
            }
            Err(Fault::Damaged) => {
                let _ = std::fs::rename(root.join(FILE), root.join(DAMAGED));
                let before = read(&root.join(BEFORE)).ok().flatten();
                let then = if before.is_some() {
                    "Those before the last change are used. Look whether the last calibration is \
                     missing."
                } else {
                    "They are lost: the images have the sizes in their files again."
                };
                trouble = Some(format!(
                    "The file with the pixel sizes calibrated by hand is damaged. {then}"
                ));
                before.unwrap_or_default()
            }
        };
        Self {
            root: root.to_owned(),
            sizes: Mutex::new(sizes),
            values: Mutex::default(),
            revision: AtomicU64::new(0),
            trouble,
            closed,
            ended: AtomicBool::new(false),
        }
    }

    pub fn revision(&self) -> u64 {
        self.revision.load(Ordering::Acquire)
    }

    pub fn calibration(&self, key: &Key) -> Option<Arc<Calibration>> {
        lock(&self.sizes).get(key).cloned()
    }

    /// Sets or removes sizes, and writes the file. Returns how it was before. When the file
    /// cannot be written, nothing has changed.
    pub fn calibrate(&self, new: Before) -> Result<Before, String> {
        if self.closed {
            return Err(self.trouble.clone().unwrap_or_default());
        }
        let mut sizes = lock(&self.sizes);
        if self.ended.load(Ordering::Acquire) {
            return Err("Not calibrated: this database is closed.".into());
        }
        let mut next = sizes.clone();
        let mut before = Vec::with_capacity(new.len());
        for (key, size) in new {
            let old = match size {
                Some(size) => next.insert(key.clone(), size),
                None => next.remove(&key),
            };
            before.push((key, old));
        }
        let failed = |e: std::io::Error| match e.kind() {
            std::io::ErrorKind::StorageFull => "Not calibrated: the disk is full.".to_owned(),
            kind => format!("Not calibrated: the size cannot be saved: {kind}."),
        };
        let file = self.root.join(FILE);
        if let Ok(text) = std::fs::read(&file) {
            write_whole(&self.root.join(BEFORE), &text).map_err(failed)?;
        }
        let text = serde_json::to_vec_pretty(&written(&next));
        let text = text.map_err(|_| "Not calibrated: the size cannot be written.")?;
        write_whole(&file, &text).map_err(failed)?;
        *sizes = next;
        self.revision.fetch_add(1, Ordering::AcqRel);
        Ok(before)
    }

    pub fn values(&self, key: &Key) -> Values {
        lock(&self.values)
            .get(key)
            .cloned()
            .unwrap_or_else(|| Values::from([]))
    }

    /// Sets what is done to the pixels of images. Nothing at all brings back those of the file.
    pub fn set_values(&self, new: Vec<(Key, Values)>) -> Vec<(Key, Values)> {
        let mut values = lock(&self.values);
        let mut before = Vec::with_capacity(new.len());
        for (key, changes) in new {
            let old = if changes.is_empty() {
                values.remove(&key)
            } else {
                values.insert(key.clone(), changes)
            };
            before.push((key, old.unwrap_or_else(|| Values::from([]))));
        }
        self.revision.fetch_add(1, Ordering::AcqRel);
        before
    }
}

/// Without a SOP Instance UID nothing can be kept about an image.
pub fn key(facts: &super::Facts, place: &Place) -> Option<Key> {
    let uid = &facts.source.image.sop_instance_uid;
    (!uid.is_empty()).then(|| (uid.clone(), place.source.frame))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn size(spacing: [f64; 2]) -> Option<Arc<Calibration>> {
        Some(Arc::new(Calibration {
            spacing,
            at_detector: false,
            line: Some(Line {
                mm: 10.0,
                pixels: [3.0, 4.0],
            }),
            when: "2026-01-02 03:04".into(),
        }))
    }

    fn key(frame: u32) -> Key {
        ("1.2.3".into(), frame)
    }

    #[test]
    fn sizes_survive_a_restart_and_a_damaged_file() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        let book = Book::read(root);
        assert!(book.trouble.is_none() && book.calibration(&key(0)).is_none());
        // No digit is lost.
        let third = [1.0 / 3.0, 0.1 + 0.2];
        let all = [0, 1, 7].map(|f| (key(f), size(third)));
        let before = book.calibrate(all.into()).unwrap();
        assert!(before.iter().all(|b| b.1.is_none()));
        assert_eq!(book.revision(), 1);
        let again = Book::read(root);
        assert_eq!(again.calibration(&key(7)), size(third));
        assert_eq!(again.calibration(&key(2)), None);

        let before = again.calibrate(vec![(key(1), size([2.0, 2.0]))]).unwrap();
        assert_eq!(before, [(key(1), size(third))]);
        again.calibrate(vec![(key(0), None)]).unwrap();
        let again = Book::read(root);
        assert_eq!(again.calibration(&key(0)), None);
        assert_eq!(again.calibration(&key(1)), size([2.0, 2.0]));

        // Cut off, as by a disk that lost something: the one before it, and it is told.
        let text = std::fs::read(root.join(FILE)).unwrap();
        std::fs::write(root.join(FILE), &text[..text.len() / 2]).unwrap();
        let again = Book::read(root);
        assert!(again.trouble.as_ref().unwrap().contains("damaged"));
        assert_eq!(again.calibration(&key(0)), size(third));
        assert!(root.join(DAMAGED).exists());
        again.calibrate(vec![(key(5), size([1.0, 1.0]))]).unwrap();
        assert!(Book::read(root).trouble.is_none());

        back_up(root);
        let copy = std::fs::read(root.join(BACKUPS).join(FILE)).unwrap();
        assert_eq!(copy, std::fs::read(root.join(FILE)).unwrap());
    }

    #[test]
    fn what_a_newer_version_wrote_is_not_touched() {
        let folder = tempfile::tempdir().unwrap();
        let text = r#"{"version": 2, "sizes": "in another way"}"#;
        std::fs::write(folder.path().join(FILE), text).unwrap();
        let book = Book::read(folder.path());
        assert!(book.trouble.is_some());
        assert!(book.calibrate(vec![(key(0), size([1.0, 1.0]))]).is_err());
        assert!(book.calibration(&key(0)).is_none());
        let now = std::fs::read_to_string(folder.path().join(FILE)).unwrap();
        assert_eq!(now, text);
    }

    #[test]
    fn a_size_that_cannot_be_kept_is_not_used() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path().join("gone");
        std::fs::create_dir(&root).unwrap();
        let book = Book::read(&root);
        std::fs::remove_dir(&root).unwrap();
        assert!(book.calibrate(vec![(key(0), size([1.0, 1.0]))]).is_err());
        assert!(book.calibration(&key(0)).is_none() && book.revision() == 0);
    }

    /// Two libraries can have the same image.
    #[test]
    fn a_size_is_for_the_images_of_its_library() {
        let [a, b] = [0; 2].map(|_| tempfile::tempdir().unwrap());
        let book = Book::open(a.path());
        assert!(Arc::ptr_eq(&book, &Book::open(a.path())));
        Book::open(b.path());
        book.calibrate(vec![(key(0), size([3.0, 3.0]))]).unwrap();
        let mut header = FrameHeader::default();
        Arc::make_mut(&mut header.file).instance_uid = Some("1.2.3".into());
        let of = |root: &Path, frame| {
            let path = root.join("files").join("x.dcm");
            adjustment(&FrameRef { path, frame }, &header).spacing
        };
        assert_eq!(of(a.path(), 0).unwrap().spacing, [3.0, 3.0]);
        assert!(of(a.path(), 1).is_none() && of(b.path(), 0).is_none());
    }

    /// Another copy of the program can have the library in between.
    #[test]
    fn a_library_that_is_opened_again_is_read_again() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        let first = Book::begin(root);
        assert!(Arc::ptr_eq(&first, &Book::begin(root)));
        first.calibrate(vec![(key(0), size([1.0, 1.0]))]).unwrap();
        let change = ValueChange {
            place: viewer_engine::ValuePlace::Everywhere,
            work: viewer_engine::Work::Set {
                value: 100.0,
                limits: [None, None],
            },
        };
        first.set_values(vec![(key(1), [change].into())]);
        Book::end(root);
        Book::read(root)
            .calibrate(vec![(key(0), size([2.0, 2.0]))])
            .unwrap();

        // What is left over from before reads the old size, and writes nothing.
        assert!(Arc::ptr_eq(&first, &Book::open(root)));
        assert!(first.calibrate(vec![(key(5), size([9.0, 9.0]))]).is_err());
        let second = Book::begin(root);
        assert_eq!(second.calibration(&key(0)), size([2.0, 2.0]));
        assert_eq!(second.values(&key(1)).len(), 1);
        assert!(first.calibrate(vec![(key(5), size([9.0, 9.0]))]).is_err());
        second.calibrate(vec![(key(1), size([3.0, 3.0]))]).unwrap();
        let file = Book::read(root);
        assert_eq!(file.calibration(&key(0)), size([2.0, 2.0]));
        assert_eq!(file.calibration(&key(1)), size([3.0, 3.0]));
        assert_eq!(file.calibration(&key(5)), None);
    }

    #[test]
    fn files_outside_belong_to_the_library_that_was_opened_last() {
        let read = |root: &str| Arc::new(Book::read(Path::new(root)));
        let books = [read("/none/a"), read("/none/b")];
        let of = |path: &str| book_of(&books, Path::new(path)).unwrap().root.clone();
        assert_eq!(of("/none/a/files/1.dcm"), Path::new("/none/a"));
        assert_eq!(of("/none/b/files/1.dcm"), Path::new("/none/b"));
        assert_eq!(of("/elsewhere/1.dcm"), Path::new("/none/b"));
        assert!(book_of(&[], Path::new("/elsewhere/1.dcm")).is_none());
    }
}
