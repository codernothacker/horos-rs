//! Bone removal with counts worked out by hand, and against a slow direct calculation.

mod common;

use common::*;
use std::ops::ControlFlow;
use viewer_types::Volume;
use viewer_volume_edit::grow::{Connectivity, Criterion, GrowError};
use viewer_volume_edit::*;

const BONE: Criterion = Criterion::Range {
    low: 300.0,
    high: f64::INFINITY,
};

fn edit(volume: &Volume) -> VolumeEdit {
    VolumeEdit::new(volume, VolumeEdit::DEFAULT_UNDO_BYTES).unwrap()
}

fn options(widen: u32) -> PickOptions {
    PickOptions {
        widen: [widen; 3],
        ..PickOptions::new(BONE, None)
    }
}

#[test]
fn a_ball() {
    // Whole numbers with a sum of squares up to 4: 1 + 6 + 12 + 8 + 6 = 33, up to 1: 7.
    let ball = |r: i64| {
        move |x: u32, y: u32, z: u32| {
            let [x, y, z] = [x, y, z].map(|v| i64::from(v) - 6);
            if x * x + y * y + z * z <= r * r {
                1000.0
            } else {
                0.0
            }
        }
    };
    let volume = tilted([13; 3], ball(2));
    let found = edit(&volume)
        .pick(&volume, [6, 6, 4], &options(0), &mut go())
        .unwrap();
    assert_eq!(
        (found.voxels, found.change.voxels(), found.others),
        (33, 33, 0)
    );
    assert_eq!(found.change.bounds(), &[4..9, 4..9, 4..9]);
    // The slices are at right angles to z, so a voxel has 0.7 x 1.1 x 2.3 mm.
    assert!((found.ml - 33.0 * 0.001_771).abs() < 1e-12, "{}", found.ml);
    assert!((found.change.ml() - found.ml).abs() < 1e-15);

    // A block of 27 around the middle, and 9 more on each of its sides.
    let volume = cubes([13; 3], ball(1));
    let mut edit = edit(&volume);
    let found = edit.pick(&volume, [6; 3], &options(1), &mut go()).unwrap();
    assert_eq!((found.voxels, found.change.voxels()), (7, 81));
    // The other way round.
    let keep = PickOptions {
        action: Action::KeepOnly,
        ..options(1)
    };
    let kept = edit.pick(&volume, [6; 3], &keep, &mut go()).unwrap();
    assert_eq!((kept.voxels, kept.change.voxels()), (7, 13 * 13 * 13 - 81));
    edit.apply(kept.change).unwrap();
    assert_eq!(count(&shown(&edit)), 81);
}

/// Two bones of 4 x 4 x 4 voxels that touch at a corner, and a vessel in the direction of the
/// slices, with one voxel between it and the first bone.
fn bones() -> Volume {
    cubes([20, 12, 12], |x, y, z| {
        let first = (4..8).contains(&x) && (2..6).contains(&y) && (2..6).contains(&z);
        let second = (8..12).contains(&x) && (6..10).contains(&y) && (6..10).contains(&z);
        let vessel = x == 2 && y == 3;
        match (first || second, vessel) {
            (true, _) => 1200.0,
            (_, true) => 350.0,
            _ => 40.0,
        }
    })
}

