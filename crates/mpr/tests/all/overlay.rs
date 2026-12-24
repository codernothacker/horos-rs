use viewer_mpr::*;
use viewer_types::{Frame, Pixels, PlaneGeometry};

use crate::common::*;

const OUTSIDE: f32 = -1e30;

fn values(frame: &Frame) -> &[f32] {
    match &frame.pixels {
        Pixels::Gray(v) => v,
        Pixels::Rgba8(_) => panic!("grey"),
    }
}

/// 10 x 8 x 6 voxels of 1 x 1 x 2 mm, from (-5, -4, 0) on.
fn volume() -> SeriesVolume {
    let phantom = Phantom::new([10, 8], axial(&even(6, 2.0)), ramp);
    phantom.build().unwrap()
}

/// Every pixel is the value of the volume at its place.
fn check(volume: &SeriesVolume, frame: &Frame) -> (usize, usize) {
    let plane = frame.geometry.unwrap();
    let (mut inside, mut beside) = (0, 0);
    for (i, v) in values(frame).iter().enumerate() {
        let (c, r) = (i as u32 % frame.width, i as u32 / frame.width);
        let at = pixel(&plane, f64::from(c), f64::from(r));
        match volume.sample(at) {
            Some(s) => {
                assert!((s.value - f64::from(*v)).abs() < 1e-3, "{c} {r}: {v}");
                inside += 1;
            }
            None => {
                assert_eq!(*v, OUTSIDE, "{c} {r}");
                beside += 1;
            }
        }
    }
    (inside, beside)
}

#[test]
fn parallel_images_get_the_voxels_themselves() {
    let volume = volume();
    // Finer, larger, and between two slices.
    let base = plane(
        [-20.0, -20.0, 3.0],
        [1.0, 0.0, 0.0],
        [0.0, 1.0, 0.0],
        [0.25; 2],
    );
    let frame = slice_for(&volume, &base, [160, 160], OUTSIDE).unwrap();
    assert_eq!((frame.width, frame.height), (10, 8));
    let at = frame.geometry.unwrap();
    assert!(dist(at.origin, [-5.0, -4.0, 3.0]) < 1e-9);
    assert!((at.col_spacing - 1.0).abs() < 1e-9 && (at.row_spacing - 1.0).abs() < 1e-9);
    assert_eq!(check(&volume, &frame), (80, 0));
    // Turned over, only the part that both have.
    let base = plane(
        [2.0, 1.0, 10.0],
        [-1.0, 0.0, 0.0],
        [0.0, -1.0, 0.0],
        [0.5; 2],
    );
    let frame = slice_for(&volume, &base, [4, 4], OUTSIDE).unwrap();
    assert!((2..=3).contains(&frame.width) && (2..=3).contains(&frame.height));
    assert_eq!(check(&volume, &frame).1, 0);
    // A coronal image.
    let base = plane(
        [-5.0, 0.3, 12.0],
        [1.0, 0.0, 0.0],
        [0.0, 0.0, -1.0],
        [0.5; 2],
    );
    let frame = slice_for(&volume, &base, [20, 28], OUTSIDE).unwrap();
    assert_eq!((frame.width, frame.height), (10, 6));
    assert_eq!(check(&volume, &frame), (60, 0));
}

#[test]
fn oblique_images_are_finer_than_the_voxels() {
    let volume = volume();
    let (s, c) = 0.5_f64.sin_cos();
    let (t, d) = 0.4_f64.sin_cos();
    let base = plane(
        [-8.0, -6.0, -1.0],
        [c, 0.0, s],
        [-s * t, d, c * t],
        [0.7, 0.7],
    );
    let frame = slice_for(&volume, &base, [30, 20], OUTSIDE).unwrap();
    let (inside, beside) = check(&volume, &frame);
    assert!(
        inside > 100 && (1..inside).contains(&beside),
        "{inside} {beside}"
    );
}

#[test]
fn a_plane_beside_the_volume_gives_nothing() {
    let volume = volume();
    let at =
        |z| -> PlaneGeometry { plane([-5.0, -4.0, z], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [1.0; 2]) };
    // Half a slice belongs to the last one, as everywhere.
    assert!(slice_for(&volume, &at(10.9), [10, 8], OUTSIDE).is_some());
    for z in [-1.1, 11.1, 500.0, f64::NAN] {
        assert!(
            slice_for(&volume, &at(z), [10, 8], OUTSIDE).is_none(),
            "{z}"
        );
    }
    let mut beside = at(4.0);
    beside.origin[0] = 100.0;
    assert!(slice_for(&volume, &beside, [10, 8], OUTSIDE).is_none());
}
