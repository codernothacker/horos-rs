//! Opening databases: in use, damaged, of other versions, and hostile.

mod common;

use std::path::Path;
use std::sync::atomic::AtomicBool;

use common::*;
use viewer_library::Library;
use viewer_migrate::*;

const CLOSED: OpenOptions = OpenOptions {
    horos_is_closed: true,
    data_folder: None,
};

fn open(folder: &Path, options: &OpenOptions) -> Result<Source> {
    let work = tempfile::tempdir().unwrap();
    let source = Source::open(folder, work.path(), options);
    assert_eq!(
        work.path().read_dir().unwrap().count(),
        0,
        "a copy was left"
    );
    source
}

/// Copies a folder while the database in it is open.
fn copy(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in from.read_dir().unwrap() {
        let path = entry.unwrap().path();
        let target = to.join(path.file_name().unwrap());
        match path.is_dir() {
            true => copy(&path, &target),
            false => drop(std::fs::copy(&path, &target).unwrap()),
        }
    }
}

#[test]
fn a_leftover_wal_is_read_and_not_touched() {
    let mac = Mac::complete();
    let db = mac.db();
    let sql = |text| db.execute_batch(text).unwrap();
    sql("PRAGMA journal_mode = WAL; PRAGMA wal_autocheckpoint = 0;");
    sql("UPDATE ZSTUDY SET ZCOMMENT = 'only in the wal' WHERE Z_PK = 3");
    let folder = mac.temp.path().join("copied/Horos Data");
    copy(&mac.folder(), &folder);
    for shm in [true, false] {
        if !shm {
            std::fs::remove_file(folder.join("Database.sql-shm")).unwrap();
        }
        let before = tree(&folder);
        let refused = open(&folder, &OpenOptions::default()).unwrap_err();
        assert!(matches!(refused, Error::MayBeInUse(s) if s == [UseSign::OpenJournal]));
        let source = open(&folder, &CLOSED).unwrap();
        assert!(tree(&folder) == before);
        let library = mac.library();
        let no = AtomicBool::new(false);
        let report = migrate(&source, &library, &Default::default(), &no, &mut |_| {}).unwrap();
        assert!(tree(&folder) == before);
        assert_eq!(report.study_comments.found, 2);
        let study = library.studies_by_study_instance_uid("2.25.3").unwrap();
        assert_eq!(study[0].comment, "only in the wal");
    }
}

#[test]
fn an_unfinished_change_is_undone() {
    let mac = Mac::complete();
    // Too little memory, so that pages are written before the end of the transaction.
    let db = mac.db();
    let sql = |text| db.execute_batch(text).unwrap();
    sql("PRAGMA cache_size = 1; PRAGMA cache_spill = 1; BEGIN IMMEDIATE;");
    sql("UPDATE ZSTUDY SET ZCOMMENT = hex(randomblob(20000))");
    sql("UPDATE ZSERIES SET ZCOMMENT = hex(randomblob(20000))");
    let folder = mac.temp.path().join("copied");
    copy(&mac.folder(), &folder);
    let journal = folder.join("Database.sql-journal");
    assert!(journal.metadata().unwrap().len() > 512);
    let before = tree(&folder);
    assert!(matches!(
        open(&folder, &OpenOptions::default()),
        Err(Error::MayBeInUse(_))
    ));
    let source = open(&folder, &CLOSED).unwrap();
    let library = mac.library();
    let no = AtomicBool::new(false);
    let preview = source.preview(&library, &no, &mut |_| {}).unwrap();
    assert_eq!((preview.study_comments, preview.series_comments), (1, 1));
    assert!(tree(&folder) == before);
    // A copy without its journal is damaged or has the change; either way no panic.
    std::fs::remove_file(journal).unwrap();
    let _ = open(&folder, &CLOSED);
}

#[test]
fn a_database_that_is_being_loaded() {
    let mac = Mac::filled();
    std::fs::write(mac.folder().join("Loading"), "").unwrap();
    let refused = open(&mac.folder(), &OpenOptions::default()).unwrap_err();
    assert!(matches!(refused, Error::MayBeInUse(s) if s == [UseSign::Loading]));
    assert!(open(&mac.folder(), &CLOSED).is_ok());
}

