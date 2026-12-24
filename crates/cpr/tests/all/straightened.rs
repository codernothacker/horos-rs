use viewer_cpr::*;
use viewer_mpr::SlabMode;
use viewer_render::ReslicePlane;
use viewer_render::reference::reslice;
use viewer_types::{PlaneGeometry, Vec3};

use crate::common::*;

/// Diameter in every tenth row and for several turns, against twice the radius.
fn check_tube(name: &str, helix: Helix, points: usize, radius: f64) {
    let volume = helix_volume(helix, radius);
    let path = path(&helix.points(points), [0.0, 0.0, 1.0]);
    let length = path.length().mm() / helix.length() - 1.0;
    let (mut worst, mut worst_middle) = (0.0f64, 0.0f64);
    for turn in [0.0, 0.6, 1.3, 2.4] {
        let view = straightened(&path, 0.25, 4.0 * radius, turn);
        let image = image(&view, &volume);
        assert_eq!(image.pixels_outside(), 0);
        let middle = (f64::from(view.size()[0]) - 1.0) / 2.0;
        for row in (0..view.size()[1]).step_by(10) {
            let [left, right] = edges(&image, row, middle);
            let diameter = view.across(left, right).unwrap().mm();
            worst = worst.max((diameter / (2.0 * radius) - 1.0).abs());
            worst_middle = worst_middle.max(((left + right) / 2.0 - middle).abs() * 0.25);
        }
        let last = f64::from(view.size()[1]) - 1.0;
        let along = view.along(-0.5, last + 0.5).unwrap().mm();
        assert!((along / helix.length() - 1.0).abs() < 0.01);
    }
    println!(
        "{name}: diameter off by at most {:.3} %, length by {:.4} %, middle by {:.3} mm",
        worst * 100.0,
        length * 100.0,
        worst_middle
    );
    assert!(worst < 0.01 && length.abs() < 0.01);
    assert!(worst_middle < 0.1);
}

#[test]
fn helical_tube_is_straight_and_has_its_size() {
    check_tube("helix", HELIX, 17, 5.0);
}

#[test]
fn circular_tube_is_straight_and_has_its_size() {
    check_tube("arc", ARC, 9, 5.0);
}

#[test]
fn straight_tube_is_straight_and_has_its_size() {
    let direction = unit([0.3, -0.5, 0.8]);
    let start = [10.0, 20.0, -30.0];
    let end = add(start, direction, 60.0);
    let away = |p: Vec3| norm(cross(add(p, start, -1.0), direction));
    let volume = tilted(add(start, direction, 30.0), [20.0, 25.0, 34.0], |p| {
        tube(5.0, away(p))
    });
    let path = path(&[start, end], [1.0, 0.0, 0.0]);
    let view = straightened(&path, 0.25, 20.0, 0.3);
    let image = image(&view, &volume);
    let mut worst: f64 = 0.0;
    for row in 0..view.size()[1] {
        let [left, right] = edges(&image, row, 39.5);
        worst = worst.max((view.across(left, right).unwrap().mm() / 10.0 - 1.0).abs());
        assert!(((left + right) / 2.0 - 39.5).abs() * 0.25 < 0.05);
    }
    println!(
        "straight: diameter off by at most {:.3} %, length by {:.1e} mm",
        worst * 100.0,
        path.length().mm() - 60.0
    );
    assert!(worst < 0.01);
    assert!((path.length().mm() - 60.0).abs() < 1e-9);
}

/// A volume whose value is the distance along the helix: the picture shows it in every row.
#[test]
fn rows_are_millimetres_along_the_vessel() {
    let h = HELIX;
    let height = h.b * h.end / 2.0;
    let middle = add(h.center, [0.0, 0.0, height], 1.0);
    let volume = tilted(middle, [26.0, 26.0, height + 5.0], |p| {
        h.nearest(p).0 * h.speed()
    });
    let path = path(&h.points(25), [0.0, 0.0, 1.0]);
    let view = straightened(&path, 0.5, 4.0, 0.0);
    let image = image(&view, &volume);
    for row in 0..view.size()[1] {
        let shown = f64::from(image.value(4, row).unwrap());
        let (arc, _) = view.arc_at([3.5, f64::from(row)]).unwrap();
        assert!((shown - arc).abs() < 0.3, "row {row}: {shown} for {arc}");
    }
}

