//! What comes from another program: values, dates, notes and attached files.

use rusqlite::Connection;

use super::browse::find;
use super::*;
use crate::schema::{MIGRATIONS, migrate, migrate_with};

const DAY: i64 = 86400;

pub fn database(library: &Library) -> Connection {
    Connection::open(library.root().join("library.sqlite")).unwrap()
}

#[test]
fn values_only_fill_gaps() {
    let t = Setup::new();
    t.add("1", &Dicom::new(1, 1, 1));
    t.add("2", &Dicom::new(1, 1, 2));
    t.import();
    let id = t.only_study().id;
    let series = t.library.series(id).unwrap()[0].id;
    let image = t.library.frame_entries(series).unwrap()[1].image;
    let album = t.library.create_album("A").unwrap();
    let smart = t
        .library
        .create_smart_album("S", &StudyFilter::default())
        .unwrap();
    let note = |text: &str| StudyNote {
        title: "Comment 2".into(),
        text: text.into(),
    };
    let now = t.only_study().date_arrived;
    let values = [
        Annotation::Added(id, 1000),
        Annotation::Opened(id, 2000),
        Annotation::Status(id, StudyStatus::Reviewed),
        Annotation::StudyComment(id, "Größe".into()),
        Annotation::SeriesComment(series, "s".into()),
        Annotation::Lock(id),
        Annotation::KeyImage(image, 0),
        Annotation::InAlbum(album, id),
        Annotation::Note(id, note("two")),
    ];
    assert_eq!(t.library.fill_in(&values).unwrap(), [Filled::New; 9]);
    assert_eq!(t.library.fill_in(&values).unwrap(), [Filled::Same; 9]);
    let study = t.only_study();
    assert_eq!((study.date_added, study.date_arrived), (1000, now));
    assert_eq!(study.date_opened, Some(2000));
    assert_eq!((study.status, study.locked), (StudyStatus::Reviewed, true));
    assert_eq!(t.library.key_images(id).unwrap()[0].image, image);
    assert_eq!(t.library.albums().unwrap()[0].study_count, 1);
    assert_eq!(t.library.notes(id).unwrap(), [note("two")]);
    let found = StudyFilter {
        comment: "GROSSE".into(),
        ..Default::default()
    };
    assert_eq!(find(&t.library, found), 1);

    // What is there stays. Of two dates opened the later one wins.
    let others = [
        Annotation::Added(id, 900),
        Annotation::Opened(id, 1500),
        Annotation::Status(id, StudyStatus::Dictated),
        Annotation::StudyComment(id, "other".into()),
        Annotation::SeriesComment(series, "other".into()),
    ];
    use Filled::*;
    let outcome = t.library.fill_in(&others).unwrap();
    assert_eq!(outcome, [Kept, Same, Kept, Kept, Kept]);
    assert_eq!(t.only_study(), study);
    let more = [
        Annotation::Opened(id, 3000),
        Annotation::Note(id, note("three")),
        // Added elsewhere after it was here: nothing to remember.
        Annotation::Added(id, now + 5),
    ];
    assert_eq!(t.library.fill_in(&more).unwrap(), [New, Kept, Same]);
    assert_eq!(t.library.notes(id).unwrap().len(), 1);

    let gone = [
        Annotation::Added(StudyId(99), 1),
        Annotation::Lock(StudyId(99)),
        Annotation::SeriesComment(SeriesId(99), "x".into()),
        Annotation::KeyImage(image, 1),
        Annotation::InAlbum(smart, id),
        Annotation::InAlbum(AlbumId(99), id),
        Annotation::InAlbum(album, StudyId(99)),
        Annotation::Note(StudyId(99), note("x")),
    ];
    assert_eq!(t.library.fill_in(&gone).unwrap(), [NotFound; 8]);
    let text = format!("{:?}", t.library.notes(id).unwrap());
    assert!(!text.contains("two"));
}