#[test]
fn a_change_after_reading_is_told() {
    let mac = Mac::filled();
    let source = open(&mac.folder(), &CLOSED).unwrap();
    assert!(source.is_unchanged());
    mac.sql("UPDATE ZSTUDY SET ZCOMMENT = 'x'");
    assert!(!source.is_unchanged());
    let library = mac.library();
    let no = AtomicBool::new(false);
    let report = migrate(&source, &library, &Default::default(), &no, &mut |_| {}).unwrap();
    assert!(!report.source_unchanged);
}

#[test]
fn the_folder_or_the_one_above() {
    let mac = Mac::filled();
    for folder in [mac.folder(), mac.temp.path().join("disk")] {
        let source = open(&folder, &CLOSED).unwrap();
        assert!(source.folder().ends_with("Horos Data"));
    }
    let empty = tempfile::tempdir().unwrap();
    assert!(matches!(open(empty.path(), &CLOSED), Err(Error::NotHoros)));
    let missing = empty.path().join("missing");
    assert!(matches!(open(&missing, &CLOSED), Err(Error::Io { .. })));
}

#[test]
fn images_in_another_folder() {
    let mac = Mac::filled();
    let place = mac.folder().join("DBFOLDER_LOCATION");
    std::fs::write(place, "/Volumes/big/Horos Data").unwrap();
    let elsewhere = mac.temp.path().join("big");
    std::fs::create_dir(&elsewhere).unwrap();
    let images = "DATABASE.noindex";
    std::fs::rename(mac.folder().join(images), elsewhere.join(images)).unwrap();
    let library = mac.library();
    let report = mac.migrate(&library);
    assert_eq!(report.files.missing, 24);
    let issue = &report.issues.list[0];
    assert_eq!(issue.kind, IssueKind::DataElsewhere);
    assert_eq!(issue.text.as_deref(), Some("/Volumes/big/Horos Data"));
    let options = OpenOptions {
        data_folder: Some(elsewhere),
        ..CLOSED
    };
    let source = open(&mac.folder(), &options).unwrap();
    let no = AtomicBool::new(false);
    let report = migrate(&source, &library, &Default::default(), &no, &mut |_| {}).unwrap();
    assert_eq!(report.files.imported, 24);
}

#[test]
fn other_models() {
    // Other entity numbers, another order, and columns that are missing.
    let mac = Mac::filled();
    mac.sql(
        "DROP TABLE Z_1STUDIES;
         CREATE TABLE Z_12ALBUMS1 (Z_14STUDIES2 INTEGER, Z_12ALBUMS1 INTEGER);
         INSERT INTO ZALBUM (Z_PK, ZNAME) VALUES (1, 'A');
         INSERT INTO Z_12ALBUMS1 VALUES (3, 1);
         DROP TABLE ZLOGENTRY;
         ALTER TABLE ZALBUM DROP COLUMN ZINDEX;
         ALTER TABLE ZSTUDY DROP COLUMN ZLOCKEDSTUDY;
         ALTER TABLE ZSTUDY DROP COLUMN ZCOMMENT4;
         ALTER TABLE ZIMAGE DROP COLUMN ZPATHSTRING;",
    );
    let library = mac.library();
    let report = mac.migrate(&library);
    assert_eq!(report.files.imported, 24);
    assert_eq!(report.albums[0].studies.taken, 1);
    let album = library.albums().unwrap()[0].id;
    let query = viewer_library::StudyQuery {
        album: Some(album),
        ..Default::default()
    };
    let studies = library.studies(&query).unwrap().rows;
    assert_eq!(studies[0].study_instance_uid.as_deref(), Some("2.25.3"));

    for (sql, missing) in [
        (
            "ALTER TABLE ZIMAGE DROP COLUMN ZPATHNUMBER",
            "path of the images",
        ),
        ("DROP TABLE ZSERIES", "ZSERIES"),
        // Something else with the name of a table.
        (
            "DROP TABLE ZSTUDY; CREATE VIEW ZSTUDY AS SELECT 1 AS Z_PK",
            "ZSTUDY",
        ),
    ] {
        mac.sql(sql);
        let error = open(&mac.folder(), &CLOSED).unwrap_err();
        assert!(matches!(error, Error::UnknownModel(m) if m == missing));
    }
    mac.sql("DROP TABLE ZALBUM");
}