#[test]
fn pixels_map_there_and_back() {
    let mut random = Random(3);
    let mut worst: f64 = 0.0;
    for (h, count) in [(HELIX, 17), (ARC, 6)] {
        let path = path(&h.points(count), [0.0, 0.0, 1.0]);
        // Narrower than the radius of the bends, so nothing is folded.
        let view = straightened(&path, 0.4, 24.0, 1.0);
        assert!(view.folded_rows().is_empty());
        let size = view.size().map(f64::from);
        for _ in 0..3000 {
            let pixel = size.map(|n| random.within(-0.5, n - 0.5));
            let p = view.to_patient(pixel).unwrap();
            let back = view.locate(p).unwrap();
            let off = (back.pixel[0] - pixel[0]).hypot(back.pixel[1] - pixel[1]) * 0.4;
            worst = worst.max(off).max(back.depth_mm.abs());
            // A point beside the surface keeps its pixel.
            let arc = view.arc_at(pixel).unwrap().0;
            let f = path.at(arc);
            let side = unit(add(
                view.to_patient([size[0] - 0.5, pixel[1]]).unwrap(),
                view.to_patient([-0.5, pixel[1]]).unwrap(),
                -1.0,
            ));
            let beside = view.locate(add(p, cross(f.tangent, side), 1.5)).unwrap();
            let off = (beside.pixel[0] - pixel[0]).hypot(beside.pixel[1] - pixel[1]) * 0.4;
            worst = worst.max(off).max((beside.depth_mm - 1.5).abs());
        }
    }
    println!("straightened: there and back within {worst:.1e} mm");
    assert!(worst < 0.01);
}

#[test]
fn a_straight_path_equals_the_reslicer() {
    let mut random = Random(11);
    let volume = {
        let noise: Vec<f32> = (0..200_000)
            .map(|_| random.within(-1000.0, 3000.0) as f32)
            .collect();
        let smooth = tilted([0.0; 3], [15.0, 15.0, 15.0], |_| 0.0);
        let count = smooth.voxels.len();
        viewer_types::Volume {
            voxels: (0..count)
                .map(|i| noise[(i * 7919) % noise.len()])
                .collect(),
            ..smooth
        }
    };
    let direction = unit([0.4, 0.7, -0.6]);
    let across = unit(cross(direction, [0.0, 0.0, 1.0]));
    let start = add([1.0, -2.0, 0.5], direction, -22.0);
    let path = path(&[start, add(start, direction, 44.0)], across);
    for (mode, reference_mode) in [
        (SlabMode::Mean, viewer_render::SlabMode::Mean),
        (SlabMode::Max, viewer_render::SlabMode::Max),
        (SlabMode::Min, viewer_render::SlabMode::Min),
    ] {
        for thickness in [0.0, 6.0] {
            let view = Straightened::new(
                path.clone(),
                StraightenedOptions {
                    pixel_mm: 0.5,
                    width_mm: 40.5,
                    turn: 0.0,
                    slab: CurvedSlab { mode, thickness },
                },
            )
            .unwrap();
            assert_eq!(view.size(), [81, 89]);
            let image = image(&view, &volume);
            let plane = ReslicePlane {
                geometry: PlaneGeometry {
                    origin: add(start, across, -20.0),
                    row_dir: across,
                    col_dir: direction,
                    col_spacing: 0.5,
                    row_spacing: 0.5,
                },
                size: view.size(),
            };
            let slab = viewer_render::Slab {
                mode: reference_mode,
                thickness,
                samples: viewer_mpr::Samples::Even(image.slab_samples()),
            };
            let expected = reslice(&volume, &plane, &slab, -1000.0).unwrap();
            assert!(image.pixels_outside() > 0 && image.pixels_outside() < expected.len());
            for (a, b) in image.values().iter().zip(&expected) {
                assert!((f64::from(*a) - b).abs() < 0.01, "{a} {b}");
            }
        }
    }
}

