//! Lists, albums, deletion and thumbnails.

use super::*;

pub(super) fn find(library: &Library, filter: StudyFilter) -> u32 {
    let query = StudyQuery {
        filter,
        ..Default::default()
    };
    library.studies(&query).unwrap().total
}

fn text(s: &str) -> StudyFilter {
    StudyFilter {
        text: s.into(),
        ..Default::default()
    }
}

/// Three studies with names in different scripts.
fn three() -> Setup {
    let t = Setup::new();
    let utf8 = |d: Dicom| d.set(0x0008, 0x0005, "CS", "ISO_IR 192");
    t.add(
        "1",
        &utf8(Dicom::new(1, 1, 1))
            .set(0x0010, 0x0010, "PN", "Müller^Jürgen")
            .set(0x0008, 0x1030, "LO", "Schädel 100%"),
    );
    t.add(
        "2",
        &utf8(Dicom::new(2, 1, 1))
            .set(0x0010, 0x0010, "PN", "Yamada^Tarou=山田^太郎=やまだ^たろう")
            .set(0x0008, 0x0060, "CS", "MR")
            .set(0x0008, 0x0050, "SH", "ACC-7")
            .set(0x0008, 0x0020, "DA", "20200301"),
    );
    t.add(
        "3",
        &utf8(Dicom::new(3, 1, 1))
            .set(0x0010, 0x0010, "PN", "ПЕТРОВ^Пётр")
            .set(0x0008, 0x0020, "DA", ""),
    );
    assert_eq!(t.import().imported, 3);
    t
}

#[test]
fn a_search_looks_into_all_texts() {
    let t = Setup::new();
    let file = Dicom::new(1, 1, 1)
        .set(0x0008, 0x0005, "CS", "ISO_IR 192")
        .set(0x0008, 0x0090, "PN", "Übermann^Otto")
        .set(0x0008, 0x1050, "PN", "Weber^Eva")
        .set(0x0008, 0x0080, "LO", "Klinik am See")
        .set(0x0020, 0x0010, "SH", "ST-55")
        .set(0x0008, 0x0060, "CS", "MR");
    t.add("1", &file);
    t.add("2", &Dicom::new(2, 1, 1));
    t.import();
    let id = t.library.studies(&StudyQuery::default()).unwrap().rows;
    let id = id.iter().find(|r| r.study_id == "ST-55").unwrap().id;
    t.library.set_more_comment(id, 3, "Zweitmeinung").unwrap();
    let all = |s: &str| StudyFilter {
        all_texts: true,
        ..text(s)
    };
    for (words, wide, narrow) in [
        ("ubermann", 1, 0),
        ("WEBER", 1, 0),
        ("klinik see", 1, 0),
        ("st-55", 1, 0),
        ("mr", 1, 0),
        // A part of a modality is none.
        ("m weber", 1, 0),
        ("zweitmein", 1, 0),
        ("weber nobody", 0, 0),
    ] {
        assert_eq!(find(&t.library, all(words)), wide, "{words}");
        // Albums that were made before find what they did.
        assert_eq!(find(&t.library, text(words)), narrow, "{words}");
    }
    let stored = serde_json::to_string(&text("weber")).unwrap();
    assert!(!stored.contains("all_texts"));
}

#[test]
fn the_first_with_a_name_is_found_in_every_order() {
    let t = three();
    let query = StudyQuery::default();
    let rows = t.library.studies(&query).unwrap().rows;
    for (typed, name) in [
        ("m", Some("Müller")),
        ("MULLER, J", Some("Müller")),
        ("muller ", Some("Müller")),
        ("петр", Some("ПЕТРОВ")),
        ("yama", Some("Yamada")),
        // Not in the middle, and nothing for nothing.
        ("uller", None),
        ("mull ", None),
        (" ", None),
        ("", None),
    ] {
        for descending in [false, true] {
            let query = StudyQuery {
                descending,
                ..query.clone()
            };
            let rows = t.library.studies(&query).unwrap().rows;
            let found = t.library.first_named(&query, typed).unwrap();
            let found = found.map(|(place, study)| {
                assert_eq!(rows[place as usize].id, study);
                rows[place as usize].patient_name.clone()
            });
            assert_eq!(found.is_some(), name.is_some(), "{typed}");
            assert!(found.zip(name).is_none_or(|(f, n)| f.starts_with(n)));
        }
    }
    assert_eq!(rows.len(), 3);
}

#[test]
fn search_ignores_case_and_accents_in_all_scripts() {
    let t = three();
    for (words, count) in [
        ("", 3),
        ("muller", 1),
        ("JÜRGEN müll", 1),
        ("山田", 1),
        ("やまだ", 1),
        ("петр", 1),
        ("Петр Петров", 1),
        ("id", 3),
        ("acc-7", 1),
        ("schadel", 1),
        ("100%", 1),
        ("%", 1),
        ("_", 0),
        ("' OR 1=1", 0),
        ("muller 山田", 0),
    ] {
        assert_eq!(find(&t.library, text(words)), count, "{words}");
    }
    let f = StudyFilter {
        modalities: vec!["mr".into(), "PT".into()],
        ..Default::default()
    };
    assert_eq!(find(&t.library, f), 1);
    let dates = |from: Option<&str>, to: Option<&str>| StudyFilter {
        study_date: Some(DateRange::Between {
            from: from.map(Into::into),
            to: to.map(Into::into),
        }),
        ..Default::default()
    };
    assert_eq!(find(&t.library, dates(None, None)), 2);
    assert_eq!(
        find(&t.library, dates(Some("20200301"), Some("20200301"))),
        1
    );
    assert_eq!(find(&t.library, dates(Some("20210101"), None)), 1);
    assert_eq!(find(&t.library, dates(Some("rubbish"), None)), 0);
    let recent = StudyFilter {
        study_date: Some(DateRange::LastDays(30)),
        ..Default::default()
    };
    assert_eq!(find(&t.library, recent), 0);
    let added = StudyFilter {
        added_within_days: Some(1),
        opened_within_days: None,
        locked: Some(false),
        ..Default::default()
    };
    assert_eq!(find(&t.library, added), 3);
}

