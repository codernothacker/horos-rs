//! Being killed at every step, and a full disk.

use std::io;
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

use super::*;
use crate::fs::{FileSystem, RealFs};

/// Counts the operations that change the disk and calls `at` before (even
/// numbers) and after (odd numbers) each one.
pub(super) struct Steps<F>(pub AtomicU32, pub F);

impl<F: Fn(u32) + Send + Sync> Steps<F> {
    fn step<T>(&self, f: impl FnOnce() -> io::Result<T>) -> io::Result<T> {
        let n = self.0.fetch_add(2, Ordering::SeqCst);
        (self.1)(n);
        let out = f();
        (self.1)(n + 1);
        out
    }
}

impl<F: Fn(u32) + Send + Sync> FileSystem for Steps<F> {
    fn begin_copy(&self, from: &Path, to: &Path) -> io::Result<(u64, Vec<u8>)> {
        self.step(|| {
            // Half a file, as a kill in the middle would leave.
            let bytes = std::fs::read(from)?;
            std::fs::write(to, &bytes[..bytes.len() / 2])?;
            Ok(())
        })?;
        self.step(|| {
            std::fs::remove_file(to)?;
            RealFs.begin_copy(from, to)
        })
    }
    fn settle(&self, files: &[PathBuf]) -> io::Result<()> {
        self.step(|| RealFs.settle(files))
    }
    fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        self.step(|| RealFs.rename(from, to))
    }
    fn remove(&self, path: &Path) -> io::Result<()> {
        self.step(|| RealFs.remove(path))
    }
    fn create_dir(&self, path: &Path) -> io::Result<()> {
        self.step(|| RealFs.create_dir(path))
    }
    fn sync_dir(&self, path: &Path) -> io::Result<()> {
        self.step(|| RealFs.sync_dir(path))
    }
    fn available_space(&self, _: &Path) -> io::Result<u64> {
        Ok(u64::MAX)
    }
}

const GOOD: u32 = 4;

fn fill_incoming(library: &Path) {
    let incoming = library.join("incoming");
    for i in 1..=GOOD {
        Dicom::new(1, 1, i).write(&incoming.join(format!("{i}.dcm")));
    }
    std::fs::write(incoming.join("bad.dcm"), "bad").unwrap();
}

/// Import what is in the incoming folder, then delete the study.
fn work(root: &Path, fs: Box<dyn FileSystem>) {
    let library = Library::open_with(root, fs).unwrap();
    for path in files_in(&library.incoming_dir()) {
        library.import_received(&path).unwrap();
    }
    if let Some(study) = library
        .studies(&StudyQuery::default())
        .unwrap()
        .rows
        .first()
    {
        let series = library.series(study.id).unwrap();
        let entry = series[0].representative.clone().unwrap();
        library.thumbnail(entry.image, 0).unwrap();
        let report = library.incoming_dir().with_file_name("report.rtf");
        std::fs::write(&report, "report").unwrap();
        assert!(library.attach(study.id, &report, "report.rtf").unwrap());
        library.delete_studies(&[study.id]).unwrap();
    }
}

/// Runs in a process of its own and is killed at the step given.
#[test]
#[ignore = "started by killed_at_every_step"]
fn child() {
    let Ok(root) = std::env::var("VIEWER_CRASH_ROOT") else {
        return;
    };
    let at: u32 = std::env::var("VIEWER_CRASH_STEP").unwrap().parse().unwrap();
    let fs = Steps(AtomicU32::new(0), move |n| {
        if n == at {
            std::process::abort();
        }
    });
    work(Path::new(&root), Box::new(fs));
}

#[test]
fn killed_at_every_step() {
    let mut deleted = false;
    let mut step = 0;
    loop {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("library");
        fill_incoming(&root);
        let status = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "tests::crash::child", "--ignored"])
            .env("VIEWER_CRASH_ROOT", &root)
            .env("VIEWER_CRASH_STEP", step.to_string())
            .output()
            .unwrap()
            .status;
        let library = Library::open(&root).unwrap();
        assert_consistent(&library);
        // Each file is still incoming, or in the library, or was deleted
        // with the study.
        let rows = library.studies(&StudyQuery::default()).unwrap().rows;
        let recorded = rows.first().map_or(0, |r| r.image_count);
        let waiting = files_in(&library.incoming_dir());
        let good = waiting.iter().filter(|p| !p.ends_with("bad.dcm")).count() as u32;
        let bad = waiting.len() as u32 - good;
        deleted |= recorded == 0 && good == 0;
        if !deleted {
            // One file can be both: recorded, but not yet removed.
            assert!(
                (GOOD..=GOOD + 1).contains(&(recorded + good)),
                "step {step}"
            );
        } else {
            assert_eq!((recorded, good), (0, 0), "step {step}");
            assert!(files_in(&root.join("thumbs")).is_empty(), "step {step}");
        }
        assert_eq!(
            library.quarantined().unwrap().len() as u32 + bad,
            1,
            "step {step}"
        );
        // Repeating it completes the work.
        for path in waiting {
            library.import_received(&path).unwrap();
        }
        if !deleted {
            assert_eq!(
                library.studies(&StudyQuery::default()).unwrap().rows[0].image_count,
                GOOD
            );
        }
        assert_eq!(library.quarantined().unwrap().len(), 1);
        assert!(files_in(&library.incoming_dir()).is_empty());
        assert_consistent(&library);
        if status.success() {
            break;
        }
        step += 1;
    }
    println!("killed at {step} steps");
    assert!(deleted && step > 50);
}

