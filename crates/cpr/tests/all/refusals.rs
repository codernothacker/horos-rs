//! Degenerate, huge and meaningless input gives an error or a finite result, never a panic.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use viewer_cpr::*;
use viewer_mpr::SlabMode;
use viewer_types::Vec3;

use crate::common::*;

#[test]
fn curves_that_cannot_be_followed() {
    let error = |points: &[Vec3]| Path::new(points, None).unwrap_err();
    assert_eq!(error(&[]), PathError::TooFewPoints);
    assert_eq!(error(&[[0.0; 3]]), PathError::TooFewPoints);
    assert_eq!(error(&[[0.0; 3], [0.0; 3]]), PathError::EqualPoints(0));
    assert_eq!(error(&vec![[0.0; 3]; 1025]), PathError::TooManyPoints);
    assert_eq!(
        error(&[[0.0; 3], [f64::INFINITY, 0.0, 0.0]]),
        PathError::BadPoint(1)
    );
    assert_eq!(
        error(&[[0.0; 3], [5e3, 0.0, 0.0], [0.0, 6e3, 0.0]]),
        PathError::TooLong
    );
    // Straight back the way it came.
    assert!(matches!(
        error(&[[0.0; 3], [10.0, 0.0, 0.0], [0.0; 3]]),
        PathError::TooSharp(_)
    ));
    // Nearly so: a tight bend, which the path reports.
    let path = Path::new(&[[0.0; 3], [10.0, 0.0, 0.0], [0.0, 1.0, 0.0]], None).unwrap();
    assert!(path.tightest_bend().unwrap().1 < 1.0);
}

#[test]
fn images_that_are_refused() {
    let path = path(&HELIX.points(9), [0.0, 0.0, 1.0]);
    let good = StraightenedOptions {
        pixel_mm: 0.5,
        width_mm: 30.0,
        turn: 0.0,
        slab: THIN,
    };
    let error = |o| Straightened::new(path.clone(), o).unwrap_err();
    for bad in [f64::NAN, f64::INFINITY, -1.0] {
        let slab = CurvedSlab {
            thickness: bad,
            ..THIN
        };
        assert_eq!(
            error(StraightenedOptions { slab, ..good }),
            ViewError::BadNumber
        );
        let width_mm = bad;
        assert_eq!(
            error(StraightenedOptions { width_mm, ..good }),
            ViewError::BadNumber
        );
        let pixel_mm = bad;
        assert_eq!(
            error(StraightenedOptions { pixel_mm, ..good }),
            ViewError::BadNumber
        );
    }
    let turn = f64::NAN;
    assert_eq!(
        error(StraightenedOptions { turn, ..good }),
        ViewError::BadNumber
    );
    let width_mm = 1e300;
    assert_eq!(
        error(StraightenedOptions { width_mm, ..good }),
        ViewError::TooLarge
    );
    let pixel_mm = 1e-5;
    assert_eq!(
        error(StraightenedOptions { pixel_mm, ..good }),
        ViewError::TooLarge
    );
    let section = |size, pixel| CrossSection::new(&path, 5.0, 0.0, size, pixel).unwrap_err();
    assert_eq!(section([0, 5], 1.0), ViewError::TooLarge);
    assert_eq!(section([u32::MAX; 2], 1.0), ViewError::TooLarge);
    assert_eq!(section([5, 5], f64::NAN), ViewError::BadNumber);
}

#[test]
fn broken_volumes_are_refused() {
    let view = straightened(
        &path(&[[0.0; 3], [9.0, 0.0, 0.0]], [0.0, 1.0, 0.0]),
        1.0,
        3.0,
        0.0,
    );
    let good = tilted([0.0; 3], [5.0; 3], |_| 1.0);
    let mut short = good.clone();
    short.dims[2] += 1;
    let mut flat = good.clone();
    flat.slice_step = [0.0; 3];
    let mut huge = good.clone();
    huge.dims = [u32::MAX; 3];
    for volume in [short, flat, huge] {
        let result = compute(&view, &volume, 0.0, &|| false);
        assert_eq!(result.unwrap_err(), ComputeError::BadVolume);
    }
}

