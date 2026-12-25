//! A database that is older than the files: a log that is gone, cut off or damaged.

use std::collections::BTreeMap;
use std::process::{Child, Command};
use std::sync::atomic::{AtomicU32, Ordering};

use super::crash::Steps;
use super::*;
use crate::fs::RealFs;

const WAL: &str = "library.sqlite-wal";

/// As a program that is killed leaves it: nothing is closed.
pub(super) fn copy_open(library: &Library, to: &Path) {
    copy(library.root(), to);
}

fn copy(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in from.read_dir().unwrap().flatten() {
        let to = to.join(entry.file_name());
        if entry.path().is_dir() {
            copy(&entry.path(), &to);
        } else {
            std::fs::copy(entry.path(), to).unwrap();
        }
    }
}

/// All that holds data. Not the notes of SQLite about readers, and what is made to look at.
fn contents(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let files = files_in(root).into_iter();
    let files = files.map(|f| f.strip_prefix(root).unwrap().to_owned());
    let files = files.filter(|f| {
        let name = f.to_str().unwrap();
        !name.starts_with("tmp") && !name.ends_with("-shm") && name != "library.lock"
    });
    let read = |f: PathBuf| (f.clone(), std::fs::read(root.join(f)).unwrap());
    // One that is empty is the same as none.
    files.map(read).filter(|f| !f.1.is_empty()).collect()
}

fn uids(library: &Library) -> Vec<String> {
    let mut out = Vec::new();
    for study in library.studies(&StudyQuery::default()).unwrap().rows {
        for file in library.study_files(study.id).unwrap() {
            out.push(crate::parse::parse(&file.path).unwrap().sop_uid);
        }
    }
    out.sort();
    out
}

pub(super) fn rebuild(root: &Path) -> Rebuilt {
    Library::rebuild(root, Duration::ZERO, |_, _| ()).unwrap()
}

/// Opening it says so, and changes nothing.
fn assert_lost(root: &Path) -> Loss {
    let before = contents(root);
    let library = Library::open(root).unwrap();
    let loss = library.loss().expect("noticed");
    let source = root.join("incoming/new.dcm");
    Dicom::new(9, 1, 1).write(&source);
    let refused = library.import_received(&source);
    assert!(matches!(refused, Err(Error::ReadOnly)));
    let refused = library.import(vec![source.clone()], ImportOptions::default());
    assert!(matches!(refused, Err(Error::ReadOnly)));
    assert!(library.watch_incoming(WatchOptions::default()).is_err());
    assert!(library.create_album("A").is_err());
    for study in library.studies(&StudyQuery::default()).unwrap().rows {
        assert!(library.delete_studies(&[study.id]).is_err());
        for series in library.series(study.id).unwrap() {
            let _ = library.series_thumbnail(series.id, &crate::thumbs::no_videos);
        }
    }
    for entry in library.quarantined().unwrap() {
        assert!(library.delete_quarantined(entry.id).is_err());
    }
    std::fs::remove_file(source).unwrap();
    drop(library);
    assert_eq!(contents(root), before);
    loss
}

/// Three studies with three images each. The second and third are only in the log.
struct Killed {
    t: Setup,
    root: PathBuf,
}

fn killed() -> Killed {
    let t = Setup::new();
    let add = |study| {
        for i in 1..=3 {
            t.add(&format!("{study}/{i}"), &Dicom::new(study, 1, i));
        }
    };
    add(1);
    t.import();
    let id = t.only_study().id;
    t.library.set_study_comment(id, "old").unwrap();
    t.library.checkpoint();
    add(2);
    add(3);
    // So that the numbers of the files do not tell.
    for study in ["2", "3"] {
        for i in 1..=3 {
            let path = t.library.incoming_dir().join("x.dcm");
            std::fs::copy(t.source().join(study).join(i.to_string()), &path).unwrap();
            t.library.import_received(&path).unwrap();
        }
    }
    t.library.set_study_comment(id, "new").unwrap();
    let root = t.dir.path().join("killed");
    copy_open(&t.library, &root);
    Killed { t, root }
}

#[test]
fn a_normal_end_leaves_no_log() {
    let t = Setup::new();
    t.add("1", &Dicom::new(1, 1, 1));
    t.import();
    let id = t.only_study().id;
    let clone = t.library.clone();
    t.library.set_study_comment(id, "x").unwrap();
    let root = t.library.root().to_owned();
    drop((t.library, clone));
    assert!(!root.join(WAL).exists());
    // The main file alone has everything.
    let other = t.dir.path().join("other");
    copy(&root, &other);
    let library = Library::open(&other).unwrap();
    assert_eq!(library.loss(), None);
    let study = library
        .studies(&StudyQuery::default())
        .unwrap()
        .rows
        .remove(0);
    assert_eq!((study.comment.as_str(), study.image_count), ("x", 1));
}