/// A disk with room for a number of bytes. Records every removal.
struct SmallDisk {
    left: AtomicU64,
    removed: AtomicU32,
}

impl FileSystem for Arc<SmallDisk> {
    fn begin_copy(&self, from: &Path, to: &Path) -> io::Result<(u64, Vec<u8>)> {
        let size = from.metadata()?.len();
        let take = |left: u64| left.checked_sub(size);
        if self
            .left
            .try_update(Ordering::SeqCst, Ordering::SeqCst, take)
            .is_err()
        {
            std::fs::write(to, "part")?;
            return Err(io::ErrorKind::StorageFull.into());
        }
        RealFs.begin_copy(from, to)
    }
    fn settle(&self, files: &[PathBuf]) -> io::Result<()> {
        RealFs.settle(files)
    }
    fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        RealFs.rename(from, to)
    }
    fn remove(&self, path: &Path) -> io::Result<()> {
        if self.left.load(Ordering::SeqCst) == 0 || !path.exists() {
            return RealFs.remove(path);
        }
        self.removed.fetch_add(1, Ordering::SeqCst);
        RealFs.remove(path)
    }
    fn create_dir(&self, path: &Path) -> io::Result<()> {
        RealFs.create_dir(path)
    }
    fn sync_dir(&self, path: &Path) -> io::Result<()> {
        RealFs.sync_dir(path)
    }
    fn available_space(&self, _: &Path) -> io::Result<u64> {
        // Free space is not always known; the copy itself has to notice.
        Err(io::ErrorKind::Unsupported.into())
    }
}

#[test]
fn a_full_disk_stops_the_watch_and_loses_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("library");
    let size = Dicom::new(1, 1, 1).bytes().len() as u64;
    let disk = Arc::new(SmallDisk {
        left: AtomicU64::new(size * 10 + size / 2),
        removed: AtomicU32::new(0),
    });
    let library = Library::open_with(&root, Box::new(Arc::clone(&disk))).unwrap();
    for i in 1..=40 {
        Dicom::new(1, 1, i).write(&library.incoming_dir().join(format!("{i}.dcm")));
    }
    let options = WatchOptions {
        interval: Duration::from_millis(10),
        settle: Duration::ZERO,
        ..Default::default()
    };
    // Ends by itself.
    let summary = library
        .watch_incoming(options.clone())
        .unwrap()
        .wait()
        .unwrap();
    assert_eq!(summary.stopped, Some(StopReason::DiskFull));
    assert_eq!(
        library.studies(&StudyQuery::default()).unwrap().rows[0].image_count,
        10
    );
    // Whatever is not recorded is still there, and so is every recorded one
    // that was not removed before the disk was full.
    let left = files_in(&library.incoming_dir()).len() as u32;
    assert!((30..=40).contains(&left));
    assert_eq!(left, 40 - disk.removed.load(Ordering::SeqCst));
    let one = library.incoming_dir().join("40.dcm");
    let single = library.import_received(&one);
    assert!(matches!(single, Err(Error::DiskFull)) && one.exists());

    // With room again it goes on where it stopped.
    disk.left.store(u64::MAX, Ordering::SeqCst);
    let job = library.watch_incoming(options).unwrap();
    while !files_in(&library.incoming_dir()).is_empty() {
        std::thread::sleep(Duration::from_millis(10));
    }
    job.cancel();
    job.wait();
    assert_eq!(
        library.studies(&StudyQuery::default()).unwrap().rows[0].image_count,
        40
    );
    assert_consistent(&library);
}

