//! A database that Horos 4.0.1 has made. It is not in the repository. Set
//! `VIEWER_HOROS_DATABASE` to its folder; it is only read. The expected numbers were taken
//! from it with other tools, or are in `notes/D_database.json` in a folder above.

mod common;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use common::{contents, tree};
use rusqlite::{Connection, OpenFlags};
use viewer_library::{Library, StudyQuery, StudyRow, StudyStatus};
use viewer_migrate::*;

#[test]
fn database_of_horos() {
    let Some(folder) = std::env::var_os("VIEWER_HOROS_DATABASE").map(PathBuf::from) else {
        eprintln!("skipped: VIEWER_HOROS_DATABASE is not set");
        return;
    };
    // The folder above will do as well, as for the import.
    let inner = folder.join("Horos Data");
    let folder = if inner.is_dir() { inner } else { folder };
    let before = tree(&folder);
    let temp = tempfile::tempdir().unwrap();
    let library = Library::open(temp.path()).unwrap();
    let no = AtomicBool::new(false);
    let run = || {
        let work = records_dir(&library);
        let source = Source::open(&folder, &work, &OpenOptions::default()).unwrap();
        let preview = source.preview(&library, &no, &mut |_| {}).unwrap();
        println!("{preview:#?}");
        let report = migrate(&source, &library, &Options::default(), &no, &mut |_| {}).unwrap();
        assert!(report.adds_up() && report.source_unchanged);
        assert_eq!(report.stopped, None);
        report
    };
    let report = run();
    println!("{report:#?}");
    assert!(before == tree(&folder), "the source has changed");

    compare(&folder, &library);
    let first = contents(&library);
    let again = run();
    assert_eq!(contents(&library), first);
    assert_eq!(again.files.duplicates, report.files.found);

    // Rows of ZIMAGE and ZSTUDY.
    assert_eq!((report.files.found, report.files.imported), (203, 203));
    assert_eq!(report.studies.taken, 9);
    // What the session has put in, see `notes/D_database.json` beside the database.
    assert_eq!(report.study_comments.taken, 2);
    assert_eq!(report.statuses.taken, 3);
    assert_eq!(report.locks.taken, 1);
    assert_eq!(report.key_images.taken, 5);
    assert_eq!(report.reports.taken, 1);
}

