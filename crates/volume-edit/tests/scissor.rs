//! Cuts with counts worked out by hand, and every voxel against a slow direct calculation.

mod common;

use common::*;
use std::ops::ControlFlow;
use viewer_render::{Camera, Projection};
use viewer_types::{Vec3, Volume, dot};
use viewer_volume_edit::*;

/// As the viewer will do it.
fn view(camera: &Camera, size: [u32; 2]) -> View {
    View {
        focus: camera.focus,
        axes: camera.axes().unwrap(),
        field: camera.field,
        size,
        eye: match camera.projection {
            Projection::Orthographic => None,
            Projection::Perspective { distance } => Some(distance),
        },
    }
}

/// Looks along the slices. Parallel, column and row of the picture are those of a volume of
/// ten voxels in each direction.
fn straight(z: f64, projection: Projection) -> View {
    let camera = Camera {
        focus: [4.5, 4.5, z],
        direction: [0.0, 0.0, 1.0],
        up: [0.0, -1.0, 0.0],
        field: [10.0; 2],
        projection,
    };
    view(&camera, [10; 2])
}

fn rect(a: [f64; 2], b: [f64; 2]) -> Vec<[f64; 2]> {
    vec![a, [b[0], a[1]], b, [a[0], b[1]]]
}

fn find(
    edit: &VolumeEdit,
    view: View,
    outline: &[[f64; 2]],
    cut: Cut,
    deepest: Option<f64>,
) -> Change {
    let scissor = Scissor {
        view,
        outline,
        cut,
        deepest,
        crop: None,
    };
    edit.cut(&scissor, &mut go()).unwrap()
}

#[test]
fn a_block_through_a_cube() {
    let volume = cubes([10; 3], |_, _, _| 1.0);
    let mut edit = VolumeEdit::new(&volume, VolumeEdit::DEFAULT_UNDO_BYTES).unwrap();
    let view = straight(4.5, Projection::Orthographic);
    // Columns 2 to 5 and rows 3 to 7.
    let outline = rect([1.5, 2.5], [5.5, 7.5]);
    let outside = find(&edit, view, &outline, Cut::RemoveOutside, None);
    assert_eq!(
        (outside.voxels(), outside.bounds()),
        (800, &[0..10, 0..10, 0..10])
    );
    // Slices 0 to 3.
    let depth = view.depth_of([0.0, 0.0, 3.0]);
    assert_eq!(depth, -1.5);
    let front = find(&edit, view, &outline, Cut::RemoveInside, Some(depth));
    assert_eq!((front.voxels(), front.bounds()), (80, &[2..6, 3..8, 0..4]));
    assert!((front.ml() - 0.08).abs() < 1e-15);

    let inside = find(&edit, view, &outline, Cut::RemoveInside, None);
    assert_eq!(
        (inside.voxels(), inside.bounds()),
        (200, &[2..6, 3..8, 0..10])
    );
    assert!(inside.hides());
    edit.apply(inside).unwrap();
    assert_eq!((edit.hidden_voxels(), count(&shown(&edit))), (200, 800));
    for (voxel, expected) in [
        ([2, 3, 0], false),
        ([5, 7, 9], false),
        ([1, 3, 0], true),
        ([6, 7, 9], true),
        ([5, 8, 9], true),
        ([10, 0, 0], false),
    ] {
        assert_eq!(edit.is_shown(voxel), expected, "{voxel:?}");
    }
    // Hidden ones do not count again.
    let wider = rect([0.5, 2.5], [5.5, 7.5]);
    assert_eq!(
        find(&edit, view, &wider, Cut::RemoveInside, None).voxels(),
        50
    );
    // Columns 4 and 5 of the hole, through 10 slices.
    let back = find(
        &edit,
        view,
        &rect([3.5, -5.0], [20.0, 20.0]),
        Cut::RestoreInside,
        None,
    );
    assert_eq!((back.voxels(), back.hides()), (100, false));
    edit.apply(back).unwrap();
    assert_eq!(edit.hidden_voxels(), 100);
    let all = edit.restore_all().unwrap();
    assert_eq!(all.voxels(), 100);
    edit.apply(all).unwrap();
    assert_eq!((edit.hidden_voxels(), count(&shown(&edit))), (0, 1000));
}

