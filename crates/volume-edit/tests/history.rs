//! Undo, its memory, and the use of the result by others.

mod common;

use common::*;
use viewer_render::Camera;
use viewer_roi::{Channel, Point, Shape, statistics};
use viewer_surface::{Control, Options, Side, extract};
use viewer_types::{Frame, Pixels, Volume};
use viewer_volume_edit::grow::Criterion;
use viewer_volume_edit::*;

const VIEW: View = View {
    focus: [0.0; 3],
    axes: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
    field: [1.0; 2],
    size: [1; 2],
    eye: None,
};

/// Columns and rows from `a` up to but not including `b`.
fn block(edit: &VolumeEdit, a: [f64; 2], b: [f64; 2], cut: Cut) -> Change {
    let outline = [a, [b[0], a[1]], b, [a[0], b[1]]];
    let scissor = Scissor {
        view: VIEW,
        outline: &outline,
        cut,
        deepest: None,
    };
    edit.cut(&scissor, &mut go()).unwrap()
}

#[test]
fn a_thousand_steps_and_back() {
    let mut random = Random(3);
    let dims = [71, 23, 19];
    let mut noise = Random(4);
    let mut volume = tilted(dims, |_, _, _| 0.0);
    volume.voxels = (0..71 * 23 * 19).map(|_| noise.below(100) as f32).collect();
    let mut edit = VolumeEdit::new(&volume, VolumeEdit::DEFAULT_UNDO_BYTES).unwrap();
    let start = shown(&edit);
    // Kept up to date only within the boxes that are reported.
    let mut followed = start.clone();
    let mut states = vec![start.clone()];
    let mut made = [0; 3];
    while states.len() <= 1000 {
        let seed = dims.map(|n| random.below(n));
        let kind = random.below(10);
        let change = if kind == 0 {
            edit.restore_all().unwrap()
        } else if kind < 4 {
            let low = f64::from(random.below(60));
            let options = PickOptions {
                widen: [0; 3].map(|_| random.below(2)),
                ..PickOptions::new(Criterion::Range { low, high: 90.0 })
            };
            match edit.pick(&volume, seed, &options, &mut go()) {
                Ok(found) => found.change,
                Err(_) => continue,
            }
        } else {
            let camera = Camera {
                focus: volume
                    .first_slice
                    .pixel_to_patient(seed[0].into(), seed[1].into()),
                direction: std::array::from_fn(|_| random.real(-1.0, 1.0)),
                up: std::array::from_fn(|_| random.real(-1.0, 1.0)),
                field: [80.0; 2],
                projection: viewer_render::Projection::Orthographic,
            };
            let outline: Vec<[f64; 2]> = (0..3 + random.below(6))
                .map(|_| [random.real(0.0, 100.0), random.real(0.0, 100.0)])
                .collect();
            let scissor = Scissor {
                view: View {
                    focus: camera.focus,
                    axes: camera.axes().unwrap(),
                    field: camera.field,
                    size: [100; 2],
                    eye: (random.below(2) == 0).then_some(50.0),
                },
                outline: &outline,
                cut: match kind {
                    4..7 => Cut::RemoveInside,
                    7..9 => Cut::RestoreInside,
                    _ => Cut::RemoveOutside,
                },
                deepest: None,
            };
            edit.cut(&scissor, &mut go()).unwrap()
        };
        if change.voxels() == 0 {
            continue;
        }
        made[if kind == 0 {
            0
        } else if kind < 4 {
            1
        } else {
            2
        }] += 1;
        assert!(edit.undo_cost(&change).fits);
        let applied = edit.apply(change).unwrap();
        assert_eq!(applied.forgotten, 0);
        edit.update_visible(&mut followed, &applied.bounds).unwrap();
        let state = shown(&edit);
        assert_eq!(followed, state);
        states.push(state);
    }
    assert!(made.iter().all(|n| *n > 30), "{made:?}");
    assert_eq!((edit.undo_steps(), edit.redo_steps()), (1000, 0));
    let bytes = edit.undo_bytes();
    for state in states[..1000].iter().rev() {
        let part = edit.undo().unwrap();
        edit.update_visible(&mut followed, &part).unwrap();
        assert_eq!(&shown(&edit), state);
        assert_eq!(&followed, state);
    }
    assert_eq!((shown(&edit), edit.hidden_voxels()), (start, 0));
    assert_eq!(edit.undo(), None);
    assert_eq!((edit.undo_bytes(), edit.redo_steps()), (bytes, 1000));
    for state in &states[1..] {
        edit.redo().unwrap();
        assert_eq!(&shown(&edit), state);
    }
    assert_eq!(edit.redo(), None);
    assert_eq!(edit.hidden_voxels() + count(&states[1000]), 71 * 23 * 19);
}

