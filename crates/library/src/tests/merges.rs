//! Studies that are shown as one.

use std::process::Command;
use std::sync::atomic::AtomicU32;

use super::crash::Steps;
use super::lost::{copy_open, rebuild};
use super::taken_over::database;
use super::*;

/// Three studies: 1 and 2 of one patient, 3 of another. Study 1 has two images, 2 one with a
/// report of another kind, 3 one.
fn three() -> Setup {
    let t = Setup::new();
    let own = |d: Dicom| {
        d.set(0x0010, 0x0010, "PN", "Test^Anna")
            .set(0x0010, 0x0020, "LO", "A1")
    };
    t.add(
        "1a",
        &own(Dicom::new(1, 1, 1)).set(0x0020, 0x0052, "UI", "9.1"),
    );
    t.add(
        "1b",
        &own(Dicom::new(1, 1, 2)).set(0x0020, 0x0052, "UI", "9.1"),
    );
    let second = own(Dicom::new(2, 1, 1)).set(0x0008, 0x0020, "DA", "20240116");
    let second = second.set(0x0008, 0x1030, "LO", "Follow-up");
    t.add(
        "2",
        &second
            .set(0x0008, 0x0060, "CS", "PT")
            .set(0x0020, 0x0052, "UI", "9.2"),
    );
    t.add(
        "3",
        &Dicom::new(3, 1, 1).set(0x0008, 0x0020, "DA", "20240117"),
    );
    t.import();
    t
}

fn ids(library: &Library) -> [StudyId; 3] {
    ["1.1", "1.2", "1.3"].map(|uid| {
        let found = library.studies_by_study_instance_uid(uid).unwrap();
        assert_eq!(found.len(), 1);
        found[0].id
    })
}

fn listed(library: &Library, query: &StudyQuery) -> Vec<StudyRow> {
    let page = library.studies(query).unwrap();
    assert_eq!(page.rows.len(), page.total as usize);
    page.rows
}

fn list(library: &Library) -> Vec<StudyId> {
    let rows = listed(library, &StudyQuery::default());
    rows.iter().map(|r| r.id).collect()
}

/// Every row of every table that says something about studies.
fn everything(library: &Library) -> Vec<String> {
    let db = database(library);
    let mut out = Vec::new();
    for table in [
        "patient",
        "study",
        "series",
        "image",
        "key_image",
        "album",
        "album_study",
        "study_note",
        "attachment",
        "space_measure",
    ] {
        let mut query = db.prepare(&format!("SELECT * FROM {table}")).unwrap();
        let columns = query.column_count();
        let rows = query.query_map([], |r| {
            let values = (0..columns).map(|c| r.get::<_, rusqlite::types::Value>(c).unwrap());
            Ok(format!("{table} {:?}", values.collect::<Vec<_>>()))
        });
        out.extend(rows.unwrap().map(|r| r.unwrap()));
    }
    out
}

fn bytes(library: &Library) -> Vec<(PathBuf, Vec<u8>)> {
    let files = files_in(&library.root().join("files")).into_iter();
    files
        .map(|f| (f.clone(), std::fs::read(f).unwrap()))
        .collect()
}