#[test]
fn centres_on_the_outline_and_crossing_outlines() {
    let volume = cubes([10; 3], |_, _, _| 1.0);
    let edit = VolumeEdit::new(&volume, 0).unwrap();
    let view = straight(4.5, Projection::Orthographic);
    let inside =
        |outline: &[[f64; 2]]| find(&edit, view, outline, Cut::RemoveInside, None).voxels();
    // Left and top edges are in: columns 2 to 4, rows 3 to 6.
    assert_eq!(inside(&rect([2.0, 3.0], [5.0, 7.0])), 120);
    // Two neighbours share no voxel and leave none out: columns 5 to 8.
    assert_eq!(inside(&rect([5.0, 3.0], [9.0, 7.0])), 160);
    // Around twice is outside.
    let once = rect([1.5, 1.5], [6.5, 6.5]);
    assert_eq!(inside(&once), 250);
    assert_eq!(inside(&[once.clone(), once].concat()), 0);
    // 8 x 8 with a hole of 3 x 3, in one line.
    let (outer, hole) = (rect([0.5; 2], [8.5; 2]), rect([2.5; 2], [5.5; 2]));
    let line = [&outer[..], &outer[..1], &hole[..], &hole[..1]].concat();
    assert_eq!(inside(&line), 550);
    // An hourglass: row r is between 0.1 + r and 9.1 - r, which change sides after row 4.
    // That is 9, 7, 5, 3, 1 voxels from row 0 on, and 1, 3, 5, 7 from row 5 on.
    let glass = [[0.1, 0.0], [9.1, 0.0], [0.1, 9.0], [9.1, 9.0]];
    assert_eq!(inside(&glass), 10 * (9 + 7 + 5 + 3 + 1 + 1 + 3 + 5 + 7));
}

#[test]
fn a_pyramid_from_the_eye() {
    let volume = cubes([10; 3], |_, _, _| 1.0);
    let edit = VolumeEdit::new(&volume, 0).unwrap();
    let outline = rect([2.3, 2.3], [6.7, 6.7]);
    // The eye is 10 mm before slice 0, so the outline reaches 2.2 + 0.22 z voxels from the
    // middle at slice z: 4 x 4 voxels at slices 0 and 1, 6 x 6 from 2 to 5, 8 x 8 from 6 to 9.
    let view = straight(0.0, Projection::Perspective { distance: 10.0 });
    let change = find(&edit, view, &outline, Cut::RemoveInside, None);
    assert_eq!(change.voxels(), 2 * 16 + 4 * 36 + 4 * 64);
    assert_eq!(change.bounds(), &[1..9, 1..9, 0..10]);

    // The eye between slices 4 and 5. The outline reaches 0.22 (z - 4.5) voxels, which is
    // more than a half from slice 7 on: 2 x 2 voxels there. Slices 0 to 4 never change.
    let view = straight(14.5, Projection::Perspective { distance: 10.0 });
    let change = find(&edit, view, &outline, Cut::RemoveInside, None);
    assert_eq!(
        (change.voxels(), change.bounds()),
        (12, &[4..6, 4..6, 7..10])
    );
    let change = find(&edit, view, &outline, Cut::RemoveOutside, None);
    assert_eq!(
        (change.voxels(), change.bounds()),
        (488, &[0..10, 0..10, 5..10])
    );
}

#[test]
fn a_tilted_plane() {
    let volume = cubes([8; 3], |_, _, _| 1.0);
    let edit = VolumeEdit::new(&volume, 0).unwrap();
    // To the right in the picture is (x - z) / sqrt 2, and away from the viewer x + z.
    let camera = Camera {
        focus: [3.5; 3],
        direction: [1.0, 0.0, 1.0],
        up: [0.0, -1.0, 0.0],
        field: [100.0; 2],
        projection: Projection::Orthographic,
    };
    let view = view(&camera, [100; 2]);
    let right = rect([49.5 + 0.3, -100.0], [300.0, 300.0]);
    // 28 of the 64 pairs have x > z.
    let change = find(&edit, view, &right, Cut::RemoveInside, None);
    assert_eq!(change.voxels(), 28 * 8);
    // Of these 7 + 5 + 3 + 1 have x + z <= 7.
    let change = find(&edit, view, &right, Cut::RemoveInside, Some(0.1));
    assert_eq!(change.voxels(), 16 * 8);
}

