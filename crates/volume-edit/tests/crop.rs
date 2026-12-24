//! Cuts leave alone what the crop box hides from the user.

mod common;

use common::*;
use viewer_render::{Camera, CropBox, Projection, ViewFrom, VolumeShape};
use viewer_types::{Vec3, Volume, cross, dot};
use viewer_volume_edit::grow::Criterion;
use viewer_volume_edit::*;

/// As the viewer will do it.
fn crop(cut: CropBox) -> Option<Crop> {
    Some(Crop {
        center: cut.center,
        half_axes: cut.half_axes,
    })
}

const EVERYTHING: [[f64; 2]; 4] = [[-1e6, -1e6], [1e6, -1e6], [1e6, 1e6], [-1e6, 1e6]];

fn cut(
    edit: &VolumeEdit,
    volume: &Volume,
    cut: Cut,
    crop: Option<Crop>,
) -> Result<Change, EditError> {
    let size = [100; 2];
    let shape = VolumeShape::from(volume);
    let camera = Camera::fit(&shape, ViewFrom::Left, Projection::Orthographic, size);
    let scissor = Scissor {
        view: View {
            focus: camera.focus,
            axes: camera.axes().unwrap(),
            field: camera.field,
            size,
            eye: None,
        },
        outline: &EVERYTHING,
        cut,
        deepest: None,
        crop,
    };
    edit.cut(&scissor, &mut go())
}

/// A box along the slices, also with a tilted gantry, holds exactly its voxels.
#[test]
fn a_box_of_voxels() {
    for volume in [
        cubes([70, 9, 8], |_, _, _| 0.0),
        tilted([70, 9, 8], |_, _, _| 0.0),
    ] {
        let mut edit = VolumeEdit::new(&volume, 1 << 20).unwrap();
        let shape = VolumeShape::from(&volume);
        let part = crop(CropBox::voxels(&shape, [60, 2, 0], [66, 5, 6]));
        let change = cut(&edit, &volume, Cut::RemoveInside, part).unwrap();
        assert_eq!(change.voxels(), 7 * 4 * 7);
        assert_eq!(change.bounds(), &[60..67, 2..6, 0..7]);
        edit.apply(change).unwrap();
        // Nothing is outside of the outline.
        let none = cut(&edit, &volume, Cut::RemoveOutside, part).unwrap();
        assert_eq!(none.voxels(), 0);
        let part = crop(CropBox::voxels(&shape, [0, 5, 6], [64, 8, 7]));
        // Columns 60 to 64 of one row in one slice.
        let back = cut(&edit, &volume, Cut::RestoreInside, part).unwrap();
        assert_eq!((back.voxels(), back.bounds()), (5, &[60..65, 5..6, 6..7]));
        let whole = crop(CropBox::whole(&shape));
        let change = cut(&edit, &volume, Cut::RemoveInside, whole).unwrap();
        assert_eq!(change.voxels(), 70 * 9 * 8 - 196);
        assert_eq!(edit.restore_all().unwrap().voxels(), 196);
    }
}

fn centre(volume: &Volume, at: Vec3) -> Vec3 {
    let p = volume.first_slice.pixel_to_patient(at[0], at[1]);
    std::array::from_fn(|i| p[i] + at[2] * volume.slice_step[i])
}

/// Between the sides of the box, by the areas of the pyramids over them.
fn places(crop: &Crop, p: Vec3) -> Vec3 {
    let d: Vec3 = std::array::from_fn(|i| p[i] - crop.center[i]);
    let [a, b, c] = crop.half_axes;
    let whole = dot(a, cross(b, c));
    [
        dot(d, cross(b, c)),
        dot(a, cross(d, c)),
        dot(a, cross(b, d)),
    ]
    .map(|v| v / whole)
}

