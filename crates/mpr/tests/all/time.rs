use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use viewer_engine::{CancelToken, LoadError};
use viewer_mpr::*;
use viewer_types::Vec3;

use crate::common::*;

const SLICES: usize = 4;

/// Four slices, the ramp plus 1000 per phase. `at(i)` is the phase and slice of image `i`,
/// whose number is `i + 1`.
fn repeated(
    phases: usize,
    at: impl Fn(usize) -> (usize, usize) + Send + Sync + 'static,
) -> Phantom {
    let heights = even(SLICES as u32, 3.0);
    let of: Vec<_> = (0..phases * SLICES).map(&at).collect();
    let planes = of.iter().map(|(_, s)| axial(&heights)[*s]).collect();
    let mut series = Phantom::new([11, 9], planes, ramp);
    let times = of.clone();
    series.adjust = Arc::new(move |i, h| {
        h.acquisition.frame_reference_time_ms = Some(500.0 + 2000.0 * times[i].0 as f64);
    });
    series.spoil = Arc::new(move |i, frame| {
        let viewer_types::Pixels::Gray(v) = &frame.pixels else {
            unreachable!()
        };
        let add = 1000.0 * of[i].0 as f32;
        frame.pixels = viewer_types::Pixels::Gray(v.iter().map(|v| v + add).collect());
        Ok(())
    });
    series
}

fn plan(series: Phantom) -> Result<TimePlan, TimeError> {
    TimePlan::from_repeated(
        Arc::new(series),
        BuildOptions::default(),
        &CancelToken::default(),
        &mut |_| {},
    )
}

fn split(series: Vec<Phantom>) -> Result<TimePlan, TimeError> {
    let series = series
        .into_iter()
        .map(|s| Arc::new(s) as Arc<dyn Frames>)
        .collect();
    let mut last = Progress::default();
    let plan = TimePlan::from_split(
        series,
        BuildOptions::default(),
        &CancelToken::default(),
        &mut |p| last = p,
    );
    if plan.is_ok() {
        assert_eq!(last.done, last.total);
    }
    plan
}

/// The value of each phase at a patient point.
fn check(plan: &TimePlan, phases: usize) {
    assert_eq!(plan.len(), phases);
    let p: Vec3 = [1.5, 2.25, 4.5];
    for phase in 0..phases {
        let volume = plan
            .load(phase, &CancelToken::default(), &mut |_| {})
            .unwrap();
        let expected = ramp(p) + 1000.0 * phase as f64;
        assert!((volume.sample(p).unwrap().value - expected).abs() < 1e-3);
    }
}

#[test]
fn one_series_with_repeated_positions() {
    // Phase after phase, all phases of a position together, and the last phase first: the
    // time decides, not the order or number of the images.
    let series = repeated(3, |i| (i / SLICES, i % SLICES));
    let time = plan(series.clone()).unwrap();
    assert_eq!(time.dimension().kind, DimensionKind::Time);
    assert_eq!(time.dimension().attribute, "Frame Reference Time");
    assert_eq!(time.dimension().values, [500.0, 2500.0, 4500.0]);
    assert_eq!(time.stack(1).unwrap().order(), [4, 5, 6, 7]);
    check(&time, 3);
    let time = plan(repeated(3, |i| (i % 3, i / 3))).unwrap();
    assert_eq!(time.stack(1).unwrap().order(), [1, 4, 7, 10]);
    check(&time, 3);
    let time = plan(repeated(3, |i| (2 - i / SLICES, i % SLICES))).unwrap();
    assert_eq!(time.stack(0).unwrap().order(), [8, 9, 10, 11]);
    check(&time, 3);
    // Taken as one volume it is refused, not mixed.
    assert_eq!(
        series.build().unwrap_err(),
        BuildError::RepeatedPosition {
            first: 0,
            second: 4
        }
    );
}