/// Under the outline, by the turns that it makes around the point.
fn turns_inside(outline: &[[f64; 2]], [x, y]: [f64; 2]) -> bool {
    let mut crossings = 0;
    for (i, a) in outline.iter().enumerate() {
        let b = outline[(i + 1) % outline.len()];
        // Upwards or downwards over the line to the right of the point.
        let side = (b[0] - a[0]) * (y - a[1]) - (x - a[0]) * (b[1] - a[1]);
        if a[1] <= y && b[1] > y && side > 0.0 || b[1] <= y && a[1] > y && side < 0.0 {
            crossings += 1;
        }
    }
    crossings % 2 == 1
}

fn centre(volume: &Volume, [x, y, z]: [u32; 3]) -> Vec3 {
    let p = volume.first_slice.pixel_to_patient(x.into(), y.into());
    std::array::from_fn(|i| p[i] + f64::from(z) * volume.slice_step[i])
}

/// The place in the picture comes from the camera of the ray caster, so this also shows that a
/// cut hides what is seen under the outline.
#[test]
fn every_voxel_against_the_direct_calculation() {
    let mut random = Random(11);
    let mut changed = [[0u64; 3]; 2];
    let mut behind = 0;
    for round in 0..240 {
        let dims = [
            3 + random.below(80),
            2 + random.below(14),
            2 + random.below(12),
        ];
        let volume = if round % 3 == 0 {
            cubes(dims, |_, _, _| 0.0)
        } else {
            tilted(dims, |_, _, _| 0.0)
        };
        let some = |random: &mut Random| {
            let at = dims.map(|n| random.below(n));
            centre(&volume, at)
        };
        let perspective = round % 2;
        let camera = Camera {
            focus: some(&mut random),
            direction: std::array::from_fn(|_| random.real(-1.0, 1.0)),
            up: std::array::from_fn(|_| random.real(-1.0, 1.0)),
            field: [random.real(5.0, 60.0), random.real(5.0, 60.0)],
            projection: match perspective {
                0 => Projection::Orthographic,
                _ => Projection::Perspective {
                    distance: random.real(2.0, 60.0),
                },
            },
        };
        let size = [40 + random.below(300), 40 + random.below(300)];
        let view = view(&camera, size);
        let mut edit = VolumeEdit::new(&volume, VolumeEdit::DEFAULT_UNDO_BYTES).unwrap();
        for (k, cut) in [Cut::RemoveInside, Cut::RestoreInside, Cut::RemoveOutside]
            .into_iter()
            .enumerate()
        {
            let points = 3 + random.below(20);
            let outline: Vec<[f64; 2]> = (0..points)
                .map(|_| size.map(|n| random.real(-0.2, 1.2) * f64::from(n)))
                .collect();
            let point = some(&mut random);
            let deepest = (random.below(2) == 0).then(|| view.depth_of(point) + 0.01);
            let before = shown(&edit);
            let change = find(&edit, view, &outline, cut, deepest);

            let mut expected = before.clone();
            let mut i = 0;
            for z in 0..dims[2] {
                for y in 0..dims[1] {
                    for x in 0..dims[0] {
                        let p = centre(&volume, [x, y, z]);
                        let pixel = camera.pixel_of(size, p).unwrap();
                        behind += u64::from(pixel.is_none());
                        let away: Vec3 = std::array::from_fn(|i| p[i] - camera.focus[i]);
                        let near = deepest.is_none_or(|d| dot(away, view.axes[2]) <= d);
                        if let Some(pixel) = pixel.filter(|_| near) {
                            match (cut, turns_inside(&outline, pixel)) {
                                (Cut::RemoveInside, true) | (Cut::RemoveOutside, false) => {
                                    expected[i] = 0;
                                }
                                (Cut::RestoreInside, true) => expected[i] = 1,
                                _ => {}
                            }
                        }
                        i += 1;
                    }
                }
            }
            let differ = before.iter().zip(&expected).filter(|(a, b)| a != b).count();
            assert_eq!(change.voxels(), differ as u64, "round {round}, {cut:?}");
            changed[perspective][k] += change.voxels();
            let [xs, ys, zs] = change.bounds().clone();
            let applied = edit.apply(change).unwrap();
            assert_eq!(applied.bounds, [xs, ys, zs]);
            assert_eq!(shown(&edit), expected, "round {round}, {cut:?}");
            assert_eq!(
                edit.hidden_voxels(),
                expected.len() as u64 - count(&expected)
            );
        }
    }
    // Every kind of cut did something.
    assert!(changed.iter().flatten().all(|n| *n > 10_000), "{changed:?}");
    assert!(behind > 10_000, "{behind}");
}

