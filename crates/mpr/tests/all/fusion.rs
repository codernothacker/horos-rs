use std::sync::Arc;

use viewer_engine::{FileHeader, PixelUnit, Refusal};
use viewer_mpr::*;
use viewer_types::Vec3;

use crate::common::*;

/// Rows of the rotation by an angle about (1, 2, 2) / 3, by the formula of Rodrigues.
fn turn(degrees: f64) -> [Vec3; 3] {
    let (s, c) = degrees.to_radians().sin_cos();
    let [x, y, z] = [1.0 / 3.0, 2.0 / 3.0, 2.0 / 3.0];
    let t = 1.0 - c;
    [
        [c + x * x * t, x * y * t - z * s, x * z * t + y * s],
        [y * x * t + z * s, c + y * y * t, y * z * t - x * s],
        [z * x * t - y * s, z * y * t + x * s, c + z * z * t],
    ]
}

const SHIFT: Vec3 = [12.0, -30.0, 7.5];

fn moved(rows: [Vec3; 3], p: Vec3) -> Vec3 {
    std::array::from_fn(|i| dot3(rows[i], p) + SHIFT[i])
}

const POINTS: [Vec3; 5] = [
    [10.0, 0.0, 0.0],
    [-20.0, 15.0, 3.0],
    [4.0, -30.0, 25.0],
    [33.0, 8.0, -40.0],
    [0.0, 0.0, 60.0],
];

#[test]
fn point_pairs_give_the_rotation_and_shift() {
    // Three points lie in one plane, and half a turn is the hard case of other methods.
    for degrees in [0.0, 1e-4, 7.0, 90.0, 179.999, 180.0, -120.0] {
        let rows = turn(degrees);
        for n in 3..=5 {
            let pairs: Vec<_> = POINTS[..n]
                .iter()
                .map(|p| PointPair {
                    base: *p,
                    overlay: moved(rows, *p),
                })
                .collect();
            let (rigid, residuals) = fit_rigid(&pairs).unwrap();
            assert!(residuals.max_mm < 1e-9, "{degrees} {n}: {residuals:?}");
            for p in [[1.0, 2.0, 3.0], [-100.0, 40.0, 77.0]] {
                assert!(dist(rigid.point(p), moved(rows, p)) < 1e-7, "{degrees} {n}");
            }
        }
    }
}

#[test]
fn residuals_are_in_mm() {
    // A square of 20 mm. Moving opposite corners by 1 mm to opposite sides turns nothing on
    // average, so the best motion is none, and 1 mm is left at every corner.
    let square = [
        [10.0, 10.0, 0.0],
        [-10.0, 10.0, 0.0],
        [-10.0, -10.0, 0.0],
        [10.0, -10.0, 0.0],
    ];
    let pairs = [0, 1, 2, 3].map(|i| PointPair {
        base: square[i],
        overlay: [
            square[i][0] + if i % 2 == 0 { 1.0 } else { -1.0 },
            square[i][1],
            0.0,
        ],
    });
    let (rigid, r) = fit_rigid(&pairs).unwrap();
    assert!(dist(rigid.point([10.0, 5.0, 3.0]), [10.0, 5.0, 3.0]) < 1e-9);
    assert_eq!(r.each_mm.len(), 4);
    assert!(r.each_mm.iter().all(|d| (d - 1.0).abs() < 1e-9));
    assert!((r.rms_mm - 1.0).abs() < 1e-9 && (r.max_mm - 1.0).abs() < 1e-9);

    // Sheared by x += y / 10. The best angle has the tangent
    // (sum x*y' - sum y*x') / (sum x*x' + sum y*y') = -40 / 800.
    let pairs = square.map(|base| PointPair {
        base,
        overlay: [base[0] + base[1] / 10.0, base[1], 0.0],
    });
    let (rigid, r) = fit_rigid(&pairs).unwrap();
    let turned = rigid.direction([1.0, 0.0, 0.0]);
    assert!((turned[1] / turned[0] + 0.05).abs() < 1e-9, "{turned:?}");
    let (s, c) = (-0.05f64).atan().sin_cos();
    let first = [10.0 * c - 10.0 * s, 10.0 * s + 10.0 * c, 0.0];
    assert!((r.each_mm[0] - dist(first, [11.0, 10.0, 0.0])).abs() < 1e-9);

    // A size that differs by 10 % is not hidden: the corners are 14.14 mm from the middle.
    let pairs = square.map(|base| PointPair {
        base,
        overlay: base.map(|v| v * 1.1),
    });
    let (_, r) = fit_rigid(&pairs).unwrap();
    let expected = 200f64.sqrt() * 0.1;
    assert!((r.rms_mm - expected).abs() < 1e-9 && (r.max_mm - expected).abs() < 1e-9);

    // A mirror image is not a rigid motion either.
    let pairs: Vec<_> = POINTS
        .iter()
        .map(|p| PointPair {
            base: *p,
            overlay: [-p[0], p[1], p[2]],
        })
        .collect();
    let (rigid, r) = fit_rigid(&pairs).unwrap();
    assert!(r.max_mm > 1.0);
    let [a, b, c] = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]].map(|v| rigid.direction(v));
    let det = a[0] * (b[1] * c[2] - b[2] * c[1]) - a[1] * (b[0] * c[2] - b[2] * c[0])
        + a[2] * (b[0] * c[1] - b[1] * c[0]);
    assert!((det - 1.0).abs() < 1e-9);
}

