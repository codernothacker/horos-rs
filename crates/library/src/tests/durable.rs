//! Files are on the disk before the database says so, whatever happens in between.

use std::collections::BTreeSet;
use std::io;
use std::sync::{Arc, Mutex};

use super::*;
use crate::fs::{FileSystem, RealFs};
use crate::inner::{CONFLICTS, IMAGES, stored_path};
use crate::model::FileId;

#[derive(Default)]
struct State {
    /// Their content can still be lost.
    open: BTreeSet<PathBuf>,
    /// Their name can still be lost, because the folder was not synced after they got it.
    unnamed: BTreeSet<PathBuf>,
    done: usize,
    /// How many changes go well before one fails.
    cut: Option<usize>,
    /// Those after it go well again.
    once: bool,
    settled: Vec<usize>,
    /// Rows were added, and the disk was not told to empty its cache since.
    recorded: bool,
    /// A source was taken away in that time.
    early: bool,
}

/// Knows what a power cut would take away.
#[derive(Clone, Default)]
struct Disk(Arc<Mutex<State>>);

impl Disk {
    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.0.lock().unwrap()
    }

    fn change<T>(
        &self,
        f: impl FnOnce() -> io::Result<T>,
        then: impl FnOnce(&mut State),
    ) -> io::Result<T> {
        let mut state = self.state();
        state.done += 1;
        let fails = |cut| state.done == cut + 1 || state.done > cut && !state.once;
        if state.cut.is_some_and(fails) {
            return Err(io::Error::other("no power"));
        }
        let out = f()?;
        then(&mut state);
        Ok(out)
    }

    fn cut_after(&self, changes: usize, once: bool) {
        let mut state = self.state();
        state.once = once;
        state.done = 0;
        state.cut = Some(changes);
    }

    fn is_safe(&self, path: &Path) -> bool {
        let state = self.state();
        path.exists()
            && !state.open.contains(path)
            && !path.ancestors().any(|p| state.unnamed.contains(p))
    }

    /// The database is kept as it is, which is the worst case for the files.
    fn lose(&self) {
        let state = self.state();
        for path in &state.open {
            if let Ok(bytes) = std::fs::read(path) {
                std::fs::write(path, &bytes[..bytes.len() / 2]).unwrap();
            }
        }
        for path in &state.unnamed {
            let _ = std::fs::remove_file(path).or_else(|_| std::fs::remove_dir_all(path));
        }
    }

    /// Fails the test when a row comes before its file is safe.
    fn watch(&self, library: &Library) -> Arc<Mutex<Vec<bool>>> {
        let rows = Arc::new(Mutex::new(Vec::new()));
        let (disk, seen) = (self.clone(), Arc::clone(&rows));
        let root = library.root().to_owned();
        library.inner.watch_rows(move |table, id| {
            let kind = match table {
                "image" => IMAGES,
                "conflict" => CONFLICTS,
                _ => return,
            };
            disk.state().recorded = true;
            let safe = disk.is_safe(&stored_path(&root, kind, FileId(id)));
            seen.lock().unwrap().push(safe);
        });
        rows
    }
}

impl FileSystem for Disk {
    fn begin_copy(&self, from: &Path, to: &Path) -> io::Result<(u64, Vec<u8>)> {
        let copy = || RealFs.begin_copy(from, to);
        self.change(copy, |s| _ = s.open.insert(to.to_owned()))
    }
    fn settle(&self, files: &[PathBuf]) -> io::Result<()> {
        let settle = || RealFs.settle(files);
        self.change(settle, |s| {
            files.iter().for_each(|file| _ = s.open.remove(file));
            s.settled.push(files.len());
        })
    }
    fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        let rename = || RealFs.rename(from, to);
        self.change(rename, |s| {
            if s.open.remove(from) {
                s.open.insert(to.to_owned());
            }
            s.unnamed.insert(to.to_owned());
        })
    }
    fn remove(&self, path: &Path) -> io::Result<()> {
        let remove = || RealFs.remove(path);
        self.change(remove, |s| {
            s.early |= s.recorded && path.parent().is_some_and(|p| p.ends_with("incoming"));
            s.open.remove(path);
            s.unnamed.remove(path);
        })
    }
    fn create_dir(&self, path: &Path) -> io::Result<()> {
        // One of the many with files, and not those of the library itself.
        let shard = |p: &Path| p.ends_with(IMAGES) || p.ends_with(CONFLICTS);
        let new = !path.exists() && path.parent().is_some_and(shard);
        self.change(
            || RealFs.create_dir(path),
            |s| {
                if new {
                    s.unnamed.insert(path.to_owned());
                }
            },
        )
    }
    fn sync_dir(&self, path: &Path) -> io::Result<()> {
        let sync = || RealFs.sync_dir(path);
        self.change(sync, |s| {
            s.unnamed.retain(|f| f.parent() != Some(path));
            s.recorded &= !path.join("library.sqlite").exists();
        })
    }
    fn available_space(&self, _: &Path) -> io::Result<u64> {
        Ok(u64::MAX)
    }
}