#[test]
fn series_that_cannot_be_divided() {
    let error = |series| plan(series).err().unwrap();
    let mut series = repeated(3, |i| (i / SLICES, i % SLICES));
    series.planes.pop();
    assert_eq!(
        error(series.clone()),
        TimeError::UnequalPhases { fewest: 2, most: 3 }
    );
    series.planes.truncate(SLICES);
    assert_eq!(error(series.clone()), TimeError::OnePhase);
    series.planes.clear();
    assert!(matches!(error(series), TimeError::Series(_)));
    // At the same height but beside it.
    let mut series = repeated(2, |i| (i / SLICES, i % SLICES));
    series.planes[5].as_mut().unwrap().origin[0] += 2.0;
    assert!(matches!(
        error(series),
        TimeError::Series(BuildError::NotAligned { .. })
    ));
    // Only one position.
    let mut series = repeated(5, |i| (i / SLICES, i % SLICES));
    series.planes = vec![series.planes[0]; 5];
    series.adjust = Arc::new(|i, h| {
        h.acquisition.temporal_position_identifier = Some(i as i64);
    });
    assert!(matches!(
        error(series),
        TimeError::Phase {
            phase: 0,
            error: BuildError::TooFewSlices(1)
        }
    ));
}

/// One series per phase.
fn phase(k: usize) -> Phantom {
    repeated(1, move |i| (k, i))
}

#[test]
fn one_series_per_phase() {
    let shifted = |k: usize| {
        let mut p = phase(0);
        p.field = Arc::new(move |x| ramp(x) + 1000.0 * k as f64);
        p.adjust = Arc::new(move |_, h| {
            h.acquisition.cardiac_phase_percent = Some(10.0 + 30.0 * k as f64);
        });
        p
    };
    let time = split((0..3).map(shifted).collect()).unwrap();
    assert_eq!(time.dimension().kind, DimensionKind::CardiacPhase);
    assert_eq!(time.dimension().values, [10.0, 40.0, 70.0]);
    // Given in another order, the index of a phase would not be that of its series.
    assert_eq!(
        split(vec![shifted(1), shifted(0), shifted(2)]).err(),
        Some(TimeError::OutOfOrder { phase: 0 })
    );
    // Without anything that tells them apart.
    assert_eq!(
        split(vec![shifted(1), shifted(1)]).err(),
        Some(TimeError::Unknown)
    );
    check(&time, 3);

    let error = |change: fn(&mut Phantom)| {
        let mut odd = shifted(1);
        change(&mut odd);
        split(vec![shifted(0), odd]).err().unwrap()
    };
    let differs = |what| TimeError::DifferentPhase { phase: 1, what };
    assert_eq!(
        error(|p| {
            p.planes.pop();
        }),
        differs("size")
    );
    assert_eq!(
        error(|p| {
            for plane in p.planes.iter_mut().flatten() {
                plane.origin[1] += 0.2;
            }
        }),
        differs("position")
    );
    assert_eq!(
        error(|p| p.header.unit = viewer_engine::PixelUnit::Unspecified),
        differs("unit")
    );
    assert_eq!(
        error(|p| p.adjust = Arc::new(|_, h| {
            Arc::make_mut(&mut h.file).frame_of_reference_uid = None;
        })),
        differs("frame of reference")
    );
    assert!(matches!(
        error(|p| p.planes[2] = None),
        TimeError::Phase {
            phase: 1,
            error: BuildError::NoGeometry { frame: 2 }
        }
    ));
    assert_eq!(split(vec![shifted(0)]).err(), Some(TimeError::OnePhase));
    assert_eq!(split(vec![]).err(), Some(TimeError::OnePhase));
}

