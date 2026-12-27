//! Copies of the database, and what they bring back.

use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use super::crash::Steps;
use super::*;
use crate::backup::{check, list};
use crate::fs::{FileSystem, RealFs};
use crate::health;
use crate::inner::{IMAGES, stored_path};

static NO: AtomicBool = AtomicBool::new(false);

fn back_up(library: &Library) -> BackedUp {
    library.back_up(Duration::ZERO, &NO).unwrap()
}

/// Makes the newest copy older, as if it had been made then.
fn age(library: &Library, seconds: i64) -> UnixTime {
    let (time, path) = list(library.root()).remove(0);
    let time = time - seconds;
    let to = path.with_file_name(format!("library-{time}.sqlite"));
    std::fs::rename(path, to).unwrap();
    time
}

fn album_studies(library: &Library, album: AlbumId) -> Vec<StudyId> {
    let query = StudyQuery {
        album: Some(album),
        ..Default::default()
    };
    let rows = library.studies(&query).unwrap().rows;
    rows.into_iter().map(|r| r.id).collect()
}

/// A study with everything that no file tells.
fn marked() -> (Setup, StudyId, AlbumId) {
    let t = Setup::new();
    t.add("1", &Dicom::new(1, 1, 1));
    t.import();
    let id = t.only_study().id;
    let library = &t.library;
    library.set_study_comment(id, "comment").unwrap();
    library.set_status(id, StudyStatus::Reviewed).unwrap();
    let album = library.create_album("Album").unwrap();
    library.add_to_album(album, &[id]).unwrap();
    let series = library.series(id).unwrap().remove(0);
    let image = series.representative.unwrap().image;
    library.set_key_image(image, 0, true).unwrap();
    let report = t.dir.path().join("report.rtf");
    std::fs::write(&report, "report").unwrap();
    assert!(library.attach(id, &report, "report.rtf").unwrap());
    (t, id, album)
}

/// The library as it is when the database is gone.
fn lose(library: Library, with: &str) -> PathBuf {
    let root = library.root().to_owned();
    drop(library);
    let _ = std::fs::remove_file(root.join("library.sqlite-wal"));
    std::fs::write(root.join("library.sqlite"), with).unwrap();
    root
}

#[test]
fn a_copy_is_only_made_when_there_is_something_new() {
    let (t, id, _) = marked();
    assert_eq!(back_up(&t.library), BackedUp::Made);
    let copies = list(t.library.root());
    assert_eq!(copies.len(), 1);
    // One file, that is complete.
    assert_eq!(files_in(&t.library.root().join("backups")).len(), 1);
    assert!(check(&copies[0].1).is_some());
    age(&t.library, 10);
    assert_eq!(back_up(&t.library), BackedUp::NotNeeded);
    // Of the day before.
    age(&t.library, 86_400);
    t.library.set_study_comment(id, "new").unwrap();
    let days = Duration::from_secs(2 * 86_400);
    assert_eq!(t.library.back_up(days, &NO).unwrap(), BackedUp::NotNeeded);
    let stop = AtomicBool::new(true);
    let stopped = t.library.back_up(Duration::ZERO, &stop).unwrap();
    assert_eq!(stopped, BackedUp::Cancelled);
    assert_eq!(list(t.library.root()).len(), 1);
    assert_consistent(&t.library);
    assert_eq!(back_up(&t.library), BackedUp::Made);
    assert_eq!(list(t.library.root()).len(), 2);
    assert_consistent(&t.library);
    // One for each day.
    age(&t.library, 1);
    t.library.set_study_comment(id, "newer").unwrap();
    assert_eq!(back_up(&t.library), BackedUp::Made);
    assert!(list(t.library.root()).len() <= 3);
}