/// New images, one that differs from an image of the library, and one that the library has lost.
fn sources() -> Vec<Vec<u8>> {
    let new = (3..=8).map(|i| Dicom::new(1, 1, i).bytes());
    let other = Dicom::new(1, 1, 1).pixel(0, 9).bytes();
    let lost = Dicom::new(1, 1, 2).bytes();
    new.chain([other, lost]).collect()
}

/// A library to which `sources` can come.
fn library(root: &Path, disk: &Disk) -> Library {
    let library = Library::open_with(root, Box::new(disk.clone())).unwrap();
    let first = root.with_file_name("first");
    for i in 1..=2 {
        Dicom::new(1, 1, i).write(&first.join(i.to_string()));
    }
    assert_eq!(import(&library, first, ImportMode::Copy).imported, 2);
    let study = library.studies(&StudyQuery::default()).unwrap().rows[0].id;
    let files = library.study_files(study).unwrap();
    let lost = Dicom::new(1, 1, 2).bytes();
    let lost = files
        .iter()
        .find(|f| std::fs::read(&f.path).unwrap() == lost);
    std::fs::remove_file(&lost.unwrap().path).unwrap();
    library
}

fn put(folder: &Path) {
    std::fs::create_dir_all(folder).unwrap();
    for (i, bytes) in sources().iter().enumerate() {
        std::fs::write(folder.join(format!("{i}.dcm")), bytes).unwrap();
    }
}

/// Everything that the library lists is there and whole. Only the image that was lost before may
/// still be so. Gives the content of all of its files.
fn listed(library: &Library) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    let mut lost = 0;
    let study = library.studies(&StudyQuery::default()).unwrap().rows[0].id;
    for file in library.study_files(study).unwrap() {
        match std::fs::read(&file.path) {
            Ok(bytes) => out.push(bytes),
            Err(_) => lost += 1,
        }
    }
    assert!(lost <= 1);
    let conflicts = library.conflicts().unwrap();
    out.extend(conflicts.iter().map(|c| std::fs::read(&c.path).unwrap()));
    let mut known = sources();
    known.push(Dicom::new(1, 1, 1).bytes());
    assert!(out.iter().all(|bytes| known.contains(bytes)));
    out
}

/// The way that files come in.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Way {
    Import,
    /// These two take the sources away.
    Watch,
    Receive,
}

fn power_cut_at_every_change(way: Way) {
    // Or only one of them fails, and the power goes when all is done.
    for once in [false, true] {
        power_cut_after_each_change(way, once);
    }
}

fn power_cut_after_each_change(way: Way, once: bool) {
    for cut in 0.. {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("library");
        let disk = Disk::default();
        let t = library(&root, &disk);
        let folder = match way {
            Way::Import => dir.path().join("source"),
            _ => t.incoming_dir(),
        };
        put(&folder);
        let rows = disk.watch(&t);
        disk.cut_after(cut, once);
        match way {
            Way::Import => _ = import(&t, folder.clone(), ImportMode::Copy),
            Way::Watch => {
                let options = WatchOptions {
                    interval: Duration::from_millis(1),
                    settle: Duration::ZERO,
                    ..Default::default()
                };
                let job = t.watch_incoming(options).unwrap();
                let ended = |e: &ImportEvent| matches!(e, ImportEvent::Finished(_));
                assert!(job.events.iter().any(|e| ended(&e)));
                job.cancel();
                job.wait();
            }
            Way::Receive => {
                for path in files_in(&folder) {
                    let _ = t.import_received(&path);
                }
            }
        }
        let on = disk.state().done <= cut;
        drop(t);
        disk.lose();
        assert!(!disk.state().early, "{cut}");
        assert!(rows.lock().unwrap().iter().all(|safe| *safe), "{cut}");

        let t = Library::open(&root).unwrap();
        let held = listed(&t);
        let left = files_in(&folder).into_iter();
        let left: Vec<_> = left.map(|p| std::fs::read(p).unwrap()).collect();
        for source in sources() {
            let there = left.contains(&source);
            assert!(there || way != Way::Import && held.contains(&source));
        }
        // What is left can be done again, and then all is there.
        if way == Way::Import {
            import(&t, folder, ImportMode::Copy);
        } else {
            for path in files_in(&folder) {
                t.import_received(&path).unwrap();
            }
        }
        assert_eq!(listed(&t).len(), 9, "{cut}");
        assert_consistent(&t);
        if on {
            println!("{way:?}: cut at {cut} changes");
            assert!(cut > 20 && rows.lock().unwrap().len() >= 7);
            return;
        }
    }
}

