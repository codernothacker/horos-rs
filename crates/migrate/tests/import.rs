//! Imports of made-up databases.

mod common;

use std::sync::atomic::{AtomicBool, Ordering};

use common::*;
use viewer_library::{AlbumKind, DateRange, Library, StopReason, StudyStatus};
use viewer_migrate::*;

fn study(library: &Library, number: u32) -> viewer_library::StudyRow {
    let uid = format!("2.25.{number}");
    let mut found = library.studies_by_study_instance_uid(&uid).unwrap();
    assert_eq!(found.len(), 1);
    found.remove(0)
}

fn tally(found: u64, taken: u64) -> Tally {
    Tally {
        found,
        taken,
        ..Tally::default()
    }
}

fn kinds(report: &Report) -> Vec<&IssueKind> {
    report.issues.list.iter().map(|i| &i.kind).collect()
}

#[test]
fn everything_arrives() {
    let mac = Mac::complete();
    let library = mac.library();
    let no = AtomicBool::new(false);
    let source = mac.open(&library);
    assert_eq!(source.version(), Some("2.5"));
    let preview = source.preview(&library, &no, &mut |_| {}).unwrap();
    assert_eq!((preview.studies, preview.series), (4, 9));
    assert_eq!((preview.files.found, preview.files.not_done), (25, 25));
    let size: u64 = tree(&mac.folder().join("DATABASE.noindex"))
        .keys()
        .filter(|p| p.is_file())
        .map(|p| p.metadata().unwrap().len())
        .sum();
    assert_eq!(preview.bytes, size);
    let plans: Vec<_> = preview
        .albums
        .iter()
        .map(|a| (a.0.as_str(), a.1, a.2))
        .collect();
    use AlbumPlan as P;
    let expected = [
        ("Album A", P::Album, 1),
        ("Übung β", P::Album, 2),
        ("Smart CT", P::Smart, 4),
        ("Smart name", P::Snapshot(NotExact::Text), 1),
        ("Smart days", P::Smart, 3),
        ("Today", P::Smart, 0),
        ("Strange", P::OnlyRule(NotExact::NotUnderstood), 0),
        ("Just Added", P::OnlyRule(NotExact::AddedOrOpened), 0),
    ];
    assert_eq!(plans, expected);
    assert!(
        library
            .studies(&Default::default())
            .unwrap()
            .rows
            .is_empty()
    );

    let report = mac.migrate(&library);
    assert_eq!(report.stopped, None);
    assert_eq!((report.files.found, report.files.imported), (25, 25));
    assert_eq!(report.studies, tally(4, 4));
    assert_eq!(report.study_comments, tally(1, 1));
    assert_eq!(report.series_comments, tally(1, 1));
    assert_eq!(report.statuses, tally(2, 2));
    assert_eq!(report.locks, tally(1, 1));
    assert_eq!(report.key_images, tally(3, 3));
    assert_eq!(report.roi_files, tally(1, 1));
    assert_eq!((report.rois.found, report.rois.usable), (1, 1));
    assert_eq!(report.reports, tally(1, 1));
    assert_eq!(report.internal_files, 1);
    assert_eq!(report.more_comments, tally(1, 1));
    assert_eq!(report.dates_added, tally(4, 4));
    assert_eq!(report.dates_opened, tally(1, 1));
    assert_eq!((kinds(&report).len(), report.not_taken.len()), (0, 0));

    let one = study(&library, 1);
    assert_eq!(
        (one.status, one.comment.as_str()),
        (StudyStatus::Reviewed, "größer Δ")
    );
    let note = |title: &str, text: &str| viewer_library::StudyNote {
        title: title.into(),
        text: text.into(),
    };
    // The dates of Horos, and when it arrived here.
    const REFERENCE: i64 = 978_307_200;
    assert_eq!(one.date_added, REFERENCE + 800_000_000);
    assert_eq!(one.date_opened, Some(REFERENCE + 800_000_100));
    assert!(one.date_arrived > one.date_added);
    let two = study(&library, 2);
    let notes = library.notes(two.id).unwrap();
    assert_eq!(notes, [note("Comment 2", "second")]);
    assert_eq!((two.status, two.locked), (StudyStatus::Validated, true));
    let series = library.series(one.id).unwrap();
    let comments: Vec<_> = series.iter().map(|s| s.comment.as_str()).collect();
    assert_eq!(comments, ["", "of a series", ""]);
    let keys = library.key_images(one.id).unwrap();
    let keys: Vec<_> = keys
        .iter()
        .map(|k| {
            library
                .image_file(k.image)
                .unwrap()
                .sop_instance_uid
                .unwrap()
        })
        .collect();
    assert_eq!(keys, ["2.25.1.1.2", "2.25.1.2.2"]);

    // In the order of Horos, and only those that could be made.
    let albums = library.albums().unwrap();
    let names: Vec<_> = albums
        .iter()
        .map(|a| (a.name.as_str(), a.study_count))
        .collect();
    let expected = [
        ("Album A", 1),
        ("Übung β", 2),
        ("Smart CT", 4),
        ("Smart name", 1),
        ("Smart days", 3),
        ("Today", 0),
    ];
    assert_eq!(names, expected);
    let AlbumKind::Smart(today) = &albums[5].kind else {
        panic!()
    };
    assert_eq!(today.study_date, Some(DateRange::SinceDays(0)));
    // Never a list of what was new on the day of the import.
    let new = AlbumOutcome::OnlyRule(NotExact::AddedOrOpened);
    assert_eq!(report.albums[7].outcome, new);
    let AlbumKind::Smart(days) = &albums[4].kind else {
        panic!()
    };
    let from = DateRange::Between {
        from: Some("20200102".into()),
        to: None,
    };
    assert_eq!(days.study_date, Some(from));
    assert_eq!(albums[3].kind, AlbumKind::Manual);
    let snapshot = AlbumOutcome::Snapshot(albums[3].id, NotExact::Text);
    assert_eq!(report.albums[3].outcome, snapshot);
    let rule = report.albums[5].predicate.as_deref();
    assert_eq!(rule, Some("(date >= $NSDATE_TODAY)"));

    let records = Records::open(&records_dir(&library)).unwrap();
    let rules = records.albums().unwrap();
    let rule = rules.iter().find(|a| a.name == "Strange").unwrap();
    assert_eq!(
        (rule.album, rule.rule.as_deref()),
        (None, Some("noFiles.@max > 3"))
    );
    let reports = library.attachments(one.id).unwrap();
    assert_eq!(std::fs::read(&reports[0].path).unwrap(), b"{\\rtf1 one}");
    assert_eq!(
        (reports.len(), reports[0].name.as_str()),
        (1, "report 1.rtf")
    );

    // The copy of the database is gone.
    let left = records_dir(&library).read_dir().unwrap();
    let mut left: Vec<_> = left.map(|e| e.unwrap().file_name()).collect();
    left.sort();
    assert_eq!(left, ["imported.sqlite"]);
}