#[test]
fn merged_is_one_study_and_undone_exactly() {
    let t = three();
    let [a, b, c] = ids(&t.library);
    t.library.set_study_comment(b, "of the second").unwrap();
    t.library.set_status(b, StudyStatus::Reviewed).unwrap();
    let album = t.library.create_album("Second").unwrap();
    t.library.add_to_album(album, &[b]).unwrap();
    let before = (everything(&t.library), bytes(&t.library));
    let rows = listed(&t.library, &StudyQuery::default());

    t.library.merge_studies(a, &[b]).unwrap();
    assert_eq!(list(&t.library), [c, a]);
    let shown = t.library.study(a).unwrap().unwrap();
    // By hand: 2 + 1 images in 1 + 1 series.
    assert_eq!(
        (shown.image_count, shown.series_count, shown.frame_count),
        (3, 2, 3)
    );
    assert_eq!(shown.modalities, ["CT", "PT"]);
    assert_eq!((shown.merged_count, shown.merged_patients), (1, false));
    assert_eq!(
        (shown.study_date.as_str(), shown.albums.as_str()),
        ("20240115", "Second")
    );
    assert_eq!(
        (shown.comment.as_str(), shown.status),
        ("", StudyStatus::Empty)
    );
    let series = t.library.series(a).unwrap();
    assert_eq!(series.len(), 2);
    assert!(series.iter().all(|s| s.study == a));
    assert!(series[0].merged_from.is_none());
    let from = series[1].merged_from.as_ref().unwrap();
    assert_eq!((from.study.id, from.other_patient), (b, false));
    let files = t.library.study_files(a).unwrap();
    let uids: Vec<_> = files
        .iter()
        .map(|f| f.study_instance_uid.clone().unwrap())
        .collect();
    assert_eq!(uids, ["1.1", "1.1", "1.2"]);
    assert_eq!(files.iter().map(|f| f.study).collect::<Vec<_>>(), [a, a, b]);
    assert_eq!(t.library.count_frames(&StudyQuery::default()).unwrap(), 4);
    // The part alone.
    assert_eq!(t.library.study(b).unwrap().unwrap().image_count, 1);
    assert_eq!(t.library.study_files(b).unwrap().len(), 1);
    assert_eq!((t.library.shown_in(b), t.library.shown_in(a)), (a, a));
    let parts = t.library.parts(a).unwrap();
    assert_eq!(parts.len(), 1);
    assert_eq!(parts[0].study, rows[1]);
    // Albums show it as what it is in.
    assert_eq!(t.library.albums().unwrap()[0].study_count, 1);
    let of_album = StudyQuery {
        album: Some(album),
        ..Default::default()
    };
    assert_eq!(listed(&t.library, &of_album)[0].id, a);
    // Separately as before.
    let separate = StudyQuery {
        separate: true,
        ..Default::default()
    };
    assert_eq!(listed(&t.library, &separate), rows);

    t.library.unmerge(&[b]).unwrap();
    assert_eq!((everything(&t.library), bytes(&t.library)), before);
    assert_eq!(listed(&t.library, &StudyQuery::default()), rows);
}

#[test]
fn what_is_found() {
    let t = three();
    let [a, b, c] = ids(&t.library);
    t.library.set_study_comment(b, "nodule").unwrap();
    t.library.merge_studies(a, &[b]).unwrap();
    let find = |f: StudyFilter| {
        let rows = listed(
            &t.library,
            &StudyQuery {
                filter: f,
                ..Default::default()
            },
        );
        rows.iter().map(|r| r.id).collect::<Vec<_>>()
    };
    let text = |text: &str| StudyFilter {
        text: text.into(),
        ..Default::default()
    };
    // By what any of them has, once.
    assert_eq!(find(text("follow")), [a]);
    assert_eq!(find(text("nodule")), [a]);
    assert_eq!(find(text("anna")), [a]);
    let of = |modality: &str| StudyFilter {
        modalities: vec![modality.into()],
        ..Default::default()
    };
    assert_eq!((find(of("PT")), find(of("CT"))), (vec![a], vec![c, a]));
    // Not the words of one with the modality of the other.
    assert!(
        find(StudyFilter {
            modalities: vec!["CT".into()],
            ..text("nodule")
        })
        .is_empty()
    );
    let day = |d: &str| StudyFilter {
        study_date: Some(DateRange::Between {
            from: Some(d.into()),
            to: Some(d.into()),
        }),
        ..Default::default()
    };
    assert_eq!(
        (find(day("20240115")), find(day("20240116"))),
        (vec![a], vec![a])
    );
    let commented = |has| StudyFilter {
        has_comment: Some(has),
        ..Default::default()
    };
    assert_eq!(
        (find(commented(true)), find(commented(false))),
        (vec![a], vec![c])
    );
    let images = StudyQuery {
        sort: StudySort::ImageCount,
        ..Default::default()
    };
    assert_eq!(listed(&t.library, &images)[0].id, a);
    let single = StudyQuery {
        one_of_each_patient: true,
        ..Default::default()
    };
    assert_eq!(listed(&t.library, &single).len(), 2);
    // The other studies of the patient, without those that are shown already.
    let same = t.library.studies_of_patient(a).unwrap();
    assert_eq!(same.iter().map(|s| s.id).collect::<Vec<_>>(), [a]);
    assert!(t.library.earlier_studies(a, 9).unwrap().is_empty());
    assert!(t.library.other_studies(a, 9).unwrap().is_empty());
}

