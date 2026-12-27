//! Several patients that are one person, names that sound alike, and comments made of files.

use super::lost::{copy_open, rebuild};
use super::*;

fn of(n: u32, name: &str, id: &str, birth: &str) -> Dicom {
    Dicom::new(n, 1, 1)
        .set(0x0010, 0x0010, "PN", name)
        .set(0x0010, 0x0020, "LO", id)
        .set(0x0010, 0x0030, "DA", birth)
        .set(0x0008, 0x0020, "DA", &format!("202401{:02}", 10 + n))
}

/// Meier, Maier with the same ID, Meyer with the same birth date, somebody else, and nobody.
fn five() -> Setup {
    let t = Setup::new();
    let all = [
        ("Meier^Hanna", "M-1", "19610517"),
        ("Maier^Hanna", "M-1", "19610517"),
        ("Meyer^Hanna", "OLD-7", "19610517"),
        ("Berger^Otto", "B-1", "19500101"),
        ("", "", ""),
    ];
    // One after the other, so that their numbers in the library are in this order.
    for (n, (name, id, birth)) in (1..).zip(all) {
        t.add(&n.to_string(), &of(n, name, id, birth));
        t.import();
    }
    t
}

fn id(library: &Library, n: u32) -> StudyId {
    row(library, n).id
}

fn row(library: &Library, n: u32) -> StudyRow {
    let found = library.studies_by_study_instance_uid(&format!("1.{n}"));
    found.unwrap().remove(0)
}

fn patient(library: &Library, n: u32) -> PatientId {
    library.spellings(id(library, n)).unwrap()[0].patient
}

fn uids(rows: &[StudyRow]) -> Vec<String> {
    let uid = |r: &StudyRow| r.study_instance_uid.clone().unwrap();
    rows.iter().map(uid).collect()
}

fn found(library: &Library, filter: StudyFilter) -> Vec<String> {
    let query = StudyQuery {
        filter,
        ..StudyQuery::default()
    };
    uids(&library.studies(&query).unwrap().rows)
}

fn people(library: &Library) -> usize {
    let query = StudyQuery {
        one_of_each_patient: true,
        ..StudyQuery::default()
    };
    library.studies(&query).unwrap().rows.len()
}

fn join(library: &Library, all: &[u32]) -> Result<()> {
    let all: Vec<_> = all.iter().map(|n| patient(library, *n)).collect();
    library.join_patients(&all)
}

#[test]
fn joined_patients_are_one_and_keep_their_own_names() {
    let t = five();
    let l = &t.library;
    let before: Vec<_> = (1..=5).map(|n| row(l, n)).collect();
    assert_eq!(people(l), 5);
    join(l, &[1, 2]).unwrap();
    assert_eq!(people(l), 4);
    let history = l.studies_of_patient(id(l, 1)).unwrap();
    assert_eq!(uids(&history), ["1.2", "1.1"]);
    assert_eq!(history[0].patient, history[1].patient);
    assert_ne!(history[0].patient_in_files, history[1].patient_in_files);
    let own = l.spellings(id(l, 2)).unwrap()[0].patient;
    assert_eq!(row(l, 2).patient_in_files, own);
    // Nothing else of the rows is different.
    for (n, old) in (1..).zip(&before) {
        let now = row(l, n);
        let expected = StudyRow {
            patient: if n == 2 {
                before[0].patient
            } else {
                old.patient
            },
            other_spellings: u32::from(n <= 2),
            ..old.clone()
        };
        assert!(now == expected, "{n}");
    }
    // Only when all that comes along was named.
    assert!(matches!(join(l, &[2, 3]), Err(Error::MoreSpellings)));
    join(l, &[1, 2, 3]).unwrap();
    assert_eq!(people(l), 3);
    let spellings = l.spellings(id(l, 3)).unwrap();
    let names: Vec<_> = spellings.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, ["Meyer^Hanna", "Meier^Hanna", "Maier^Hanna"]);
    assert_eq!(
        uids(&l.studies_of_patient(id(l, 2)).unwrap()),
        ["1.3", "1.2", "1.1"]
    );
    // Earlier ones, although Meyer has another ID.
    let earlier = l.earlier_studies(id(l, 3), 5).unwrap();
    assert_eq!(uids(&earlier), ["1.2", "1.1"]);
    assert_eq!(uids(&l.other_studies(id(l, 1), 5).unwrap()), ["1.3", "1.2"]);
    // The files are found by what they say, each for itself.
    let id_filter = StudyFilter {
        patient_id: "OLD-7".into(),
        ..StudyFilter::default()
    };
    assert_eq!(found(l, id_filter), ["1.3"]);

    // The next study of one of them is of the person too.
    t.add("6", &of(6, "Maier^Hanna", "M-1", "19610517"));
    t.import();
    assert_eq!(l.studies_of_patient(id(l, 3)).unwrap().len(), 4);

    l.part_patient(patient(l, 3)).unwrap();
    assert_eq!(uids(&l.studies_of_patient(id(l, 3)).unwrap()), ["1.3"]);
    assert_eq!(l.studies_of_patient(id(l, 1)).unwrap().len(), 3);
    l.part_patient(patient(l, 1)).unwrap();
    for (n, old) in (1..).zip(&before) {
        assert!(row(l, n) == *old, "{n}");
    }
}