#[test]
fn an_import_does_not_stay_in_the_log() {
    let t = Setup::new();
    t.add("1", &Dicom::new(1, 1, 1));
    t.import();
    let root = t.dir.path().join("killed");
    copy_open(&t.library, &root);
    std::fs::remove_file(root.join(WAL)).unwrap();
    let library = Library::open(&root).unwrap();
    // The sweep after the import may be missing.
    if library.loss().is_none() {
        assert_eq!(uids(&library).len(), 1);
    }
    drop(library);
    rebuild(&root);
    assert_eq!(uids(&Library::open(&root).unwrap()), uids(&t.library));
}

#[test]
fn a_log_is_read_after_a_kill() {
    let k = killed();
    let library = Library::open(&k.root).unwrap();
    assert_eq!(library.loss(), None);
    assert_eq!(uids(&library), uids(&k.t.library));
    assert_consistent(&library);
}

/// The log is removed, cut off, and damaged at the beginning, in the middle and at the end.
#[test]
fn a_damaged_log_is_noticed_and_all_files_come_back() {
    let k = killed();
    let wal = std::fs::read(k.root.join(WAL)).unwrap();
    let all = uids(&k.t.library);
    let damage = |at: usize| {
        let mut wal = wal.clone();
        wal[at..at + 8].fill(0xff);
        Some(wal)
    };
    let cases = [
        None,
        Some(Vec::new()),
        Some(wal[..wal.len() / 2].to_vec()),
        Some(wal[..wal.len() - 1].to_vec()),
        damage(16),
        damage(wal.len() / 2),
        damage(wal.len() - 100),
    ];
    for (n, wal) in cases.into_iter().enumerate() {
        let root = k.t.dir.path().join(format!("case-{n}"));
        copy(&k.root, &root);
        match wal {
            None => std::fs::remove_file(root.join(WAL)).unwrap(),
            Some(wal) => std::fs::write(root.join(WAL), wal).unwrap(),
        }
        let files = contents(&root);
        let loss = assert_lost(&root);
        assert!(
            !loss.damaged && loss.images < 10 && loss.files == 9,
            "{loss:?}"
        );
        // Put back, everything is as before.
        let back = k.t.dir.path().join(format!("back-{n}"));
        copy(&root, &back);
        std::fs::copy(k.root.join(WAL), back.join(WAL)).unwrap();
        let library = Library::open(&back).unwrap();
        assert_eq!((library.loss(), uids(&library)), (None, all.clone()));
        drop(library);

        let done = rebuild(&root);
        assert_eq!(u64::from(done.images) + loss.images, 9, "{done:?}");
        assert_eq!((done.missing, done.unreadable, done.spare), (0, 0, 0));
        // Images are where they were, and the old database is kept.
        for (name, bytes) in files {
            let text = name.to_str().unwrap();
            let at = if text.starts_with("library.sqlite") {
                done.kept.join(&name)
            } else if text == "library.state" {
                continue;
            } else {
                root.join(&name)
            };
            assert!(std::fs::read(&at).unwrap() == bytes, "{n}: {text}");
        }
        let library = Library::open(&root).unwrap();
        assert_eq!((library.loss(), uids(&library)), (None, all.clone()));
        assert_consistent(&library);
        let rows = library.studies(&StudyQuery::default()).unwrap().rows;
        assert!(
            rows.iter()
                .any(|r| ["old", "new"].contains(&r.comment.as_str()))
        );
        // No number is used again.
        let before = k.t.library.studies(&StudyQuery::default()).unwrap().rows;
        let highest = before.iter().map(|r| r.id).max();
        import(&library, k.t.source(), ImportMode::Copy);
        let new = k.t.dir.path().join("new.dcm");
        Dicom::new(8, 1, 1).write(&new);
        let added = import(&library, new, ImportMode::Copy);
        assert!(added.studies.first() > highest.as_ref());
        assert_eq!(uids(&library).len(), 10);
        assert_consistent(&library);
    }
}