#[test]
fn rows_that_lead_nowhere() {
    let mac = Mac::complete();
    mac.sql(
        "UPDATE ZIMAGE SET ZSERIES = 999 WHERE Z_PK = 1;
         UPDATE ZSERIES SET ZSTUDY = NULL WHERE Z_PK = 202;
         INSERT INTO Z_1STUDIES VALUES (1, 77), (88, 1);",
    );
    let library = mac.library();
    let report = mac.migrate(&library);
    // Their files are taken all the same.
    assert_eq!(report.files.imported, 25);
    let lost = report.issues.list.iter();
    let lost = lost.filter(|i| i.kind == IssueKind::WithoutParent);
    assert_eq!(lost.map(|i| i.count).sum::<u64>(), 4);
}

#[test]
fn hostile_values() {
    let mac = Mac::complete();
    mac.sql(
        "UPDATE ZSTUDY SET ZCOMMENT = zeroblob(1000), ZSTATETEXT = 'x', ZDATE = 'y' WHERE Z_PK = 1;
         UPDATE ZSTUDY SET ZCOMMENT = CAST(zeroblob(3000000) AS TEXT), ZSTATETEXT = 99,
            ZDATE = 9e999, ZNAME = CAST(x'FFFE41' AS TEXT) WHERE Z_PK = 2;
         UPDATE ZSTUDY SET ZSTATETEXT = -9223372036854775808, ZDATE = -1e300 WHERE Z_PK = 3;
         UPDATE ZIMAGE SET ZFRAMEID = -1, ZSTOREDISKEYIMAGE = 7 WHERE Z_PK = 7;
         UPDATE ZIMAGE SET ZFRAMEID = 99999999999, ZSTOREDISKEYIMAGE = 1 WHERE Z_PK = 8;
         UPDATE ZIMAGE SET ZCOMPRESSEDSOPINSTANCEUID = randomblob(100000) WHERE Z_PK = 9;
         UPDATE ZIMAGE SET ZPATHNUMBER = 9223372036854775807 WHERE Z_PK = 10;
         UPDATE ZALBUM SET ZPREDICATESTRING = CAST(zeroblob(200000) AS TEXT) WHERE Z_PK = 3;
         UPDATE ZALBUM SET ZNAME = NULL, ZINDEX = 'q' WHERE Z_PK = 2;
         UPDATE ZSTUDY SET ZREPORTURL = 'REPORTS/../Database.sql' WHERE Z_PK = 1;
         UPDATE ZSTUDY SET ZREPORTURL = 'Database.sql' WHERE Z_PK = 2;
         UPDATE ZSTUDY SET ZREPORTURL = 'REPORTS' WHERE Z_PK = 3;
         UPDATE ZSTUDY SET ZREPORTURL = '/REPORTS/../../../x' WHERE Z_PK = 4;
         CREATE TRIGGER t AFTER INSERT ON ZSTUDY BEGIN SELECT load_extension('x'); END;",
    );
    let library = mac.library();
    let report = mac.migrate(&library);
    assert_eq!((report.files.imported, report.files.no_path), (24, 1));
    assert_eq!(report.stopped, None);
    assert_eq!((report.reports.found, report.reports.failed), (4, 4));
    // 'x', which is no number, counts as damaged and not as a state.
    assert_eq!((report.statuses.found, report.statuses.failed), (2, 2));
    let has = |kind: &IssueKind| report.issues.list.iter().any(|i| i.kind == *kind);
    assert!(has(&IssueKind::FieldDamaged) && has(&IssueKind::BadStatus));
    // Issues can go into a log.
    let text = format!("{report:?}");
    for private in ["Patient", "REPORTS", "disk", "Übung", "größer"] {
        assert!(!text.contains(private), "{private}");
    }
}