#[test]
fn what_cannot_be_joined() {
    let t = five();
    let l = &t.library;
    assert!(matches!(join(l, &[1]), Err(Error::NothingToJoin)));
    assert!(matches!(join(l, &[1, 1]), Err(Error::NothingToJoin)));
    assert!(matches!(join(l, &[1, 5]), Err(Error::Nameless)));
    let none = l.join_patients(&[patient(l, 1), PatientId(99)]);
    assert!(matches!(none, Err(Error::NotFound(_))));
    assert!(matches!(
        l.part_patient(PatientId(99)),
        Err(Error::NotFound(_))
    ));
    assert_eq!(people(l), 5);
    join(l, &[1, 2]).unwrap();
    assert!(matches!(join(l, &[1, 2]), Err(Error::NothingToJoin)));
}

/// Names of one person do not warn of each other, but of those of others.
#[test]
fn who_has_the_name_of_another_patient() {
    let t = five();
    t.add("7", &of(7, "Meyer^Hanna", "X-1", "19990101"));
    t.add("8", &of(8, "Meier^Hanna", "M-9", "19610517"));
    t.import();
    let l = &t.library;
    let warned = |n: u32| {
        let who = row(l, n).patient;
        l.namesakes(&[who]).unwrap() == [who]
    };
    assert_eq!([1, 2, 3, 7, 8].map(warned), [true, false, true, true, true]);
    join(l, &[1, 8]).unwrap();
    assert_eq!(
        [1, 2, 3, 7, 8].map(warned),
        [false, false, true, true, false]
    );
    // By a name that is not the shown one.
    join(l, &[1, 8, 3]).unwrap();
    assert_eq!([1, 2, 3, 7, 8].map(warned), [true, false, true, true, true]);
}

#[test]
fn who_may_be_the_same() {
    let t = five();
    let l = &t.library;
    let alike = |n| -> Vec<Vec<String>> {
        let all = l.alike_patients(id(l, n), 9).unwrap();
        let names = |p: &Vec<Spelling>| p.iter().map(|s| s.patient_id.clone() + &s.name).collect();
        all.iter().map(names).collect()
    };
    assert_eq!(alike(1), [vec!["M-1Maier^Hanna"], vec!["OLD-7Meyer^Hanna"]]);
    assert!(alike(4).is_empty() && alike(5).is_empty());
    join(l, &[2, 3]).unwrap();
    assert_eq!(alike(1), [vec!["M-1Maier^Hanna", "OLD-7Meyer^Hanna"]]);
    join(l, &[1, 2, 3]).unwrap();
    assert!(alike(1).is_empty());
}

#[test]
fn persons_survive_a_lost_database_and_end_with_their_studies() {
    let t = five();
    join(&t.library, &[1, 2, 3]).unwrap();
    let root = t.dir.path().join("lost");
    copy_open(&t.library, &root);
    for name in ["library.sqlite", "library.sqlite-wal", "library.sqlite-shm"] {
        let _ = std::fs::remove_file(root.join(name));
    }
    rebuild(&root);
    let l = &Library::open(&root).unwrap();
    assert_eq!(
        uids(&l.studies_of_patient(id(l, 1)).unwrap()),
        ["1.3", "1.2", "1.1"]
    );
    l.delete_studies(&[id(l, 2)]).unwrap();
    assert_eq!(row(l, 1).other_spellings, 1);
    l.delete_studies(&[id(l, 3)]).unwrap();
    assert_eq!(row(l, 1).other_spellings, 0);
    // The one who comes back is asked about again.
    import(l, t.source(), ImportMode::Copy);
    assert_eq!(l.studies_of_patient(id(l, 1)).unwrap().len(), 1);
}