#[test]
fn points_that_leave_the_rotation_open_are_refused() {
    let pair = |p: Vec3| PointPair {
        base: p,
        overlay: p,
    };
    let line = [0.0, 10.0, 35.0, 50.0].map(|t| pair([t, 2.0 * t, -t]));
    assert_eq!(fit_rigid(&line).unwrap_err(), RegistrationError::OnOneLine);
    assert_eq!(
        fit_rigid(&[pair([1.0; 3]); 5]).unwrap_err(),
        RegistrationError::OnOneLine
    );
    assert_eq!(
        fit_rigid(&line[..2]).unwrap_err(),
        RegistrationError::TooFewPoints(2)
    );
    let mut bad = POINTS.map(pair);
    bad[2].overlay[1] = f64::NAN;
    assert_eq!(fit_rigid(&bad).unwrap_err(), RegistrationError::NotFinite);
}

fn ct() -> Phantom {
    Phantom::new([41, 41], axial(&even(21, 2.0)), ramp)
}

fn activity(p: Vec3) -> f64 {
    1000.0 + 20.0 * p[0] + 10.0 * p[1] - 5.0 * p[2]
}

/// PET with other voxels, in Bq/ml with a factor to SUV.
fn pet() -> Phantom {
    let planes = even(12, 4.0)
        .iter()
        .map(|z| {
            plane(
                [-20.0, -18.0, *z],
                [1.0, 0.0, 0.0],
                [0.0, 1.0, 0.0],
                [3.0, 3.5],
            )
        })
        .collect();
    let mut pet = Phantom::new([20, 18], planes, activity);
    pet.header.unit = PixelUnit::Other("Bq/ml".into());
    pet.header.suv_factor = Some(0.002);
    pet
}

/// One voxel can be hotter than all others together.
#[test]
fn a_hot_voxel_does_not_set_the_first_window() {
    let hot = |modality: &str, factor: Option<f64>| {
        let mut series = pet();
        series.header.suv_factor = factor;
        series.field = Arc::new(|p| match p[0].hypot(p[1]).hypot(p[2] - 20.0) < 2.0 {
            true => 1e6,
            false => activity(p),
        });
        let modality = modality.to_owned();
        series.adjust = Arc::new(move |_, h| {
            Arc::make_mut(&mut h.file).modality = Some(modality.clone());
        });
        series.spoil = Arc::new(|_, frame| {
            frame.default_window = None;
            Ok(())
        });
        series.build().unwrap()
    };
    let suv = hot("PT", Some(0.002));
    assert!(suv.range()[1] > 9e5);
    assert_eq!(suv.usual_range(), [0.0, 3000.0]);
    for other in [hot("PT", None), hot("NM", None)] {
        let [low, high] = other.usual_range();
        // By hand: without the hot one the values go from 200 to 2155.
        assert!((200.0..400.0).contains(&low), "{low}");
        assert!((1900.0..=2155.0).contains(&high), "{high}");
    }
}

fn with_file(mut series: Phantom, change: fn(&mut FileHeader)) -> Arc<SeriesVolume> {
    series.adjust = Arc::new(move |_, h| change(Arc::make_mut(&mut h.file)));
    Arc::new(series.build().unwrap())
}