#[test]
fn again_changes_nothing() {
    let mac = Mac::complete();
    let library = mac.library();
    mac.migrate(&library);
    let first = contents(&library);
    let report = mac.migrate(&library);
    assert_eq!(contents(&library), first);
    assert_eq!((report.files.imported, report.files.duplicates), (0, 25));
    let present = |found| Tally {
        found,
        present: found,
        ..Tally::default()
    };
    assert_eq!(report.studies, present(4));
    assert_eq!(report.study_comments, present(1));
    assert_eq!(report.series_comments, present(1));
    assert_eq!(report.statuses, present(2));
    assert_eq!(report.locks, present(1));
    assert_eq!(report.key_images, present(3));
    assert_eq!(report.reports, present(1));
    assert_eq!(report.more_comments, present(1));
    assert_eq!(report.dates_added, present(4));
    assert_eq!(report.dates_opened, present(1));
    assert_eq!(report.roi_files, present(1));
    assert!(report.albums[..5].iter().all(|a| a.existing));
}

#[test]
fn changes_of_the_user_stay() {
    let mac = Mac::complete();
    let library = mac.library();
    mac.migrate(&library);
    let (one, two) = (study(&library, 1).id, study(&library, 2).id);
    library.set_study_comment(one, "").unwrap();
    library.set_status(one, StudyStatus::Empty).unwrap();
    library.set_locked(two, false).unwrap();
    let key = library.key_images(one).unwrap().remove(0);
    library.set_key_image(key.image, 0, false).unwrap();
    let albums = library.albums().unwrap();
    library.remove_from_album(albums[1].id, &[one]).unwrap();
    library.delete_album(albums[0].id).unwrap();
    library.rename_album(albums[2].id, "Renamed").unwrap();
    let changed = contents(&library);

    let report = mac.migrate(&library);
    assert_eq!(contents(&library), changed);
    assert_eq!(report.albums[0].outcome, AlbumOutcome::Deleted);

    // What is new in Horos still arrives.
    mac.sql(
        "UPDATE ZSTUDY SET ZCOMMENT = 'new in Horos' WHERE Z_PK IN (2, 3);
         UPDATE ZIMAGE SET ZSTOREDISKEYIMAGE = 1 WHERE Z_PK = 7;
         INSERT INTO Z_1STUDIES VALUES (1, 4);",
    );
    std::fs::write(mac.folder().join("REPORTS/report 1.rtf"), "{\\rtf1 two}").unwrap();
    library.set_study_comment(two, "mine").unwrap();
    let report = mac.migrate(&library);
    assert_eq!(
        (report.study_comments.taken, report.study_comments.kept),
        (1, 1)
    );
    assert_eq!(study(&library, 2).comment, "mine");
    assert_eq!(study(&library, 3).comment, "new in Horos");
    assert_eq!(report.key_images.taken, 1);
    assert_eq!(report.albums[1].studies.taken, 1);
    assert_eq!(report.reports.taken, 1);
    // Both versions of the report.
    let reports = library.attachments(one).unwrap();
    assert_eq!(reports.len(), 2);
    assert_eq!(std::fs::read(&reports[1].path).unwrap(), b"{\\rtf1 two}");
}