#[test]
fn a_lost_database_comes_back_from_the_copy() {
    for with in ["", "This is no database, whatever its name says."] {
        let (t, id, album) = marked();
        assert_eq!(back_up(&t.library), BackedUp::Made);
        let time = age(&t.library, 100);
        // Later than the copy.
        t.add("2", &Dicom::new(2, 1, 1));
        t.import();
        t.library.set_study_comment(id, "later").unwrap();

        let root = lose(t.library, with);
        let library = Library::open(&root).unwrap();
        assert_eq!(library.loss().unwrap().backup, Some(time));
        // Nothing is copied from it, which would push out the good ones.
        assert_eq!(back_up(&library), BackedUp::NotNeeded);
        // Looking shows the copy.
        assert_eq!(album_studies(&library, album), [id]);
        drop(library);

        let done = Library::rebuild(&root, Duration::ZERO, |_, _| ()).unwrap();
        assert_eq!((done.backup, done.images), (Some(time), 1));
        assert_eq!((done.missing, done.attachments), (0, 0));
        let library = Library::open(&root).unwrap();
        assert_eq!(library.loss(), None);
        let rows = library.studies(&StudyQuery::default()).unwrap().rows;
        assert_eq!(rows.len(), 2);
        let study = rows.iter().find(|r| r.id == id).unwrap();
        assert_eq!(study.comment, "comment");
        assert_eq!(study.status, StudyStatus::Reviewed);
        assert_eq!(album_studies(&library, album), [id]);
        assert_eq!(library.attachments(id).unwrap().len(), 1);
        let keys: u32 = {
            let path = root.join("library.sqlite");
            let db = health::read_only(&path).unwrap();
            db.query_row("SELECT count(*) FROM key_image", [], |r| r.get(0))
                .unwrap()
        };
        assert_eq!(keys, 1);
        assert_consistent(&library);
        // The next copy is one of the new database.
        assert_eq!(back_up(&library), BackedUp::Made);
    }
}

/// An older one is used instead, also when the damage is not seen at once.
#[test]
fn a_damaged_copy_is_passed_over() {
    let (t, id, _) = marked();
    back_up(&t.library);
    let old = age(&t.library, 100_000);
    t.library.set_study_comment(id, "second").unwrap();
    back_up(&t.library);
    let path = list(t.library.root()).remove(0).1;
    let mut bytes = std::fs::read(&path).unwrap();
    let half = bytes.len() / 2;
    bytes[half..].fill(0xa5);
    std::fs::write(&path, bytes).unwrap();
    let root = lose(t.library, "");
    let done = Library::rebuild(&root, Duration::ZERO, |_, _| ()).unwrap();
    assert_eq!(done.backup, Some(old));
    let library = Library::open(&root).unwrap();
    let rows = library.studies(&StudyQuery::default()).unwrap().rows;
    assert_eq!(rows[0].comment, "comment");
}

/// What the database still has is not replaced by something older.
#[test]
fn an_older_copy_does_not_win() {
    let (t, id, _) = marked();
    back_up(&t.library);
    t.library.set_study_comment(id, "later").unwrap();
    let root = t.library.root().to_owned();
    // A file with a number that the database does not know.
    let file = stored_path(&root, IMAGES, FileId(0x7fff));
    drop(t.library);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    Dicom::new(3, 1, 1).write(&file);
    let library = Library::open(&root).unwrap();
    assert_eq!(library.loss().unwrap().backup, None);
    drop(library);
    let done = Library::rebuild(&root, Duration::ZERO, |_, _| ()).unwrap();
    assert_eq!(done.backup, None);
    let library = Library::open(&root).unwrap();
    let rows = library.studies(&StudyQuery::default()).unwrap().rows;
    assert!(rows.iter().any(|r| r.comment == "later"));
}

#[test]
fn others_write_meanwhile() {
    let (t, id, _) = marked();
    let stop = AtomicBool::new(false);
    std::thread::scope(|s| {
        s.spawn(|| {
            for n in 0.. {
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                let text = format!("{n}");
                t.library.set_study_comment(id, &text).unwrap();
            }
        });
        for _ in 0..10 {
            let made = back_up(&t.library);
            assert!(matches!(made, BackedUp::Made), "{made:?}");
            let copies = list(t.library.root());
            assert!(check(&copies[0].1).is_some());
            // So that the next one has another name.
            age(&t.library, 100_000);
        }
        stop.store(true, Ordering::Relaxed);
    });
    assert!(list(t.library.root()).len() <= 4);
    assert_consistent(&t.library);
}