#[test]
fn many_values_are_one_step() {
    let t = Setup::new();
    t.add("1", &Dicom::new(1, 1, 1));
    t.import();
    let id = t.only_study().id;
    let note = |n: usize| {
        let text = format!("{n} {}", "x".repeat(2000));
        Annotation::Note(
            id,
            StudyNote {
                title: "N".into(),
                text,
            },
        )
    };
    let values: Vec<_> = (0..500).map(note).collect();
    t.library.limit_database_pages(120);
    let refused = t.library.fill_in(&values);
    assert!(matches!(refused, Err(Error::DiskFull)), "{refused:?}");
    assert_eq!(t.library.notes(id).unwrap(), []);
    t.library.limit_database_pages(100_000);
    t.library.fill_in(&values).unwrap();
    assert_eq!(t.library.notes(id).unwrap().len(), 500);
}

/// Old dates of another program must not make a study look forgotten.
#[test]
fn what_has_just_arrived_is_not_cleaned_up() {
    let t = Setup::new();
    t.add("1", &Dicom::new(1, 1, 1));
    t.add("2", &Dicom::new(2, 1, 1));
    t.import();
    let rows = t.library.studies(&StudyQuery::default()).unwrap().rows;
    let (a, b) = (rows[0].id.min(rows[1].id), rows[0].id.max(rows[1].id));
    let old = [
        Annotation::Added(a, 1000),
        Annotation::Opened(a, 2000),
        Annotation::Added(b, 1000),
        Annotation::Opened(b, 2000),
    ];
    t.library.fill_in(&old).unwrap();
    let policies = [
        AutocleanPolicy {
            study_older_than_days: Some(30),
            ..Default::default()
        },
        AutocleanPolicy {
            unopened_for_days: Some(30),
            ..Default::default()
        },
        AutocleanPolicy {
            min_free_bytes: Some(u64::MAX),
            ..Default::default()
        },
    ];
    let proposed = |p| {
        let found = t.library.propose_autoclean(p).unwrap();
        let found = found.into_iter().map(|c| (c.study, c.last_used));
        let mut found: Vec<_> = found.collect();
        found.sort();
        found
    };
    for policy in &policies {
        assert_eq!(proposed(policy), []);
    }
    // After ten days here only its age counts, and not when it was opened elsewhere.
    let arrived = rows[0].date_arrived - 10 * DAY;
    let db = database(&t.library);
    db.execute("UPDATE study SET date_added = ?1", [arrived])
        .unwrap();
    assert_eq!(proposed(&policies[0]), [(a, arrived), (b, arrived)]);
    assert_eq!(proposed(&policies[1]), []);
    // Texts and files that are only here are worth as much as a comment.
    let note = StudyNote {
        title: "Comment 2".into(),
        text: "x".into(),
    };
    t.library.fill_in(&[Annotation::Note(a, note)]).unwrap();
    let file = t.dir.path().join("r");
    std::fs::write(&file, "x").unwrap();
    t.library.attach(b, &file, "r.rtf").unwrap();
    assert_eq!(proposed(&policies[0]), []);
    // The list goes by the date of the other program.
    let lately = StudyFilter {
        added_within_days: Some(30),
        ..Default::default()
    };
    assert_eq!(find(&t.library, lately), 0);
}

#[test]
fn since_some_days_has_no_end() {
    let t = Setup::new();
    let db = database(&t.library);
    for (n, days) in [
        (1, "-3 days"),
        (2, "-1 days"),
        (3, "+0 days"),
        (4, "+400 days"),
    ] {
        let sql = "SELECT strftime('%Y%m%d', 'now', 'localtime', ?1)";
        let date: String = db.query_row(sql, [days], |r| r.get(0)).unwrap();
        t.add(
            &n.to_string(),
            &Dicom::new(n, 1, 1).set(8, 0x20, "DA", &date),
        );
    }
    t.add("5", &Dicom::new(5, 1, 1).set(8, 0x20, "DA", ""));
    t.import();
    let count = |range| {
        let study_date = Some(range);
        find(
            &t.library,
            StudyFilter {
                study_date,
                ..Default::default()
            },
        )
    };
    assert_eq!(count(DateRange::LastDays(1)), 2);
    assert_eq!(count(DateRange::SinceDays(0)), 2);
    assert_eq!(count(DateRange::SinceDays(1)), 3);
    assert_eq!(count(DateRange::SinceDays(3)), 4);
    assert_eq!(count(DateRange::SinceDays(u32::MAX)), 4);
    // And in an album.
    let filter = StudyFilter {
        study_date: Some(DateRange::SinceDays(1)),
        ..Default::default()
    };
    t.library.create_smart_album("S", &filter).unwrap();
    let album = &t.library.albums().unwrap()[0];
    assert_eq!(
        (&album.kind, album.study_count),
        (&AlbumKind::Smart(filter), 3)
    );
}