#[test]
fn the_library_wins() {
    let mac = Mac::complete();
    let library = mac.library();
    // The same study is there already, with other values.
    let slice = Slice::new(1, 1, 1);
    let path = mac.temp.path().join("other.dcm");
    slice.write(&path);
    let job = library.import(vec![path], Default::default()).unwrap();
    assert_eq!(job.wait().unwrap().imported, 1);
    let one = study(&library, 1).id;
    library.set_study_comment(one, "mine").unwrap();
    library.set_status(one, StudyStatus::Unread).unwrap();
    let album = library.create_album("Album A").unwrap();
    library.add_to_album(album, &[one]).unwrap();
    let smart = library
        .create_smart_album("Smart CT", &Default::default())
        .unwrap();

    let report = mac.migrate(&library);
    assert_eq!((report.files.imported, report.files.duplicates), (24, 1));
    assert_eq!((report.study_comments.kept, report.statuses.kept), (1, 1));
    let row = study(&library, 1);
    assert_eq!(
        (row.comment.as_str(), row.status),
        ("mine", StudyStatus::Unread)
    );
    let issue = report
        .issues
        .list
        .iter()
        .find(|i| i.kind == IssueKind::StudyComment);
    let issue = issue.unwrap();
    assert_eq!(
        (issue.study, issue.text.as_deref()),
        (Some(one), Some("größer Δ"))
    );
    // The ordinary album gained a study, and the smart one with another rule is untouched.
    let albums = library.albums().unwrap();
    assert_eq!((albums[0].id, albums[0].study_count), (album, 2));
    assert_eq!((albums[1].id, albums[1].study_count), (smart, 4));
    assert_eq!(albums[1].kind, AlbumKind::Smart(Default::default()));
    assert!(albums.iter().any(|a| a.name == "Smart CT (Horos)"));
    assert!(report.albums[0].existing);
    let first = contents(&library);
    mac.migrate(&library);
    assert_eq!(contents(&library), first);
}