#[test]
fn sorting_and_paging() {
    let t = three();
    let ids = |sort, descending| {
        let query = StudyQuery {
            sort,
            descending,
            ..Default::default()
        };
        let rows = t.library.studies(&query).unwrap().rows;
        rows.into_iter().map(|r| r.patient_id).collect::<Vec<_>>()
    };
    assert_eq!(ids(StudySort::PatientName, false), ["ID1", "ID2", "ID3"]);
    // Without a date last, both ways.
    assert_eq!(ids(StudySort::StudyDate, true), ["ID1", "ID2", "ID3"]);
    assert_eq!(ids(StudySort::StudyDate, false), ["ID2", "ID1", "ID3"]);
    for sort in [
        StudySort::PatientId,
        StudySort::BirthDate,
        StudySort::Description,
        StudySort::Modality,
        StudySort::AccessionNumber,
        StudySort::Status,
        StudySort::Comment,
        StudySort::DateAdded,
        StudySort::DateOpened,
        StudySort::ImageCount,
        StudySort::SeriesCount,
        StudySort::Locked,
        StudySort::ReferringPhysician,
        StudySort::Institution,
    ] {
        assert_eq!(ids(sort, true).len(), 3);
    }
    let all = StudyQuery::default();
    let rows = t.library.studies(&all).unwrap().rows;
    let images: u64 = rows.iter().map(|r| u64::from(r.frame_count)).sum();
    assert_eq!(t.library.count_frames(&all).unwrap(), images);
    let one = StudyQuery {
        filter: StudyFilter {
            patient_id: "ID2".into(),
            ..Default::default()
        },
        ..all
    };
    let two = rows.iter().find(|r| r.patient_id == "ID2").unwrap();
    // Some that were chosen, and all else still applies.
    let chosen = |only: Vec<StudyId>, id: &str| {
        let query = StudyQuery {
            only: Some(only),
            filter: StudyFilter {
                patient_id: id.into(),
                ..Default::default()
            },
            ..Default::default()
        };
        let list = t.library.studies(&query).unwrap();
        assert_eq!(list.total as usize, list.rows.len());
        list.rows.into_iter().map(|r| r.id).collect::<Vec<_>>()
    };
    assert_eq!(chosen(vec![two.id], ""), [two.id]);
    assert_eq!(chosen(vec![two.id], "ID1"), []);
    assert_eq!(chosen(rows.iter().map(|r| r.id).collect(), "").len(), 3);
    assert_eq!(chosen(Vec::new(), ""), []);
    assert_eq!(
        t.library.count_frames(&one).unwrap(),
        u64::from(two.frame_count)
    );
    let page = t
        .library
        .studies(&StudyQuery {
            sort: StudySort::PatientId,
            descending: false,
            offset: 1,
            limit: Some(1),
            ..Default::default()
        })
        .unwrap();
    assert_eq!((page.total, page.rows.len()), (3, 1));
    assert_eq!(page.rows[0].patient_id, "ID2");
    assert_eq!(t.library.modalities().unwrap(), ["CT", "MR"]);
}

#[test]
fn studies_belong_to_a_patient() {
    let t = Setup::new();
    // One UID for two people, and one person written in two ways.
    t.add("1", &Dicom::new(1, 1, 1));
    t.add(
        "2",
        &Dicom::new(1, 1, 2).set(0x0010, 0x0010, "PN", "TEST PATIENT1"),
    );
    t.add("3", &Dicom::new(1, 1, 3).set(0x0010, 0x0010, "PN", "Other"));
    t.add(
        "4",
        &Dicom::new(9, 1, 1)
            .set(0x0010, 0x0010, "PN", "Other")
            .set(0x0010, 0x0020, "LO", "ID1"),
    );
    t.import();
    let mut rows = t.library.studies(&StudyQuery::default()).unwrap().rows;
    rows.sort_by_key(|r| (r.patient, r.image_count));
    assert_eq!(rows.len(), 3);
    let others = rows.iter().filter(|r| r.patient_name == "Other");
    let patients: Vec<_> = others.map(|r| r.patient).collect();
    assert_eq!(patients.len(), 2);
    assert_eq!(patients[0], patients[1]);
    for row in &rows {
        let all = t.library.studies_of_patient(row.id).unwrap();
        let same = rows.iter().filter(|r| r.patient == row.patient);
        assert_eq!(all.len(), same.count());
        assert!(all.iter().all(|r| r.patient == row.patient));
    }
}

#[test]
fn studies_that_name_nobody_have_nothing_in_common() {
    let t = Setup::new();
    for study in 1..=2 {
        let nobody = Dicom::new(study, 1, 1)
            .set(0x0010, 0x0010, "PN", "")
            .set(0x0010, 0x0020, "LO", "");
        t.add(&study.to_string(), &nobody);
    }
    t.import();
    let rows = t.library.studies(&StudyQuery::default()).unwrap().rows;
    assert_eq!(rows.len(), 2);
    for row in rows {
        let all = t.library.studies_of_patient(row.id).unwrap();
        assert_eq!(all.iter().map(|r| r.id).collect::<Vec<_>>(), [row.id]);
    }
}

#[test]
fn series_are_grouped_for_display() {
    let t = Setup::new();
    let echo = |n: u32, te: &str| Dicom::new(1, 1, n).set(0x0018, 0x0081, "DS", te);
    for n in 0..3 {
        t.add(&format!("a{n}"), &echo(n + 1, "10"));
        t.add(&format!("b{n}"), &echo(n + 11, "20.50"));
    }
    let scout = |series, n| Dicom::new(1, series, n).set(0x0008, 0x103E, "LO", "Scout");
    t.add("c1", &scout(2, 1));
    t.add("c2", &scout(3, 1));
    // One series with another matrix.
    t.add("d1", &Dicom::new(1, 4, 1));
    t.add("d2", &Dicom::new(1, 4, 2).size(8, 8));
    t.add("e1", &Dicom::new(1, 5, 1).frames(3));
    t.add("e2", &Dicom::new(1, 5, 2).frames(2));
    t.add(
        "r",
        &Dicom::new(1, 6, 1)
            .set(0x0008, 0x0060, "CS", "SR")
            .without(0x7FE0, 0x0010),
    );
    assert_eq!(t.import().imported, 13);
    let study = t.only_study();
    assert_eq!(study.modalities, ["CT", "SR"]);
    let series = t.library.series(study.id).unwrap();
    let seen: Vec<_> = series
        .iter()
        .map(|s| (s.split_label.as_str(), s.image_count, s.frame_count))
        .collect();
    assert_eq!(
        seen,
        [
            ("TE 10", 3, 3),
            ("TE 20.5", 3, 3),
            ("Localizers", 2, 2),
            ("Part 1", 1, 1),
            ("Part 2", 1, 1),
            ("Image 1", 1, 3),
            ("Image 2", 1, 2),
            ("", 1, 0),
        ]
    );
    // The real UIDs stay visible.
    assert_eq!(
        series[0].series_instance_uids,
        series[1].series_instance_uids
    );
    assert_eq!(series[2].series_instance_uids, ["1.1.2", "1.1.3"]);
    assert_eq!(series[2].description, "Localizers");
    assert_eq!(series[7].representative, None);
    assert_eq!((study.series_count, study.image_count), (8, 13));
    assert_consistent(&t.library);
}

