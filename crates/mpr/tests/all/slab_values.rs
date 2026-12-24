//! The values of thick slabs, against series whose slabs can be computed by hand.

use viewer_mpr::*;
use viewer_render::{ReslicePlane, Slab as RenderSlab, SlabMode as RenderMode, reference::reslice};
use viewer_types::Vec3;

use crate::common::*;

/// The picture of an axial slab at a height, one pixel for each of the volume, and the values
/// under the pointer, which must be the same.
fn axial_slab(built: &SeriesVolume, z: f64, thickness: f64, mode: SlabMode) -> Vec<f64> {
    let first = *built.grid().first_slice();
    let mut geometry = first;
    geometry.origin[2] = z;
    picture(built, geometry, [8, 6], thickness, mode)
}

fn picture(
    built: &SeriesVolume,
    geometry: viewer_types::PlaneGeometry,
    size: [u32; 2],
    thickness: f64,
    mode: SlabMode,
) -> Vec<f64> {
    let slab = RenderSlab {
        mode: match mode {
            SlabMode::Mean => RenderMode::Mean,
            SlabMode::Max => RenderMode::Max,
            SlabMode::Min => RenderMode::Min,
        },
        thickness,
        samples: slab_samples(built.grid(), geometry.normal(), thickness),
    };
    let plane = ReslicePlane { geometry, size };
    let values = reslice(built.volume(), &plane, &slab, f32::NAN).unwrap();
    for (i, value) in values.iter().enumerate() {
        let (c, r) = (i as u32 % size[0], i as u32 / size[0]);
        let at = geometry.pixel_to_patient(c.into(), r.into());
        match built.sample_slab(at, geometry.normal(), thickness, mode) {
            Some(told) => assert!((told.value - value).abs() < 1e-6, "{} {value}", told.value),
            None => assert!(value.is_nan(), "{c} {r}: {value}"),
        }
    }
    values
}

fn all_are(values: &[f64], wanted: f64) {
    let right = values.iter().all(|v| (v - wanted).abs() < 1e-6);
    assert!(right, "{:?} is not {wanted}", values[0]);
}

/// Slices 5 mm apart, one of them bright or dark.
fn one_slice(heights: &[f64], at: f64, value: f64) -> SeriesVolume {
    let field = move |p: Vec3| if (p[2] - at).abs() < 0.1 { value } else { 0.0 };
    Phantom::new([8, 6], axial(heights), field).build().unwrap()
}

/// The rule before would take samples 4 mm apart for a slab of 20 mm, and find 600 of 1000.
#[test]
fn a_single_slice_is_found_in_full_height() {
    let heights = even(12, 5.0);
    let bright = one_slice(&heights, 25.0, 1000.0);
    let dark = one_slice(&heights, 25.0, -1000.0);
    for z in [17.0, 21.0, 25.0, 27.3, 34.9] {
        all_are(&axial_slab(&bright, z, 20.0, SlabMode::Max), 1000.0);
        all_are(&axial_slab(&dark, z, 20.0, SlabMode::Min), -1000.0);
        all_are(&axial_slab(&bright, z, 20.0, SlabMode::Min), 0.0);
    }
    // All of the triangle of 10 mm is inside: 5000 of 20 mm.
    for z in [21.0, 25.0, 27.3] {
        all_are(&axial_slab(&bright, z, 20.0, SlabMode::Mean), 250.0);
    }
    // Beside it, 2 mm away, it is 600 at the face.
    all_are(&axial_slab(&bright, 13.0, 20.0, SlabMode::Max), 600.0);
}

#[test]
fn a_mean_is_the_integral() {
    let ramp = Phantom::new([8, 6], axial(&even(12, 5.0)), |p| 3.0 * p[2] - 7.0);
    let ramp = ramp.build().unwrap();
    // Slabs thinner than a slice, and of no whole number of them.
    for thickness in [0.5, 3.0, 5.0, 7.0, 13.7, 20.0] {
        for z in [12.0, 20.0, 26.1] {
            all_are(
                &axial_slab(&ramp, z, thickness, SlabMode::Mean),
                3.0 * z - 7.0,
            );
            let high = 3.0 * (z + thickness / 2.0) - 7.0;
            all_are(&axial_slab(&ramp, z, thickness, SlabMode::Max), high);
        }
    }
    // Inside one gap between slices.
    let bright = one_slice(&even(12, 5.0), 25.0, 1000.0);
    all_are(&axial_slab(&bright, 28.0, 2.0, SlabMode::Mean), 400.0);
    all_are(&axial_slab(&bright, 28.0, 2.0, SlabMode::Max), 600.0);
}