#[test]
fn problems_with_files_are_listed() {
    let mac = Mac::complete();
    let outside = mac.temp.path().join("outside.dcm");
    let mut secret = Slice::new(9, 1, 1);
    secret.patient = "Other^Person".into();
    secret.write(&outside);
    std::fs::copy(&outside, mac.folder().join("beside.dcm")).unwrap();

    std::fs::remove_file(mac.file(1)).unwrap();
    std::fs::write(mac.file(2), b"not DICOM at all").unwrap();
    let bytes = std::fs::read(mac.file(3)).unwrap();
    std::fs::write(mac.file(3), &bytes[..bytes.len() - 20]).unwrap();
    let odd = [
        "../../beside.dcm",
        "..\\..\\beside.dcm",
        "..",
        "/etc/hosts",
        "C:\\Windows\\win.ini",
        "10000/7.dcm",
        "x\0y.dcm",
    ];
    for (row, path) in (4..).zip(odd) {
        let sql = "UPDATE ZIMAGE SET ZPATHNUMBER = NULL, ZPATHSTRING = ?2 WHERE Z_PK = ?1";
        mac.db().execute(sql, rusqlite::params![row, path]).unwrap();
    }
    mac.sql(
        "UPDATE ZIMAGE SET ZPATHNUMBER = NULL WHERE Z_PK = 11;
         UPDATE ZIMAGE SET ZPATHNUMBER = -12 WHERE Z_PK = 12;",
    );
    // A stray file, and one that was received but not taken in.
    secret.write(&mac.file(777));
    secret.write(&mac.folder().join("INCOMING.noindex/a.dcm"));

    let library = mac.library();
    let report = mac.migrate(&library);
    let f = report.files;
    // Number 1 was removed, and there is no "x\0y.dcm".
    assert_eq!((f.found, f.missing, f.no_path, f.failed), (25, 2, 2, 2));
    assert_eq!((f.outside, f.imported), (6, 13));
    // Numbers 4 to 12, which no row names now, and 777.
    assert_eq!((report.strays.images, report.strays.waiting), (10, 1));
    assert_eq!(report.stopped, None);
    let bad = kinds(&report)
        .into_iter()
        .filter(|k| {
            use IssueKind as K;
            matches!(
                k,
                K::FileMissing | K::NoPath | K::FileOutside | K::FileFailed(_)
            )
        })
        .count() as u64;
    assert_eq!(bad, f.missing + f.no_path + f.outside + f.failed);
    assert!(
        library
            .studies_by_study_instance_uid("2.25.9")
            .unwrap()
            .is_empty()
    );
    // The key image of a missing file is accounted for.
    assert_eq!(report.key_images.without_target, 2);
    assert_eq!(report.stopped, None);
}

#[cfg(unix)]
#[test]
fn links_lead_nowhere() {
    use std::os::unix::fs::symlink;
    let mac = Mac::filled();
    let other = mac.temp.path().join("other");
    Slice::new(1, 1, 1).write(&other.join("1.dcm"));
    Slice::new(9, 1, 1).write(&other.join("10001.dcm"));
    std::fs::remove_file(mac.file(1)).unwrap();
    symlink(other.join("1.dcm"), mac.file(1)).unwrap();
    // One that stays inside is followed.
    std::fs::rename(mac.file(2), mac.folder().join("moved.dcm")).unwrap();
    symlink("../../moved.dcm", mac.file(2)).unwrap();
    // A whole folder.
    symlink(&other, mac.folder().join("DATABASE.noindex/20000")).unwrap();
    mac.image(101, "2.25.9.1.1", 10_001);
    symlink(&other, mac.folder().join("REPORTS/x")).unwrap();
    mac.sql("UPDATE ZSTUDY SET ZREPORTURL = 'REPORTS/x/1.dcm' WHERE Z_PK = 2");
    let library = mac.library();
    let report = mac.migrate(&library);
    assert_eq!((report.files.outside, report.files.imported), (2, 23));
    assert!(kinds(&report).contains(&&IssueKind::ReportOutside));
    assert!(
        library
            .studies_by_study_instance_uid("2.25.9")
            .unwrap()
            .is_empty()
    );
}