/// A box in any position: all voxels are in of which a part is in, and none a voxel away.
#[test]
fn slanted_boxes() {
    let mut random = Random(21);
    let (mut kept, mut left) = (0, 0);
    for _ in 0..60 {
        let dims = [
            2 + random.below(75),
            2 + random.below(8),
            2 + random.below(8),
        ];
        let volume = tilted(dims, |_, _, _| 0.0);
        let edit = VolumeEdit::new(&volume, 1 << 20).unwrap();
        let middle = dims.map(|n| random.real(0.0, f64::from(n)));
        let part = Crop {
            center: centre(&volume, middle),
            half_axes: [0; 3].map(|_| [0; 3].map(|_| random.real(-9.0, 9.0))),
        };
        let change = cut(&edit, &volume, Cut::RemoveInside, Some(part)).unwrap();
        let mut edit = edit;
        edit.apply(change).unwrap();
        // How far a step of half a voxel goes between the sides.
        let zero = places(&part, centre(&volume, [0.0; 3]));
        let reach: Vec3 = std::array::from_fn(|side| {
            (0..3)
                .map(|axis| {
                    let mut at = [0.0; 3];
                    at[axis] = 0.5;
                    (places(&part, centre(&volume, at))[side] - zero[side]).abs()
                })
                .sum()
        });
        for z in 0..dims[2] {
            for y in 0..dims[1] {
                for x in 0..dims[0] {
                    let at = [x, y, z].map(f64::from);
                    let cut = !edit.is_shown([x, y, z]);
                    // 5 x 5 x 5 points within the voxel.
                    let any = (0..125).any(|i| {
                        let shift = [i % 5, i / 5 % 5, i / 25].map(|n| f64::from(n - 2) * 0.24);
                        let p = std::array::from_fn(|k| at[k] + shift[k]);
                        places(&part, centre(&volume, p))
                            .iter()
                            .all(|v| v.abs() < 1.0)
                    });
                    let place = places(&part, centre(&volume, at));
                    let near = (0..3).all(|i| place[i].abs() < 1.0 + reach[i]);
                    assert!(cut || !any, "{x} {y} {z}");
                    assert!(!cut || near, "{x} {y} {z}");
                    kept += u32::from(any);
                    left += u32::from(!cut);
                }
            }
        }
    }
    assert!(kept > 1000 && left > 1000, "{kept} {left}");
}

/// A rod along the rows, of which the picture shows columns 5 to 14.
#[test]
fn what_is_not_seen_is_not_picked() {
    let volume = cubes(
        [30, 5, 5],
        |_, y, z| if (y, z) == (2, 2) { 900.0 } else { 0.0 },
    );
    let edit = VolumeEdit::new(&volume, 1 << 20).unwrap();
    let shape = VolumeShape::from(&volume);
    let part = crop(CropBox::voxels(&shape, [5, 0, 0], [14, 4, 2]));
    let bone = Criterion::Range {
        low: 300.0,
        high: 2000.0,
    };
    let options = PickOptions::new(bone, part);
    let pick = |seed, options: &PickOptions| edit.pick(&volume, seed, options, &mut go());
    let found = pick([8, 2, 2], &options).unwrap();
    // The margin is 3 x 3 voxels, of which slice 3 is not seen.
    assert_eq!((found.voxels, found.change.voxels()), (10, 10 * 3 * 2));
    assert_eq!(found.change.bounds(), &[5..15, 1..4, 1..3]);
    let keep = PickOptions {
        action: Action::KeepOnly,
        ..options
    };
    assert_eq!(
        pick([8, 2, 2], &keep).unwrap().change.voxels(),
        10 * 5 * 3 - 60
    );
    assert_eq!(
        pick([4, 2, 2], &options).unwrap_err(),
        EditError::SeedHidden
    );
    let all = pick([4, 2, 2], &PickOptions::new(bone, None)).unwrap();
    assert_eq!((all.voxels, all.change.voxels()), (30, 270));
}

#[test]
fn boxes_that_make_no_sense() {
    let volume = cubes([4; 3], |_, _, _| 900.0);
    let edit = VolumeEdit::new(&volume, 0).unwrap();
    let good = Crop {
        center: [1.0; 3],
        half_axes: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
    };
    let mut flat = good;
    flat.half_axes[2] = [1.0, 1.0, 0.0];
    let mut lost = good;
    lost.center[1] = f64::NAN;
    let mut wide = good;
    wide.half_axes[0][0] = f64::INFINITY;
    let empty = Crop {
        half_axes: [[0.0; 3]; 3],
        ..good
    };
    for bad in [flat, lost, wide, empty] {
        let error = cut(&edit, &volume, Cut::RemoveInside, Some(bad)).unwrap_err();
        assert_eq!(error, EditError::InvalidCrop);
        let options = PickOptions::new(
            Criterion::Range {
                low: 0.0,
                high: 1e3,
            },
            Some(bad),
        );
        let error = edit.pick(&volume, [1; 3], &options, &mut go()).unwrap_err();
        assert_eq!(error, EditError::InvalidCrop);
    }
}