#[test]
fn a_group_is_split_when_later_images_differ() {
    let t = Setup::new();
    t.add("1", &Dicom::new(1, 1, 1));
    t.add("2", &Dicom::new(1, 1, 2));
    t.import();
    let study = t.only_study().id;
    let before = t.library.series(study).unwrap();
    assert_eq!(before.len(), 1);
    t.library.set_series_comment(before[0].id, "first").unwrap();
    let sagittal = |n| Dicom::new(1, 1, n).set(0x0020, 0x0037, "DS", "0\\1\\0\\0\\0\\-1");
    t.add("3", &sagittal(3));
    t.add("4", &sagittal(4));
    t.import();
    let after = t.library.series(study).unwrap();
    assert_eq!(after.len(), 2);
    assert_eq!(
        (after[0].id, after[0].comment.as_str()),
        (before[0].id, "first")
    );
    assert_eq!((after[0].image_count, after[1].image_count), (2, 2));
}

#[test]
fn frames_are_in_display_order() {
    let t = Setup::new();
    for (n, z) in [(1, 5.0), (2, 0.0), (3, -2.5)] {
        t.add(&n.to_string(), &Dicom::new(1, 1, n).position(z));
    }
    t.import();
    let study = t.only_study().id;
    let series = &t.library.series(study).unwrap()[0];
    let entries = t.library.frame_entries(series.id).unwrap();
    let numbers = |e: &[FrameEntry]| e.iter().map(|e| e.instance_number).collect::<Vec<_>>();
    // From the head to the feet, as the images are numbered.
    assert_eq!(numbers(&entries), [Some(1), Some(2), Some(3)]);
    let before = t.library.frame_entries_before(series.id).unwrap();
    assert_eq!(numbers(&before), [Some(3), Some(2), Some(1)]);
    assert_eq!(series.representative.as_ref(), Some(&entries[1]));

    t.library.set_key_image(entries[0].image, 0, true).unwrap();
    t.library.set_key_image(entries[0].image, 0, true).unwrap();
    let missing = t.library.set_key_image(entries[0].image, 1, true);
    assert!(matches!(missing, Err(Error::NotFound(_))));
    let keys = t.library.key_images(study).unwrap();
    assert_eq!(keys.len(), 1);
    assert!(keys[0].key_image && keys[0].image == entries[0].image);
    assert_eq!(t.only_study().key_image_count, 1);
    t.library.set_key_image(entries[0].image, 0, false).unwrap();
    assert!(t.library.key_images(study).unwrap().is_empty());
    // All or none.
    let mut all: Vec<_> = entries.iter().map(|e| (e.image, 0)).collect();
    t.library.set_key_images(all.clone(), true).unwrap();
    assert_eq!(t.library.key_images(study).unwrap().len(), 3);
    all.push((entries[0].image, 1));
    assert!(t.library.set_key_images(all, false).is_err());
    assert_eq!(t.library.key_images(study).unwrap().len(), 3);
}

#[test]
fn files_without_identifiers() {
    let t = Setup::new();
    let bare = |n| {
        let d = Dicom::new(1, 1, n).without(0x0008, 0x0018);
        d.without(0x0020, 0x000D).without(0x0020, 0x000E)
    };
    t.add("1", &bare(1));
    t.add("2", &bare(2));
    assert_eq!(t.import().imported, 2);
    assert_eq!(t.import().duplicates, 2);
    let study = t.only_study();
    assert_eq!(study.study_instance_uid, None);
    let series = t.library.series(study.id).unwrap();
    assert_eq!((series.len(), series[0].series_instance_uids.len()), (1, 0));
}

#[test]
fn albums() {
    let t = three();
    let rows = t.library.studies(&StudyQuery::default()).unwrap().rows;
    let manual = t.library.create_album("Teaching").unwrap();
    t.library
        .add_to_album(manual, &[rows[0].id, rows[1].id])
        .unwrap();
    t.library.add_to_album(manual, &[rows[0].id]).unwrap();
    t.library.remove_from_album(manual, &[rows[1].id]).unwrap();
    let filter = StudyFilter {
        modalities: vec!["MR".into()],
        ..Default::default()
    };
    let smart = t.library.create_smart_album("MR", &filter).unwrap();
    let albums = t.library.albums().unwrap();
    assert_eq!((albums[0].study_count, albums[1].study_count), (1, 1));
    assert_eq!(albums[1].kind, AlbumKind::Smart(filter));
    let in_album = |album| {
        let query = StudyQuery {
            album: Some(album),
            ..Default::default()
        };
        t.library.studies(&query).unwrap().rows
    };
    assert_eq!(in_album(smart)[0].patient_id, "ID2");
    assert_eq!(in_album(manual)[0].id, rows[0].id);
    let wrong = t.library.add_to_album(smart, &[rows[0].id]);
    assert!(matches!(wrong, Err(Error::WrongAlbumKind)));
    // A condition from a newer version must not widen the album.
    let db = rusqlite::Connection::open(t.library.root().join("library.sqlite")).unwrap();
    db.execute(
        "UPDATE album SET filter = '{\"new\":1}' WHERE id = ?1",
        [smart],
    )
    .unwrap();
    assert_eq!(t.library.albums().unwrap()[1].kind, AlbumKind::Unreadable);
    assert!(in_album(smart).is_empty());
    t.library.delete_album(manual).unwrap();
    t.library.rename_album(smart, "Other").unwrap();
    assert_eq!(t.library.albums().unwrap()[0].name, "Other");
    assert_eq!(find(&t.library, StudyFilter::default()), 3);
}

