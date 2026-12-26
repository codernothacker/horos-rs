//! Measurements in the patient.

use super::*;
use crate::{Sight, SpaceMeasure, SpaceShape, StudyId};

fn length(uid: &str) -> SpaceMeasure {
    SpaceMeasure {
        uid: uid.into(),
        space: "1.2.3".into(),
        points: vec![[0.1, -2.5, 1e-9], [3.0, 4.0, 5.0]],
        slab: 12.5,
        phase: Some(3),
        name: String::new(),
        sight: None,
        shape: None,
    }
}

#[test]
fn they_stay_with_their_study_bit_by_bit() {
    let t = Setup::new();
    t.add("a", &Dicom::new(1, 1, 1));
    t.add("b", &Dicom::new(2, 1, 1));
    t.import();
    let page = t.library.studies(&Default::default()).unwrap();
    let [one, two] = [page.rows[0].id, page.rows[1].id];
    let (mut a, b) = (length("a"), length("b"));
    let put = [a.clone(), b.clone()];
    t.library.change_space_measures(one, &put, &[]).unwrap();
    assert_eq!(t.library.space_measures(one).unwrap(), put);
    assert!(t.library.space_measures(two).unwrap().is_empty());

    // Moved, and the place in the list is the same.
    a.points[0] = [7.0; 3];
    let moved = std::slice::from_ref(&a);
    t.library.change_space_measures(one, moved, &[]).unwrap();
    assert_eq!(t.library.space_measures(one).unwrap(), [a.clone(), b]);

    // All or nothing.
    let mut wrong = length("c");
    wrong.points[1][2] = f64::NAN;
    let both = [length("d"), wrong];
    assert!(t.library.change_space_measures(one, &both, &[]).is_err());
    let none = t
        .library
        .change_space_measures(StudyId(99), &both[..1], &[]);
    assert!(matches!(none, Err(Error::NotFound("study"))));
    assert_eq!(t.library.space_measures(one).unwrap().len(), 2);

    // Not from another study.
    let gone = ["b".to_owned()];
    t.library.change_space_measures(two, &[], &gone).unwrap();
    assert_eq!(t.library.space_measures(one).unwrap().len(), 2);
    t.library.change_space_measures(one, &[], &gone).unwrap();
    assert_eq!(t.library.space_measures(one).unwrap(), [a]);

    t.library.delete_studies(&[one]).unwrap();
    assert!(t.library.space_measures(one).unwrap().is_empty());
}

/// A name and the doubt about a place, and what programs do that do not know them.
#[test]
fn names_and_doubts_are_kept() {
    let t = Setup::new();
    t.add("a", &Dicom::new(1, 1, 1));
    t.import();
    let study = t.library.studies(&Default::default()).unwrap().rows[0].id;
    let named = SpaceMeasure {
        name: "Apex \u{e4}\"".into(),
        ..length("a")
    };
    let seen = SpaceMeasure {
        sight: Some(Sight {
            projection: true,
            reach: vec![[[0.1, -2.5, 1e-9], [0.1, 9.0, 1.0 / 3.0]], [[3.0; 3]; 2]],
        }),
        ..length("b")
    };
    let put = [named, seen, length("c")];
    let library = &t.library;
    library.change_space_measures(study, &put, &[]).unwrap();
    assert_eq!(library.space_measures(study).unwrap(), put);

    // Every place needs its doubt.
    let mut wrong = put[1].clone();
    wrong.sight.as_mut().unwrap().reach.pop();
    assert!(library.change_space_measures(study, &[wrong], &[]).is_err());

    let blob = |uid: &str| -> Vec<u8> {
        let query = "SELECT points FROM space_measure WHERE uid = ?1";
        let db = library.inner.read();
        db.query_row(query, [uid], |r| r.get(0)).unwrap()
    };
    // As it always was.
    assert_eq!(blob("c").len(), 6 * 8);
    // Read as places only, there are more than three, and some are no numbers.
    let old = blob("b");
    let values = old
        .as_chunks::<8>()
        .0
        .iter()
        .map(|b| f64::from_le_bytes(*b));
    let values: Vec<f64> = values.collect();
    assert!(values.len() >= 12 && values[6..9].iter().all(|v| v.is_nan()));

    // Something that this program cannot read is left out, and not taken away.
    let write = "UPDATE space_measure SET points = ?1 WHERE uid = 'a'";
    let mut newer = blob("a");
    newer.truncate(6 * 8 + 24);
    newer.extend(b"?");
    let changed = library.inner.write(|tx| Ok(tx.execute(write, [&newer])?));
    changed.unwrap();
    assert_eq!(library.space_measures(study).unwrap(), put[1..]);
    assert_eq!(blob("a"), newer);
}

/// A program that knows points, lengths and angles only finds no place at all.
#[test]
fn shapes_are_kept_and_are_nothing_else_without_their_kind() {
    let t = Setup::new();
    t.add("a", &Dicom::new(1, 1, 1));
    t.import();
    let study = t.library.studies(&Default::default()).unwrap().rows[0].id;
    let shaped = |uid: &str, shape: SpaceShape, points: usize| SpaceMeasure {
        points: (0..points).map(|i| [i as f64 / 3.0, 1e-9, -2.5]).collect(),
        shape: Some(shape),
        ..length(uid)
    };
    let put = [
        shaped("a", SpaceShape::Rectangle, 4),
        shaped("b", SpaceShape::OpenPolygon, 2),
        shaped("c", SpaceShape::Pencil, crate::MOST_POINTS),
        SpaceMeasure {
            name: "Here".into(),
            ..shaped("d", SpaceShape::Text, 1)
        },
    ];
    let library = &t.library;
    library.change_space_measures(study, &put, &[]).unwrap();
    assert_eq!(library.space_measures(study).unwrap(), put);
    for uid in ["a", "b", "c", "d"] {
        let db = library.inner.read();
        let query = "SELECT points FROM space_measure WHERE uid = ?1";
        let blob: Vec<u8> = db.query_row(query, [uid], |r| r.get(0)).unwrap();
        assert_eq!(blob[..24], [0xFF; 24]);
    }
    for wrong in [
        shaped("e", SpaceShape::Oval, 3),
        shaped("e", SpaceShape::ClosedPolygon, 2),
        shaped("e", SpaceShape::Pencil, crate::MOST_POINTS + 1),
    ] {
        assert!(library.change_space_measures(study, &[wrong], &[]).is_err());
    }
}