#[test]
fn free_space_is_kept() {
    let t = Setup::new();
    t.add("1", &Dicom::new(1, 1, 1));
    let options = ImportOptions {
        min_free_bytes: u64::MAX,
        ..Default::default()
    };
    let job = t.library.import(vec![t.source()], options.clone()).unwrap();
    assert_eq!(job.wait().unwrap().stopped, Some(StopReason::DiskFull));
    // Indexing needs no room.
    let options = ImportOptions {
        mode: ImportMode::Index,
        ..options
    };
    let job = t.library.import(vec![t.source()], options).unwrap();
    assert_eq!(job.wait().unwrap().imported, 1);
}

/// The watch finishes while the network receiver works on the same file: its
/// claim ends before it has written to the database and removed the file.
#[test]
fn a_file_that_the_watch_removes_meanwhile_is_taken() {
    struct Race {
        before: bool,
    }
    impl FileSystem for Race {
        fn begin_copy(&self, from: &Path, to: &Path) -> io::Result<(u64, Vec<u8>)> {
            if self.before {
                std::fs::remove_file(from)?;
            }
            let done = RealFs.begin_copy(from, to)?;
            std::fs::remove_file(from)?;
            Ok(done)
        }
        fn settle(&self, files: &[PathBuf]) -> io::Result<()> {
            RealFs.settle(files)
        }
        fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
            RealFs.rename(from, to)
        }
        fn remove(&self, path: &Path) -> io::Result<()> {
            RealFs.remove(path)
        }
        fn create_dir(&self, path: &Path) -> io::Result<()> {
            RealFs.create_dir(path)
        }
        fn sync_dir(&self, path: &Path) -> io::Result<()> {
            RealFs.sync_dir(path)
        }
        fn available_space(&self, path: &Path) -> io::Result<u64> {
            RealFs.available_space(path)
        }
    }
    for before in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let library =
            Library::open_with(&dir.path().join("library"), Box::new(Race { before })).unwrap();
        let path = library.incoming_dir().join("1.dcm");
        Dicom::new(1, 1, 1).write(&path);
        let received = library.import_received(&path);
        assert_eq!(received.unwrap(), Received::AlreadyTaken, "{before}");
        assert_consistent(&library);
    }
}

#[test]
fn a_full_database_stops_the_import() {
    let t = Setup::new();
    for i in 1..=50 {
        let long = "x".repeat(2000);
        t.add(
            &i.to_string(),
            &Dicom::new(i, 1, 1).set(0x0008, 0x1030, "LO", &long),
        );
    }
    t.library.limit_database_pages(40);
    let summary = t.import();
    assert_eq!(summary.stopped, Some(StopReason::DiskFull));
    t.library.limit_database_pages(1 << 30);
    let rest = t.import();
    assert_eq!((rest.imported + rest.duplicates, rest.stopped), (50, None));
    assert_consistent(&t.library);
}

#[test]
fn files_open_elsewhere_are_removed_later() {
    struct Busy(Arc<AtomicU32>);
    impl FileSystem for Busy {
        fn begin_copy(&self, from: &Path, to: &Path) -> io::Result<(u64, Vec<u8>)> {
            RealFs.begin_copy(from, to)
        }
        fn settle(&self, files: &[PathBuf]) -> io::Result<()> {
            RealFs.settle(files)
        }
        fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
            RealFs.rename(from, to)
        }
        fn remove(&self, path: &Path) -> io::Result<()> {
            if self.0.load(Ordering::SeqCst) > 0 {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            RealFs.remove(path)
        }
        fn create_dir(&self, path: &Path) -> io::Result<()> {
            RealFs.create_dir(path)
        }
        fn sync_dir(&self, path: &Path) -> io::Result<()> {
            RealFs.sync_dir(path)
        }
        fn available_space(&self, path: &Path) -> io::Result<u64> {
            RealFs.available_space(path)
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let busy = Arc::new(AtomicU32::new(0));
    let library = Library::open_with(
        &dir.path().join("library"),
        Box::new(Busy(Arc::clone(&busy))),
    )
    .unwrap();
    let source = dir.path().join("1.dcm");
    Dicom::new(1, 1, 1).write(&source);
    let done = import(&library, source.clone(), ImportMode::Copy);
    busy.store(1, Ordering::SeqCst);
    let report = library.delete_studies(&done.studies).unwrap();
    assert_eq!((report.files_removed, report.files_pending), (0, 1));
    // Importing it again makes a new copy next to the one that is stuck.
    assert_eq!(import(&library, source, ImportMode::Copy).imported, 1);
    busy.store(0, Ordering::SeqCst);
    drop(library);
    assert_consistent(&Library::open(dir.path().join("library")).unwrap());
}