/// Only the part in the volume counts. That ends half a slice beyond the outermost images,
/// with their values.
#[test]
fn a_slab_beyond_the_end_of_the_volume() {
    let bright = one_slice(&even(12, 5.0), 0.0, 1000.0);
    // From -2.5 to 6 mm: 2.5 mm of 1000, and a triangle down to 5 mm.
    let mean = (2.5 * 1000.0 + 2500.0) / 8.5;
    all_are(&axial_slab(&bright, -4.0, 20.0, SlabMode::Mean), mean);
    all_are(&axial_slab(&bright, -4.0, 20.0, SlabMode::Max), 1000.0);
    let out = axial_slab(&bright, -20.0, 20.0, SlabMode::Mean);
    assert!(out.iter().all(|v| v.is_nan()));
    // Thicker than everything.
    all_are(&axial_slab(&bright, 30.0, 500.0, SlabMode::Max), 1000.0);
}

/// The slice that is made up for a missing one is a slice too.
#[test]
fn slices_with_a_gap() {
    let bright = one_slice(&[0.0, 5.0, 10.0, 20.0, 25.0, 30.0], 10.0, 1000.0);
    assert!(matches!(bright.spacing(), Spacing::Resampled { .. }));
    all_are(&axial_slab(&bright, 14.0, 20.0, SlabMode::Max), 1000.0);
    // 5 mm up and 10 mm down.
    all_are(&axial_slab(&bright, 14.0, 20.0, SlabMode::Mean), 375.0);
}

/// Numbered from the head to the feet, and seen from behind.
#[test]
fn a_turned_series_has_the_same_values() {
    let field = |p: Vec3| (p[0] * 0.7).sin() * 300.0 + (p[2] * 0.4).cos() * 500.0;
    let mut heights = even(12, 5.0);
    let up = Phantom::new([8, 6], axial(&heights), field)
        .build()
        .unwrap();
    heights.reverse();
    let down = Phantom::new([8, 6], axial(&heights), field)
        .build()
        .unwrap();
    for mode in [SlabMode::Mean, SlabMode::Max, SlabMode::Min] {
        let a = axial_slab(&up, 26.0, 17.0, mode);
        for built in [&up, &down] {
            let mut geometry = *built.grid().first_slice();
            geometry.origin[2] = 26.0;
            let from_behind = viewer_types::PlaneGeometry {
                origin: geometry.pixel_to_patient(7.0, 0.0),
                row_dir: geometry.row_dir.map(|v| -v),
                ..geometry
            };
            let b = picture(built, geometry, [8, 6], 17.0, mode);
            let c = picture(built, from_behind, [8, 6], 17.0, mode);
            for (i, a) in a.iter().enumerate() {
                let mirrored = i / 8 * 8 + 7 - i % 8;
                assert!((a - b[i]).abs() < 1e-3 && (a - c[mirrored]).abs() < 1e-3);
            }
        }
    }
}

/// Along rows and columns the voxels of these are the slices.
#[test]
fn every_axis_of_the_volume_is_straight() {
    let field = |p: Vec3| if (p[0] - 3.0).abs() < 0.1 { 800.0 } else { 0.0 };
    let mut series = Phantom::new([12, 9], axial(&even(8, 5.0)), field);
    for plane in series.planes.iter_mut().flatten() {
        (plane.origin, plane.col_spacing, plane.row_spacing) =
            ([0.0, 0.0, plane.origin[2]], 1.5, 1.5);
    }
    let built = series.build().unwrap();
    let sagittal = plane(
        [4.4, 0.0, 0.0],
        [0.0, 1.0, 0.0],
        [0.0, 0.0, 1.0],
        [1.5, 5.0],
    );
    let samples = slab_samples(built.grid(), sagittal.normal(), 4.0);
    assert_eq!(samples, Samples::Slices(5));
    all_are(
        &picture(&built, sagittal, [9, 8], 4.0, SlabMode::Max),
        800.0,
    );
}

/// Oblique, no more than half a voxel is between two samples, and what the pointer tells is
/// what is drawn.
#[test]
fn an_oblique_slab() {
    let field = |p: Vec3| (p[0] * 0.9).sin() * (p[1] * 0.6).cos() * 400.0 + p[2] * 9.0;
    let built = Phantom::new([24, 24], axial(&even(20, 2.0)), field);
    let built = built.build().unwrap();
    let mut geometry = *built.grid().first_slice();
    geometry.row_dir = [0.8, 0.0, 0.6];
    geometry.origin[2] = 12.0;
    let size = built.grid().voxel_size_along(geometry.normal());
    let Samples::Even(n) = slab_samples(built.grid(), geometry.normal(), 9.0) else {
        panic!("not straight");
    };
    assert!(9.0 / f64::from(n - 1) <= size / 2.0 + 1e-9);
    for mode in [SlabMode::Mean, SlabMode::Max, SlabMode::Min] {
        let values = picture(&built, geometry, [30, 24], 9.0, mode);
        assert!(values.iter().filter(|v| !v.is_nan()).count() > 100);
    }
}