/// Before the version that counts changes, only the numbers of the files tell.
#[test]
fn without_the_record_the_files_tell() {
    let k = killed();
    let bare = |name: &str| {
        let root = k.t.dir.path().join(name);
        copy(&k.root, &root);
        std::fs::remove_file(root.join("library.state")).unwrap();
        for part in crate::health::PARTS {
            let _ = std::fs::remove_file(root.join(part));
        }
        root
    };
    let all = uids(&k.t.library);
    let gone = bare("gone");
    // What the first version left after a normal end: a database without tables.
    let empty = bare("empty");
    let db = rusqlite::Connection::open(empty.join("library.sqlite")).unwrap();
    db.pragma_update(None, "journal_mode", "WAL").unwrap();
    drop(db);
    let zero = bare("zero");
    std::fs::write(zero.join("library.sqlite"), "").unwrap();
    std::fs::copy(k.root.join(WAL), zero.join(WAL)).unwrap();
    let garbage = bare("garbage");
    std::fs::write(garbage.join("library.sqlite"), vec![7; 9000]).unwrap();
    for root in [gone, empty, zero, garbage] {
        let loss = assert_lost(&root);
        assert_eq!((loss.images, loss.files), (0, 9));
        assert_eq!(loss.damaged, root.ends_with("garbage"));
        assert_eq!(rebuild(&root).images, 9);
        let library = Library::open(&root).unwrap();
        assert_eq!((library.loss(), uids(&library)), (None, all.clone()));
        assert_consistent(&library);
    }
}

#[test]
fn a_new_library_is_complete() {
    let t = Setup::new();
    let root = t.dir.path().join("killed");
    copy_open(&t.library, &root);
    let _ = std::fs::remove_file(root.join(WAL));
    assert_eq!(Library::open(&root).unwrap().loss(), None);
    assert_eq!(t.library.loss(), None);
}

/// Everything else that a folder can hold.
#[test]
fn conflicts_quarantine_and_leftovers() {
    let t = Setup::new();
    let receive = |file: &Dicom| {
        let path = t.library.incoming_dir().join("x.dcm");
        file.write(&path);
        t.library.import_received(&path).unwrap()
    };
    t.library.checkpoint();
    receive(&Dicom::new(1, 1, 1));
    let other = Dicom::new(1, 1, 1).set(0x0008, 0x1030, "LO", "other");
    assert!(matches!(receive(&other), Received::Conflict { .. }));
    receive(&Dicom::new(1, 1, 2));
    let bad = t.library.incoming_dir().join("bad.dcm");
    std::fs::write(&bad, "bad").unwrap();
    t.library.import_received(&bad).unwrap();
    let one = t.only_study().id;
    let report = t.dir.path().join("report");
    std::fs::write(&report, "report").unwrap();
    assert!(t.library.attach(one, &report, "report.rtf").unwrap());
    // Deleted, which the old database does not know.
    receive(&Dicom::new(2, 1, 1));
    let root = t.dir.path().join("killed");
    copy_open(&t.library, &root);
    let two = t.library.studies(&StudyQuery::default()).unwrap().rows;
    let two = two.iter().find(|r| r.image_count == 1).unwrap().id;
    let two = t.library.study_files(two).unwrap()[0].path.clone();
    std::fs::remove_file(root.join(two.strip_prefix(t.library.root()).unwrap())).unwrap();
    // Not readable, and one that is there twice.
    let folder = root.join("files/0000");
    let first = files_in(&folder)[0].clone();
    std::fs::write(folder.join("00000000f0.dcm"), "bad").unwrap();
    std::fs::copy(first, folder.join("00000000f1.dcm")).unwrap();
    let kept = contents(&root.join("files"));

    // From the numbers alone, with a database that still knows all, and one that knows
    // nothing.
    let bare = t.dir.path().join("bare");
    copy(&root, &bare);
    for part in crate::health::PARTS {
        let _ = std::fs::remove_file(bare.join(part));
    }
    for (root, missing, images) in [(root, 1, 0), (bare, 0, 2)] {
        assert_lost(&root);
        let done = rebuild(&root);
        assert_eq!((done.unreadable, done.spare), (1, 1));
        assert_eq!((done.missing, done.images), (missing, images));
        assert_eq!(done.conflicts, u32::from(images > 0));
        assert_eq!(done.attachments, u32::from(images > 0));
        let library = Library::open(&root).unwrap();
        assert_eq!(library.loss(), None);
        assert_eq!(uids(&library).len(), 2);
        assert_eq!(library.conflicts().unwrap().len(), 1);
        assert!(library.conflicts().unwrap()[0].path.exists());
        assert_eq!(library.quarantined().unwrap().len(), 1);
        assert_eq!(contents(&root.join("files")), kept);
        assert_eq!(files_in(&root.join("attachments")).len(), 1);
        // And after closing and opening again.
        drop(library);
        let library = Library::open(&root).unwrap();
        assert_eq!((library.loss(), uids(&library).len()), (None, 2));
        assert_eq!(files_in(&root.join("attachments")).len(), 1);
        assert_eq!(contents(&root.join("files")), kept);
    }
}

