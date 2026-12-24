use viewer_cpr::*;
use viewer_mpr::Grid;

use crate::common::*;

#[test]
fn edits_and_undo() {
    let mut e = PathEditor::default();
    assert_eq!(e.path(None).unwrap_err(), PathError::TooFewPoints);
    e.apply(Edit::Add([0.0; 3])).unwrap();
    e.apply(Edit::Add([10.0, 0.0, 0.0])).unwrap();
    e.apply(Edit::Insert(1, [5.0, 5.0, 0.0])).unwrap();
    assert_eq!(e.points()[1], [5.0, 5.0, 0.0]);
    // A drag is one step.
    e.begin_drag();
    for i in 0..10 {
        e.apply(Edit::Move(1, [5.0, f64::from(i), 0.0])).unwrap();
    }
    assert!(e.can_undo());
    e.end_drag();
    e.apply(Edit::Delete(0)).unwrap();
    assert_eq!(e.points(), [[5.0, 9.0, 0.0], [10.0, 0.0, 0.0]]);
    assert!(e.undo() && e.points().len() == 3);
    assert!(e.undo() && e.points()[1] == [5.0, 5.0, 0.0]);
    assert!(e.redo() && e.points()[1] == [5.0, 9.0, 0.0]);
    e.apply(Edit::Clear).unwrap();
    assert!(!e.can_redo() && e.points().is_empty());
    while e.undo() {}
    assert!(e.points().is_empty() && !e.can_undo());
    // No more than 100 steps are kept.
    for i in 0..300 {
        e.apply(Edit::Add([f64::from(i), 0.0, 0.0])).unwrap();
    }
    let mut steps = 0;
    while e.undo() {
        steps += 1;
    }
    assert_eq!(steps, 100);
}

#[test]
fn bad_edits_change_nothing() {
    let mut e = PathEditor::from_points(vec![[0.0; 3], [10.0, 0.0, 0.0]]).unwrap();
    for (edit, error) in [
        (Edit::Add([10.0, 0.0, 0.001]), PathError::EqualPoints(1)),
        (Edit::Insert(1, [0.0; 3]), PathError::EqualPoints(0)),
        (Edit::Move(0, [10.0, 0.0, 0.0]), PathError::EqualPoints(0)),
        (Edit::Add([f64::NAN, 0.0, 0.0]), PathError::BadPoint(2)),
        (Edit::Add([1e6, 0.0, 0.0]), PathError::BadPoint(2)),
        (Edit::Delete(2), PathError::NoSuchPoint(2)),
        (Edit::Move(2, [1.0; 3]), PathError::NoSuchPoint(2)),
        (Edit::Insert(3, [1.0; 3]), PathError::NoSuchPoint(3)),
    ] {
        assert_eq!(e.apply(edit), Err(error));
    }
    assert_eq!(e.points().len(), 2);
    assert!(!e.can_undo());
}

#[test]
fn points_out_of_the_volume_are_named() {
    let volume = tilted([0.0; 3], [10.0; 3], |_| 1.0);
    let grid = Grid::of(&volume).unwrap();
    let points = vec![[0.0; 3], [80.0, 0.0, 0.0], [90.0, 0.0, 0.0]];
    let editor = PathEditor::from_points(points).unwrap();
    assert_eq!(editor.outside(&grid), [1, 2]);
    // The picture has values only where the volume is.
    let path = std::sync::Arc::new(editor.path(None).unwrap());
    let view = straightened(&path, 1.0, 5.0, 0.0);
    let image = image(&view, &volume);
    assert_eq!(image.value(2, 0), Some(1.0));
    assert_eq!(image.value(2, 85), None);
    assert_eq!(image.values()[85 * 5 + 2], -1000.0);
    let empty = image.values().iter().filter(|v| **v == -1000.0).count();
    assert_eq!(image.pixels_outside(), empty);
}