/// Every value of the database against the library, read here with SQL of its own.
fn compare(folder: &Path, library: &Library) {
    let path = folder.join("Database.sql");
    // `immutable` makes no files.
    let uri = path
        .to_str()
        .unwrap()
        .replace('%', "%25")
        .replace(' ', "%20");
    let uri = format!("file:{uri}?immutable=1");
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI;
    let db = Connection::open_with_flags(uri, flags).unwrap();
    let of = |uid: &str| -> StudyRow {
        let mut found = library.studies_by_study_instance_uid(uid).unwrap();
        assert_eq!(found.len(), 1);
        found.remove(0)
    };

    // Studies, and their key images as a set of UID and frame.
    let mut statement = db
        .prepare(
            "SELECT ZSTUDYINSTANCEUID, IFNULL(ZCOMMENT, ''), IFNULL(ZSTATETEXT, 0),
             IFNULL(ZLOCKEDSTUDY, 0), Z_PK, ZDATEADDED, ZDATEOPENED FROM ZSTUDY",
        )
        .unwrap();
    let mut rows = statement.query([]).unwrap();
    let mut studies = 0;
    while let Some(row) = rows.next().unwrap() {
        let study = of(&row.get::<_, String>(0).unwrap());
        assert_eq!(study.comment, row.get::<_, String>(1).unwrap());
        let status = StudyStatus::ALL[usize::from(row.get::<_, u8>(2).unwrap())];
        assert_eq!(study.status, status);
        assert_eq!(study.locked, row.get::<_, bool>(3).unwrap());
        let unix = |column| {
            let time: Option<f64> = row.get(column).unwrap();
            time.map(|t| (t + 978_307_200.0).floor() as i64)
        };
        assert_eq!(Some(study.date_added), unix(5));
        assert_eq!(study.date_opened, unix(6));
        let mut keys = BTreeSet::new();
        let sql = "SELECT i.ZCOMPRESSEDSOPINSTANCEUID, IFNULL(i.ZFRAMEID, 0) FROM ZIMAGE i
                   JOIN ZSERIES s ON s.Z_PK = i.ZSERIES
                   WHERE s.ZSTUDY = ?1 AND i.ZSTOREDISKEYIMAGE = 1";
        let mut statement = db.prepare(sql).unwrap();
        let mut images = statement.query([row.get::<_, i64>(4).unwrap()]).unwrap();
        while let Some(image) = images.next().unwrap() {
            keys.insert((
                unpacked(&image.get::<_, Vec<u8>>(0).unwrap()),
                image.get(1).unwrap(),
            ));
        }
        let ours = library.key_images(study.id).unwrap();
        let ours = ours.iter().map(|k| {
            let file = library.image_file(k.image).unwrap();
            (file.sop_instance_uid.unwrap(), k.source.frame)
        });
        assert_eq!(ours.collect::<BTreeSet<(String, u32)>>(), keys);
        studies += 1;
    }
    assert_eq!(
        library.studies(&StudyQuery::default()).unwrap().rows.len(),
        studies
    );

    // Images: the same bytes, and the comment of the series and the number of ROIs.
    let mut statement = db
        .prepare(
            "SELECT i.ZCOMPRESSEDSOPINSTANCEUID, i.ZPATHNUMBER, IFNULL(s.ZCOMMENT, ''),
             s.ZNAME, i.ZSCALE, t.ZSTUDYINSTANCEUID
             FROM ZIMAGE i JOIN ZSERIES s ON s.Z_PK = i.ZSERIES JOIN ZSTUDY t ON t.Z_PK = s.ZSTUDY",
        )
        .unwrap();
    let mut rows = statement.query([]).unwrap();
    let (mut images, mut rois) = (0, 0);
    while let Some(row) = rows.next().unwrap() {
        let uid = unpacked(&row.get::<_, Vec<u8>>(0).unwrap());
        let study = of(&row.get::<_, String>(5).unwrap());
        let files = library.files_by_sop_instance_uid(&uid).unwrap();
        let file = files.iter().find(|f| f.study == study.id).unwrap();
        let number: u32 = row.get(1).unwrap();
        let name = format!("DATABASE.noindex/10000/{number}.dcm");
        let bytes = std::fs::read(folder.join(name)).unwrap();
        assert!(bytes == std::fs::read(&file.path).unwrap());
        let comment: String = row.get(2).unwrap();
        let series = library.series(study.id).unwrap();
        let series = series.iter().find(|s| s.id == file.series).unwrap();
        assert!(
            series.comment.contains(&comment) && series.comment.is_empty() == comment.is_empty()
        );
        if row.get::<_, String>(3).unwrap_or_default() == "OsiriX ROI SR" {
            let found = viewer_roi_store::read(bytes, &mut |_| None).unwrap();
            let shown: usize = found.images.iter().map(|i| i.rois.len()).sum();
            let all = shown + found.problems.len();
            // Horos keeps the number of ROIs of the file in the scale.
            assert_eq!(all as f64, row.get::<_, f64>(4).unwrap());
            rois += all;
        }
        images += 1;
    }
    assert_eq!((images, rois), (203, 31));

    let found = |name: &str| {
        let albums = library.albums().unwrap();
        let album = albums.iter().find(|a| a.name == name).unwrap();
        let query = StudyQuery {
            album: Some(album.id),
            ..StudyQuery::default()
        };
        let rows = library.studies(&query).unwrap().rows;
        let uids = rows.into_iter().map(|r| r.study_instance_uid.unwrap());
        uids.collect::<BTreeSet<_>>()
    };
    // Ordinary albums, and for the smart ones what Horos itself found with their rules.
    let mut notes = folder.ancestors().map(|a| a.join("notes/D_database.json"));
    let notes = notes.find(|n| n.is_file()).unwrap();
    let notes: serde_json::Value = serde_json::from_slice(&std::fs::read(notes).unwrap()).unwrap();
    let albums = notes["albums"].as_array().unwrap();
    assert_eq!(albums.len(), 5);
    for album in albums {
        let name = album["name"].as_str().unwrap();
        let studies = match album["smart"].as_i64().unwrap() {
            0 => &album["studies"],
            _ => &album["studies_found_by_horos"],
        };
        let studies = studies.as_array().unwrap().iter();
        let uids = studies.map(|s| s["study_uid"].as_str().unwrap().to_owned());
        assert_eq!(found(name), uids.collect());
    }
}

/// As `sopInstanceUIDDecode` in `DicomImage.m`.
fn unpacked(bytes: &[u8]) -> String {
    let halves = bytes.iter().flat_map(|b| [b >> 4, b & 15]);
    let digits = halves.take_while(|h| *h != 0).map(|h| match h {
        11 => '.',
        h => char::from(b'0' + h - 1),
    });
    digits.collect()
}