#[test]
fn the_memory_for_undo() {
    let volume = cubes([64, 64, 8], |_, _, _| 0.0);
    let mut edit = VolumeEdit::new(&volume, 0).unwrap();
    let size = |edit: &VolumeEdit, x: f64| {
        block(edit, [x, 10.0], [x + 3.0, 20.0], Cut::RemoveInside).bytes()
    };
    let one = size(&edit, 0.0);
    // 80 runs, so 160 bytes: some for the way between slices take two.
    assert!((160..400).contains(&one), "{one}");

    // Nothing fits.
    let state = (shown(&edit), edit.revision());
    let change = block(&edit, [0.0, 10.0], [3.0, 20.0], Cut::RemoveInside);
    let cost = edit.undo_cost(&change);
    assert_eq!((cost.fits, cost.bytes, cost.forgets), (false, one, 0));
    let error = edit.apply(change).unwrap_err();
    assert_eq!(
        error,
        EditError::TooLargeToUndo {
            needed: one,
            limit: 0
        }
    );
    assert_eq!((shown(&edit), edit.revision()), state);
    let change = block(&edit, [0.0, 10.0], [3.0, 20.0], Cut::RemoveInside);
    edit.apply_without_undo(change).unwrap();
    assert_eq!(
        (edit.hidden_voxels(), edit.undo_steps(), edit.undo_bytes()),
        (240, 0, 0)
    );

    // Three of the same size fit.
    let mut edit = VolumeEdit::new(&volume, 3 * one + one / 2).unwrap();
    for (i, forgets) in [0, 0, 0, 1, 1].into_iter().enumerate() {
        let x = 5.0 * i as f64;
        let change = block(&edit, [x, 10.0], [x + 3.0, 20.0], Cut::RemoveInside);
        assert_eq!(change.bytes(), one);
        assert_eq!(edit.undo_cost(&change).forgets, forgets);
        assert_eq!(edit.apply(change).unwrap().forgotten, forgets);
        assert_eq!(edit.undo_bytes(), one * (i as u64 + 1).min(3));
    }
    assert_eq!((edit.undo_steps(), edit.hidden_voxels()), (3, 5 * 240));
    while edit.undo().is_some() {}
    assert_eq!(edit.hidden_voxels(), 2 * 240);
    // Steps to redo make room first.
    let change = block(&edit, [50.0, 10.0], [53.0, 20.0], Cut::RemoveInside);
    assert_eq!(edit.undo_cost(&change).forgets, 0);
    edit.apply(change).unwrap();
    assert_eq!(
        (edit.undo_steps(), edit.redo_steps(), edit.undo_bytes()),
        (1, 0, one)
    );

    // A larger change forgets all.
    let change = block(&edit, [30.0, 0.0], [31.0, 64.0], Cut::RemoveInside);
    assert!(change.bytes() > 3 * one + one / 2);
    let applied = edit.apply_without_undo(change).unwrap();
    assert_eq!(
        (applied.forgotten, edit.undo_steps(), edit.undo_bytes()),
        (1, 0, 0)
    );
}

#[test]
fn changes_for_another_state() {
    let volume = cubes([10; 3], |_, _, _| 0.0);
    let mut edit = VolumeEdit::new(&volume, 1 << 20).unwrap();
    let mut other = VolumeEdit::new(&volume, 1 << 20).unwrap();
    let find = |edit: &VolumeEdit| block(edit, [0.0; 2], [4.0; 2], Cut::RemoveInside);
    let (first, second, third) = (find(&edit), find(&edit), find(&edit));
    assert_eq!(other.apply(find(&edit)), Err(EditError::Outdated));
    edit.apply(first).unwrap();
    assert_eq!(edit.apply(second), Err(EditError::Outdated));
    assert_eq!(edit.hidden_voxels(), 160);
    edit.undo();
    assert_eq!(edit.apply_without_undo(third), Err(EditError::Outdated));
    assert_eq!((edit.hidden_voxels(), edit.redo_steps()), (0, 1));
    // A change of nothing is no step, and keeps what can be redone.
    let nothing = block(&edit, [20.0; 2], [40.0; 2], Cut::RemoveInside);
    assert_eq!(
        (nothing.voxels(), nothing.bounds()),
        (0, &[0..0, 0..0, 0..0])
    );
    edit.apply(nothing).unwrap();
    assert_eq!((edit.undo_steps(), edit.redo_steps()), (0, 1));
}