#[test]
fn deletion_spares_locked_studies() {
    let t = three();
    let rows = t.library.studies(&StudyQuery::default()).unwrap().rows;
    let ids: Vec<_> = rows.iter().map(|r| r.id).collect();
    t.library.set_locked(ids[1], true).unwrap();
    let refused = t.library.delete_studies(&ids);
    assert!(matches!(refused, Err(Error::Locked(l)) if l == [ids[1]]));
    let series = t.library.series(ids[1]).unwrap()[0].id;
    assert!(matches!(
        t.library.delete_series(&[series]),
        Err(Error::Locked(_))
    ));
    assert_eq!(find(&t.library, StudyFilter::default()), 3);

    let entry = t.library.series(ids[0]).unwrap()[0]
        .representative
        .clone()
        .unwrap();
    let picture = t.library.thumbnail(entry.image, 0).unwrap();
    assert_eq!((picture.width, picture.height), (4, 4));
    assert_eq!(files_in(&t.library.root().join("thumbs")).len(), 1);
    // From the cache, without the file.
    std::fs::rename(&entry.source.path, t.dir.path().join("aside")).unwrap();
    assert_eq!(t.library.thumbnail(entry.image, 0).unwrap(), picture);
    std::fs::rename(t.dir.path().join("aside"), &entry.source.path).unwrap();
    assert!(matches!(
        t.library.thumbnail(entry.image, 1),
        Err(Error::NotFound(_))
    ));

    let report = t.library.delete_studies(&[ids[0]]).unwrap();
    assert_eq!(
        (report.studies, report.images, report.files_removed),
        (1, 1, 1)
    );
    assert!(files_in(&t.library.root().join("thumbs")).is_empty());
    let series = t.library.series(ids[2]).unwrap()[0].id;
    assert_eq!(t.library.delete_series(&[series]).unwrap().studies, 1);
    assert_eq!(find(&t.library, StudyFilter::default()), 1);
    assert_consistent(&t.library);
}

#[test]
fn each_patient_can_be_listed_once() {
    let t = Setup::new();
    let study = |n: u32, who: &str, date: &str, what: &str| {
        let file = Dicom::new(n, 1, 1)
            .set(0x0010, 0x0010, "PN", who)
            .set(0x0010, 0x0020, "LO", who)
            .set(0x0008, 0x0020, "DA", date)
            .set(0x0008, 0x1030, "LO", what);
        t.add(&n.to_string(), &file);
    };
    study(1, "ONE", "20200101", "old knee");
    study(2, "ONE", "20230101", "new chest");
    study(3, "ONE", "20210101", "knee");
    study(4, "TWO", "20220101", "knee");
    // They name nobody, so nobody knows whether they belong together.
    study(5, "", "20190101", "knee");
    study(6, "", "20180101", "knee");
    t.import();
    let list = |text_of: &str, offset| {
        let query = StudyQuery {
            filter: text(text_of),
            sort: StudySort::StudyDate,
            offset,
            limit: Some(3),
            one_of_each_patient: true,
            ..Default::default()
        };
        let page = t.library.studies(&query).unwrap();
        let dates = page.rows.iter().map(|r| r.study_date[..4].to_owned());
        (dates.collect::<Vec<_>>(), page.total)
    };
    assert_eq!(
        list("", 0),
        (vec!["2023".into(), "2022".into(), "2019".into()], 4)
    );
    assert_eq!(list("", 3), (vec!["2018".into()], 4));
    // The latest one of those that match.
    assert_eq!(list("knee", 0).0, ["2022", "2021", "2019"]);
}

#[test]
fn patients_of_one_name_are_found() {
    let t = Setup::new();
    let people = [("MUSTER^EVA", "A"), ("Muster^Eva", "B"), ("TEST^EVA", "C")];
    let nameless = [("", "D"), ("", "E")];
    for (n, (name, id)) in (1..).zip(people.into_iter().chain(nameless)) {
        let file = Dicom::new(n, 1, 1)
            .set(0x0010, 0x0010, "PN", name)
            .set(0x0010, 0x0020, "LO", id);
        t.add(id, &file);
    }
    t.import();
    let rows = t.library.studies(&StudyQuery::default()).unwrap().rows;
    let of = |ids: &[&str]| -> Vec<_> {
        let of = |id: &&str| rows.iter().find(|r| r.patient_id == *id).unwrap().patient;
        let mut found: Vec<_> = ids.iter().map(of).collect();
        found.sort();
        found
    };
    let all = of(&["A", "B", "C", "D", "E"]);
    assert_eq!(t.library.namesakes(&all).unwrap(), of(&["A", "B"]));
    // Also when the other one is not on the screen.
    assert_eq!(t.library.namesakes(&of(&["B", "C"])).unwrap(), of(&["B"]));
    assert_eq!(t.library.namesakes(&[]).unwrap(), []);
}

#[test]
fn a_large_picture_belongs_to_the_files_of_its_series() {
    let t = Setup::new();
    for image in 1..=3 {
        t.add(&image.to_string(), &Dicom::new(1, 1, image));
    }
    t.add("other", &Dicom::new(1, 2, 1));
    t.import();
    let study = t.only_study().id;
    let series = t.library.series(study).unwrap();
    let (series, other) = (series[0].id, series[1].id);
    let kept = || files_in(&t.library.root().join("thumbs")).len();
    let red = LargePicture::Picture(Thumbnail {
        width: 300,
        height: 2,
        rgba: [200, 0, 0, 100].repeat(600),
    });
    let content = t.library.content_of(series).unwrap();
    assert_eq!(t.library.large_picture(series, 1).unwrap(), None);
    t.library.keep_large_picture(series, 1, &content, &red);
    assert_eq!(
        t.library.large_picture(series, 1).unwrap(),
        Some(red.clone())
    );
    assert_eq!(t.library.large_picture(series, 2).unwrap(), None);
    assert_eq!(t.library.large_picture(other, 1).unwrap(), None);
    // Of another version, instead of the one before.
    let none = LargePicture::Impossible;
    t.library.keep_large_picture(series, 2, &content, &none);
    assert_eq!(t.library.large_picture(series, 2).unwrap(), Some(none));
    assert_eq!(kept(), 1);

    // One more image: neither the old picture nor one that was made from the old images.
    t.add("4", &Dicom::new(1, 1, 4));
    t.import();
    assert_eq!(t.library.large_picture(series, 2).unwrap(), None);
    t.library.keep_large_picture(series, 2, &content, &red);
    assert_eq!(t.library.large_picture(series, 2).unwrap(), None);
    let content = t.library.content_of(series).unwrap();
    t.library.keep_large_picture(series, 2, &content, &red);
    assert_eq!(kept(), 1);

    // It goes with its series, and does not come back.
    t.library.delete_series(&[series]).unwrap();
    assert_eq!(kept(), 0);
    t.library.keep_large_picture(series, 2, &content, &red);
    assert_eq!(kept(), 0);
}