/// Damage at random places gives an error or a report that adds up, never a panic.
#[test]
fn damaged_databases() {
    let mac = Mac::complete();
    mac.sql("VACUUM");
    let path = mac.folder().join("Database.sql");
    let whole = std::fs::read(&path).unwrap();
    let broken = mac.temp.path().join("broken");
    copy(&mac.folder(), &broken);
    let library = mac.library();
    let no = AtomicBool::new(false);
    let mut random = 88_172_645_463_325_252_u64;
    let mut next = |limit: usize| {
        random ^= random << 13;
        random ^= random >> 7;
        random ^= random << 17;
        (random % limit as u64) as usize
    };
    let (mut opened, mut refused) = (0, 0);
    for round in 0..300 {
        let mut bytes = whole.clone();
        match round % 3 {
            0 => bytes.truncate(next(whole.len())),
            1 => {
                for _ in 0..next(20) + 1 {
                    let at = next(bytes.len());
                    bytes[at] = next(256) as u8;
                }
            }
            _ => {
                let at = next(bytes.len() / 512) * 512;
                bytes[at..at + 512].fill(next(256) as u8);
            }
        }
        std::fs::write(broken.join("Database.sql"), &bytes).unwrap();
        match open(&broken, &CLOSED) {
            Ok(source) => {
                opened += 1;
                let preview = source.preview(&library, &no, &mut |_| {}).unwrap();
                assert!(preview.files.adds_up());
                if round % 10 == 0 {
                    let report = migrate(&source, &library, &Default::default(), &no, &mut |_| {});
                    assert!(report.unwrap().adds_up());
                }
            }
            Err(Error::Damaged | Error::UnknownModel(_)) => refused += 1,
            Err(e) => panic!("{e}"),
        }
    }
    assert!(opened > 30 && refused > 30, "{opened} {refused}");
}

#[test]
fn notes_of_a_newer_version() {
    let mac = Mac::filled();
    let library = mac.library();
    mac.migrate(&library);
    let notes = records_dir(&library).join("imported.sqlite");
    let db = rusqlite::Connection::open(notes).unwrap();
    db.pragma_update(None, "user_version", 99).unwrap();
    let source = mac.open(&library);
    let no = AtomicBool::new(false);
    let result = migrate(&source, &library, &Default::default(), &no, &mut |_| {});
    assert!(matches!(result, Err(Error::NewerRecords)));
}

#[test]
fn a_library_in_the_same_folder() {
    let mac = Mac::filled();
    let before = tree(&mac.folder());
    let inside = mac.folder().join("our library/horos-import");
    let refused = Source::open(&mac.folder(), &inside, &CLOSED);
    assert!(matches!(refused, Err(Error::Nested)));
    assert!(tree(&mac.folder()) == before);
    let no = AtomicBool::new(false);
    let source = open(&mac.folder(), &CLOSED).unwrap();
    for place in ["disk/Horos Data/library", "disk"] {
        let library = Library::open(mac.temp.path().join(place)).unwrap();
        let refused = migrate(&source, &library, &Default::default(), &no, &mut |_| {});
        assert!(matches!(refused, Err(Error::Nested)));
        assert!(!records_dir(&library).exists());
    }
}

/// Another program has the database open for writing.
#[cfg(windows)]
#[test]
fn an_open_database_is_refused() {
    let mac = Mac::filled();
    let db = mac.db();
    let refused = open(&mac.folder(), &OpenOptions::default()).unwrap_err();
    assert!(matches!(refused, Error::MayBeInUse(s) if s == [UseSign::Locked]));
    assert!(open(&mac.folder(), &CLOSED).is_ok());
    drop(db);
    assert!(open(&mac.folder(), &OpenOptions::default()).is_ok());
}