#[test]
fn names_that_sound_alike() {
    let t = five();
    let l = &t.library;
    let look = |text: &str, name: &str, sounds_alike| {
        found(
            l,
            StudyFilter {
                text: text.into(),
                patient_name: name.into(),
                sounds_alike,
                ..StudyFilter::default()
            },
        )
    };
    assert_eq!(look("mayer", "", false), Vec::<String>::new());
    assert_eq!(look("mayer", "", true), ["1.3", "1.2", "1.1"]);
    assert_eq!(look("", "Mayr hana", true), ["1.3", "1.2", "1.1"]);
    // A part of a name as before.
    assert_eq!(look("", "erge", true), ["1.4"]);
    // The ID is no name, and a single letter has no sound.
    assert_eq!(look("OLT-7", "", true), Vec::<String>::new());
    assert_eq!(look("m", "", true), look("m", "", false));

    // Kept with an album, and only written when it is on, for older versions.
    let mut filter = StudyFilter::default();
    assert!(!serde_json::to_string(&filter).unwrap().contains("sounds"));
    (filter.patient_name, filter.sounds_alike) = ("Mayer".into(), true);
    l.create_smart_album("Hanna", &filter).unwrap();
    assert_eq!(l.albums().unwrap()[0].study_count, 3);
}

fn body(n: u32, series: u32, image: u32, part: &str) -> Dicom {
    Dicom::new(n, series, image)
        .set(0x0018, 0x0015, "CS", part)
        .set(0x0008, 0x1010, "SH", " Room  2 ")
}

#[test]
fn comments_made_of_the_files() {
    let t = Setup::new();
    let l = &t.library;
    let series = |n, i: usize| l.series(id(l, n)).unwrap()[i].clone();
    t.add("1", &body(1, 1, 1, "HEAD"));
    t.import();
    assert_eq!(row(l, 1).comment, "");
    let rule = |study, series| CommentRule {
        fields: vec![(0x0018, 0x0015), (0x0018, 0x1030), (0x0008, 0x1010)],
        study,
        series,
    };
    l.set_comment_rule(rule(true, true));
    // The first image with any values. A field that is missing leaves no mark.
    t.add("2", &Dicom::new(2, 1, 1));
    t.add("3", &body(3, 1, 1, "CHEST"));
    t.import();
    assert_eq!(row(l, 2).comment, "");
    assert_eq!(row(l, 3).comment, "CHEST / Room 2");
    assert_eq!(series(3, 0).comment, "CHEST / Room 2");
    let by_comment = StudyFilter {
        comment: "chest".into(),
        ..StudyFilter::default()
    };
    assert_eq!(found(l, by_comment), ["1.3"]);
    // It is filled once, and what somebody wrote or took away stays.
    t.add("3b", &body(3, 1, 2, "ABDOMEN"));
    t.add("3c", &body(3, 2, 1, "ABDOMEN"));
    t.import();
    assert_eq!(row(l, 3).comment, "CHEST / Room 2");
    assert_eq!(series(3, 1).comment, "ABDOMEN / Room 2");
    l.set_study_comment(id(l, 3), "").unwrap();
    l.set_study_comment(id(l, 2), "Mine").unwrap();
    t.add("3d", &body(3, 1, 3, "ABDOMEN"));
    t.add("2b", &body(2, 1, 2, "HEAD"));
    t.import();
    assert_eq!(row(l, 3).comment, "");
    assert_eq!(row(l, 2).comment, "Mine");
    // Only where it is wanted.
    l.set_comment_rule(rule(false, true));
    t.add("4", &body(4, 1, 1, "HAND"));
    t.import();
    assert_eq!(row(l, 4).comment, "");
    assert_eq!(series(4, 0).comment, "HAND / Room 2");
}

/// A comment that no person wrote keeps no study from being proposed.
#[test]
fn a_made_comment_does_not_keep_a_study() {
    let t = Setup::new();
    let l = &t.library;
    l.set_comment_rule(CommentRule {
        fields: vec![(0x0018, 0x0015)],
        study: true,
        series: true,
    });
    t.add(
        "1",
        &body(1, 1, 1, "HEAD").set(0x0008, 0x0020, "DA", "20010101"),
    );
    t.add(
        "2",
        &body(2, 1, 1, "HEAD").set(0x0008, 0x0020, "DA", "20010101"),
    );
    t.import();
    l.set_study_comment(id(l, 2), "Keep").unwrap();
    super::taken_over::database(l)
        .execute("UPDATE study SET date_added = 1", [])
        .unwrap();
    let policy = AutocleanPolicy {
        study_older_than_days: Some(100),
        keep_commented: true,
        ..AutocleanPolicy::default()
    };
    let found = l.propose_autoclean(&policy).unwrap();
    let studies: Vec<_> = found.iter().map(|c| c.study).collect();
    assert_eq!(studies, [id(l, 1)]);
}