#[test]
fn autoclean_only_proposes() {
    let t = Setup::new();
    for n in 1..=5 {
        t.add(&n.to_string(), &Dicom::new(n, 1, 1));
    }
    // A recent examination of the patient of study 1.
    let recent = Dicom::new(6, 1, 1).set(0x0010, 0x0010, "PN", "Test^Patient1");
    t.add(
        "6",
        &recent
            .set(0x0010, 0x0020, "LO", "ID1")
            .set(0x0008, 0x0020, "DA", "20990101"),
    );
    t.import();
    let mut rows = t.library.studies(&StudyQuery::default()).unwrap().rows;
    rows.sort_by_key(|r| r.study_instance_uid.clone());
    let id = |n: usize| rows[n - 1].id;
    let policy = AutocleanPolicy {
        study_older_than_days: Some(30),
        ..Default::default()
    };
    // All were added just now.
    assert!(t.library.propose_autoclean(&policy).unwrap().is_empty());
    let db = rusqlite::Connection::open(t.library.root().join("library.sqlite")).unwrap();
    db.execute("UPDATE study SET date_added = 1000 + id", [])
        .unwrap();
    t.library.set_locked(id(2), true).unwrap();
    let album = t.library.create_album("Keep").unwrap();
    t.library.add_to_album(album, &[id(3)]).unwrap();
    t.library.set_study_comment(id(4), "interesting").unwrap();
    let proposed = |p: &AutocleanPolicy| -> Vec<StudyId> {
        let list = t.library.propose_autoclean(p).unwrap();
        list.into_iter().map(|c| c.study).collect()
    };
    assert_eq!(proposed(&policy), [id(5)]);
    let all = AutocleanPolicy {
        keep_commented: false,
        ..policy.clone()
    };
    assert_eq!(proposed(&all).len(), 2);
    assert!(proposed(&AutocleanPolicy::default()).is_empty());
    let space = AutocleanPolicy {
        min_free_bytes: Some(u64::MAX),
        ..Default::default()
    };
    assert_eq!(proposed(&space).len(), 3);
    assert_eq!(rows.len(), 6);

    let report = t.library.apply_autoclean(&[id(2), id(3), id(5)]).unwrap();
    assert_eq!(report.skipped, [id(2), id(3)]);
    assert_eq!(report.deleted.studies, 1);
    assert_eq!(find(&t.library, StudyFilter::default()), 5);
    assert_consistent(&t.library);
}

#[test]
fn study_fields() {
    let t = Setup::new();
    t.add("1", &Dicom::new(1, 1, 1));
    t.import();
    let id = t.only_study().id;
    t.library.set_status(id, StudyStatus::Dictated).unwrap();
    t.library.set_study_comment(id, "Größe prüfen").unwrap();
    t.library.mark_opened(id).unwrap();
    let study = t.library.study(id).unwrap().unwrap();
    assert_eq!(
        (study.status, study.comment.as_str()),
        (StudyStatus::Dictated, "Größe prüfen")
    );
    assert!(study.date_opened.unwrap() >= study.date_added);
    assert_eq!(display_name(&study.patient_name), "Test, Patient1");
    let filter = StudyFilter {
        comment: "GROSSE".into(),
        statuses: vec![StudyStatus::Dictated],
        opened_within_days: Some(1),
        ..Default::default()
    };
    assert_eq!(find(&t.library, filter), 1);
    let gone = StudyId(999);
    assert_eq!(t.library.study(gone).unwrap(), None);
    assert!(matches!(
        t.library.mark_opened(gone),
        Err(Error::NotFound("study"))
    ));
}

const SR: &str = "1.2.840.10008.5.1.4.1.1.88.11";

fn report() -> Dicom {
    Dicom::new(1, 3, 1)
        .set(0x0008, 0x0016, "UI", SR)
        .set(0x0008, 0x0060, "CS", "SR")
        .without(0x7FE0, 0x0010)
}

#[test]
fn files_to_send_include_objects_without_pixels() {
    let t = Setup::new();
    t.add("image", &Dicom::new(1, 1, 1));
    t.add("loop", &Dicom::new(1, 2, 1).frames(3));
    t.add("report", &report());
    t.import();
    let study = t.only_study().id;
    let files = t.library.study_files(study).unwrap();
    let uids: Vec<_> = files
        .iter()
        .map(|f| f.sop_instance_uid.as_deref())
        .collect();
    // The multi-frame file once.
    assert_eq!(uids, [Some("1.1.1.1"), Some("1.1.2.1"), Some("1.1.3.1")]);
    assert_eq!(files[2].sop_class_uid.as_deref(), Some(SR));
    let series = t.library.series(study).unwrap();
    assert!(t.library.frames(series[2].id).unwrap().is_empty());
    for (file, series) in files.iter().zip(&series) {
        assert_eq!(file.transfer_syntax_uid, "1.2.840.10008.1.2.1");
        assert!(file.path.is_file());
        assert_eq!((file.study, file.series), (study, series.id));
        let same = std::slice::from_ref(file);
        assert_eq!(t.library.series_files(series.id).unwrap(), same);
        assert_eq!(&t.library.image_file(file.image).unwrap(), file);
        let uid = file.sop_instance_uid.as_deref().unwrap();
        assert_eq!(t.library.files_by_sop_instance_uid(uid).unwrap(), same);
    }
    assert!(
        t.library
            .files_by_sop_instance_uid("1.2.3")
            .unwrap()
            .is_empty()
    );
    assert!(matches!(
        t.library.study_files(StudyId(99)),
        Err(Error::NotFound("study"))
    ));
    assert!(matches!(
        t.library.image_file(ImageId(99)),
        Err(Error::NotFound("image"))
    ));
}

#[test]
fn one_sop_instance_uid_in_several_studies() {
    let t = Setup::new();
    let uid = "1.1.3.1";
    t.add("1", &report());
    // Within a study only the first file is in use.
    t.add("2", &report().set(0x0020, 0x000E, "UI", "1.1.77"));
    // The same study UID for another patient, and another study.
    t.add("3", &report().set(0x0010, 0x0020, "LO", "OTHER"));
    t.add("4", &report().set(0x0020, 0x000D, "UI", "1.88"));
    // No UID of its own: listed, but not found by its stand-in.
    t.add("5", &Dicom::new(5, 1, 1).without(0x0008, 0x0018));
    let summary = t.import();
    assert_eq!((summary.imported, summary.conflicts), (4, 1));
    let files = t.library.files_by_sop_instance_uid(uid).unwrap();
    let studies: Vec<_> = files.iter().map(|f| f.study).collect();
    assert_eq!(studies.len(), 3);
    assert!(files.iter().all(|f| !f.has_pixels));
    // By study UID: two patients.
    let by_uid = |uid| t.library.studies_by_study_instance_uid(uid).unwrap();
    let found = by_uid("1.1");
    assert_eq!(found.len(), 2);
    for study in &found {
        let file = files.iter().find(|f| f.study == study.id).unwrap();
        assert_eq!(file.study_instance_uid.as_deref(), Some("1.1"));
        assert_eq!(study.study_instance_uid.as_deref(), Some("1.1"));
    }
    assert_eq!(by_uid("1.88").len(), 1);
    assert!(by_uid("1.99").is_empty() && by_uid("").is_empty());
    assert!(studies.is_sorted_by(|a, b| a < b));
    assert!(
        files
            .iter()
            .all(|f| f.sop_instance_uid.as_deref() == Some(uid))
    );

    let query = StudyQuery {
        filter: text("id5"),
        ..Default::default()
    };
    let bare = t.library.studies(&query).unwrap().rows.remove(0).id;
    assert!(t.library.study_files(bare).unwrap()[0].has_pixels);
    assert_eq!(
        t.library.study_files(bare).unwrap()[0].sop_instance_uid,
        None
    );
}

