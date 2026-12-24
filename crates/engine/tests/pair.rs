//! Two studies side by side, against distances known by hand.

mod common;

use common::*;
use viewer_engine::*;

const DOWN: (viewer_types::Vec3, viewer_types::Vec3) = ([1.0, 0.0, 0.0], [0.0, -1.0, 0.0]);

/// Axial slices of 100 x 100 mm from `z` on, `step` apart.
fn stack(frame: &str, count: usize, z: f64, step: f64) -> SeriesGeometry {
    planes(frame, count, z, step, AXIAL)
}

fn planes(
    frame: &str,
    count: usize,
    z: f64,
    step: f64,
    directions: (viewer_types::Vec3, viewer_types::Vec3),
) -> SeriesGeometry {
    let at = |i| slice([0.0, 0.0, z + step * i as f64], directions, [100, 100], 1.0);
    SeriesGeometry {
        // Each series is a study of its own.
        study_uid: Some(format!("{frame} {z} {step}")),
        frame_of_reference_uid: (!frame.is_empty()).then(|| frame.into()),
        slices: (0..count).map(|i| Some(at(i))).collect(),
    }
}

fn matched(a: &SeriesGeometry, i: usize, b: &SeriesGeometry, j: usize) -> HandMatch {
    let middle = [49.5, 49.5];
    let slices = (a.slice(i).unwrap(), b.slice(j).unwrap());
    HandMatch::of_images((slices.0, middle), (slices.1, middle)).unwrap()
}

fn z(series: &SeriesGeometry, index: usize) -> f64 {
    series.slice(index).unwrap().plane.origin[2]
}

#[test]
fn one_frame_of_reference_goes_by_position() {
    let a = stack("one", 40, 0.0, 2.0);
    let b = stack("one", 30, 10.0, 5.0);
    // A match by hand is not asked for, and does not count.
    let hand = matched(&a, 0, &b, 9);
    let relation = Relation::between(&a, &b, Some(hand)).unwrap();
    assert_eq!(relation, Relation::Position);
    for (from, to) in [(5, 0), (15, 4), (39, 14)] {
        let found = relation.frame(&a, from, &b, 0).unwrap();
        assert_eq!(found, to);
        assert!((z(&a, from) - z(&b, found)).abs() <= 2.5);
    }
    // 0 mm is 10 mm below the first slice, and that is more than one step.
    let refused = relation.frame(&a, 0, &b, 7);
    assert_eq!(refused, Err(Refusal::TooFar { distance: 10.0 }));
}

#[test]
fn other_frames_of_reference_need_a_match_by_hand() {
    // The same positions by chance.
    let a = stack("one", 40, 0.0, 2.0);
    let b = stack("two", 40, 0.0, 2.0);
    let refused = Relation::between(&a, &b, None);
    assert_eq!(refused, Err(Refusal::DifferentFrameOfReference));
    // Unknown is not the same.
    let unknown = stack("", 40, 0.0, 2.0);
    let refused = Relation::between(&unknown, &unknown, None);
    assert_eq!(refused, Err(Refusal::DifferentFrameOfReference));
    assert!(pair_lines(&a, 3, &b, 3).is_err());

    let nowhere = SeriesGeometry {
        slices: vec![None; 5],
        ..Default::default()
    };
    let hand = matched(&a, 0, &b, 0);
    for (a, b) in [(&a, &nowhere), (&nowhere, &b)] {
        let refused = Relation::between(a, b, Some(hand));
        assert_eq!(refused, Err(Refusal::NoGeometry));
    }
}

#[test]
fn a_match_goes_on_by_distance() {
    let a = stack("one", 40, 0.0, 2.0);
    // Three times as far apart, and with the origin of another day.
    let b = stack("two", 20, -500.0, 6.0);
    // 20 mm here is -470 mm there.
    let hand = matched(&a, 10, &b, 5);
    close(hand.offset(), -490.0);
    close(hand.reversed().offset(), 490.0);
    let there = Relation::between(&a, &b, Some(hand)).unwrap();
    let back = Relation::Hand(hand.reversed());
    for i in 0..40 {
        let distance = z(&a, i) - 20.0;
        let found = there.frame(&a, i, &b, 0).unwrap();
        assert!((z(&b, found) + 470.0 - distance).abs() <= 3.0, "{i}");
        // The nearest slice is within half a step.
        let again = back.frame(&b, found, &a, i).unwrap();
        assert!((z(&a, again) - z(&a, i)).abs() <= 3.0, "{i} {again}");
    }
    assert_eq!(there.frame(&a, 13, &b, 0), Ok(6));
    // The last slice there is 104 mm along here, and the series ends at 78 mm.
    assert_eq!(
        back.frame(&b, 19, &a, 0),
        Err(Refusal::TooFar { distance: 26.0 })
    );
}