#[test]
fn two_patients_are_marked_and_come_apart() {
    let t = three();
    let [a, b, c] = ids(&t.library);
    t.library.merge_studies(a, &[b]).unwrap();
    // With what was merged before.
    t.library.merge_studies(c, &[a]).unwrap();
    assert_eq!(list(&t.library), [c]);
    let row = t.library.study(c).unwrap().unwrap();
    assert_eq!(
        (row.image_count, row.merged_count, row.merged_patients),
        (4, 2, true)
    );
    assert_eq!(row.patient_name, "Test^Patient3");
    // Its own files first: reports take the patient from them.
    assert_eq!(t.library.study_files(c).unwrap()[0].study, c);
    let parts = t.library.parts(c).unwrap();
    assert_eq!(
        (parts.len(), parts[0].study.id, parts[0].parts[0].study.id),
        (1, a, b)
    );
    assert_eq!(parts[0].study.image_count, 2);
    let name = |id| t.library.study(id).unwrap().unwrap().patient_name;
    assert_eq!((name(a), name(b)), ("Test^Anna".into(), "Test^Anna".into()));

    // Nonsense changes nothing.
    assert!(matches!(
        t.library.merge_studies(c, &[b, a, c]),
        Err(Error::NothingToMerge)
    ));
    assert!(matches!(
        t.library.merge_studies(c, &[StudyId(99)]),
        Err(Error::NotFound(_))
    ));
    // Any of them names the whole.
    assert!(matches!(
        t.library.merge_studies(b, &[a]),
        Err(Error::NothingToMerge)
    ));

    t.library.unmerge(&[a]).unwrap();
    assert_eq!(list(&t.library), [c, a]);
    assert_eq!(t.library.study(a).unwrap().unwrap().merged_count, 1);
}

#[test]
fn later_images_go_to_the_study_of_their_files() {
    let t = three();
    let [a, b, _] = ids(&t.library);
    t.library.merge_studies(a, &[b]).unwrap();
    let own = |d: Dicom| {
        d.set(0x0010, 0x0010, "PN", "Test^Anna")
            .set(0x0010, 0x0020, "LO", "A1")
    };
    t.add("4", &own(Dicom::new(1, 1, 3)));
    let path = t.library.incoming_dir().join("x.dcm");
    own(Dicom::new(2, 1, 2)).write(&path);
    assert_eq!(t.import().imported, 1);
    match t.library.import_received(&path).unwrap() {
        Received::Imported { study, .. } => assert_eq!((study, t.library.shown_in(study)), (b, a)),
        other => panic!("{other:?}"),
    }
    assert_eq!(t.library.study(a).unwrap().unwrap().image_count, 5);
    t.library.unmerge(&[b]).unwrap();
    let count = |id| t.library.study(id).unwrap().unwrap().image_count;
    assert_eq!((count(a), count(b)), (3, 2));
}

#[test]
fn locked_deleted_and_cleaned_up() {
    let t = three();
    let [a, b, c] = ids(&t.library);
    t.library.set_locked(b, true).unwrap();
    assert!(matches!(t.library.merge_studies(a, &[b]), Err(Error::Locked(l)) if l == [b]));
    assert_eq!(list(&t.library).len(), 3);
    t.library.set_locked(b, false).unwrap();
    t.library.merge_studies(a, &[b]).unwrap();
    // The lock of a part holds for all.
    t.library.set_locked(b, true).unwrap();
    assert!(t.library.study(a).unwrap().unwrap().locked);
    let first = t.library.series(a).unwrap()[0].id;
    assert!(matches!(
        t.library.delete_studies(&[a]),
        Err(Error::Locked(_))
    ));
    assert!(matches!(
        t.library.delete_series(&[first]),
        Err(Error::Locked(_))
    ));
    assert!(matches!(t.library.unmerge(&[b]), Err(Error::Locked(_))));
    t.library.set_locked(a, false).unwrap();
    assert!(!t.library.study(a).unwrap().unwrap().locked);
    // Never proposed.
    database(&t.library)
        .execute("UPDATE study SET date_added = 5", [])
        .unwrap();
    let policy = AutocleanPolicy {
        min_free_bytes: Some(u64::MAX),
        ..Default::default()
    };
    let proposed = t.library.propose_autoclean(&policy).unwrap();
    assert_eq!(proposed.iter().map(|p| p.study).collect::<Vec<_>>(), [c]);
    assert_eq!(t.library.apply_autoclean(&[a, b]).unwrap().skipped, [a, b]);

    // Without images of its own it stays for the others.
    t.library.delete_series(&[first]).unwrap();
    let row = t.library.study(a).unwrap().unwrap();
    assert_eq!((row.image_count, row.merged_count), (1, 1));
    t.library.unmerge(&[b]).unwrap();
    assert_eq!(list(&t.library), [c, b]);
    assert_consistent(&t.library);
    t.library.merge_studies(c, &[b]).unwrap();
    let report = t.library.delete_studies(&[c]).unwrap();
    assert_eq!((report.studies, report.images), (2, 2));
    assert!(list(&t.library).is_empty());
    assert_consistent(&t.library);
}