#[test]
fn a_series_shows_the_nearest_frame_that_can_be_decoded() {
    const JPEG: &str = "1.2.840.10008.1.2.4.50";
    let t = Setup::new();
    // Every image has another brightness pattern; the header of all is right.
    let write = |image: u32, damaged: bool| {
        let dicom = Dicom::new(1, 1, image).pixel(0, 100 + image as u16 * 10);
        let bytes = if damaged {
            dicom.encoded(JPEG, &[])
        } else {
            dicom.bytes()
        };
        std::fs::create_dir_all(t.source()).unwrap();
        std::fs::write(t.source().join(image.to_string()), bytes).unwrap();
    };
    let notes = || {
        let files = files_in(&t.library.root().join("thumbs")).into_iter();
        files.filter(|f| f.extension().unwrap() == "none").count()
    };
    // Images 1 to 7, 4 in the middle. The order is 4, 5, 3, 6, 2.
    for image in 1..=7 {
        write(image, (3..=5).contains(&image));
    }
    assert_eq!(t.import().imported, 7);
    let study = t.only_study().id;
    let series = t.library.series(study).unwrap()[0].id;
    let frames = t.library.frame_entries(series).unwrap();
    let found = t
        .library
        .series_thumbnail(series, &crate::thumbs::no_videos)
        .unwrap();
    assert_eq!((found.image, found.frame), (frames[5].image, 0));
    assert!(!found.is_middle);
    let direct = t.library.thumbnail(frames[5].image, 0).unwrap();
    assert_eq!(found.picture, direct);
    assert_eq!(notes(), 3);
    // The choice is kept: none of the files is opened again.
    let aside = t.dir.path().join("aside");
    std::fs::rename(t.library.root().join("files"), &aside).unwrap();
    assert_eq!(
        t.library
            .series_thumbnail(series, &crate::thumbs::no_videos)
            .unwrap(),
        found
    );
    std::fs::rename(&aside, t.library.root().join("files")).unwrap();

    // A file that is only missing is passed over, but not noted.
    let png = |f: &PathBuf| f.extension().unwrap() == "png";
    let pictures = files_in(&t.library.root().join("thumbs"));
    pictures
        .iter()
        .filter(|f| png(f))
        .for_each(|f| std::fs::remove_file(f).unwrap());
    let path = &frames[5].source.path;
    std::fs::rename(path, &aside).unwrap();
    let next = t
        .library
        .series_thumbnail(series, &crate::thumbs::no_videos)
        .unwrap();
    assert_eq!(next.image, frames[1].image);
    std::fs::rename(&aside, path).unwrap();
    assert_eq!(
        t.library
            .series_thumbnail(series, &crate::thumbs::no_videos)
            .unwrap(),
        found
    );

    // When the middle gets a good file, its note goes with the damaged one.
    write(4, false);
    assert_eq!(t.import().conflicts, 1);
    let conflict = t.library.conflicts().unwrap()[0].id;
    t.library.use_new(conflict).unwrap();
    assert_eq!(notes(), 2);
    let middle = t
        .library
        .series_thumbnail(series, &crate::thumbs::no_videos)
        .unwrap();
    assert_eq!((middle.image, middle.is_middle), (frames[3].image, true));
    t.library.delete_studies(&[study]).unwrap();
    assert!(files_in(&t.library.root().join("thumbs")).is_empty());
    assert_consistent(&t.library);
}

#[test]
fn a_video_needs_a_player() {
    use crate::NoPicture;
    let t = Setup::new();
    let film = Dicom::new(1, 1, 1).set(0x0028, 0x0008, "IS", "9");
    std::fs::create_dir_all(t.source()).unwrap();
    let bytes = film.encoded("1.2.840.10008.1.2.4.102", &[]);
    std::fs::write(t.source().join("film"), bytes).unwrap();
    t.import();
    let study = t.library.studies(&StudyQuery::default()).unwrap().rows[0].id;
    let series = t.library.series(study).unwrap()[0].id;
    let asked = std::cell::RefCell::new(Vec::new());
    let none = |why| {
        let asked = &asked;
        move |_: &std::path::Path, _: &viewer_dicom_core::DicomFile, frame| {
            asked.borrow_mut().push(frame);
            Err(why)
        }
    };
    // Without a player nothing is remembered, and one frame is enough to know it.
    for _ in 0..2 {
        let got = t.library.series_thumbnail(series, &none(NoPicture::Video));
        assert!(matches!(got, Err(Error::Video)), "{got:?}");
    }
    assert_eq!(asked.take(), [4, 4]);
    let got = t.library.thumbnail(ImageId(1), 4);
    assert!(matches!(got, Err(Error::Video)), "{got:?}");
    // A frame that is damaged gives its place to its neighbour.
    let red = |_: &std::path::Path, _: &viewer_dicom_core::DicomFile, frame| {
        if frame == 4 {
            return Err(NoPicture::Frame);
        }
        Ok(viewer_types::Frame {
            width: 2,
            height: 2,
            pixels: viewer_types::Pixels::Rgba8([255, 0, 0, 255].repeat(4).into()),
            inverted: false,
            geometry: None,
            pixel_spacing: None,
            default_window: None,
            voi_function: Default::default(),
            voi_lut: None,
        })
    };
    let got = t.library.series_thumbnail(series, &red).unwrap();
    assert_eq!((got.frame, got.is_middle), (5, false));
    assert_eq!(got.picture.rgba[..4], [255, 0, 0, 255]);
    // From the disk.
    let again = t.library.series_thumbnail(series, &none(NoPicture::Video));
    assert_eq!(again.unwrap(), got);
    assert!(asked.take().is_empty());
}