#[test]
fn both_values_at_one_patient_point() {
    let fusion = Fusion::new(with_file(ct(), |_| {}), with_file(pet(), |_| {})).unwrap();
    assert_eq!((fusion.chosen_despite(), fusion.notice()), (None, None));
    let p = [7.3, -2.2, 13.1];
    let Reading { base, overlay } = fusion.read(p);
    let (base, overlay) = (base.unwrap(), overlay.unwrap());
    assert!((base.value - ramp(p)).abs() < 1e-4);
    assert_eq!((base.unit.label(), base.suv), ("HU", None));
    assert!((overlay.value - activity(p)).abs() < 1e-3);
    assert_eq!(overlay.unit.label(), "Bq/ml");
    assert!((overlay.suv.unwrap() - 0.002 * activity(p)).abs() < 1e-6);
    // In the PET only.
    let read = fusion.read([-15.0, 0.0, 10.0]);
    assert!(read.base.is_none() && read.overlay.is_some());
}

#[test]
fn another_space_needs_the_choice_of_the_user() {
    type Change = fn(&mut FileHeader);
    let cases: [(Change, Refusal); 4] = [
        (
            |f| f.frame_of_reference_uid = Some("9".into()),
            Refusal::DifferentFrameOfReference,
        ),
        (
            |f| f.frame_of_reference_uid = None,
            Refusal::DifferentFrameOfReference,
        ),
        (|f| f.study_uid = Some("9".into()), Refusal::DifferentStudy),
        (|f| f.study_uid = None, Refusal::DifferentStudy),
    ];
    for (change, refusal) in cases {
        let (base, overlay) = (with_file(ct(), |_| {}), with_file(pet(), change));
        assert_eq!(
            Fusion::new(Arc::clone(&base), Arc::clone(&overlay)).unwrap_err(),
            refusal
        );
        let fusion = Fusion::by_user_choice(base, overlay);
        assert_eq!(fusion.chosen_despite(), Some(refusal));
        assert!(fusion.notice().unwrap().starts_with("Fused by user choice"));
    }
    // Unknown on both sides is not the same.
    let unknown: fn(&mut FileHeader) = |f| f.frame_of_reference_uid = None;
    assert!(Fusion::new(with_file(ct(), unknown), with_file(pet(), unknown)).is_err());
    // No flag where none is needed.
    let fusion = Fusion::by_user_choice(with_file(ct(), |_| {}), with_file(pet(), |_| {}));
    assert_eq!(fusion.notice(), None);
}

#[test]
fn a_registration_moves_the_overlay() {
    let change: fn(&mut FileHeader) = |f| f.frame_of_reference_uid = Some("9".into());
    let mut fusion = Fusion::by_user_choice(with_file(ct(), |_| {}), with_file(pet(), change));
    // The overlay has everything 6 mm further to the left and 4 mm higher.
    let pairs = [[0.0, 0.0, 5.0], [20.0, 3.0, 9.0], [5.0, 20.0, 30.0]].map(|p| PointPair {
        base: p,
        overlay: [p[0] + 6.0, p[1], p[2] + 4.0],
    });
    assert!(fusion.register(&pairs).unwrap().max_mm < 1e-9);
    let p = [3.0, 4.0, 5.0];
    let there = [9.0, 4.0, 9.0];
    let read = fusion.read(p);
    assert!((read.base.unwrap().value - ramp(p)).abs() < 1e-4);
    assert!((read.overlay.unwrap().value - activity(there)).abs() < 1e-3);
    let base_plane = plane(p, [0.0, 1.0, 0.0], [0.0, 0.0, -1.0], [0.4, 0.5]);
    let overlay_plane = fusion.overlay_plane(&base_plane);
    assert!(dist(overlay_plane.origin, there) < 1e-9);
    assert!(dist(pixel(&overlay_plane, 3.0, 2.0), [9.0, 5.2, 8.0]) < 1e-9);
    let notice = fusion.notice().unwrap();
    assert!(notice.contains("user choice") && notice.contains("3 point pairs, residual 0.0 mm"));
    // An error keeps what is there.
    assert!(fusion.register(&pairs[..2]).is_err());
    assert!(fusion.residuals().is_some());
    fusion.clear_registration();
    let read = fusion.read(p);
    assert!((read.overlay.unwrap().value - activity(p)).abs() < 1e-3);
}