#[test]
fn a_power_cut_in_an_import() {
    power_cut_at_every_change(Way::Import);
}

#[test]
fn a_power_cut_while_the_folder_is_watched() {
    power_cut_at_every_change(Way::Watch);
}

#[test]
fn a_power_cut_while_files_are_received() {
    power_cut_at_every_change(Way::Receive);
}

#[test]
fn a_stopped_import_has_recorded_only_files_that_are_safe() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source");
    for i in 1..=400 {
        Dicom::new(1, 1, i).write(&source.join(format!("{i:03}")));
    }
    let root = dir.path().join("library");
    let disk = Disk::default();
    let library = Library::open_with(&root, Box::new(disk.clone())).unwrap();
    let rows = disk.watch(&library);
    let job = library
        .import(vec![source.clone()], ImportOptions::default())
        .unwrap();
    let first = |e: &ImportEvent| matches!(e, ImportEvent::Imported(_));
    assert!(job.events.iter().any(|e| first(&e)));
    job.cancel();
    let summary = job.wait().unwrap();
    assert_eq!(summary.stopped, Some(StopReason::Cancelled));
    let rows = std::mem::take(&mut *rows.lock().unwrap());
    assert_eq!(rows.len() as u64, summary.imported);
    assert!(rows.iter().all(|safe| *safe));
    // Many files wait for the disk once. How many come in the time of one batch depends on the
    // disk; where each copy is flushed by itself they can be few.
    let least = if cfg!(target_os = "macos") { 20 } else { 1 };
    assert!(disk.state().settled.iter().any(|files| *files > least));
    drop(library);
    disk.lose();
    let library = Library::open(&root).unwrap();
    assert_consistent(&library);
    let rest = import(&library, source, ImportMode::Copy);
    assert_eq!(rest.imported + summary.imported, 400);
    assert_eq!((rest.duplicates, rest.stopped), (summary.imported, None));
}

/// A copy that cannot be brought into its place stops the import, and the others of its batch
/// are recorded.
#[test]
fn one_copy_that_cannot_be_moved() {
    struct Stubborn(Disk);
    impl FileSystem for Stubborn {
        fn begin_copy(&self, from: &Path, to: &Path) -> io::Result<(u64, Vec<u8>)> {
            self.0.begin_copy(from, to)
        }
        fn settle(&self, files: &[PathBuf]) -> io::Result<()> {
            self.0.settle(files)
        }
        fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
            if std::fs::read(from)? == Dicom::new(1, 1, 5).bytes() {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            self.0.rename(from, to)
        }
        fn remove(&self, path: &Path) -> io::Result<()> {
            self.0.remove(path)
        }
        fn create_dir(&self, path: &Path) -> io::Result<()> {
            self.0.create_dir(path)
        }
        fn sync_dir(&self, path: &Path) -> io::Result<()> {
            self.0.sync_dir(path)
        }
        fn available_space(&self, path: &Path) -> io::Result<u64> {
            self.0.available_space(path)
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source");
    for i in 1..=8 {
        Dicom::new(1, 1, i).write(&source.join(i.to_string()));
    }
    let disk = Disk::default();
    let fs = Box::new(Stubborn(disk.clone()));
    let library = Library::open_with(&dir.path().join("library"), fs).unwrap();
    let rows = disk.watch(&library);
    let summary = import(&library, source, ImportMode::Copy);
    assert!(matches!(summary.stopped, Some(StopReason::Failed(_))));
    assert!((4..8).contains(&summary.imported));
    let rows = rows.lock().unwrap();
    assert_eq!(rows.len() as u64, summary.imported);
    assert!(rows.iter().all(|safe| *safe));
    assert_consistent(&library);
}