#[test]
fn volumes_that_do_not_fit() {
    let good = cubes([4, 3, 2], |_, _, _| 0.0);
    let edit = VolumeEdit::new(&good, 0).unwrap();
    let mut flat = good.clone();
    flat.slice_step = [1.0, 0.0, 0.0];
    let mut short = good.clone();
    short.voxels = vec![0.0; 23].into();
    let mut empty = good.clone();
    (empty.dims, empty.voxels) = ([4, 0, 2], Vec::new().into());
    let mut huge = good.clone();
    huge.dims = [u32::MAX; 3];
    let mut lost = good.clone();
    lost.first_slice.origin[1] = f64::NAN;
    for bad in [&flat, &short, &empty, &huge, &lost] {
        assert_eq!(
            VolumeEdit::new(bad, 0).unwrap_err(),
            EditError::InvalidVolume
        );
    }
    let options = PickOptions::new(Criterion::Range {
        low: 0.0,
        high: 1.0,
    });
    for other in [&flat, &short, &cubes([3, 4, 2], |_, _, _| 0.0)] {
        assert_eq!(edit.masked(other, 0.0).unwrap_err(), EditError::OtherVolume);
        let error = edit.pick(other, [0; 3], &options, &mut go()).unwrap_err();
        assert_eq!(error, EditError::OtherVolume);
    }
    let mut bytes = vec![0; 24];
    for part in [[0..5, 0..3, 0..2], [0..4, 0..3, 1..3]] {
        assert_eq!(edit.visible_box(&part), Err(EditError::BadSize));
        assert_eq!(
            edit.update_visible(&mut bytes, &part),
            Err(EditError::BadSize)
        );
    }
    let part = [0..4, 0..3, 0..2];
    assert_eq!(
        edit.update_visible(&mut bytes[1..], &part),
        Err(EditError::BadSize)
    );
    assert_eq!(edit.visible_box(&[1..3, 0..2, 1..2]), Ok(vec![1; 4]));
    assert_eq!(edit.visible_box(&[2..2, 0..2, 1..2]), Ok(vec![]));
}

/// The whole volume as one tall image, so that the statistics of ROIs measure it.
fn as_frame(volume: &Volume) -> (Shape, Frame) {
    let (width, height) = (volume.dims[0], volume.dims[1] * volume.dims[2]);
    let shape = Shape::Rect {
        a: Point::new(-0.5, -0.5),
        b: Point::new(f64::from(width), f64::from(height)),
    };
    let frame = Frame {
        width,
        height,
        pixels: Pixels::Gray(volume.voxels.clone()),
        inverted: false,
        geometry: None,
        pixel_spacing: None,
        default_window: None,
        voi_function: Default::default(),
        voi_lut: None,
    };
    (shape, frame)
}

#[test]
fn statistics_and_surfaces_leave_hidden_voxels_out() {
    // Two blocks of 4 x 4 x 4 voxels, of 100 and 300, in a volume of 0.
    let volume = cubes([14, 8, 8], |x, y, z| {
        let inside = (2..6).contains(&y) && (2..6).contains(&z);
        match x {
            2..6 if inside => 100.0,
            8..12 if inside => 300.0,
            _ => 0.0,
        }
    });
    let mut edit = VolumeEdit::new(&volume, 1 << 20).unwrap();
    let cut = block(&edit, [7.0, -1.0], [20.0, 20.0], Cut::RemoveInside);
    assert_eq!(cut.voxels(), 7 * 64);
    edit.apply(cut).unwrap();

    let masked = edit.masked(&volume, f32::NAN).unwrap();
    let hidden = masked.voxels.iter().filter(|v| v.is_nan()).count();
    assert_eq!(hidden, 448);
    assert_eq!(volume.voxels.iter().sum::<f32>(), 64.0 * 400.0);
    let (shape, frame) = as_frame(&masked);
    let stats = statistics(&shape, &frame, Channel::Value).unwrap();
    assert_eq!((stats.count, stats.max, stats.sum), (448, 100.0, 6400.0));
    let zero = edit.masked(&volume, -5.0).unwrap();
    assert_eq!(zero.voxels.iter().sum::<f32>(), 6400.0 - 5.0 * 448.0);

    // The surface at 50 runs halfway between the outer voxels of the block and their neighbours.
    let bytes = shown(&edit);
    let mut options = Options::new(50.0, Side::Above);
    options.mask = Some(&bytes);
    let mesh = extract(&volume, &options, &Control::default()).unwrap();
    let from_mask = mesh.stats().unwrap();
    // Around 3 x 3 x 3 between the outer centres: six sides of a half, twelve edges of an
    // eighth, eight corners of a 48th.
    let expected = 27.0 + 6.0 * 9.0 / 2.0 + 12.0 * 3.0 / 8.0 + 8.0 / 48.0;
    let measured = from_mask.volume_mm3.unwrap();
    assert!((measured - expected).abs() < 1e-4, "{measured} {expected}");
    let both = Options::new(50.0, Side::Above);
    let all = extract(&volume, &both, &Control::default()).unwrap();
    assert_eq!(all.triangles.len(), 2 * mesh.triangles.len());
    // The masked copy gives the same surface, as nothing shown is near the cut.
    let copy = extract(&masked, &both, &Control::default()).unwrap();
    assert_eq!(copy.triangles.len(), mesh.triangles.len());
}

#[test]
fn rows_of_bits() {
    let volume = cubes([70, 3, 2], |_, _, _| 0.0);
    let mut edit = VolumeEdit::new(&volume, 1 << 20).unwrap();
    assert_eq!(edit.row(2, 1), [u64::MAX, 0b11_1111]);
    let cut = block(&edit, [0.0, 1.0], [65.0, 2.0], Cut::RemoveInside);
    edit.apply(cut).unwrap();
    assert_eq!(edit.row(1, 1), [0, 0b11_1110]);
    assert_eq!(edit.row(2, 1), [u64::MAX, 0b11_1111]);
}