#[test]
fn paths_of_a_mac() {
    let mac = Mac::complete();
    let set = |row: u32, path: &str| {
        let sql = "UPDATE ZIMAGE SET ZPATHNUMBER = NULL, ZPATHSTRING = ?2,
                   ZSTOREDINDATABASEFOLDER = 0 WHERE Z_PK = ?1";
        mac.db().execute(sql, rusqlite::params![row, path]).unwrap();
    };
    // Into this folder, where it was on the Mac.
    set(1, "/Users/x/Horos Data/DATABASE.noindex/10000/1.dcm");
    // Of another database: here the number belongs to another image.
    set(2, "/Volumes/y/Horos Data/DATABASE.noindex/10000/3.dcm");
    // Indexed where it is.
    set(4, "/Users/x/Desktop/4.dcm");
    // Not all files have the usual ending.
    std::fs::rename(mac.file(5), mac.file(5).with_extension("DCM")).unwrap();
    // A folder size of 1000.
    std::fs::create_dir(mac.folder().join("DATABASE.noindex/1000")).unwrap();
    let there = mac.folder().join("DATABASE.noindex/1000/6.dcm");
    std::fs::rename(mac.file(6), there).unwrap();
    // The database has composed letters, the disk decomposed ones.
    let reports = mac.folder().join("REPORTS");
    std::fs::write(reports.join("U\u{308}bung e\u{301}.rtf"), "x").unwrap();
    // Pages makes folders.
    std::fs::create_dir_all(reports.join("b.pages/Data")).unwrap();
    std::fs::write(reports.join("b.pages/index.xml"), "y").unwrap();
    std::fs::write(reports.join("b.pages/Data/1.jpg"), "z").unwrap();
    mac.sql(
        "UPDATE ZSTUDY SET ZREPORTURL = '/Users/x/Horos Data/REPORTS/Übung é.rtf' WHERE Z_PK = 2;
         UPDATE ZSTUDY SET ZREPORTURL = 'REPORTS/b.pages' WHERE Z_PK = 3;
         UPDATE ZSTUDY SET ZREPORTURL = 'https://example.org/1' WHERE Z_PK = 4;",
    );
    let library = mac.library();
    let report = mac.migrate(&library);
    assert_eq!((report.files.outside, report.files.imported), (2, 23));
    assert_eq!((report.reports.taken, report.reports.failed), (3, 1));
    assert!(kinds(&report).contains(&&IssueKind::ReportIsLink));
    let name = |number| {
        let mut all = library.attachments(study(&library, number).id).unwrap();
        assert_eq!(all.len(), 1);
        all.remove(0)
    };
    assert_eq!(name(2).name, "Übung é.rtf");
    let pages = name(3);
    assert_eq!(pages.name, "b.pages.zip");
    let mut zip = zip::ZipArchive::new(std::fs::File::open(pages.path).unwrap()).unwrap();
    let names: Vec<_> = zip.file_names().map(|n| n.unwrap().into_owned()).collect();
    assert_eq!(names, ["Data/1.jpg", "index.xml"]);
    let text = std::io::read_to_string(zip.by_index(0).unwrap()).unwrap();
    assert_eq!(text, "z");
    // Folders are recognised again, too.
    assert_eq!(mac.migrate(&library).reports.present, 3);
}

#[test]
fn frames_conflicts_and_patients() {
    let mac = Mac::filled();
    // One file with three frames has three rows. The second is a key image, and a fifth is
    // not there.
    mac.series(1, 3);
    let mut many = Slice::new(1, 3, 1);
    many.frames = 3;
    many.write(&mac.file(60));
    for (row, frame, key) in [(60, 0, 0), (61, 1, 1), (62, 2, 0), (63, 4, 1)] {
        mac.sql(&format!(
            "INSERT INTO ZIMAGE (Z_PK, ZSERIES, ZPATHNUMBER, ZFRAMEID, ZSTOREDISKEYIMAGE)
             VALUES ({row}, 103, 60, {frame}, {key})"
        ));
    }
    let uid = packed(&many.uid());
    let sql = "UPDATE ZIMAGE SET ZCOMPRESSEDSOPINSTANCEUID = ?1 WHERE Z_PK IN (60, 61, 63)";
    mac.db().execute(sql, [uid]).unwrap();
    // The library has another file for one image, and the same UIDs for another patient.
    let library = mac.library();
    let mut other = Slice::new(2, 1, 1);
    other.shade = 9;
    let path = mac.temp.path().join("shade.dcm");
    other.write(&path);
    let mut person = Slice::new(3, 1, 1);
    person.patient = "Somebody^Else".into();
    let person_path = mac.temp.path().join("person.dcm");
    person.write(&person_path);
    let job = library.import(vec![path, person_path], Default::default());
    assert_eq!(job.unwrap().wait().unwrap().imported, 2);
    mac.sql("UPDATE ZSTUDY SET ZCOMMENT = 'of patient 3' WHERE Z_PK = 3");

    let report = mac.migrate(&library);
    let f = report.files;
    assert_eq!((f.found, f.imported, f.conflicts), (25, 24, 1));
    assert_eq!((report.key_images.taken, report.key_images.failed), (1, 1));
    let keys = library.key_images(study(&library, 1).id).unwrap();
    assert_eq!((keys.len(), keys[0].source.frame), (1, 1));
    assert_eq!(library.conflicts().unwrap().len(), 1);
    let third = library.studies_by_study_instance_uid("2.25.3").unwrap();
    let comments: Vec<_> = third
        .iter()
        .map(|s| (s.patient_name.as_str(), s.comment.as_str()))
        .collect();
    assert_eq!(
        comments,
        [("Somebody^Else", ""), ("Test^Patient3", "of patient 3")]
    );
}