pub struct Full;

impl FileSystem for Full {
    fn begin_copy(&self, from: &Path, to: &Path) -> std::io::Result<(u64, Vec<u8>)> {
        RealFs.begin_copy(from, to)
    }
    fn settle(&self, files: &[PathBuf]) -> std::io::Result<()> {
        RealFs.settle(files)
    }
    fn rename(&self, from: &Path, to: &Path) -> std::io::Result<()> {
        RealFs.rename(from, to)
    }
    fn remove(&self, path: &Path) -> std::io::Result<()> {
        RealFs.remove(path)
    }
    fn create_dir(&self, path: &Path) -> std::io::Result<()> {
        RealFs.create_dir(path)
    }
    fn sync_dir(&self, path: &Path) -> std::io::Result<()> {
        RealFs.sync_dir(path)
    }
    fn available_space(&self, _: &Path) -> std::io::Result<u64> {
        Ok(1 << 30)
    }
}

#[test]
fn none_when_space_is_short() {
    let dir = tempfile::tempdir().unwrap();
    let library = Library::open_with(dir.path(), Box::new(Full)).unwrap();
    library.create_album("A").unwrap();
    assert_eq!(back_up(&library), BackedUp::NoRoom);
    assert!(list(dir.path()).is_empty());
}

/// Runs in a process of its own and is killed at the step given.
#[test]
#[ignore = "started by killed_while_copying"]
fn backup_child() {
    let Ok(root) = std::env::var("VIEWER_BACKUP_ROOT") else {
        return;
    };
    let at: u32 = std::env::var("VIEWER_BACKUP_STEP")
        .unwrap()
        .parse()
        .unwrap();
    let on = std::sync::Arc::new(AtomicBool::new(false));
    let count = AtomicU32::new(0);
    let watched = on.clone();
    let fs = Steps(AtomicU32::new(0), move |_| {
        if watched.load(Ordering::Relaxed) && count.fetch_add(1, Ordering::Relaxed) == at {
            std::process::abort();
        }
    });
    let library = Library::open_with(Path::new(&root), Box::new(fs)).unwrap();
    on.store(true, Ordering::Relaxed);
    back_up(&library);
}

#[test]
fn killed_while_copying() {
    let (t, id, _) = marked();
    // Enough that old ones are removed too.
    for n in 0..4 {
        t.library.set_study_comment(id, &format!("{n}")).unwrap();
        back_up(&t.library);
        for (time, path) in list(t.library.root()).into_iter().rev() {
            let to = path.with_file_name(format!("library-{}.sqlite", time - 86_400));
            std::fs::rename(path, to).unwrap();
        }
    }
    t.library.set_study_comment(id, "last").unwrap();
    let root = t.library.root().to_owned();
    let before = list(&root);
    drop(t.library);
    let mut step = 0;
    loop {
        let status = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "tests::backups::backup_child", "--ignored"])
            .env("VIEWER_BACKUP_ROOT", &root)
            .env("VIEWER_BACKUP_STEP", step.to_string())
            .output()
            .unwrap()
            .status;
        let library = Library::open(&root).unwrap();
        assert_eq!(library.loss(), None);
        // Whatever is in the folder is complete.
        let copies = list(&root);
        assert!(copies.len() >= 3 && copies.iter().all(|c| check(&c.1).is_some()));
        assert_consistent(&library);
        if status.success() {
            break;
        }
        // As before, for the next step.
        for (_, path) in copies.iter().filter(|c| !before.contains(c)) {
            std::fs::remove_file(path).unwrap();
        }
        step += 1;
    }
    assert!(step >= 5, "{step}");
}