#[test]
fn touching_bones_and_a_vessel() {
    let volume = bones();
    let edit = edit(&volume);
    let pick = |options: &PickOptions| edit.pick(&volume, [5, 3, 3], options, &mut go()).unwrap();
    // One bone over faces, both over corners.
    assert_eq!(pick(&options(0)).voxels, 64);
    let mut corners = options(0);
    corners.grow.connectivity = Connectivity::Corners;
    assert_eq!(pick(&corners).voxels, 128);

    // One voxel around the bone is 6 x 6 x 6 and does not reach the vessel, but one corner of
    // the other bone.
    let one = pick(&options(1));
    assert_eq!((one.change.voxels(), one.others), (216, 1));
    assert_eq!(one.change.bounds(), &[3..9, 1..7, 1..7]);
    // Two voxels are 8 x 8 x 8 (columns 2 to 9, rows and slices 0 to 7), with 8 voxels of the
    // vessel and 2 x 2 x 2 of the other bone.
    let two = pick(&options(2));
    assert_eq!((two.change.voxels(), two.others), (512, 16));
    let spare = pick(&PickOptions {
        spare_others: true,
        ..options(2)
    });
    assert_eq!((spare.change.voxels(), spare.others), (496, 16));
    // Only along the columns: 8 x 4 x 4, with 4 voxels of the vessel.
    let columns = pick(&PickOptions {
        widen: [2, 0, 0],
        ..options(0)
    });
    assert_eq!((columns.change.voxels(), columns.others), (128, 4));
    // More than the volume has.
    let all = pick(&options(u32::MAX));
    assert_eq!(all.change.voxels(), 20 * 12 * 12);
}

#[test]
fn a_limit_against_growing_on() {
    let volume = bones();
    let edit = edit(&volume);
    let pick = |max_ml, seed| {
        let options = PickOptions {
            max_ml: Some(max_ml),
            ..options(1)
        };
        edit.pick(&volume, seed, &options, &mut go())
            .map(|p| p.voxels)
    };
    // 64 voxels of a cubic millimetre.
    assert_eq!(pick(0.0641, [5, 3, 3]), Ok(64));
    assert_eq!(
        pick(0.0639, [5, 3, 3]),
        Err(EditError::OverLimit { ml: 0.0639 })
    );
    assert_eq!(pick(0.0, [5, 3, 3]), Err(EditError::OverLimit { ml: 0.0 }));
    assert_eq!(pick(-1.0, [5, 3, 3]), Err(EditError::InvalidLimit));
    assert_eq!(pick(f64::NAN, [5, 3, 3]), Err(EditError::InvalidLimit));
    assert_eq!(
        pick(1.0, [0, 0, 0]),
        Err(EditError::Grow(GrowError::SeedNotIncluded))
    );
    assert_eq!(
        pick(1.0, [20, 0, 0]),
        Err(EditError::Grow(GrowError::SeedOutside))
    );
}

/// A rod along the rows, cut in the middle with the scissor.
#[test]
fn hidden_voxels_do_not_connect() {
    let volume = cubes(
        [20, 5, 5],
        |_, y, z| if (y, z) == (2, 2) { 900.0 } else { 0.0 },
    );
    let mut edit = edit(&volume);
    let pick = |edit: &VolumeEdit, seed| edit.pick(&volume, seed, &options(1), &mut go());
    assert_eq!(pick(&edit, [3, 2, 2]).unwrap().voxels, 20);
    let view = View {
        focus: [0.0; 3],
        axes: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
        field: [1.0; 2],
        size: [1; 2],
        eye: None,
    };
    let scissor = Scissor {
        view,
        outline: &[[9.5, -1.0], [10.5, -1.0], [10.5, 9.0], [9.5, 9.0]],
        cut: Cut::RemoveInside,
        deepest: None,
        crop: None,
    };
    let cut = edit.cut(&scissor, &mut go()).unwrap();
    assert_eq!(cut.voxels(), 25);
    edit.apply(cut).unwrap();
    // Columns 0 to 9 are left of the cut, 11 to 19 right of it. The margin has nothing to
    // hide in the gap.
    let left = pick(&edit, [3, 2, 2]).unwrap();
    assert_eq!((left.voxels, left.change.voxels()), (10, 90));
    let right = pick(&edit, [19, 2, 2]).unwrap();
    assert_eq!((right.voxels, right.change.voxels()), (9, 81));
    assert_eq!(pick(&edit, [10, 2, 2]).unwrap_err(), EditError::SeedHidden);
    edit.apply(left.change).unwrap();
    assert_eq!(pick(&edit, [3, 2, 2]).unwrap_err(), EditError::SeedHidden);
    let rest = pick(&edit, [19, 2, 2]).unwrap();
    assert_eq!((rest.voxels, rest.change.voxels()), (9, 81));
}

