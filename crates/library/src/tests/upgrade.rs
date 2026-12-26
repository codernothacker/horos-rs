//! The copy of the database of an older version, before it is upgraded.

use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU32};

use super::backups::Full;
use super::conflicts::version_1;
use super::crash::Steps;
use super::taken_over::{version, version_2};
use super::*;
use crate::backup::before_upgrades;
use crate::schema::{MIGRATIONS, migrate_with};

const NOW: i64 = MIGRATIONS.len() as i64;

/// The only copy there is. It is complete, and the program that made it can go on with it.
fn copy_of(root: &Path, from: i64) -> PathBuf {
    let copies = before_upgrades(root);
    assert_eq!(copies.len(), 1, "{copies:?}");
    let (named, copy) = copies[0].clone();
    assert_eq!(named, from);
    let work = root.join("tmp/of-the-test.sqlite");
    let _ = std::fs::remove_file(&work);
    std::fs::copy(&copy, &work).unwrap();
    let mut db = rusqlite::Connection::open(&work).unwrap();
    migrate_with(&mut db, &MIGRATIONS[..from as usize]).unwrap();
    let ask = |sql: &str| db.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap();
    assert_eq!(ask("SELECT user_version FROM pragma_user_version"), from);
    let sql = "SELECT count(*) FROM study WHERE comment = 'old comment'";
    assert_eq!(ask(sql), 2);
    drop(db);
    std::fs::remove_file(work).unwrap();
    copy
}

fn old(folder: &Path, from: i64) -> PathBuf {
    if from == 1 {
        let outside = folder.join("outside.dcm");
        Dicom::new(2, 1, 1).write(&outside);
        version_1(folder, &outside.canonicalize().unwrap())
    } else {
        let root = version_2(folder);
        let mut db = rusqlite::Connection::open(root.join("library.sqlite")).unwrap();
        migrate_with(&mut db, &MIGRATIONS[..from as usize]).unwrap();
        root
    }
}

/// The oldest, one between, and the one that was released last.
const OLD: [i64; 3] = [1, 2, NOW - 1];

fn comments(library: &Library) -> Vec<String> {
    let rows = library.studies(&StudyQuery::default()).unwrap().rows;
    rows.into_iter().map(|r| r.comment).collect()
}

#[test]
fn an_older_database_is_copied_first() {
    for from in OLD {
        let dir = tempfile::tempdir().unwrap();
        let root = old(dir.path(), from);
        // One of an upgrade before this one.
        std::fs::create_dir(root.join("backups")).unwrap();
        let former = root.join("backups/version-0-5.sqlite");
        std::fs::write(&former, "").unwrap();

        let library = Library::open(&root).unwrap();
        let done = library.upgraded().unwrap().clone();
        assert_eq!((done.from, done.to), (from, NOW));
        assert_eq!(version(&root), NOW);
        assert!(!former.exists());
        let copy = done.copy.unwrap();
        assert!(copy.is_absolute());
        assert_eq!(copy.file_name(), copy_of(&root, from).file_name());

        // The usual copies come and go, and this one stays.
        let id = library.studies(&StudyQuery::default()).unwrap().rows[0].id;
        for n in 0..6 {
            library.set_study_comment(id, &n.to_string()).unwrap();
            let made = library.back_up(Duration::ZERO, &AtomicBool::new(false));
            assert_eq!(made.unwrap(), BackedUp::Made);
            for (time, path) in crate::backup::list(&root) {
                let to = path.with_file_name(format!("library-{}.sqlite", time - 86_400));
                std::fs::rename(path, to).unwrap();
            }
        }
        copy_of(&root, from);
        drop(library);
        let library = Library::open(&root).unwrap();
        assert!(library.upgraded().is_none());
        copy_of(&root, from);
    }
    // A new one has nothing to copy.
    let t = Setup::new();
    assert!(t.library.upgraded().is_none());
    assert!(before_upgrades(t.library.root()).is_empty());
}

#[test]
fn without_room_nothing_is_upgraded_until_the_user_wants_it() {
    for from in OLD {
        let dir = tempfile::tempdir().unwrap();
        let root = old(dir.path(), from);
        for _ in 0..2 {
            let refused = Library::open_with(&root, Box::new(Full)).err().unwrap();
            assert!(matches!(refused, Error::NoRoomForCopy { needed, free } if needed > free));
            assert!(refused.to_string().contains("1024 MB free"), "{refused}");
            assert_eq!(version(&root), from);
            assert!(before_upgrades(&root).is_empty());
        }
        let library = Library::open_without_copy(&root, Duration::ZERO).unwrap();
        assert_eq!(library.upgraded().unwrap().copy, None);
        assert_eq!(comments(&library), ["old comment", "old comment"]);
        assert_eq!(version(&root), NOW);
    }
}