#[test]
fn the_order_of_the_images_does_not_matter() {
    let a = stack("one", 40, 0.0, 2.0);
    // The normal points to the feet, and so do the numbers.
    let b = planes("two", 40, 300.0, -2.0, DOWN);
    let hand = matched(&a, 10, &b, 20);
    close(hand.offset(), 240.0);
    close(hand.axis()[2], 1.0);
    let relation = Relation::Hand(hand);
    for (from, to) in [(10, 20), (13, 17), (0, 30), (25, 5)] {
        assert_eq!(relation.frame(&a, from, &b, 0), Ok(to));
        close(z(&b, to) - z(&a, from), 240.0);
    }
    close(hand.reversed().offset(), -240.0);
    close(hand.reversed().axis()[2], 1.0);
}

#[test]
fn only_parallel_series_follow() {
    let a = stack("one", 40, 0.0, 2.0);
    let b = planes("two", 40, 100.0, 2.0, SAGITTAL);
    let middle = [49.5, 49.5];
    let refused =
        HandMatch::of_images((a.slice(0).unwrap(), middle), (b.slice(0).unwrap(), middle));
    assert_eq!(refused, Err(Refusal::NotParallel));
    // A match of two axial images says nothing about others.
    let c = stack("two", 40, 0.0, 2.0);
    let relation = Relation::Hand(matched(&a, 0, &c, 0));
    assert_eq!(relation.frame(&a, 3, &b, 0), Err(Refusal::NotParallel));
    assert_eq!(relation.frame(&b, 3, &c, 0), Err(Refusal::NotParallel));
}

#[test]
fn tilted_stacks_count_along_the_normal() {
    let (sin, cos) = 0.3_f64.sin_cos();
    let directions = ([1.0, 0.0, 0.0], [0.0, cos, sin]);
    // Moved along the table: a step of 5 mm there is less along the normal.
    let tilted = |frame: &str, z: f64, step: f64| {
        let at = |i| slice([0.0, 0.0, z + step * i as f64], directions, [100, 100], 1.0);
        SeriesGeometry {
            study_uid: None,
            frame_of_reference_uid: Some(frame.into()),
            slices: (0..30).map(|i| Some(at(i))).collect(),
        }
    };
    let (a, b) = (tilted("one", 0.0, 5.0), tilted("two", 1000.0, 2.5));
    let hand = matched(&a, 0, &b, 0);
    close(hand.offset(), 1000.0 * cos);
    let relation = Relation::Hand(hand);
    for i in 0..15 {
        assert_eq!(relation.frame(&a, i, &b, 0), Ok(2 * i));
    }
}

#[test]
fn a_saved_match_must_make_sense() {
    let a = stack("one", 4, 0.0, 2.0);
    let hand = matched(&a, 1, &a, 3);
    let [from, to] = hand.places();
    assert_eq!(HandMatch::of_places(from, to), Ok(hand));
    let broken = Place {
        point: [f64::NAN; 3],
        ..from
    };
    assert!(HandMatch::of_places(broken, to).is_err());
    let flat = Place {
        normal: [0.0; 3],
        ..from
    };
    assert!(HandMatch::of_places(from, flat).is_err());
}

// ------------------------------------------------------- whole viewports

fn header(size: [u32; 2], mm: Option<f64>) -> FrameHeader {
    FrameHeader {
        file: std::sync::Arc::new(FileHeader {
            modality: Some("CT".into()),
            ..FileHeader::default()
        }),
        width: size[0],
        height: size[1],
        pixel_spacing: mm.map(|mm| [mm; 2]),
        unit: PixelUnit::Hounsfield,
        ..FrameHeader::default()
    }
}

const ZOOM: PairSettings = PairSettings {
    frame: false,
    window: false,
    zoom: true,
};

/// Millimetres per point.
fn scale(v: &Viewport, mm: f64, density: f64) -> f64 {
    mm / (v.view().unwrap().zoom / density)
}