fn settle(store: &mut PhaseStore, phases: &[usize]) {
    let start = Instant::now();
    loop {
        store.poll();
        let ready = |p: &usize| matches!(store.get(*p), PhaseStatus::Ready(_));
        if phases.iter().all(ready) {
            return;
        }
        assert!(start.elapsed() < Duration::from_secs(30));
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn kept(store: &PhaseStore) -> Vec<usize> {
    (0..store.plan().len())
        .filter(|p| matches!(store.get(*p), PhaseStatus::Ready(_)))
        .collect()
}

/// All phases together do not fit, but the plan needs no memory for them, and one fits.
#[test]
fn a_series_is_divided_also_when_not_all_of_it_fits() {
    let one = 11 * 9 * 4 * (SLICES as u64 + 2);
    let within = |max_bytes| {
        let options = BuildOptions {
            max_bytes,
            ..BuildOptions::default()
        };
        let series = Arc::new(repeated(10, |i| (i / SLICES, i % SLICES)));
        let cancel = CancelToken::default();
        let whole = build_volume(&*series, &options, &cancel, &mut |_| {});
        let repeated = BuildError::RepeatedPosition {
            first: 0,
            second: 4,
        };
        assert_eq!(whole.unwrap_err(), repeated);
        TimePlan::from_repeated(series, options, &cancel, &mut |_| {})
    };
    check(&within(one).unwrap(), 10);
    assert!(within(one - 1).is_err());
}

#[test]
fn phases_around_the_current_one_are_kept() {
    let time = Arc::new(plan(repeated(10, |i| (i / SLICES, i % SLICES))).unwrap());
    // 11 x 9 pixels, 4 slices, 4 bytes; two more slices while one is loaded.
    let (volume, extra) = (11 * 9 * 4 * 4, 11 * 9 * 4 * 2);
    let wakes = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&wakes);
    let mut store = PhaseStore::new(Arc::clone(&time), 3 * volume + extra, move || {
        count.fetch_add(1, Ordering::SeqCst);
    })
    .unwrap();
    assert_eq!(store.capacity(), 3);
    settle(&mut store, &[0, 1, 9]);
    assert_eq!(kept(&store), [0, 1, 9]);
    assert!(matches!(store.get(5), PhaseStatus::OutOfMemory));
    assert!(matches!(store.get(10), PhaseStatus::OutOfRange));
    assert!(wakes.load(Ordering::SeqCst) > 0);
    store.set_current(5);
    settle(&mut store, &[4, 5, 6]);
    assert_eq!(kept(&store), [4, 5, 6]);
    // One window for all phases, from the first volume: its middle slice is image 3.
    assert_eq!(store.window().map(|w| w.0.center), Some(42.0));
    // Through all phases without waiting: never more than fit.
    for i in 0..200 {
        store.set_current(i * 7 % 10);
        assert!(kept(&store).len() <= 3);
        if i % 3 == 0 {
            std::thread::sleep(Duration::from_micros(200));
        }
    }
    store.set_current(99);
    assert_eq!(store.current(), 199 * 7 % 10);

    let mut store = PhaseStore::new(Arc::clone(&time), u64::MAX, || {}).unwrap();
    assert_eq!(store.capacity(), 10);
    settle(&mut store, &(0..10).collect::<Vec<_>>());
    let needed = volume + extra;
    assert_eq!(
        PhaseStore::new(time, needed - 1, || {}).err(),
        Some(TimeError::TooLarge {
            needed,
            limit: needed - 1
        })
    );
}

#[test]
fn a_failed_phase_does_not_stop_the_others() {
    let mut series = repeated(3, |i| (i / SLICES, i % SLICES));
    let broken = Arc::new(AtomicUsize::new(1));
    let state = Arc::clone(&broken);
    series.spoil = Arc::new(move |i, _| {
        if i / SLICES == state.load(Ordering::SeqCst) {
            Err(LoadError::decode("bad data"))
        } else {
            Ok(())
        }
    });
    let mut store = PhaseStore::new(Arc::new(plan(series).unwrap()), 1 << 20, || {}).unwrap();
    settle(&mut store, &[0, 2]);
    assert!(matches!(
        store.get(1),
        PhaseStatus::Failed(BuildError::Frame { frame: 4, .. })
    ));
    broken.store(99, Ordering::SeqCst);
    store.retry(1);
    settle(&mut store, &[0, 1, 2]);
}
