use super::*;

/// A study of the patient `ID1`, unless something else is set.
fn study(number: u32, date: &str, modality: &str) -> Dicom {
    Dicom::new(number, 1, 1)
        .set(0x0010, 0x0010, "PN", "Doe^Jane")
        .set(0x0010, 0x0020, "LO", "ID1")
        .set(0x0010, 0x0030, "DA", "19700102")
        .set(0x0008, 0x0020, "DA", date)
        .set(0x0008, 0x0060, "CS", modality)
}

fn row(t: &Setup, uid: &str) -> StudyRow {
    let mut rows = t.library.studies_by_study_instance_uid(uid).unwrap();
    assert_eq!(rows.len(), 1, "{uid}");
    rows.remove(0)
}

#[test]
fn earlier_studies_of_the_same_id_and_kind() {
    let t = Setup::new();
    let files = [
        study(1, "20250601", "CT"),
        study(2, "20240301", "CT"),
        study(3, "20250101", "CT"),
        // Later, of another kind, of another patient, and without a date.
        study(4, "20250602", "CT"),
        study(5, "20250102", "MR"),
        study(6, "20250103", "CT").set(0x0010, 0x0020, "LO", "ID11"),
        study(7, "", "CT"),
        // Another spelling of the name is another patient for the library, with the same ID.
        study(8, "20241231", "CT").set(0x0010, 0x0010, "PN", "Doe^J"),
        // The same day, in the morning and in the evening.
        study(9, "20250601", "CT").set(0x0008, 0x0030, "TM", "080000"),
        study(10, "20250601", "CT").set(0x0008, 0x0030, "TM", "200000"),
        study(11, "20250301", "CT").set(0x0010, 0x0020, "LO", ""),
        study(12, "20250201", "CT").set(0x0010, 0x0020, "LO", ""),
        // Reports with both kinds of images.
        study(1, "20250601", "SR").set(0x0008, 0x0018, "UI", "1.1.2.1"),
        study(5, "20250102", "SR").set(0x0008, 0x0018, "UI", "1.5.2.1"),
    ];
    for (i, file) in files.iter().enumerate() {
        let file = if i >= 12 {
            &file.clone().set(0x0020, 0x000E, "UI", &format!("1.2.{i}"))
        } else {
            file
        };
        t.add(&i.to_string(), file);
    }
    assert_eq!(t.import().imported, 14);
    let found = |uid: &str, limit| -> Vec<String> {
        let rows = t.library.earlier_studies(row(&t, uid).id, limit).unwrap();
        let uids = rows.into_iter().map(|s| s.study_instance_uid.unwrap());
        uids.collect()
    };
    assert!(row(&t, "1.1").modalities.contains(&"SR".into()));
    assert_eq!(found("1.1", 10), ["1.9", "1.3", "1.8", "1.2"]);
    assert_eq!(found("1.1", 2), ["1.9", "1.3"]);
    assert_eq!(found("1.10", 1), ["1.1"]);
    for none in ["1.2", "1.5", "1.6", "1.7", "1.11"] {
        assert!(found(none, 10).is_empty(), "{none}");
    }
    // Of any date and kind, but of nobody else: the rule for the patient is the same.
    let others = |uid: &str, limit| -> Vec<String> {
        let rows = t.library.other_studies(row(&t, uid).id, limit).unwrap();
        let uids = rows.into_iter().map(|s| s.study_instance_uid.unwrap());
        uids.collect()
    };
    let all = [
        "1.4", "1.10", "1.1", "1.9", "1.5", "1.3", "1.8", "1.2", "1.7",
    ];
    for this in all {
        let rest: Vec<_> = all.iter().filter(|u| **u != this).copied().collect();
        assert_eq!(others(this, 20), rest, "{this}");
    }
    assert_eq!(others("1.2", 3), ["1.4", "1.10", "1.1"]);
    // One rule for both: what is compared as an earlier study is what these are, without those
    // that are later or of another kind.
    for i in 1..=12 {
        let this = row(&t, &format!("1.{i}"));
        let when = |s: &StudyRow| (s.study_date.clone(), s.study_time.clone());
        let mut rest = t.library.other_studies(this.id, 20).unwrap();
        rest.retain(|s| {
            let dated = !s.study_date.is_empty() && !this.study_date.is_empty();
            let kind = |m: &String| m != "SR" && this.modalities.contains(m);
            dated && when(s) < when(&this) && s.modalities.iter().any(kind)
        });
        assert!(
            rest == t.library.earlier_studies(this.id, 20).unwrap(),
            "{i}"
        );
    }
    for none in ["1.6", "1.11", "1.12"] {
        assert!(others(none, 20).is_empty(), "{none}");
    }
}

#[test]
fn what_speaks_against_one_patient() {
    let t = Setup::new();
    t.add("1", &study(1, "20250601", "CT"));
    t.import();
    let a = t.only_study();
    let differs = |change: fn(&mut StudyRow)| {
        let mut b = a.clone();
        change(&mut b);
        let d = PatientDifference::between(&a, &b);
        assert_eq!(d, PatientDifference::between(&b, &a));
        assert_eq!(d.any(), d.id || d.name || d.birth_date);
        [d.id, d.name, d.birth_date]
    };
    let same = [false; 3];
    assert_eq!(differs(|_| {}), same);
    assert_eq!(differs(|b| b.patient_name = "DOE^JANE^^=X".into()), same);
    assert_eq!(differs(|b| b.patient_id = " id1 ".into()), same);
    let id = [true, false, false];
    assert_eq!(differs(|b| b.patient_id = "ID01".into()), id);
    assert_eq!(differs(|b| b.patient_id.clear()), id);
    let name = [false, true, false];
    assert_eq!(differs(|b| b.patient_name = "Doe^John".into()), name);
    assert_eq!(differs(|b| b.patient_name.clear()), name);
    let born = [false, false, true];
    assert_eq!(differs(|b| b.patient_birth_date = "19700103".into()), born);

    let mut nobody = a.clone();
    nobody.patient_id.clear();
    let unknown = PatientDifference::between(&nobody, &nobody);
    assert!(unknown.id && !unknown.name);
    let all = PatientDifference {
        id: true,
        name: true,
        birth_date: true,
    };
    assert!(unknown.is_within(all) && !all.is_within(unknown));
}