#[test]
fn attached_files() {
    let t = Setup::new();
    t.add("1", &Dicom::new(1, 1, 1));
    t.add("2", &Dicom::new(2, 1, 1));
    t.import();
    let rows = t.library.studies(&StudyQuery::default()).unwrap().rows;
    let (a, b) = (rows[0].id, rows[1].id);
    let file = t.dir.path().join("source.rtf");
    std::fs::write(&file, "{\\rtf1 one}").unwrap();
    assert!(t.library.attach(a, &file, "Bericht: 1.rtf").unwrap());
    assert!(!t.library.attach(a, &file, "another name.rtf").unwrap());
    assert!(t.library.attach(b, &file, "../../x/..\\con.rtf").unwrap());
    assert!(t.library.attach(b, &t.source().join("1"), "").unwrap());
    let one = t.library.attachments(a).unwrap().remove(0);
    assert_eq!((one.name.as_str(), one.size), ("Bericht_ 1.rtf", 11));
    let names: Vec<_> = t
        .library
        .attachments(b)
        .unwrap()
        .into_iter()
        .map(|a| a.name)
        .collect();
    assert_eq!(names, [".._.._x_.._con.rtf", "_"]);
    assert_consistent(&t.library);
    assert!(matches!(
        t.library.attach(StudyId(99), &file, "x"),
        Err(Error::NotFound(_))
    ));
    assert!(
        t.library
            .attach(a, &t.dir.path().join("missing"), "x")
            .is_err()
    );

    // Copies for other programs.
    let copies = [(); 2].map(|()| t.library.copy_attachment(one.id).unwrap());
    assert_ne!(copies[0], copies[1]);
    assert!(copies.iter().all(|c| c.ends_with("Bericht_ 1.rtf")));
    assert_eq!(std::fs::read(&copies[0]).unwrap(), b"{\\rtf1 one}");
    assert!(copies[0].metadata().unwrap().permissions().readonly());
    let root = t.library.root().to_owned();
    drop(t.library);
    let library = Library::open(&root).unwrap();
    assert!(!copies[0].exists() && root.join("tmp").read_dir().unwrap().next().is_none());
    // The refused ones have left nothing.
    assert_consistent(&library);

    // The file goes with the study, however that is deleted.
    let series = library.series(a).unwrap()[0].id;
    library.delete_series(&[series]).unwrap();
    assert_consistent(&library);
    assert_eq!(files_in(&root.join("attachments")).len(), 2);
    library.delete_studies(&[b]).unwrap();
    assert!(files_in(&root.join("attachments")).is_empty());
    assert!(matches!(
        library.copy_attachment(one.id),
        Err(Error::NotFound(_))
    ));
}

/// A library as a former version has left it, with two studies.
pub fn version_2(folder: &Path) -> PathBuf {
    let root = folder.join("old");
    for (id, study) in [(1, 1), (2, 2)] {
        let file = root.join(format!("files/0000/{id:010x}.dcm"));
        Dicom::new(study, 1, 1).write(&file);
    }
    let mut db = Connection::open(root.join("library.sqlite")).unwrap();
    crate::schema::configure(&db).unwrap();
    migrate_with(&mut db, &MIGRATIONS[..2]).unwrap();
    for id in 1..=2 {
        let sql = format!(
            "INSERT INTO patient VALUES ({id}, 'p{id}', 'Test^Patient{id}', 'ID{id}', '', '', '', '');
             INSERT INTO study (id, patient, key, uid, date, time, description, description_fold,
                accession, accession_fold, referring, institution, modalities, date_added,
                date_opened, comment, locked)
             VALUES ({id}, {id}, '1.{id}', '1.{id}', '20240115', '101500', '', '', '', '', '', '',
                '\\CT\\', 5, 7, 'old comment', 1);
             INSERT INTO series VALUES ({id}, {id}, 'k', 0, '', 'CT', 1, '', '', '', '', '');
             INSERT INTO image (id, study, series, sop_uid, sop_class_uid, series_uid,
                transfer_syntax, frames, rows, columns, size)
             VALUES ({id}, {id}, {id}, '1.{id}.1.1', '1.2.840.10008.5.1.4.1.1.2', '1.{id}.1',
                '1.2.840.10008.1.2.1', 1, 4, 4, 500);
             INSERT INTO key_image VALUES ({id}, 0);"
        );
        db.execute_batch(&sql).unwrap();
    }
    // The numbers that were given out.
    db.execute_batch("INSERT INTO pending (id) VALUES (2); DELETE FROM pending")
        .unwrap();
    root
}