#[test]
fn rois_without_use_are_listed() {
    let mac = Mac::complete();
    write_roi(2, "2.25.2.50.1", "2.25.404", &mac.file(51));
    write_roi_with(2, "2.25.2.50.2", "2.25.2.1.1", &mac.file(52), b"no archive");
    mac.series(2, 50);
    mac.sql("UPDATE ZSERIES SET ZNAME = 'OsiriX ROI SR' WHERE Z_PK = 250");
    mac.image(250, "2.25.2.50.1", 51);
    mac.image(250, "2.25.2.50.2", 52);
    mac.image(250, "2.25.2.50.3", 53);
    let library = mac.library();
    let no = AtomicBool::new(false);
    let preview = mac.open(&library).preview(&library, &no, &mut |_| {});
    let preview = preview.unwrap();
    let report = mac.migrate(&library);
    assert_eq!(preview.rois, report.rois);
    let told = |i: &Issue| matches!(i.kind, IssueKind::RoiFile(_));
    assert_eq!(preview.issues.list.iter().filter(|i| told(i)).count(), 1);
    let r = report.roi_files;
    assert_eq!((r.found, r.taken, r.failed, r.without_target), (4, 2, 1, 1));
    let r = report.rois;
    assert_eq!((r.found, r.usable, r.without_image), (2, 1, 1));
    let kinds = kinds(&report);
    assert!(kinds.contains(&&IssueKind::RoiWithoutImage));
    assert!(kinds.iter().any(|k| matches!(k, IssueKind::RoiFile(_))));
}

/// Horos shows the ROIs of all files of an image, so all count.
#[test]
fn several_roi_files_of_one_image_all_count() {
    let mac = Mac::complete();
    write_roi(1, "2.25.1.50.2", "2.25.1.1.2", &mac.file(51));
    mac.image(150, "2.25.1.50.2", 51);
    let library = mac.library();
    let report = mac.migrate(&library);
    assert_eq!((report.rois.found, report.rois.usable), (2, 2));
    assert_eq!(
        library
            .files_by_sop_instance_uid("2.25.1.50.1")
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        library
            .files_by_sop_instance_uid("2.25.1.50.2")
            .unwrap()
            .len(),
        1
    );
}

/// Horos writes its file again under the same UID when the user draws something.
#[test]
fn rois_that_horos_has_changed_since_are_kept_apart() {
    let mac = Mac::complete();
    let library = mac.library();
    mac.migrate(&library);
    let ours = || {
        let file = library
            .files_by_sop_instance_uid("2.25.1.50.1")
            .unwrap()
            .remove(0);
        std::fs::read(file.path).unwrap()
    };
    let first = ours();
    let archive = include_bytes!("../../roi/tests/fixtures/all_types_v11.bin");
    write_roi_with(1, "2.25.1.50.1", "2.25.1.1.2", &mac.file(50), archive);
    // Also the third time, when the library has the new file already.
    for conflicts in [1, 0] {
        let no = AtomicBool::new(false);
        let preview = mac
            .open(&library)
            .preview(&library, &no, &mut |_| {})
            .unwrap();
        let report = mac.migrate(&library);
        assert_eq!(preview.rois, report.rois);
        assert_eq!(report.files.conflicts, conflicts);
        let r = report.rois;
        assert!(r.found > 1);
        assert_eq!((r.changed_in_horos, r.usable), (r.found, 0));
        assert_eq!((report.roi_files.kept, report.roi_files.present), (1, 0));
        assert!(kinds(&report).contains(&&IssueKind::RoisChanged));
        assert!(ours() == first);
        assert_eq!(library.conflicts().unwrap().len(), 1);
    }
}