#[test]
fn a_series_without_a_picture() {
    let t = Setup::new();
    for image in 1..=9 {
        let bytes = Dicom::new(1, 1, image).encoded("1.2.840.10008.1.2.4.50", &[]);
        std::fs::create_dir_all(t.source()).unwrap();
        std::fs::write(t.source().join(image.to_string()), bytes).unwrap();
    }
    t.add("report", &report().set(0x0020, 0x000D, "UI", "1.7"));
    t.import();
    let mut seen = Vec::new();
    for study in t.library.studies(&StudyQuery::default()).unwrap().rows {
        let series = t.library.series(study.id).unwrap().remove(0);
        for _ in 0..2 {
            let got = t
                .library
                .series_thumbnail(series.id, &crate::thumbs::no_videos);
            let expected = if series.frame_count > 0 {
                matches!(got, Err(Error::Decode))
            } else {
                matches!(got, Err(Error::NotFound(_)))
            };
            assert!(expected, "{got:?}");
        }
        seen.push(series.frame_count);
    }
    seen.sort_unstable();
    assert_eq!(seen, [0, 9]);
    // No more than five were tried.
    assert_eq!(files_in(&t.library.root().join("thumbs")).len(), 5);
    assert!(matches!(
        t.library
            .series_thumbnail(SeriesId(99), &crate::thumbs::no_videos),
        Err(Error::NotFound("series"))
    ));
}

/// As many programs write them: a frame for each image, and nothing in any of them.
#[test]
fn an_empty_segmentation_has_a_picture_that_says_so() {
    let picture = |last: u16| {
        let t = Setup::new();
        let mut file = Dicom::new(1, 1, 1)
            .size(64, 64)
            .frames(9)
            .set(0x0008, 0x0016, "UI", "1.2.840.10008.5.1.4.1.1.66.4")
            .set(0x0008, 0x0060, "CS", "SEG")
            .set(0x0062, 0x0001, "CS", "BINARY");
        file = file.pixel(64 * 64 * 9 - 1, last);
        t.add("a.dcm", &file);
        t.import();
        let frames = t.library.studies(&StudyQuery::default()).unwrap().rows[0].id;
        let series = t.library.series(frames).unwrap()[0].id;
        let found = t
            .library
            .series_thumbnail(series, &crate::thumbs::no_videos);
        found.unwrap().picture
    };
    let bright = |t: &Thumbnail| t.rgba.chunks(4).filter(|p| p[0] > 100).count();
    let empty = picture(0);
    let part = bright(&empty) as f64 / f64::from(empty.width * empty.height);
    assert!((0.01..0.3).contains(&part), "{part}");
    // The frame in the middle is as black, but there is something in the last one.
    assert_eq!(bright(&picture(1)), 0);
}

/// A key image that a version before has stored, in a file whose frames that version put in the
/// order of their positions. Nothing in the library changes, and the mark is on the same frame.
#[test]
fn frames_that_fall_come_in_the_order_of_the_file() {
    let t = Setup::new();
    t.add("a.dcm", &Dicom::new(1, 1, 1));
    t.import();
    let study = t.only_study().id;
    let series = t.library.series(study).unwrap()[0].id;
    let image = t.library.frame_entries(series).unwrap()[0].image;
    let order = |order: &[u32]| {
        let bytes: Vec<u8> = order.iter().flat_map(|n| n.to_le_bytes()).collect();
        let db = rusqlite::Connection::open(t.library.root().join("library.sqlite")).unwrap();
        let sql = "UPDATE image SET frames = ?1, frame_order = ?2 WHERE id = ?3";
        let frames = order.len() as u32;
        db.execute(sql, rusqlite::params![frames, bytes, image.0])
            .unwrap();
    };
    let frames = |entries: Vec<FrameEntry>| {
        let frames: Vec<_> = entries.iter().map(|e| e.source.frame).collect();
        let keys = entries.iter().filter(|e| e.key_image);
        (frames, keys.map(|e| e.source.frame).collect::<Vec<_>>())
    };
    order(&[4, 3, 2, 1, 0]);
    t.library.set_key_image(image, 1, true).unwrap();
    let before = t.library.frame_entries_before(series).unwrap();
    assert_eq!(frames(before), (vec![4, 3, 2, 1, 0], vec![1]));
    let now = t.library.frame_entries(series).unwrap();
    assert_eq!(frames(now), (vec![0, 1, 2, 3, 4], vec![1]));
    // Mixed ones that do not fall stay along the normal.
    order(&[1, 0, 2, 4, 3]);
    let now = t.library.frame_entries(series).unwrap();
    assert_eq!(frames(now), (vec![1, 0, 2, 4, 3], vec![1]));
}

/// Versions before made other pictures of some files.
#[test]
fn thumbnails_of_versions_before_are_made_again_once() {
    let t = Setup::new();
    t.add("a.dcm", &Dicom::new(1, 1, 1));
    t.import();
    let study = t.only_study().id;
    let series = t.library.series(study).unwrap()[0].id;
    let image = t.library.frame_entries(series).unwrap()[0].image;
    let right = t.library.thumbnail(image, 0).unwrap();
    let folder = t.library.root().join("thumbs");
    let new = files_in(&folder);
    assert_eq!(new.len(), 1);
    let name = new[0].to_str().unwrap();
    let old = PathBuf::from(name.replace(".v3.png", ".png"));
    assert_ne!(old, new[0]);
    std::fs::write(&old, "white").unwrap();
    std::fs::write(old.with_extension("none"), "").unwrap();
    std::fs::remove_file(&new[0]).unwrap();
    assert_eq!(t.library.thumbnail(image, 0).unwrap(), right);
    assert_eq!(files_in(&folder), new);
    // Then it is kept.
    std::fs::rename(t.library.root().join("files"), t.dir.path().join("aside")).unwrap();
    assert_eq!(t.library.thumbnail(image, 0).unwrap(), right);
}