/// The parts of a part go to the study above it when it has no images left.
#[test]
fn a_part_without_images_goes() {
    let t = three();
    let [a, b, c] = ids(&t.library);
    t.library.merge_studies(a, &[b]).unwrap();
    t.library.merge_studies(c, &[a]).unwrap();
    let of_a = t.library.series(a).unwrap()[0].id;
    t.library.delete_series(&[of_a]).unwrap();
    assert!(t.library.study(a).unwrap().is_none());
    let row = t.library.study(c).unwrap().unwrap();
    assert_eq!((row.image_count, row.merged_count), (2, 1));
    assert_eq!(t.library.parts(c).unwrap()[0].study.id, b);
    assert_consistent(&t.library);
}

#[test]
fn a_measurement_stays_with_the_images_it_was_made_in() {
    let t = three();
    let [a, b, _] = ids(&t.library);
    t.library.merge_studies(a, &[b]).unwrap();
    let measure = |uid: &str, space: &str| SpaceMeasure {
        uid: uid.into(),
        space: space.into(),
        points: vec![[1.0, 2.0, 3.0]],
        slab: 0.0,
        phase: None,
        name: String::new(),
        sight: None,
        shape: None,
    };
    let all = [
        measure("m1", "9.1"),
        measure("m2", "9.2"),
        measure("m3", "none"),
    ];
    t.library.change_space_measures(a, &all, &[]).unwrap();
    assert_eq!(t.library.space_measures(a).unwrap(), all);
    t.library.unmerge(&[b]).unwrap();
    let of = |id| {
        let all = t.library.space_measures(id).unwrap();
        all.into_iter().map(|m| m.uid).collect::<Vec<_>>()
    };
    assert_eq!(
        (of(a), of(b)),
        (vec!["m1".into(), "m3".into()], vec!["m2".to_string()])
    );
}

#[test]
fn it_survives_a_lost_database() {
    let t = three();
    let [a, b, c] = ids(&t.library);
    t.library.merge_studies(a, &[b]).unwrap();
    t.library.merge_studies(c, &[a]).unwrap();
    let root = t.dir.path().join("killed");
    copy_open(&t.library, &root);
    // Nothing of the database is left.
    for name in ["library.sqlite", "library.sqlite-wal", "library.sqlite-shm"] {
        let _ = std::fs::remove_file(root.join(name));
    }
    rebuild(&root);
    let library = Library::open(&root).unwrap();
    let [a, b, c] = ids(&library);
    assert_eq!(list(&library), [c]);
    let parts = library.parts(c).unwrap();
    assert_eq!((parts[0].study.id, parts[0].parts[0].study.id), (a, b));
    library.unmerge(&[a]).unwrap();
    library.unmerge(&[b]).unwrap();
    assert_eq!(list(&library).len(), 3);
    let made = library.back_up(Duration::ZERO, &std::sync::atomic::AtomicBool::new(false));
    assert_eq!(made.unwrap(), BackedUp::Made);

    // One that was undone does not come back with an older copy of the database.
    let t = three();
    let [a, b, _] = ids(&t.library);
    t.library.merge_studies(a, &[b]).unwrap();
    let made = t
        .library
        .back_up(Duration::ZERO, &std::sync::atomic::AtomicBool::new(false));
    assert_eq!(made.unwrap(), BackedUp::Made);
    t.library.unmerge(&[b]).unwrap();
    let root = t.dir.path().join("killed");
    copy_open(&t.library, &root);
    std::fs::write(root.join("library.sqlite"), "damaged".repeat(1000)).unwrap();
    let _ = std::fs::remove_file(root.join("library.sqlite-wal"));
    assert!(rebuild(&root).backup.is_some());
    assert_eq!(list(&Library::open(&root).unwrap()).len(), 3);

    // Whatever is in the file, there is no circle and no part of nothing.
    let t = three();
    let [a, b, _] = ids(&t.library);
    t.library.merge_studies(a, &[b]).unwrap();
    let file = t.library.root().join("library.merges");
    let text = std::fs::read_to_string(&file).unwrap();
    let mut links: Vec<serde_json::Value> = serde_json::from_str(&text).unwrap();
    let mut back = links[0].clone();
    back["part"] = links[0]["into"].clone();
    back["into"] = links[0]["part"].clone();
    let mut gone = back.clone();
    gone["into"] = serde_json::json!(["nobody", "1.9"]);
    links.extend([back, gone]);
    let root = t.dir.path().join("killed");
    copy_open(&t.library, &root);
    std::fs::write(
        root.join("library.merges"),
        serde_json::to_vec(&links).unwrap(),
    )
    .unwrap();
    let _ = std::fs::remove_file(root.join("library.sqlite"));
    let _ = std::fs::remove_file(root.join("library.sqlite-wal"));
    rebuild(&root);
    assert_eq!(list(&Library::open(&root).unwrap()).len(), 2);
}