#[test]
fn only_true_lengths_are_measured() {
    let path = path(&ARC.points(9), [0.0, 0.0, 1.0]);
    // Turned so that the bend is in the picture: columns go to or from the centre.
    let view = straightened(&path, 0.5, 20.0, std::f64::consts::FRAC_PI_2);
    let middle = 19.5;
    let axes = view.axes();
    assert_eq!(axes.horizontal, AxisDistance::Across);
    assert_eq!(axes.vertical, AxisDistance::OnCentreline);
    match view.measure([middle, 10.0], [middle, 90.0]) {
        Some(Measurement::Centreline(l)) => assert!((l.mm() - 40.0).abs() < 1e-9),
        other => panic!("{other:?}"),
    }
    match view.measure([4.0, 50.0], [30.0, 50.2]) {
        Some(Measurement::Across(l)) => assert!((l.mm() - 13.0).abs() < 1e-9),
        other => panic!("{other:?}"),
    }
    // 40 mm in the picture, 8 mm beside the path: on circles of 22 and 38 mm. The straight
    // distance is the chord.
    for (column, side) in [(middle - 16.0, -8.0), (middle + 16.0, 8.0)] {
        let a = view.to_patient([column, 50.0]).unwrap();
        let radius = distance(a, ARC.center);
        let expected = 30.0 + if radius > 30.0 { 8.0 } else { -8.0 };
        assert!((radius - expected).abs() < 0.05, "{side}");
        let scale = view.scale_beside([column, 50.0]).unwrap();
        assert!((scale - expected / 30.0).abs() < 0.01);
        match view.measure([column, 10.0], [column, 90.0]) {
            Some(Measurement::NotTrue { straight }) => {
                let chord = 2.0 * expected * (40.0 / 30.0 / 2.0f64).sin();
                assert!((straight.mm() - chord).abs() < 0.2);
            }
            other => panic!("{other:?}"),
        }
    }
    assert!(view.measure([-1.0, 0.0], [3.0, 0.0]).is_none());
    assert!(view.measure([f64::NAN, 0.0], [3.0, 0.0]).is_none());
    assert!(view.across(0.0, 40.0).is_none());
}

#[test]
fn folds_are_reported() {
    let small = Helix { a: 10.0, ..ARC };
    let path = path(&small.points(12), [0.0, 0.0, 1.0]);
    let in_plane = std::f64::consts::FRAC_PI_2;
    assert!(
        straightened(&path, 0.5, 14.0, in_plane)
            .folded_rows()
            .is_empty()
    );
    let wide = straightened(&path, 0.5, 30.0, in_plane);
    let folded: u32 = wide.folded_rows().iter().map(|r| r.len() as u32).sum();
    assert_eq!(folded, wide.size()[1]);
    // Out of the plane of the arc there is no bend.
    assert!(straightened(&path, 0.5, 30.0, 0.0).folded_rows().is_empty());
}

#[test]
fn slab_shows_what_is_beside_the_surface() {
    // A bright layer 3 to 4.5 mm above the plane of an arc.
    let volume = tilted(ARC.center, [36.0, 36.0, 8.0], |p| {
        let z = p[2] - ARC.center[2];
        if (3.0..4.5).contains(&z) { 500.0 } else { 0.0 }
    });
    let path = path(&ARC.points(9), [0.0, 0.0, 1.0]);
    let value = |mode, thickness| {
        let view = Straightened::new(
            path.clone(),
            StraightenedOptions {
                pixel_mm: 0.5,
                width_mm: 10.0,
                turn: std::f64::consts::FRAC_PI_2,
                slab: CurvedSlab { mode, thickness },
            },
        )
        .unwrap();
        image(&view, &volume).value(9, 60).unwrap()
    };
    assert_eq!(value(SlabMode::Max, 0.0), 0.0);
    assert_eq!(value(SlabMode::Max, 3.0), 0.0);
    assert!(value(SlabMode::Max, 10.0) > 450.0);
    assert_eq!(value(SlabMode::Min, 10.0), 0.0);
    // 1.5 of 10 mm.
    assert!((value(SlabMode::Mean, 10.0) - 75.0).abs() < 25.0);
}

#[test]
fn draft_covers_the_same_part() {
    let path = path(&HELIX.points(17), [0.0, 0.0, 1.0]);
    let volume = helix_volume(HELIX, 5.0);
    let view = straightened(&path, 0.2, 24.0, 0.5);
    let draft = view.draft();
    assert!(view.size()[0] >= 3 * draft.size()[0] && view.size()[1] >= 3 * draft.size()[1] - 3);
    let (full, coarse) = (image(&view, &volume), image(&draft, &volume));
    for row in 0..draft.size()[1] {
        for column in 0..draft.size()[0] {
            let p = draft
                .to_patient([f64::from(column), f64::from(row)])
                .unwrap();
            let at = view.locate(p).unwrap().pixel.map(|v| v.round());
            let shown = full.value(at[0] as u32, at[1] as u32).unwrap();
            assert!((shown - coarse.value(column, row).unwrap()).abs() < 20.0);
        }
    }
}