#[test]
fn cancelling_stops_the_work() {
    let volume = tilted([0.0; 3], [5.0; 3], |_| 1.0);
    let view = straightened(
        &path(&[[0.0; 3], [500.0, 0.0, 0.0]], [0.0, 1.0, 0.0]),
        0.1,
        30.0,
        0.0,
    );
    let asked = AtomicUsize::new(0);
    let result = compute(&view, &volume, 0.0, &|| {
        asked.fetch_add(1, Ordering::Relaxed) >= 100
    });
    assert_eq!(result.unwrap_err(), ComputeError::Cancelled);
    // Once more per thread, of 5001 rows.
    assert!(asked.load(Ordering::Relaxed) <= 100 + 16);
}

#[test]
fn random_paths_give_an_error_or_finite_numbers() {
    let volume = tilted([0.0; 3], [12.0; 3], |p| p[0]);
    let mut random = Random(99);
    let special = [f64::NAN, f64::INFINITY, 1e300, -1e5, 1e5, 0.0, 1e-300, 0.02];
    let mut accepted = 0;
    for round in 0..3000 {
        let count = (random.bits() % 9) as usize;
        let reach = 10f64.powf(random.within(-2.5, 4.0));
        let points: Vec<Vec3> = (0..count)
            .map(|_| {
                [0; 3].map(|_| match random.bits() % 60 {
                    k if k < 8 && round % 3 == 0 => special[k as usize],
                    // Equal and collinear points often.
                    k if k < 30 && round % 2 == 0 => (random.within(-3.0, 3.0)).round() * reach,
                    _ => random.within(-reach, reach),
                })
            })
            .collect();
        let mut number = |high: f64| match random.bits() % 20 {
            k if k < 8 && round % 5 == 0 => special[k as usize],
            _ => random.within(0.0, high),
        };
        let direction = [number(1.0), number(1.0), number(1.0)];
        let Ok(path) = Path::new(&points, Some(direction)) else {
            continue;
        };
        accepted += 1;
        assert!(path.length().mm().is_finite() && path.length().mm() <= MAX_LENGTH_MM);
        let path = Arc::new(path);
        let slab = CurvedSlab {
            mode: SlabMode::Mean,
            thickness: number(20.0),
        };
        let pixel_mm = number(3.0).max(path.length().mm() / 200.0);
        let straight = Straightened::new(
            path.clone(),
            StraightenedOptions {
                pixel_mm,
                width_mm: number(50.0),
                turn: number(7.0),
                slab,
            },
        );
        let stretched = Stretched::new(
            path.clone(),
            StretchedOptions {
                pixel_mm: pixel_mm * 5.0,
                direction,
                margin_mm: number(20.0),
                slab,
            },
        );
        if let Ok(view) = straight {
            check(&view, &volume);
            view.folded_rows();
            check(&view.draft(), &volume);
        }
        if let Ok(view) = stretched {
            check(&view, &volume);
            check(&view.draft(), &volume);
        }
    }
    println!("{accepted} of 3000 random paths were accepted");
    assert!(accepted > 1000);
}

fn check<V: CurvedView + Clone>(view: &V, volume: &viewer_types::Volume) {
    let [columns, rows] = view.size();
    if u64::from(columns) * u64::from(rows) < 100_000 {
        assert!(image(view, volume).values().iter().all(|v| v.is_finite()));
    }
    let last = [f64::from(columns) - 1.0, f64::from(rows) - 1.0];
    for pixel in [[0.0; 2], last, last.map(|v| v / 2.0)] {
        if let Some(p) = view.to_patient(pixel)
            && let Some(at) = view.locate(p)
        {
            assert!(at.pixel.iter().all(|v| v.is_finite()) && at.depth_mm.is_finite());
        }
        view.measure(pixel, last);
    }
    for p in [[f64::NAN; 3], [1e300; 3], [f64::INFINITY; 3], [0.0; 3]] {
        view.locate(p);
    }
    for q in [f64::NAN, 1e300, -1e300, f64::INFINITY] {
        assert!(view.to_patient([q, q]).is_none());
        view.arc_at([q, 0.0]);
        view.pixel_at(q);
    }
}