#[test]
fn the_same_size_on_displays_of_different_scale() {
    let a = stack("one", 20, 0.0, 2.0);
    let mut b = stack("two", 20, 700.0, 2.0);
    for s in b.slices.iter_mut().flatten() {
        *s = slice([30.0, 40.0, s.plane.origin[2]], AXIAL, [200, 200], 0.5);
    }
    // The middle of both images shows the same: (49.5, 49.5) and (79.75, 89.75).
    let hand = HandMatch::of_images(
        (a.slice(5).unwrap(), [49.5; 2]),
        (b.slice(5).unwrap(), [99.5; 2]),
    )
    .unwrap();
    let (ha, hb) = (header([100, 100], Some(1.0)), header([200, 200], Some(0.5)));
    let (from, to) = (
        SyncPeer {
            geometry: &a,
            header: &ha,
        },
        SyncPeer {
            geometry: &b,
            header: &hb,
        },
    );
    let mut va = Viewport::new(20, [400.0, 400.0]);
    let mut vb = Viewport::new(20, [900.0, 600.0]);
    va.set_image(image([100, 100]));
    vb.set_image(image([200, 200]));
    va.apply(Command::GoTo(8));
    va.apply(Command::SetZoom(Zoom::Scale(6.0)));
    va.apply(Command::Pan {
        dx: -60.0,
        dy: 30.0,
    });
    let all = PairSettings {
        frame: true,
        ..ZOOM
    };
    let done = follow_pair(
        all,
        Relation::between(&a, &b, Some(hand)),
        &va,
        from,
        &mut vb,
        to,
        [1.0, 1.5],
    );
    assert_eq!((done.frame, done.zoom_pan), (Ok(8), Ok(())));
    assert_eq!(done.window, Err(Refusal::Off));
    close(scale(&va, 1.0, 1.0), 1.0 / 6.0);
    close(scale(&vb, 0.5, 1.5), 1.0 / 6.0);
    // 10 mm to the right of the middle, and 5 mm above it.
    close2(va.view().unwrap().center, [59.5, 44.5]);
    close2(vb.view().unwrap().center, [119.5, 89.5]);
    assert!(!vb.can_undo());

    // Not matched: only the size.
    let mut fresh = Viewport::new(20, [900.0, 600.0]);
    fresh.set_image(image([200, 200]));
    let refused = Relation::between(&a, &b, None);
    let done = follow_pair(all, refused, &va, from, &mut fresh, to, [1.0, 1.0]);
    assert_eq!(done.frame, Err(Refusal::DifferentFrameOfReference));
    assert_eq!(done.zoom_pan, Ok(()));
    assert_eq!(fresh.state().frame, 0);
    close(scale(&fresh, 0.5, 1.0), 1.0 / 6.0);
    close2(fresh.view().unwrap().center, [99.5, 99.5]);
}

#[test]
fn no_zoom_without_a_known_size() {
    let none = SeriesGeometry {
        slices: vec![None],
        ..Default::default()
    };
    let mut va = Viewport::new(1, [400.0, 400.0]);
    va.set_image(image([100, 100]));
    va.apply(Command::SetZoom(Zoom::Scale(8.0)));
    va.apply(Command::Pan { dx: -80.0, dy: 0.0 });
    let detector = |mm| FrameHeader {
        spacing_at_detector: true,
        ..header([200, 200], mm)
    };
    let known = header([100, 100], Some(1.0));
    for (from, to, expected) in [
        (
            &known,
            header([200, 200], None),
            Err(Refusal::UnknownSpacing),
        ),
        (
            &known,
            header([200, 200], Some(0.0)),
            Err(Refusal::UnknownSpacing),
        ),
        (&known, detector(Some(0.5)), Err(Refusal::DifferentSpacing)),
        (&known, header([200, 200], Some(0.5)), Ok(())),
        (&detector(Some(1.0)), detector(Some(0.5)), Ok(())),
    ] {
        let mut vb = Viewport::new(1, [400.0, 400.0]);
        vb.set_image(image([200, 200]));
        let before = vb.view();
        let done = follow_pair(
            ZOOM,
            Err(Refusal::NoGeometry),
            &va,
            SyncPeer {
                geometry: &none,
                header: from,
            },
            &mut vb,
            SyncPeer {
                geometry: &none,
                header: &to,
            },
            [1.0; 2],
        );
        assert_eq!(done.zoom_pan, expected);
        if expected.is_ok() {
            close(vb.view().unwrap().zoom, 4.0);
        } else {
            assert_eq!(vb.view(), before);
        }
    }
}
