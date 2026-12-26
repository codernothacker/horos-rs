//! Phases from headers alone. Every expected number is one that is written here into a header.

use std::sync::Arc;

use viewer_engine::{DimensionKind, FileHeader, FrameHeader, PhaseError, Phases};
use viewer_types::{PlaneGeometry, Vec3};

const X: Vec3 = [1.0, 0.0, 0.0];
const Y: Vec3 = [0.0, 1.0, 0.0];

fn header(origin: Vec3, row_dir: Vec3, col_dir: Vec3) -> FrameHeader {
    FrameHeader {
        file: Arc::new(FileHeader {
            study_uid: Some("1.2.1".into()),
            frame_of_reference_uid: Some("1.2.4".into()),
            ..FileHeader::default()
        }),
        width: 64,
        height: 48,
        geometry: Some(PlaneGeometry {
            origin,
            row_dir,
            col_dir,
            col_spacing: 0.8,
            row_spacing: 0.8,
        }),
        ..FrameHeader::default()
    }
}

/// `at` is the phase and slice of each image, `change` writes what the scanner would.
fn series(
    images: usize,
    at: impl Fn(usize) -> (usize, usize),
    change: impl Fn(&mut FrameHeader, usize, usize),
) -> Vec<Arc<FrameHeader>> {
    let one = |i| {
        let (phase, slice) = at(i);
        let mut h = header([0.0, 0.0, 5.0 * slice as f64], X, Y);
        change(&mut h, phase, slice);
        Arc::new(h)
    };
    (0..images).map(one).collect()
}

#[test]
fn trigger_times_in_every_order() {
    // Slice after slice through all phases, phase after phase, and the last phase first.
    let orders: [fn(usize) -> (usize, usize); 3] = [
        |i| (i % 5, i / 5),
        |i| (i / 4, i % 4),
        |i| (4 - i / 4, 3 - i % 4),
    ];
    for at in orders {
        let all = series(20, at, |h, phase, slice| {
            // Each slice has a heartbeat of its own.
            h.acquisition.trigger_time_ms = Some((40.0 + slice as f64) * phase as f64);
        });
        let phases = Phases::of(&all).unwrap();
        assert_eq!((phases.count(), phases.slices()), (5, 4));
        assert_eq!(phases.dimension().kind, DimensionKind::CardiacPhase);
        // The mean of 40, 41, 42 and 43 ms times the phase.
        assert_eq!(phases.dimension().values, [0.0, 41.5, 83.0, 124.5, 166.0]);
        for i in 0..20 {
            let (phase, slice) = at(i);
            assert_eq!(phases.place(i), Some([phase, slice]));
            assert_eq!(phases.image(phase, slice), Some(i));
        }
        assert_eq!((phases.place(20), phases.image(5, 0)), (None, None));
        assert!(phases.images(5).is_empty());
    }
}

#[test]
fn temporal_positions_of_colour_images_and_of_one_slice() {
    let all = series(
        6,
        |i| (i / 2, i % 2),
        |h, phase, _| {
            h.color = true;
            h.acquisition.temporal_position_identifier = Some(phase as i64 + 1);
        },
    );
    let phases = Phases::of(&all).unwrap();
    assert_eq!((phases.count(), phases.slices()), (3, 2));
    assert_eq!(phases.dimension().values, [1.0, 2.0, 3.0]);
    assert_eq!(phases.dimension().attribute, "Temporal Position Identifier");

    let all = series(
        30,
        |i| (29 - i, 0),
        |h, phase, _| h.acquisition.frame_reference_time_ms = Some(500.0 * phase as f64),
    );
    let phases = Phases::of(&all).unwrap();
    assert_eq!((phases.count(), phases.slices()), (30, 1));
    assert_eq!(phases.image(3, 0), Some(26));
    assert_eq!(phases.dimension().label(3), "1500 ms");
}

#[test]
fn planes_that_turn_around_an_axis() {
    // Three long axes of a heart, 60 degrees apart, through one point.
    let plane = |k: usize| {
        let (sin, cos) = (k as f64 * std::f64::consts::FRAC_PI_3).sin_cos();
        let row = [cos, sin, 0.0];
        let origin = row.map(|v| -25.0 * v);
        (origin, row, [0.0, 0.0, -1.0])
    };
    let all: Vec<_> = (0..12)
        .map(|i| {
            let (origin, row, col) = plane(i / 4);
            let mut h = header(origin, row, col);
            h.acquisition.trigger_time_ms = Some(50.0 * (i % 4) as f64);
            Arc::new(h)
        })
        .collect();
    let phases = Phases::of(&all).unwrap();
    assert_eq!((phases.count(), phases.slices()), (4, 3));
    assert_eq!(phases.images(1), [1, 5, 9]);
}

#[test]
fn series_without_phases_say_why() {
    let plain = |h: &mut FrameHeader, phase: usize, _: usize| {
        h.acquisition.trigger_time_ms = Some(30.0 * phase as f64);
    };
    let of = |all: &[Arc<FrameHeader>]| Phases::of(all).unwrap_err();
    assert_eq!(of(&[]), PhaseError::OnePhase);
    assert_eq!(of(&series(8, |i| (0, i), plain)), PhaseError::OnePhase);
    assert_eq!(
        of(&series(11, |i| (i / 4, i % 4), plain)),
        PhaseError::UnequalPhases { fewest: 2, most: 3 }
    );
    // Nothing but the order of the images: no reason to call them a film.
    assert_eq!(
        of(&series(8, |i| (i / 4, i % 4), |_, _, _| {})),
        PhaseError::Unknown
    );
    // An echo train is no time, whatever it is acquired in.
    let echoes = series(
        8,
        |i| (i / 4, i % 4),
        |h, k, _| {
            h.acquisition.echo_time_ms = Some(10.0 * (k + 1) as f64);
        },
    );
    let PhaseError::NotTime(split) = of(&echoes) else {
        panic!("{:?}", of(&echoes))
    };
    assert_eq!(split.dimension.kind, DimensionKind::Echo);

    let spoilt = |change: fn(&mut FrameHeader)| {
        let mut all = series(8, |i| (i / 4, i % 4), plain);
        change(Arc::make_mut(&mut all[6]));
        of(&all)
    };
    assert_eq!(
        spoilt(|h| h.geometry = None),
        PhaseError::NoPosition { frame: 6 }
    );
    let differs = |what| PhaseError::Differs { frame: 6, what };
    assert_eq!(spoilt(|h| h.width = 32), differs("size"));
    assert_eq!(
        spoilt(|h| h.geometry.as_mut().unwrap().col_spacing = 0.9),
        differs("pixel spacing")
    );
    assert_eq!(
        spoilt(|h| Arc::make_mut(&mut h.file).study_uid = None),
        differs("study")
    );
    assert_eq!(
        spoilt(|h| h.geometry.as_mut().unwrap().origin[0] = 3.0),
        PhaseError::NotAligned {
            frame: 6,
            offset_mm: 3.0
        }
    );
}