/// Scanners number series as they like.
#[test]
fn images_in_a_series_with_the_number_of_rois_are_images() {
    let mac = Mac::complete();
    mac.sql("UPDATE ZSERIES SET ZID = 5002 WHERE Z_PK = 102");
    std::fs::create_dir_all(mac.folder().join("ROIs")).unwrap();
    std::fs::write(mac.folder().join("ROIs/2.25.1-0.dcm"), "old").unwrap();
    let report = mac.migrate(&mac.library());
    assert_eq!(report.roi_files, tally(1, 1));
    assert_eq!(report.strays.old_rois, 1);
}

#[test]
fn albums_with_one_name_stay_apart() {
    let mac = Mac::filled();
    mac.sql(
        "INSERT INTO ZALBUM (Z_PK, ZSMARTALBUM, ZNAME) VALUES (1, 0, 'X'), (2, 0, 'X'), (3, 0, '');
         INSERT INTO Z_1STUDIES VALUES (1, 1), (2, 2);",
    );
    let library = mac.library();
    for _ in 0..2 {
        mac.migrate(&library);
        let albums = library.albums().unwrap();
        let names: Vec<_> = albums
            .iter()
            .map(|a| (a.name.as_str(), a.study_count))
            .collect();
        assert_eq!(names, [("", 0), ("X", 1), ("X (Horos)", 1)]);
    }
}

/// The dates agree in the rule and the library, but one study has a wrong one in Horos.
#[test]
fn a_filter_with_another_result_is_not_used() {
    let mac = Mac::complete();
    mac.sql("UPDATE ZSTUDY SET ZDATE = 0 WHERE Z_PK = 4");
    let library = mac.library();
    let report = mac.migrate(&library);
    let result = &report.albums[4];
    let AlbumOutcome::Snapshot(album, NotExact::OtherResult) = result.outcome else {
        panic!("{result:?}")
    };
    assert_eq!(result.studies, tally(2, 2));
    let albums = library.albums().unwrap();
    let album = albums.iter().find(|a| a.id == album).unwrap();
    assert_eq!((&album.kind, album.study_count), (&AlbumKind::Manual, 2));
}

#[test]
fn dates_and_notes() {
    let mac = Mac::filled();
    mac.sql(
        "UPDATE ZSTUDY SET ZDATEADDED = 9e9, ZDATEOPENED = NULL WHERE Z_PK = 1;
         UPDATE ZSTUDY SET ZDATEADDED = -1e300 WHERE Z_PK = 2;
         UPDATE ZSERIES SET ZID = 4, ZNAME = 'Thorax', ZCOMMENT3 = 'third' WHERE Z_PK = 101;
         UPDATE ZSTUDY SET ZCOMMENT4 = 'fourth', ZCOMMENT2 = ' ' WHERE Z_PK = 1;",
    );
    let library = mac.library();
    let report = mac.migrate(&library);
    assert_eq!(
        (report.dates_added.failed, report.dates_added.taken),
        (2, 2)
    );
    assert_eq!(kinds(&report), [&IssueKind::BadDate; 2]);
    let one = study(&library, 1);
    assert_eq!(one.date_added, one.date_arrived);
    let notes = library.notes(one.id).unwrap();
    let notes: Vec<_> = notes
        .iter()
        .map(|n| (n.title.as_str(), n.text.as_str()))
        .collect();
    let expected = [
        ("Comment 4", "fourth"),
        ("Series 4 Thorax, comment 3", "third"),
    ];
    assert_eq!(notes, expected);

    // Nothing that has just arrived is proposed for deletion, however old it is.
    let policy = viewer_library::AutocleanPolicy {
        study_older_than_days: Some(1),
        ..Default::default()
    };
    assert!(library.propose_autoclean(&policy).unwrap().is_empty());
}