/// Adds every voxel next to the region until nothing changes, then compares distances.
#[test]
fn every_voxel_against_the_direct_calculation() {
    let mut random = Random(5);
    let mut total = [0u64; 3];
    for round in 0..450 {
        let dims = [
            1 + random.below(70),
            1 + random.below(9),
            1 + random.below(8),
        ];
        let n = dims.iter().product::<u32>() as usize;
        let values: Vec<f32> = (0..n)
            .map(|_| match random.below(40) {
                0 => f32::NAN,
                1 => f32::INFINITY,
                v => v as f32,
            })
            .collect();
        let mut volume = tilted(dims, |_, _, _| 0.0);
        volume.voxels = values.clone().into();
        let mut edit = edit(&volume);
        // Something hidden in two of three rounds.
        let mut visible = vec![1u8; n];
        if round % 3 > 0 {
            for _ in 0..3 {
                let options = PickOptions {
                    widen: [0; 3],
                    ..PickOptions::new(
                        Criterion::Range {
                            low: 0.0,
                            high: 8.0,
                        },
                        None,
                    )
                };
                let seed = dims.map(|n| random.below(n));
                if let Ok(found) = edit.pick(&volume, seed, &options, &mut go()) {
                    edit.apply(found.change).unwrap();
                }
            }
            visible = shown(&edit);
        }
        let position = |i: usize| {
            let (w, h) = (dims[0] as usize, dims[1] as usize);
            [i % w, i / w % h, i / (w * h)].map(|v| v as i64)
        };
        // From nearly all voxels to a few loose ones.
        let low = 12.0 + random.below(24) as f32;
        let good = |i: usize| visible[i] == 1 && (low..=99.0).contains(&values[i]);
        let start = random.below(n as u32) as usize;
        let seed = position(start).map(|v| v as u32);
        let corners = random.below(2) == 0;
        let widen = [0; 3].map(|_| random.below(4));
        let (keep, spare) = (random.below(2) == 0, random.below(2) == 0);
        let mut options = PickOptions {
            widen,
            spare_others: spare,
            action: if keep {
                Action::KeepOnly
            } else {
                Action::Remove
            },
            ..PickOptions::new(
                Criterion::Range {
                    low: low.into(),
                    high: 99.0,
                },
                None,
            )
        };
        if corners {
            options.grow.connectivity = Connectivity::Corners;
        }
        let found = edit.pick(&volume, seed, &options, &mut go());
        if !good(start) {
            let expected = if visible[start] == 0 {
                EditError::SeedHidden
            } else {
                EditError::Grow(GrowError::SeedNotIncluded)
            };
            assert_eq!(found.unwrap_err(), expected);
            continue;
        }
        let found = found.unwrap();
        let away = |a: usize, b: usize| {
            let (a, b) = (position(a), position(b));
            [0, 1, 2].map(|k| (a[k] - b[k]).unsigned_abs() as u32)
        };
        let mut region = vec![start];
        let mut next = 0;
        while next < region.len() {
            let from = region[next];
            next += 1;
            for i in (0..n).filter(|i| good(*i)) {
                let d = away(from, i);
                let near = if corners {
                    d.iter().all(|v| *v <= 1)
                } else {
                    d.iter().sum::<u32>() == 1
                };
                if near && !region.contains(&i) {
                    region.push(i);
                }
            }
        }
        assert_eq!(found.voxels, region.len() as u64, "round {round}");
        let mut others = 0;
        let expected: Vec<u8> = (0..n)
            .map(|i| {
                let covered = visible[i] == 1
                    && region
                        .iter()
                        .any(|r| (0..3).all(|k| away(*r, i)[k] <= widen[k]));
                let other = covered && good(i) && !region.contains(&i);
                others += u64::from(other);
                let chosen = covered && !(other && spare);
                u8::from(visible[i] == 1 && chosen == keep)
            })
            .collect();
        assert_eq!(found.others, others, "round {round}");
        edit.apply(found.change).unwrap();
        assert_eq!(shown(&edit), expected, "round {round}");
        total[0] += region.len() as u64;
        total[1] += others;
        total[2] += count(&expected);
    }
    assert!(total.iter().all(|n| *n > 1000), "{total:?}");
}