#[test]
fn hours_and_one_day_alone() {
    let t = Setup::new();
    let db = super::taken_over::database(&t.library);
    // Horos asks for the last hour and for yesterday.
    for (n, back) in [
        (1, "-30 minutes"),
        (2, "-3 hours"),
        (3, "-30 hours"),
        (4, "-9 days"),
    ] {
        let sql = "SELECT strftime('%Y%m%d', 'now', 'localtime', ?1),
                          strftime('%H%M%S', 'now', 'localtime', ?1)";
        let (date, time): (String, String) = db
            .query_row(sql, [back], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap();
        let file = Dicom::new(n, 1, 1);
        let file = file.set(8, 0x20, "DA", &date).set(8, 0x30, "TM", &time);
        t.add(&n.to_string(), &file);
    }
    t.import();
    let count = |range| {
        let study_date = Some(range);
        let filter = StudyFilter {
            study_date,
            ..Default::default()
        };
        find(&t.library, filter)
    };
    assert_eq!(count(DateRange::LastHours(1)), 1);
    assert_eq!(count(DateRange::LastHours(6)), 2);
    assert_eq!(count(DateRange::LastHours(48)), 3);
    assert_eq!(count(DateRange::LastHours(u32::MAX)), 4);
    assert_eq!(count(DateRange::DaysAgo(9)), 1);
    let days = |n| count(DateRange::DaysAgo(n));
    assert_eq!(days(0) + days(1) + days(2), 3);
    assert_eq!(count(DateRange::DaysAgo(u32::MAX)), 0);

    db.execute(
        "UPDATE study SET date_added = date_added - 7200 WHERE id % 2 = 0",
        [],
    )
    .unwrap();
    let added = |hours| StudyFilter {
        added_within_hours: Some(hours),
        ..Default::default()
    };
    assert_eq!(find(&t.library, added(1)), 2);
    assert_eq!(find(&t.library, added(3)), 4);
    let opened = StudyFilter {
        opened_within_hours: Some(1),
        ..Default::default()
    };
    assert_eq!(find(&t.library, opened.clone()), 0);
    let first = t.library.studies(&StudyQuery::default()).unwrap().rows[0].id;
    t.library.mark_opened(first).unwrap();
    assert_eq!(find(&t.library, opened), 1);
    // An album without these conditions can be read by the versions before.
    let plain = serde_json::to_string(&StudyFilter::default()).unwrap();
    assert!(!plain.contains("hours"), "{plain}");
}

#[test]
fn what_files_and_people_say_about_a_study_beyond_the_usual() {
    let t = Setup::new();
    let file = Dicom::new(1, 1, 1);
    let file = file
        .set(8, 0x1050, "PN", "Beta^B")
        .set(0x20, 0x10, "SH", "ID 7");
    t.add("1", &file);
    t.add("2", &Dicom::new(2, 1, 1).set(8, 0x1050, "PN", "Alpha^A"));
    t.import();
    let rows = |sort| {
        let query = StudyQuery {
            sort,
            descending: false,
            ..Default::default()
        };
        t.library.studies(&query).unwrap().rows
    };
    let sorted = rows(StudySort::PerformingPhysician);
    assert_eq!(sorted[0].performing_physician, "Alpha^A");
    let (b, a) = (sorted[0].id, sorted[1].id);
    assert_eq!(rows(StudySort::StudyId).len(), 2);
    let study = |id| t.library.study(id).unwrap().unwrap();
    assert_eq!(study(a).study_id, "ID 7");

    for (number, text) in [(2, "two"), (4, "four"), (2, "zwei")] {
        t.library.set_more_comment(a, number, text).unwrap();
    }
    assert_eq!(study(a).more_comments, ["zwei", "", "four"]);
    assert_eq!(rows(StudySort::Comment2)[0].id, a);
    // What another program had does not come over it, and not beside it.
    let note = |text: &str| StudyNote {
        title: "Comment 2".into(),
        text: text.into(),
    };
    let filled = |id, text| {
        t.library
            .fill_in(&[Annotation::Note(id, note(text))])
            .unwrap()
    };
    assert_eq!(filled(a, "old"), [Filled::Kept]);
    assert_eq!(filled(a, "zwei"), [Filled::Same]);
    assert_eq!(filled(b, "old"), [Filled::New]);
    assert_eq!(study(b).more_comments[0], "old");
    t.library.set_more_comment(a, 2, "").unwrap();
    assert_eq!(study(a).more_comments[0], "");
    assert!(t.library.set_more_comment(a, 1, "x").is_err());
    assert!(t.library.set_more_comment(StudyId(99), 2, "x").is_err());

    for (name, studies) in [("Zoo", vec![a]), ("ape", vec![a, b])] {
        let album = t.library.create_album(name).unwrap();
        t.library.add_to_album(album, &studies).unwrap();
    }
    let all = StudyFilter::default();
    t.library.create_smart_album("Smart", &all).unwrap();
    assert_eq!(study(a).albums, "ape, Zoo");
    assert_eq!(study(b).albums, "ape");
    assert_eq!(rows(StudySort::Albums)[0].id, b);

    // A library that was made before these values.
    let db = super::taken_over::database(&t.library);
    db.execute("UPDATE study SET performing = NULL, study_id = NULL", [])
        .unwrap();
    assert_eq!(study(a).performing_physician, "");
    let stop = std::sync::atomic::AtomicBool::new(true);
    assert_eq!(t.library.complete(&stop).unwrap(), 0);
    let go = std::sync::atomic::AtomicBool::new(false);
    assert_eq!(t.library.complete(&go).unwrap(), 2);
    assert_eq!(study(a).performing_physician, "Beta^B");
    assert_eq!(study(a).study_id, "ID 7");
    assert_eq!(t.library.complete(&go).unwrap(), 0);
}

#[test]
fn the_next_patient_of_the_whole_list() {
    let t = Setup::new();
    let name = |n: u32| ["A", "B", "A", "C"][n as usize - 1];
    for n in 1..=4 {
        let file = Dicom::new(n, 1, 1).set(8, 0x20, "DA", &format!("2020010{n}"));
        let file = file.set(0x10, 0x10, "PN", name(n));
        t.add(&n.to_string(), &file.set(0x10, 0x20, "LO", name(n)));
    }
    t.import();
    let query = StudyQuery {
        sort: StudySort::StudyDate,
        descending: false,
        // Whatever page the list shows.
        limit: Some(1),
        ..Default::default()
    };
    let all = StudyQuery {
        limit: None,
        ..query.clone()
    };
    let rows = t.library.studies(&all).unwrap().rows;
    let ids: Vec<StudyId> = rows.iter().map(|r| r.id).collect();
    let next = |n: usize, below| t.library.other_patient(&query, ids[n], below).unwrap();
    assert_eq!(next(0, true), Some(ids[1]));
    assert_eq!(next(2, true), Some(ids[3]));
    assert_eq!(next(2, false), Some(ids[1]));
    assert_eq!(next(0, false), None);
    assert_eq!(next(3, true), None);
    let gone = t.library.other_patient(&query, StudyId(99), true).unwrap();
    assert_eq!(gone, None);
}