/// Cancelled at every step in turn, always on the same library.
#[test]
fn interrupted_imports_can_be_repeated() {
    let mac = Mac::complete();
    let whole = {
        let library = Library::open(mac.temp.path().join("whole")).unwrap();
        mac.migrate(&library);
        contents(&library)
    };
    let library = mac.library();
    let mut stops = 0;
    let mut limit = 0;
    loop {
        let source = mac.open(&library);
        let cancel = AtomicBool::new(false);
        let mut steps = 0;
        let result = migrate(&source, &library, &Options::default(), &cancel, &mut |_| {
            steps += 1;
            if steps > limit {
                cancel.store(true, Ordering::Relaxed);
            }
        });
        limit += 1;
        match result {
            Err(Error::Cancelled) => {}
            Err(e) => panic!("{e}"),
            Ok(report) => {
                assert!(report.adds_up(), "{report:?}");
                match report.stopped {
                    Some(StopReason::Cancelled) => stops += 1,
                    None => break,
                    other => panic!("{other:?}"),
                }
            }
        }
    }
    assert!(stops > 10, "{stops}");
    assert_eq!(contents(&library), whole);
}

#[test]
fn a_full_disk() {
    let mac = Mac::complete();
    let library = mac.library();
    let options = Options {
        min_free_bytes: u64::MAX,
        ..Options::default()
    };
    let no = AtomicBool::new(false);
    let source = mac.open(&library);
    let report = migrate(&source, &library, &options, &no, &mut |_| {}).unwrap();
    assert_eq!(report.stopped, Some(StopReason::DiskFull));
    assert!(report.adds_up());
    assert_eq!(
        (report.files.not_done, report.study_comments.not_done),
        (25, 1)
    );
    assert!(
        library
            .studies(&Default::default())
            .unwrap()
            .rows
            .is_empty()
    );
    assert_eq!(mac.migrate(&library).files.imported, 25);
}

/// The process ends without any warning, at different times.
#[test]
fn killed() {
    const FOLDER: &str = "MIGRATE_KILLED_CHILD";
    if let Some(folder) = std::env::var_os(FOLDER) {
        let folder = std::path::PathBuf::from(folder);
        let library = Library::open(folder.join("library")).unwrap();
        let work = records_dir(&library);
        let source = Source::open(&folder.join("disk"), &work, &Default::default()).unwrap();
        let no = AtomicBool::new(false);
        println!("ready");
        migrate(&source, &library, &Default::default(), &no, &mut |p| {
            println!("{p:?}");
        })
        .unwrap();
        return;
    }
    use std::io::{BufRead, BufReader};
    let mac = Mac::complete();
    let whole = {
        let library = Library::open(mac.temp.path().join("whole")).unwrap();
        mac.migrate(&library);
        contents(&library)
    };
    let mut killed = 0;
    // After this many lines of output, which come all through the import.
    for lines in [1, 3, 5, 6, 7, 8, 10, 12, 14, 16, 18, 20, 22, 24, 26] {
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "killed", "--nocapture"])
            .env(FOLDER, mac.temp.path())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        // Kept open until the end, or the child would stop because of that.
        let mut output = BufReader::new(child.stdout.take().unwrap()).lines();
        let ours = |l: &std::io::Result<String>| {
            l.as_ref()
                .is_ok_and(|l| l.contains("ready") || l.contains("Progress"))
        };
        let seen = output.by_ref().filter(ours).take(lines).count();
        assert!(seen > 0);
        child.kill().unwrap();
        killed += u32::from(!child.wait().unwrap().success());
    }
    assert!(killed > 5, "{killed}");
    let library = Library::open_within(
        mac.temp.path().join("library"),
        std::time::Duration::from_secs(10),
    );
    let library = library.unwrap();
    mac.migrate(&library);
    assert_eq!(contents(&library), whole);
    // Copies of the database that were left are gone.
    let left = records_dir(&library).read_dir().unwrap();
    let left = left.map(|e| e.unwrap().file_name().into_string().unwrap());
    assert!(!left.into_iter().any(|n| n.starts_with("temp-")));
}