#[test]
fn the_limit_of_memory_holds_for_all() {
    let volume = cubes([64, 32, 32], |x, _, _| if x < 32 { 900.0 } else { 0.0 });
    let edit = edit(&volume);
    // 8 KiB for each set of voxels: the region, the margin and the change; and what is seen.
    let mut options = options(1);
    let mut pick = |max_bytes, crop| {
        options.grow.max_bytes = max_bytes;
        options.crop = crop;
        let found = edit.pick(&volume, [0; 3], &options, &mut go());
        found.map(|p| p.voxels)
    };
    let all = Some(Crop {
        center: [32.0, 16.0, 16.0],
        half_axes: [[40.0, 0.0, 0.0], [0.0, 40.0, 0.0], [0.0, 0.0, 40.0]],
    });
    for (sets, crop) in [(3, None), (4, all)] {
        let limit = sets * 8192 - 1;
        let error = EditError::Grow(GrowError::TooLarge { limit });
        assert_eq!(pick(limit, crop), Err(error));
        assert_eq!(pick(sets * 8192 + 70_000, crop), Ok(32 * 32 * 32));
    }
}

/// Stops every kind of call at its first, second, ... report.
#[test]
fn cancel_changes_nothing() {
    let volume = cubes(
        [100, 40, 40],
        |x, y, _| if (x + y) % 7 < 5 { 900.0 } else { 0.0 },
    );
    let mut edit = edit(&volume);
    let view = View {
        focus: [50.0, 20.0, 20.0],
        axes: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
        field: [100.0; 2],
        size: [100; 2],
        eye: Some(300.0),
    };
    let scissor = Scissor {
        view,
        outline: &[[20.0, 40.0], [70.0, 45.0], [50.0, 90.0]],
        cut: Cut::RemoveInside,
        deepest: None,
        crop: None,
    };
    let change = edit.cut(&scissor, &mut go()).unwrap();
    assert!(change.voxels() > 0);
    edit.apply(change).unwrap();
    let (state, revision, steps) = (shown(&edit), edit.revision(), edit.undo_steps());
    let restore = Scissor {
        cut: Cut::RemoveOutside,
        ..scissor
    };
    let mut stopped = [0; 2];
    for (kind, count) in stopped.iter_mut().enumerate() {
        for last in 1.. {
            let mut calls = 0;
            let mut stop = |_| {
                calls += 1;
                if calls == last {
                    ControlFlow::Break(())
                } else {
                    ControlFlow::Continue(())
                }
            };
            let result = if kind == 0 {
                edit.cut(&restore, &mut stop)
            } else {
                edit.pick(&volume, [0; 3], &options(2), &mut stop)
                    .map(|p| p.change)
            };
            assert_eq!((edit.revision(), edit.undo_steps()), (revision, steps));
            match result {
                Err(e) => assert_eq!(e, EditError::Cancelled),
                Ok(change) => {
                    assert!(change.voxels() > 0);
                    break;
                }
            }
            *count += 1;
        }
        assert_eq!(shown(&edit), state);
    }
    // One thread marks such a small volume, with a report before each of 40 slices and one at
    // the end. A pick also widens 3 x 2 times, and reports at the start and end of growing.
    assert!(stopped[0] == 41 && stopped[1] >= 41 + 6 + 2, "{stopped:?}");
}