#[test]
fn a_copy_that_fails_stops_the_upgrade() {
    let dir = tempfile::tempdir().unwrap();
    let root = version_2(dir.path());
    // Where the folder should be.
    std::fs::write(root.join("backups"), "").unwrap();
    let refused = Library::open(&root).err().unwrap();
    assert!(matches!(refused, Error::NoCopy(_)));
    let text = refused.to_string();
    assert!(!text.contains(&*root.to_string_lossy()), "{text}");
    assert_eq!(version(&root), 2);
    std::fs::remove_file(root.join("backups")).unwrap();
    assert!(Library::open(&root).unwrap().upgraded().is_some());
    copy_of(&root, 2);
}

/// Runs in a process of its own and is killed at the step given.
#[test]
#[ignore = "started by killed_while_opening"]
fn opening_child() {
    let Ok(root) = std::env::var("VIEWER_OPENING_ROOT") else {
        return;
    };
    let at = std::env::var("VIEWER_OPENING_STEP").unwrap();
    let at: u32 = at.parse().unwrap();
    let fs = Steps(AtomicU32::new(0), move |n| {
        if n == at {
            std::process::abort();
        }
    });
    Library::open_with(Path::new(&root), Box::new(fs)).unwrap();
}

#[test]
fn killed_while_opening() {
    for from in [2, NOW - 1] {
        killed_while_upgrading(from);
    }
}

fn killed_while_upgrading(from: i64) {
    let (mut before, mut after) = (0, 0);
    for step in 0.. {
        let dir = tempfile::tempdir().unwrap();
        let root = old(dir.path(), from);
        let child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "tests::upgrade::opening_child", "--ignored"])
            .env("VIEWER_OPENING_ROOT", &root)
            .env("VIEWER_OPENING_STEP", step.to_string())
            .output();
        let ended = child.unwrap().status.success();
        match version(&root) {
            v if v == from => before += 1,
            NOW => {
                // Never without the copy.
                copy_of(&root, from);
                after += 1;
            }
            other => panic!("version {other}"),
        }
        let library = Library::open(&root).unwrap();
        copy_of(&root, from);
        assert_eq!(comments(&library), ["old comment", "old comment"]);
        assert_consistent(&library);
        if ended {
            break;
        }
    }
    println!("{before} times before the upgrade, {after} after it");
    assert!(before > 10 && after > 0);
}

/// What the version before knew: nobody is joined, and comments made of files leave alone what
/// is there, also an empty one that somebody may have made empty.
#[test]
fn persons_and_comments_after_the_upgrade() {
    let dir = tempfile::tempdir().unwrap();
    let root = old(dir.path(), NOW - 1);
    // With the keys that these studies have when they are imported.
    let new = Setup::new();
    for study in [1, 2] {
        let image = Dicom::new(study, 1, 1);
        image.write(&new.source().join(format!("{study}.dcm")));
    }
    assert_eq!(new.import().imported, 2);
    let from = new.library.root().join("library.sqlite");
    let db = rusqlite::Connection::open(root.join("library.sqlite")).unwrap();
    let sql = format!(
        "ATTACH '{}' AS new;
         UPDATE patient SET key = (SELECT key FROM new.patient n WHERE n.patient_id = 'ID' || patient.id);
         UPDATE study SET key = (SELECT n.key FROM new.study n JOIN new.patient p ON p.id = n.patient
             WHERE p.patient_id = 'ID' || study.id);
         UPDATE study SET comment = '' WHERE id = 2;",
        from.display()
    );
    db.execute_batch(&sql).unwrap();
    drop(db);
    let library = Library::open(&root).unwrap();
    assert_eq!(before_upgrades(&root).len(), 1);
    let rows = library.studies(&StudyQuery::default()).unwrap().rows;
    assert!(rows.iter().all(|r| r.other_spellings == 0));
    library.set_comment_rule(crate::CommentRule {
        fields: vec![(0x0018, 0x0015)],
        study: true,
        series: true,
    });
    let more = dir.path().join("more");
    std::fs::create_dir(&more).unwrap();
    for study in [1, 2] {
        let image = Dicom::new(study, 1, 2).set(0x0018, 0x0015, "CS", "HEAD");
        image.write(&more.join(format!("{study}.dcm")));
    }
    let done = super::import(&library, more, crate::ImportMode::Copy);
    assert_eq!(done.imported, 2);
    let mut now = comments(&library);
    now.sort();
    assert_eq!(now, ["", "old comment"]);
    drop(library);
    // The release before refuses it, and the copy is for that one.
    let mut db = rusqlite::Connection::open(root.join("library.sqlite")).unwrap();
    let refused = migrate_with(&mut db, &MIGRATIONS[..NOW as usize - 1]).unwrap_err();
    assert!(refused.to_string().contains("newer version"), "{refused}");
}