/// Large enough for several threads.
#[test]
fn many_slices_at_once() {
    let volume = tilted([60, 64, 300], |_, _, _| 0.0);
    let edit = VolumeEdit::new(&volume, 0).unwrap();
    let camera = Camera {
        focus: centre(&volume, [30, 32, 150]),
        direction: [0.3, 1.0, 0.2],
        up: [0.1, 0.0, 1.0],
        field: [400.0; 2],
        projection: Projection::Perspective { distance: 500.0 },
    };
    let view = view(&camera, [800; 2]);
    let outline = [
        [390.0, 100.0],
        [420.0, 650.0],
        [370.0, 300.0],
        [450.0, 500.0],
    ];
    let change = find(&edit, view, &outline, Cut::RemoveInside, None);
    let mut expected = 0;
    for z in 0..300 {
        for y in 0..64 {
            for x in 0..60 {
                let pixel = camera.pixel_of([800; 2], centre(&volume, [x, y, z]));
                expected += u64::from(turns_inside(&outline, pixel.unwrap().unwrap()));
            }
        }
    }
    assert_eq!(change.voxels(), expected);
    assert!(expected > 50_000, "{expected}");

    let scissor = Scissor {
        view,
        outline: &outline,
        cut: Cut::RemoveInside,
        deepest: None,
        crop: None,
    };
    let mut last = 0;
    let mut half = |p: Progress| {
        assert!(p.stage == Stage::Marking && p.done >= last && p.total == 300);
        last = p.done;
        if p.done >= 150 {
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(())
        }
    };
    assert_eq!(
        edit.cut(&scissor, &mut half).unwrap_err(),
        EditError::Cancelled
    );
    assert_eq!(edit.hidden_voxels(), 0);
}

#[test]
fn cameras_that_make_no_sense() {
    let volume = cubes([4; 3], |_, _, _| 0.0);
    let edit = VolumeEdit::new(&volume, 0).unwrap();
    let good = straight(1.0, Projection::Orthographic);
    let outline = rect([0.0; 2], [2.0; 2]);
    let mut skewed = good;
    skewed.axes[0] = [0.8, 0.0, 0.6];
    let bad = [
        skewed,
        View {
            focus: [f64::NAN, 0.0, 0.0],
            ..good
        },
        View {
            axes: [[0.0; 3]; 3],
            ..good
        },
        View {
            field: [0.0, 1.0],
            ..good
        },
        View {
            size: [0, 1],
            ..good
        },
        View {
            eye: Some(0.0),
            ..good
        },
        View {
            eye: Some(f64::INFINITY),
            ..good
        },
    ];
    let cut = |view, outline: &[[f64; 2]], deepest| {
        let scissor = Scissor {
            view,
            outline,
            cut: Cut::RemoveInside,
            deepest,
            crop: None,
        };
        edit.cut(&scissor, &mut go()).map(|c| c.voxels())
    };
    for view in bad {
        assert_eq!(
            cut(view, &outline, None),
            Err(EditError::InvalidView),
            "{view:?}"
        );
    }
    assert_eq!(
        cut(good, &outline, Some(f64::NAN)),
        Err(EditError::InvalidView)
    );
    assert_eq!(
        cut(good, &outline[..2], None),
        Err(EditError::InvalidOutline)
    );
    assert!(cut(good, &outline, None).is_ok());
}
