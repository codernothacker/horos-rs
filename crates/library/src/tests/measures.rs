//! Measurements in the patient.

use super::*;
use crate::{SpaceMeasure, StudyId};

fn length(uid: &str) -> SpaceMeasure {
    SpaceMeasure {
        uid: uid.into(),
        space: "1.2.3".into(),
        points: vec![[0.1, -2.5, 1e-9], [3.0, 4.0, 5.0]],
        slab: 12.5,
        phase: Some(3),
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