/// Runs in a process of its own and is killed at the step given.
#[test]
#[ignore = "started by killed_while_merging"]
fn child() {
    let Ok(root) = std::env::var("VIEWER_MERGE_ROOT") else {
        return;
    };
    let at: u32 = std::env::var("VIEWER_MERGE_STEP").unwrap().parse().unwrap();
    let fs = Steps(AtomicU32::new(0), move |n| {
        if n == at {
            std::process::abort();
        }
    });
    let library = Library::open_with(Path::new(&root), Box::new(fs)).unwrap();
    let [a, b, _] = ids(&library);
    library.merge_studies(a, &[b]).unwrap();
    std::fs::write(Path::new(&root).join("merged"), "").unwrap();
    library.unmerge(&[b]).unwrap();
}

/// Merged or not, but never half, and what is beside the database never claims more.
#[test]
fn killed_while_merging() {
    let t = three();
    let [a, b, c] = ids(&t.library);
    let (mut apart, mut merged) = (0, 0);
    for step in 0.. {
        let root = t.dir.path().join(format!("step-{step}"));
        copy_open(&t.library, &root);
        let done = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "tests::merges::child", "--ignored"])
            .env("VIEWER_MERGE_ROOT", &root)
            .env("VIEWER_MERGE_STEP", step.to_string())
            .output()
            .unwrap();
        let file = std::fs::read_to_string(root.join("library.merges")).unwrap_or_default();
        let claims = file.contains("into");
        let library = Library::open(&root).unwrap();
        assert!(library.loss().is_none());
        let now = list(&library);
        if now == [c, a] {
            assert_eq!(library.study(a).unwrap().unwrap().image_count, 3);
            merged += 1;
        } else {
            assert_eq!(now, [c, b, a]);
            assert!(!claims, "step {step}");
            apart += 1;
        }
        assert_consistent(&library);
        // Opening has brought the file up to date.
        let file = std::fs::read_to_string(root.join("library.merges")).unwrap_or_default();
        assert_eq!(file.contains("into"), now == [c, a]);
        if done.status.success() {
            assert_eq!(now, [c, b, a]);
            break;
        }
    }
    println!("killed with {apart} apart, {merged} merged");
    assert!(apart > 5 && merged > 1);
}

/// What is told to other systems is what the files say, whatever is shown as one here.
#[test]
fn objects_are_those_of_the_study_alone() {
    let t = three();
    let [first, second, third] = ids(&t.library);
    let before = t.library.objects(first).unwrap();
    t.library.merge_studies(first, &[second, third]).unwrap();
    let uids = |study| -> Vec<String> {
        let all = t.library.objects(study).unwrap().into_iter();
        all.map(|o| o.sop_instance_uid).collect()
    };
    assert_eq!(t.library.objects(first).unwrap(), before);
    assert_eq!(
        [uids(first).len(), uids(second).len(), uids(third).len()],
        [2, 1, 1]
    );
    assert_eq!(t.library.objects(second).unwrap()[0].modality, "PT");
    assert_eq!(before[0].instance_number, Some(1));
    assert!(
        before
            .iter()
            .all(|o| o.series_instance_uid == before[0].series_instance_uid)
    );
    assert!((before[0].rows > 0) && (before[0].frames == 1));
    assert!(t.library.objects(StudyId(999)).unwrap().is_empty());
}