pub fn version(root: &Path) -> i64 {
    let db = Connection::open(root.join("library.sqlite")).unwrap();
    db.pragma_query_value(None, "user_version", |r| r.get(0))
        .unwrap()
}

/// Everything that was there before, and what is new works.
fn assert_upgraded(root: &Path) {
    let library = Library::open(root).unwrap();
    let rows = library.studies(&StudyQuery::default()).unwrap().rows;
    assert_eq!(rows.len(), 2);
    for row in rows {
        assert_eq!(
            (row.date_added, row.date_arrived, row.date_opened),
            (5, 5, Some(7))
        );
        assert_eq!(
            (row.comment.as_str(), row.locked, row.key_image_count),
            ("old comment", true, 1)
        );
        assert_eq!(library.notes(row.id).unwrap(), []);
        assert_eq!(
            library.fill_in(&[Annotation::Added(row.id, 3)]).unwrap(),
            [Filled::New]
        );
    }
    assert_consistent(&library);
}

#[test]
fn a_version_2_database_is_upgraded() {
    let dir = tempfile::tempdir().unwrap();
    let root = version_2(dir.path());
    assert_eq!(version(&root), 2);
    assert_upgraded(&root);
    assert_eq!(version(&root), MIGRATIONS.len() as i64);
    // The program that made it refuses it now and changes nothing.
    let mut db = Connection::open(root.join("library.sqlite")).unwrap();
    let refused = migrate_with(&mut db, &MIGRATIONS[..2]);
    assert!(matches!(refused, Err(Error::NewerVersion { known: 2, .. })));
}

/// Runs in a process of its own and is killed in the middle of the upgrade.
#[test]
#[ignore = "started by killed_in_the_upgrade"]
fn upgrade_child() {
    let Ok(root) = std::env::var("VIEWER_UPGRADE_ROOT") else {
        return;
    };
    let at: u64 = std::env::var("VIEWER_UPGRADE_STEP")
        .unwrap()
        .parse()
        .unwrap();
    let mut db = Connection::open(Path::new(&root).join("library.sqlite")).unwrap();
    crate::schema::configure(&db).unwrap();
    let mut steps = 0;
    let count = move || {
        steps += 1;
        if steps == at {
            std::process::abort();
        }
        false
    };
    db.progress_handler(1, Some(count)).unwrap();
    migrate(&mut db).unwrap();
}

#[test]
fn killed_in_the_upgrade() {
    // SQLite calls once for each of its small steps.
    let dir = tempfile::tempdir().unwrap();
    let all = {
        let root = version_2(dir.path());
        let mut db = Connection::open(root.join("library.sqlite")).unwrap();
        let steps = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
        let count = std::sync::Arc::clone(&steps);
        let count = move || {
            count.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            false
        };
        db.progress_handler(1, Some(count)).unwrap();
        migrate(&mut db).unwrap();
        steps.load(std::sync::atomic::Ordering::Relaxed)
    };
    let mut killed = 0;
    for step in (1..=all).step_by((all / 40).max(1) as usize) {
        let dir = tempfile::tempdir().unwrap();
        let root = version_2(dir.path());
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "tests::taken_over::upgrade_child", "--ignored"])
            .env("VIEWER_UPGRADE_ROOT", &root)
            .env("VIEWER_UPGRADE_STEP", step.to_string())
            .output()
            .unwrap()
            .status;
        if !status.success() {
            killed += 1;
            // Not half: one of the versions.
            assert!([2, MIGRATIONS.len() as i64].contains(&version(&root)));
        }
        assert_upgraded(&root);
    }
    println!("killed {killed} times in {all} steps");
    assert!(killed > 30);
}