/// Runs in a process of its own and is killed at the step given.
#[test]
#[ignore = "started by a_rebuild_can_be_cut_off"]
fn rebuild_child() {
    let Ok(root) = std::env::var("VIEWER_CRASH_ROOT") else {
        return;
    };
    let at: u32 = std::env::var("VIEWER_CRASH_STEP").unwrap().parse().unwrap();
    let steps = Steps(AtomicU32::new(0), move |n| {
        if n == at {
            std::process::abort();
        }
    });
    Library::rebuild_with(Path::new(&root), &steps, Duration::ZERO, &mut |_, _| ()).unwrap();
}

fn child(name: &str, root: &Path, step: u32) -> Command {
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .args(["--exact", &format!("tests::lost::{name}"), "--ignored"])
        .env("VIEWER_CRASH_ROOT", root)
        .env("VIEWER_CRASH_STEP", step.to_string());
    command
}

#[test]
fn a_rebuild_can_be_cut_off() {
    let k = killed();
    let all = uids(&k.t.library);
    let mut step = 0;
    loop {
        let root = k.t.dir.path().join(format!("step-{step}"));
        copy(&k.root, &root);
        let wal = std::fs::read(root.join(WAL)).unwrap();
        std::fs::write(root.join(WAL), &wal[..wal.len() / 2]).unwrap();
        let files = contents(&root.join("files"));
        let old = std::fs::read(root.join("library.sqlite")).unwrap();
        let done = child("rebuild_child", &root, step)
            .output()
            .unwrap()
            .status
            .success();
        // Either still lost, or already well.
        let library = Library::open(&root).unwrap();
        let lost = library.loss().is_some();
        drop(library);
        if lost {
            rebuild(&root);
        }
        let library = Library::open(&root).unwrap();
        assert_eq!(
            (library.loss(), uids(&library)),
            (None, all.clone()),
            "{step}"
        );
        assert_consistent(&library);
        assert_eq!(contents(&root.join("files")), files);
        let kept = files_in(&root.join("replaced"));
        assert!(
            kept.iter().any(|f| std::fs::read(f).unwrap() == old),
            "{step}"
        );
        let logs = kept.iter().filter(|f| f.ends_with(WAL));
        assert!(
            logs.into_iter()
                .any(|f| std::fs::read(f).unwrap().len() == wal.len() / 2)
        );
        if done {
            break;
        }
        step += 1;
    }
    assert!(step > 10);
}

/// Imports what is in the incoming folder until it is killed.
#[test]
#[ignore = "started by killed_during_an_import"]
fn import_child() {
    let Ok(root) = std::env::var("VIEWER_CRASH_ROOT") else {
        return;
    };
    let library = Library::open_with(Path::new(&root), Box::new(RealFs)).unwrap();
    let options = WatchOptions {
        settle: Duration::ZERO,
        ..Default::default()
    };
    let _job = library.watch_incoming(options).unwrap();
    std::thread::sleep(Duration::from_secs(60));
}

struct KillOnDrop(Child);

impl Drop for KillOnDrop {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Taken from the incoming folder, so that a file is nowhere else.
#[test]
fn killed_during_an_import() {
    const ALL: u32 = 400;
    static LOST: AtomicU32 = AtomicU32::new(0);
    for part in [1, 100, 250] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("library");
        for i in 1..=ALL {
            Dicom::new(i % 7, 1, i).write(&root.join(format!("incoming/{i}.dcm")));
        }
        let program = KillOnDrop(child("import_child", &root, 0).spawn().unwrap());
        let started = Instant::now();
        while files_in(&root.join("files")).len() < part {
            assert!(started.elapsed() < Duration::from_secs(60));
            std::thread::sleep(Duration::from_millis(1));
        }
        drop(program);
        let waiting = |root: &Path| files_in(&root.join("incoming")).len();
        // Some can be both: recorded, and not yet removed.
        let assert_all = |root: &Path| {
            let library = Library::open(root).unwrap();
            assert_eq!(library.loss(), None);
            assert!(uids(&library).len() + waiting(root) >= ALL as usize);
            assert_consistent(&library);
            for path in files_in(&library.incoming_dir()) {
                library.import_received(&path).unwrap();
            }
            assert_eq!(uids(&library).len(), ALL as usize);
            assert_consistent(&library);
        };
        // The same, and the log is lost as well.
        let without = dir.path().join("without");
        copy(&root, &without);
        assert_all(&root);
        let _ = std::fs::remove_file(without.join(WAL));
        if Library::open(&without).unwrap().loss().is_some() {
            LOST.fetch_add(1, Ordering::Relaxed);
            rebuild(&without);
        }
        assert_all(&without);
    }
    assert!(LOST.load(Ordering::Relaxed) > 0);
}
