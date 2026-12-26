use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use viewer_engine::*;
use viewer_mpr::{Command as MprCommand, *};
use viewer_render::reference::reslice;
use viewer_render::{ReslicePlane, Slab as RenderSlab, SlabMode as RenderMode};
use viewer_types::{FrameRef, Pixels, PlaneGeometry, Vec3};

use crate::common::*;

/// Name, size and slices of stacks that must all work. The order of the slices is shuffled.
fn stacks() -> Vec<(&'static str, [u32; 2], Vec<PlaneGeometry>)> {
    let (s15, c15) = 15f64.to_radians().sin_cos();
    let at = |o: Vec3, d: Vec3, k: f64| -> Vec3 { std::array::from_fn(|i| o[i] + d[i] * k) };
    let stack = |origin, step, row, col, spacing| {
        (0..20u32)
            .map(|i| f64::from(i * 7 % 20))
            .map(|k| plane(at(origin, step, k), row, col, spacing))
            .collect::<Vec<_>>()
    };
    let (x, y) = ([1.0, 0.0, 0.0], [0.0, 1.0, 0.0]);
    // A turn of 30 degrees about z, then of 20 degrees about the new x.
    let (s, c) = 30f64.to_radians().sin_cos();
    let (t, u) = 20f64.to_radians().sin_cos();
    let row = [c, s, 0.0];
    let col = [-s * u, c * u, t];
    let normal = [s * t, -c * t, u];
    vec![
        (
            "axial, not square",
            [40, 25],
            stack([-20.0, -16.0, -25.0], [0.0, 0.0, 2.5], x, y, [0.9, 1.4]),
        ),
        (
            "gantry tilt 15",
            [36, 40],
            stack(
                [-18.0, -20.0, -30.0],
                [0.0, 0.0, 3.0],
                x,
                [0.0, c15, -s15],
                [1.0; 2],
            ),
        ),
        (
            "sheared",
            [30, 30],
            stack([-35.0, -15.0, -20.0], [1.7, -0.6, 2.0], x, y, [1.2, 1.1]),
        ),
        (
            "double oblique",
            [32, 32],
            stack(
                [-5.0, -30.0, -30.0],
                normal.map(|v| v * 2.0),
                row,
                col,
                [1.1, 1.3],
            ),
        ),
    ]
}

/// Orders by hand: the slice that is at place `k` is the one for which `i * 7 % 20 == k`.
fn expected_order() -> Vec<usize> {
    (0..20)
        .map(|k| (0..20).find(|i| i * 7 % 20 == k).unwrap())
        .collect()
}

#[test]
fn values_at_patient_points_equal_the_formula() {
    let mut random = Random(77);
    for (name, size, planes) in stacks() {
        let built = Phantom::new(size, planes.clone(), ramp).build().unwrap();
        assert_eq!(built.source_order(), expected_order(), "{name}");
        assert_eq!(*built.spacing(), Spacing::Even, "{name}");
        assert_eq!(built.volume().dims, [size[0], size[1], 20], "{name}");
        assert!(built.max_offset_mm() < 1e-9 && built.warnings().is_empty());
        // Points between the first and last pixel of two neighbouring slices.
        let order = expected_order();
        for _ in 0..2000 {
            let k = random.index(19);
            let f = random.between(0.0, 1.0);
            let c = random.between(0.0, f64::from(size[0] - 1));
            let r = random.between(0.0, f64::from(size[1] - 1));
            let a = pixel(&planes[order[k]], c, r);
            let b = pixel(&planes[order[k + 1]], c, r);
            let p: Vec3 = std::array::from_fn(|i| a[i] * (1.0 - f) + b[i] * f);
            let s = built.sample(p).expect(name);
            assert!((s.value - ramp(p)).abs() < 1e-4, "{name} {p:?} {s:?}");
            assert_eq!((s.unit, s.interpolated), (PixelUnit::Hounsfield, false));
        }
    }
}

/// Reslices the planes of an MPR window with the reference of the renderer, and compares every
/// pixel with a formula at the patient position of that pixel.
#[test]
fn oblique_planes_show_the_formula() {
    let centre = [1.0, -2.0, 0.5];
    let distance = move |p: Vec3| dist(p, centre);
    for (name, size, planes) in stacks() {
        for start in [Start::Patient, Start::Acquisition] {
            let ramp_volume = Phantom::new(size, planes.clone(), ramp).build().unwrap();
            let sphere = Phantom::new(size, planes.clone(), distance)
                .build()
                .unwrap();
            let mut mpr = MprPlanes::new(*ramp_volume.grid(), start, [[60, 50]; 3]);
            for (view, degrees) in [(View::Axial, 15.0), (View::Sagittal, -40.0)] {
                assert!(mpr.apply(MprCommand::RotateLines {
                    view,
                    radians: f64::to_radians(degrees),
                    only: None,
                }));
            }
            // The widest voxel here is 3 mm. Interpolating |p - c| along an axis of step h is
            // wrong by at most h * h / 8 / r, and there are three axes.
            let h2: f64 = 3.0 * 3.0 + 1.4 * 1.4 + 1.2 * 1.2;
            let mut inside = 0;
            for view in View::ALL {
                let out = mpr.output(view, Quality::Full);
                let draw = ReslicePlane {
                    geometry: out.draw.geometry,
                    size: out.draw.size,
                };
                let outside = -9999.0;
                let flat =
                    reslice(ramp_volume.volume(), &draw, &RenderSlab::THIN, outside).unwrap();
                let round = reslice(sphere.volume(), &draw, &RenderSlab::THIN, outside).unwrap();
                for (i, (a, b)) in flat.iter().zip(&round).enumerate() {
                    let p = pixel(&out.plane, (i % 60) as f64, (i / 60) as f64);
                    let v = ramp_volume.grid().to_voxel(p);
                    let dims = ramp_volume.volume().dims;
                    let whole = (0..3).all(|k| v[k] >= 0.0 && v[k] <= f64::from(dims[k]) - 1.0);
                    if !whole {
                        continue;
                    }
                    inside += 1;
                    assert!((a - ramp(p)).abs() < 1e-3, "{name} {view:?} {i}: {a}");
                    let r = dist(p, centre);
                    if r > 6.0 {
                        assert!((b - r).abs() < h2 / 8.0 / (r - 3.5), "{name} {b} {r}");
                    }
                    // The probe and the picture agree.
                    let s = ramp_volume.sample(p).unwrap().value;
                    assert!((s - a).abs() < 1e-6);
                }
            }
            assert!(inside > 1500, "{name}: only {inside} pixels in the volume");
        }
    }
}

#[test]
fn slabs_follow_the_formula() {
    // 41 slices of 1 mm: the ramp rises by 0.5 per mm along the axial normal.
    let mut series = Phantom::new([41, 41], axial(&even(41, 1.0)), ramp);
    series.header.slice_thickness = Some(1.0);
    let built = series.build().unwrap();
    let mut mpr = MprPlanes::new(*built.grid(), Start::Patient, [[41, 41]; 3]);
    for (mode, render, shift) in [
        (SlabMode::Mean, RenderMode::Mean, 0.0),
        (SlabMode::Max, RenderMode::Max, 2.5),
        (SlabMode::Min, RenderMode::Min, -2.5),
    ] {
        mpr.apply(MprCommand::SetSlab {
            view: Some(View::Axial),
            thickness: 10.0,
            mode,
        });
        let out = mpr.output(View::Axial, Quality::Full);
        assert_eq!(
            (out.draw.slab.mode, out.draw.slab.samples),
            (mode, Samples::Slices(12))
        );
        let slab = RenderSlab {
            mode: render,
            thickness: out.draw.slab.thickness,
            samples: out.draw.slab.samples,
        };
        let draw = ReslicePlane {
            geometry: out.draw.geometry,
            size: out.draw.size,
        };
        let pixels = reslice(built.volume(), &draw, &slab, 0.0).unwrap();
        // The middle of the picture is the middle of the volume: (15, 16, 20).
        let middle = pixels[20 * 41 + 20];
        assert!((middle - (ramp([15.0, 16.0, 20.0]) + shift)).abs() < 1e-4);
        assert_eq!(
            mpr.output(View::Coronal, Quality::Full).draw.slab.samples,
            Samples::ONE
        );
    }
    assert_eq!(MAX_SLAB_SAMPLES, viewer_render::MAX_SLAB_SAMPLES);
}

#[test]
fn a_missing_slice_is_interpolated_and_reported() {
    let heights = [0.0, 5.0, 10.0, 20.0, 25.0];
    let built = Phantom::new([12, 9], axial(&heights), ramp)
        .build()
        .unwrap();
    assert_eq!(built.volume().dims, [12, 9, 6]);
    assert_eq!(built.volume().slice_step, [0.0, 0.0, 5.0]);
    let expected = InterpolatedSlice {
        slice: 3,
        position: [-5.0, -4.0, 15.0],
        height_mm: 15.0,
        between: [2, 3],
        weight: 0.5,
    };
    assert_eq!(
        *built.spacing(),
        Spacing::Resampled {
            smallest_mm: 5.0,
            largest_mm: 10.0,
            interpolated: vec![expected],
        }
    );
    assert_eq!(
        built.warnings()[0].to_string(),
        "Uneven slices (5.00 to 10.00 mm apart), resampled every 5.00 mm: 1 of 6 slices are \
         interpolated."
    );
    for (z, interpolated) in [
        (10.0, false),
        (12.0, true),
        (15.0, true),
        (19.0, true),
        (20.0, false),
        (22.0, false),
    ] {
        let p = [1.5, 0.25, z];
        let s = built.sample(p).unwrap();
        assert!((s.value - ramp(p)).abs() < 1e-5);
        assert_eq!(s.interpolated, interpolated, "{z}");
    }
}

#[test]
fn varying_gaps_get_their_common_step() {
    // Gaps of 2 and 3 have the step 1 in common.
    let heights = [0.0, 2.0, 5.0, 7.0, 10.0];
    let built = Phantom::new([12, 9], axial(&heights), ramp)
        .build()
        .unwrap();
    assert_eq!(built.volume().dims[2], 11);
    assert_eq!(built.volume().slice_step, [0.0, 0.0, 1.0]);
    let Spacing::Resampled { interpolated, .. } = built.spacing() else {
        panic!("even");
    };
    let made: Vec<u32> = interpolated.iter().map(|s| s.slice).collect();
    assert_eq!(made, [1, 3, 4, 6, 8, 9]);

    // Nothing in common: a step that is not above the smallest gap, and right values, also
    // with a gantry tilt and in reverse order.
    let heights = [0.0, 1.0, 2.37, 3.52, 5.11, 6.83, 8.0];
    let mut planes = axial(&heights);
    for p in &mut planes {
        p.origin[1] += 0.3 * p.origin[2];
    }
    planes.reverse();
    let built = Phantom::new([12, 20], planes, ramp).build().unwrap();
    let step = built.volume().slice_step;
    assert!(step[2] <= 1.0 + 1e-12 && (step[1] / step[2] - 0.3).abs() < 1e-12);
    let slices = f64::from(built.volume().dims[2]);
    assert!((step[2] * (slices - 1.0) - 8.0).abs() < 1e-9);
    assert_eq!(built.source_order(), [6, 5, 4, 3, 2, 1, 0]);
    let mut random = Random(5);
    let offset = built.max_offset_mm();
    assert!(offset <= 0.1 * dist(step, [0.0; 3]) + 1e-9);
    for _ in 0..500 {
        let z = random.between(0.0, 8.0);
        let p = [random.between(-4.0, 5.0), random.between(0.0, 9.0), z];
        let s = built.sample(p).unwrap();
        // A slice used as it is may be off by `offset`; the field changes by 3.64 per mm.
        assert!((s.value - ramp(p)).abs() <= 3.64 * offset + 1e-4, "{p:?}");
    }
}

/// The viewer shows a series from the end where its numbers begin. The volume is the same.
#[test]
fn the_order_of_the_frames_does_not_change_the_volume() {
    for heights in [even(9, 2.5), vec![0.0, 1.0, 2.37, 3.52, 5.11, 6.83, 8.0]] {
        let mut planes = axial(&heights);
        let up = Phantom::new([12, 20], planes.clone(), ramp)
            .build()
            .unwrap();
        planes.reverse();
        let down = Phantom::new([12, 20], planes, ramp).build().unwrap();
        let (a, b) = (up.volume(), down.volume());
        assert_eq!(a.voxels, b.voxels);
        assert_eq!((a.dims, &a.first_slice), (b.dims, &b.first_slice));
        assert_eq!(a.slice_step, b.slice_step);
    }
}

#[test]
fn rounded_positions_are_even() {
    let heights: Vec<f64> = even(200, 0.625)
        .iter()
        .map(|z| (z * 10.0).round() / 10.0)
        .collect();
    let built = Phantom::new([4, 4], axial(&heights), ramp).build().unwrap();
    assert_eq!(*built.spacing(), Spacing::Even);
    assert!(built.max_offset_mm() > 0.0 && built.max_offset_mm() <= 0.0625);
}

fn refused(change: impl Fn(&mut Phantom)) -> BuildError {
    let mut series = Phantom::new([12, 9], axial(&even(6, 5.0)), ramp);
    change(&mut series);
    let error = series.build().unwrap_err();
    assert!(!error.to_string().is_empty());
    error
}

#[test]
fn refuses_what_is_not_one_stack() {
    let turned = |degrees: f64| {
        move |s: &mut Phantom| {
            let (sin, cos) = degrees.to_radians().sin_cos();
            let p = s.planes[3].as_mut().unwrap();
            p.row_dir = [cos, sin, 0.0];
            p.col_dir = [-sin, cos, 0.0];
        }
    };
    let mixed = |frame, what| BuildError::Mixed { frame, what };
    assert_eq!(refused(turned(10.0)), mixed(3, "orientation"));
    // 0.7 degrees pass `stack_slices`, but move the corner of a real image by millimetres.
    let mut wide = Phantom::new([400, 400], axial(&even(6, 5.0)), ramp);
    turned(0.7)(&mut wide);
    assert_eq!(wide.build().unwrap_err(), mixed(3, "orientation"));
    let mut wide = Phantom::new([2000, 4], axial(&even(6, 5.0)), ramp);
    wide.planes[2].as_mut().unwrap().col_spacing = 1.0005;
    assert_eq!(wide.build().unwrap_err(), mixed(2, "pixel spacing"));

    let geometry =
        |f: fn(&mut PlaneGeometry)| move |s: &mut Phantom| f(s.planes[3].as_mut().unwrap());
    assert_eq!(
        refused(geometry(|p| p.origin[2] = 10.0)),
        BuildError::RepeatedPosition {
            first: 2,
            second: 3
        }
    );
    assert!(matches!(
        refused(geometry(|p| p.origin[0] += 3.0)),
        BuildError::NotAligned { frame: 3, offset_mm } if (offset_mm - 3.0).abs() < 1e-9
    ));
    // Nearly the same position.
    assert!(matches!(
        refused(geometry(|p| p.origin[2] = 10.4)),
        BuildError::GapTooLarge {
            between: [3, 4],
            ..
        }
    ));
    for bad in [
        (|p| p.origin[1] = f64::NAN) as fn(&mut PlaneGeometry),
        |p| p.row_spacing = 0.0,
        |p| p.col_spacing = f64::INFINITY,
        |p| p.row_dir = [0.0; 3],
        |p| p.col_dir = p.row_dir,
    ] {
        assert_eq!(refused(geometry(bad)), BuildError::NoGeometry { frame: 3 });
    }
    assert_eq!(
        refused(|s| s.planes[4] = None),
        BuildError::NoGeometry { frame: 4 }
    );
    assert_eq!(
        refused(|s| s.planes.truncate(1)),
        BuildError::TooFewSlices(1)
    );
    assert_eq!(refused(|s| s.planes.clear()), BuildError::TooFewSlices(0));

    let header = |f: fn(&mut FrameHeader)| {
        move |s: &mut Phantom| {
            s.adjust = Arc::new(move |i, h| {
                if i == 2 {
                    f(h);
                }
            });
        }
    };
    // The places of the slices and the size of the pixels would contradict each other.
    let by_hand = refused(header(|h| h.by_hand = true));
    assert_eq!(by_hand, BuildError::ByHand { frame: 2 });
    assert!(by_hand.to_string().contains("Calibrate Resolution"));
    assert_eq!(refused(header(|h| h.width = 13)), mixed(2, "size"));
    assert_eq!(
        refused(header(|h| h.unit = PixelUnit::SuvBodyWeight)),
        mixed(2, "unit")
    );
    assert_eq!(
        refused(header(|h| Arc::make_mut(&mut h.file).study_uid = None)),
        mixed(2, "study")
    );
    assert_eq!(
        refused(header(|h| {
            Arc::make_mut(&mut h.file).frame_of_reference_uid = Some("9".into());
        })),
        mixed(2, "frame of reference")
    );
}

#[test]
fn values_changed_by_hand_are_told() {
    let mut series = Phantom::new([12, 9], axial(&even(6, 5.0)), ramp);
    series.adjust = Arc::new(|i, h| h.changed = i < 2);
    let built = series.build().unwrap();
    let told = Warning::ChangedValues {
        images: 2,
        slices: 6,
    };
    assert!(built.warnings().contains(&told));
    assert!(told.to_string().contains("by hand in 2 of 6 images"));
}

#[test]
fn a_guess_about_the_sides_is_told() {
    let mut series = Phantom::new([12, 9], axial(&even(6, 5.0)), ramp);
    assert!(!series.build().unwrap().sides_unknown());
    series.adjust = Arc::new(|i, h| Arc::make_mut(&mut h.file).sides_unknown = i == 3);
    let built = series.build().unwrap();
    assert!(built.sides_unknown());
    assert!(built.warnings().contains(&Warning::UnknownSides));
}

#[test]
fn refuses_large_gaps() {
    let gaps = |heights: &[f64]| Phantom::new([12, 9], axial(heights), ramp).build();
    assert!(gaps(&[0.0, 5.0, 10.0, 30.0]).is_ok());
    assert_eq!(
        gaps(&[0.0, 5.0, 10.0, 30.5]).unwrap_err(),
        BuildError::GapTooLarge {
            smallest_mm: 5.0,
            largest_mm: 20.5,
            between: [2, 3],
        }
    );
    // Five times the smallest one, though small.
    assert!(gaps(&[0.0, 1.0, 2.0, 7.0]).is_err());
    let odd = BuildOptions {
        max_gap_ratio: f64::NAN,
        ..BuildOptions::default()
    };
    let series = Phantom::new([12, 9], axial(&[0.0, 1.0, 3.0]), ramp);
    assert!(series.build_with(&odd).is_err());
}

#[test]
fn pixels_are_checked_too() {
    let spoiled = |f: fn(&mut viewer_types::Frame)| {
        refused(move |s| {
            s.spoil = Arc::new(move |i, frame| {
                if i == 1 {
                    f(frame);
                }
                Ok(())
            });
        })
    };
    assert_eq!(
        spoiled(|f| f.pixels = Pixels::Rgba8(vec![0; 12 * 9 * 4].into())),
        BuildError::Color { frame: 1 }
    );
    let mixed = |what| BuildError::Mixed { frame: 1, what };
    assert_eq!(
        spoiled(|f| f.pixels = Pixels::Gray(vec![0.0; 5].into())),
        mixed("size")
    );
    assert_eq!(spoiled(|f| f.height = 1), mixed("size"));
    assert_eq!(
        spoiled(|f| f.inverted = true),
        mixed("photometric interpretation")
    );
    let error = LoadError::decode("bad data");
    let failed = error.clone();
    assert_eq!(
        refused(move |s| {
            let failed = failed.clone();
            s.spoil = Arc::new(move |i, _| if i == 4 { Err(failed.clone()) } else { Ok(()) });
        }),
        BuildError::Frame { frame: 4, error }
    );
}

#[test]
fn values_that_are_not_finite_are_replaced_and_counted() {
    let mut series = Phantom::new([12, 9], axial(&[0.0, 5.0, 15.0]), ramp);
    series.spoil = Arc::new(|i, frame| {
        let Pixels::Gray(v) = &frame.pixels else {
            unreachable!()
        };
        let mut v = v.to_vec();
        if i == 1 {
            v[7] = f32::NAN;
            v[8] = f32::INFINITY;
            v[9] = f32::NEG_INFINITY;
        }
        if i == 2 {
            v[9] = f32::INFINITY;
        }
        frame.pixels = Pixels::Gray(v.into());
        Ok(())
    });
    // Smallest of the ramp: x = -5, y = 4, z = 0.
    let low = 10.0 - 10.0 - 12.0;
    // 3 in the slice at 5, 3 in the interpolated one at 10, 1 in the slice at 15.
    let built = series.build().unwrap();
    let replaced = Replaced {
        count: 7,
        value: low,
    };
    assert_eq!(built.replaced(), Some(replaced));
    assert!(built.warnings().contains(&Warning::Replaced(replaced)));
    assert!(built.volume().voxels.iter().all(|v| v.is_finite()));
    assert_eq!(built.volume().voxels[12 * 9 + 7], low);
    // x = 6, y = -4, z = 15
    assert_eq!(built.range(), [low, 41.5]);

    let options = BuildOptions {
        fill: Some(-1000.0),
        ..BuildOptions::default()
    };
    let built = series.build_with(&options).unwrap();
    assert_eq!(built.range(), [-1000.0, 41.5]);
    assert_eq!(built.volume().voxels[12 * 9 + 7], -1000.0);

    let nothing = Phantom::new([12, 9], axial(&[0.0, 5.0]), |_| f64::NAN);
    assert_eq!(nothing.build().unwrap_err(), BuildError::NoValues);
}

#[test]
fn window_and_suv_factor_of_the_volume() {
    let mut series = Phantom::new([12, 9], axial(&even(6, 5.0)), ramp);
    series.header.suv_factor = Some(0.5);
    series.header.slice_thickness = Some(3.0);
    let built = series.build().unwrap();
    // The middle slice is number 3, whose window the phantom puts at 43.
    assert_eq!(built.window().map(|w| w.center), Some(43.0));
    let p = [0.0, 0.0, 7.0];
    let s = built.sample(p).unwrap();
    assert!((s.suv.unwrap() - 0.5 * ramp(p)).abs() < 1e-6);
    assert_eq!(built.sample([0.0, 0.0, 28.0]), None);
    assert_eq!(
        built.warnings(),
        [Warning::GapsBetweenSlices {
            step_mm: 5.0,
            thickness_mm: 3.0
        }]
    );
    series.adjust = Arc::new(|i, h| h.suv_factor = Some(0.5 + i as f64 * 0.01));
    let built = series.build().unwrap();
    assert_eq!(built.sample(p).unwrap().suv, None);
    assert!(built.warnings().contains(&Warning::NoCommonSuvFactor));
}

#[test]
fn the_memory_limit_is_checked_before_anything_is_loaded() {
    let series = Phantom::new([12, 9], axial(&even(6, 5.0)), ramp);
    // Six slices and two more, 4 bytes per pixel.
    let needed = 12 * 9 * 4 * (6 + 2);
    let limited = |max_bytes| {
        series.build_with(&BuildOptions {
            max_bytes,
            ..BuildOptions::default()
        })
    };
    assert_eq!(
        limited(needed - 1).unwrap_err(),
        BuildError::TooLarge {
            needed,
            limit: needed - 1
        }
    );
    assert_eq!(series.loads(), 0);
    assert!(limited(needed).is_ok());

    // Sizes from a damaged header.
    let mut huge = series.clone();
    huge.adjust = Arc::new(|_, h| (h.width, h.height) = (u32::MAX, u32::MAX));
    assert!(huge.build().is_err());
    let mut all = huge.build_with(&BuildOptions {
        max_bytes: u64::MAX - 1,
        ..BuildOptions::default()
    });
    assert!(matches!(all, Err(BuildError::TooLarge { .. })), "{all:?}");
    // Resampling counts as well.
    let gaps = Phantom::new([12, 9], axial(&[0.0, 5.0, 10.0, 25.0]), ramp);
    all = gaps.build_with(&BuildOptions {
        max_bytes: 12 * 9 * 4 * 7,
        ..BuildOptions::default()
    });
    assert!(matches!(all, Err(BuildError::TooLarge { .. })));
    assert_eq!(gaps.loads(), 0);
}

#[test]
fn cancelling_stops_the_work() {
    let cancel = CancelToken::default();
    let mut series = Phantom::new([12, 9], axial(&even(50, 5.0)), ramp);
    let token = cancel.clone();
    series.spoil = Arc::new(move |i, _| {
        if i == 10 {
            token.cancel();
        }
        Ok(())
    });
    let mut steps = Vec::new();
    let result = build_volume(&series, &BuildOptions::default(), &cancel, &mut |p| {
        steps.push(p);
    });
    assert_eq!(result.unwrap_err(), BuildError::Cancelled);
    assert_eq!(series.loads(), 11);
    assert_eq!(steps.len(), 50 + 11);
    assert_eq!(
        steps[60],
        Progress {
            done: 61,
            total: 100
        }
    );

    // Before anything was read.
    let result = build_volume(&series, &BuildOptions::default(), &cancel, &mut |_| {});
    assert_eq!(result.unwrap_err(), BuildError::Cancelled);
}

fn until(what: &str, mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(
            start.elapsed() < Duration::from_secs(30),
            "waiting for {what}"
        );
        std::thread::sleep(Duration::from_millis(2));
    }
}

#[test]
fn jobs_report_cancel_and_survive_panics() {
    let mut series = Phantom::new([12, 9], axial(&even(6, 5.0)), ramp);
    let open = Arc::new(AtomicBool::new(false));
    let gate = Arc::clone(&open);
    series.spoil = Arc::new(move |i, _| {
        while i == 3 && !gate.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(1));
        }
        Ok(())
    });
    let wakes = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&wakes);
    let start = |series: &Phantom| {
        let count = Arc::clone(&count);
        Job::volume(
            Arc::new(series.clone()),
            BuildOptions::default(),
            move || {
                count.fetch_add(1, Ordering::SeqCst);
            },
        )
    };
    let job = start(&series);
    until("the fourth slice", || job.progress().done == 6 + 3);
    assert!(job.poll().is_none());
    open.store(true, Ordering::SeqCst);
    assert_eq!(job.wait().unwrap().volume().dims, [12, 9, 6]);
    until("the last wake", || wakes.load(Ordering::SeqCst) == 13);

    open.store(false, Ordering::SeqCst);
    let job = start(&series);
    until("the fourth slice", || job.progress().done == 6 + 3);
    job.cancel();
    open.store(true, Ordering::SeqCst);
    assert_eq!(job.wait().unwrap_err(), BuildError::Cancelled);

    series.spoil = Arc::new(|_, _| panic!("a panic on purpose"));
    assert_eq!(start(&series).wait().unwrap_err(), BuildError::Panicked);
}

/// The phantom as a source of the engine: the frame number is the index.
struct Source(Phantom);

impl FrameSource for Source {
    fn header(&self, frame: &FrameRef) -> Result<FrameHeader, LoadError> {
        Ok(self.0.head(frame.frame as usize))
    }

    fn decode(&self, frame: &FrameRef, _: &CancelToken) -> Result<LoadedFrame, LoadError> {
        self.0.image(frame.frame as usize)
    }
}

#[test]
fn frames_come_from_the_shared_loader() {
    let n = 40;
    let mut planes = axial(&even(n, 2.0));
    planes.reverse();
    let series = Phantom::new([12, 9], planes, ramp);
    let direct = series.build().unwrap();
    let source: Arc<dyn FrameSource> = Arc::new(Source(series.clone()));
    let refs: Vec<FrameRef> = (0..n)
        .map(|frame| FrameRef {
            path: "phantom".into(),
            frame,
        })
        .collect();
    let plain = SourceFrames::new(Arc::clone(&source), refs.clone());
    let cancel = CancelToken::default();
    let options = BuildOptions::default();
    let built = build_volume(&plain, &options, &cancel, &mut |_| {}).unwrap();
    assert_eq!(built.volume().voxels, direct.volume().voxels);
    assert!(plain.load(99, &cancel).is_err());

    // Room for the whole series, for three frames, and for none.
    let bytes = 12 * 9 * 4;
    for cache_bytes in [1 << 20, 3 * bytes, 0] {
        let config = LoaderConfig {
            workers: 2,
            cache_bytes,
            ..LoaderConfig::default()
        };
        let loader = FrameLoader::new(Arc::clone(&source), config, || {}).unwrap();
        let before = series.loads();
        let job = Job::volume(
            Arc::new(SeriesFrames::new(loader.open(refs.clone()))),
            options.clone(),
            || {},
        );
        let built = job.wait().unwrap();
        assert_eq!(built.volume().voxels, direct.volume().voxels);
        // At most the one visible frame beyond the limit.
        assert!(loader.stats().cached_bytes <= cache_bytes.max(bytes));
        if cache_bytes == 1 << 20 {
            // Another window decodes nothing again.
            let again = SeriesFrames::new(loader.open(refs.clone()));
            assert!(build_volume(&again, &options, &cancel, &mut |_| {}).is_ok());
            assert_eq!(series.loads() - before, n as usize);
        }
        // A loader that has gone gives an error and no endless wait.
        let frames = SeriesFrames::new(loader.open(refs.clone()));
        loader.set_cache_bytes(0);
        drop(loader);
        assert!(frames.load(n as usize - 1, &cancel).is_err());
        assert!(frames.header(99, &cancel).is_err());
    }
}

#[test]
fn colour_is_refused_from_the_header() {
    let mut series = Phantom::new([12, 9], axial(&even(6, 5.0)), ramp);
    series.adjust = Arc::new(|i, h| h.color = i >= 4);
    assert_eq!(series.build().unwrap_err(), BuildError::Color { frame: 4 });
    // The better reason, also when there is no position.
    series.planes = vec![None; 6];
    assert_eq!(series.build().unwrap_err(), BuildError::Color { frame: 4 });
    assert_eq!(series.loads(), 0);
}

#[test]
fn gaps_between_slices_are_always_told() {
    let warnings = |thickness: fn(usize) -> Option<f64>, step: f64| {
        let mut series = Phantom::new([12, 9], axial(&even(6, step)), ramp);
        series.adjust = Arc::new(move |i, h| h.slice_thickness = thickness(i));
        series.build().unwrap().warnings().to_vec()
    };
    let gaps = |step_mm, thickness_mm| Warning::GapsBetweenSlices {
        step_mm,
        thickness_mm,
    };
    // Any gap, however small, but not the rounding of the file.
    assert_eq!(warnings(|_| Some(5.0), 5.0), []);
    assert_eq!(warnings(|_| Some(5.0), 5.0001), []);
    assert_eq!(warnings(|_| Some(7.0), 5.0), []);
    assert_eq!(warnings(|_| Some(4.9), 5.0), [gaps(5.0, 4.9)]);
    // The thinnest slice counts.
    let one_thin = |i| Some(if i == 3 { 2.0 } else { 5.0 });
    assert_eq!(warnings(one_thin, 5.0), [gaps(5.0, 2.0)]);

    let unknown = Warning::UnknownThickness { step_mm: 5.0 };
    assert!(unknown.to_string().contains("thickness is not known"));
    for none in [|_| None, |_| Some(0.0), |_| Some(f64::NAN)] {
        assert_eq!(warnings(none, 5.0), std::slice::from_ref(&unknown));
    }
    let partly = |i| (i > 0).then_some(4.0);
    assert_eq!(warnings(partly, 5.0), [gaps(5.0, 4.0), unknown]);
}

/// The place of a pixel in the file says which image it is on, whatever the order of the files.
#[test]
fn a_point_is_on_the_image_whose_file_has_it() {
    for (name, size, planes) in stacks() {
        let built = Phantom::new(size, planes.clone(), ramp).build().unwrap();
        for (i, plane) in planes.iter().enumerate() {
            let at = pixel(plane, 7.25, 3.0);
            let found = built.image_at(at).expect(name);
            assert_eq!(found.frame, Some(i), "{name}");
            let [c, r] = found.pixel;
            assert!((c - 7.25).abs() < 1e-6 && (r - 3.0).abs() < 1e-6, "{name}");
        }
        assert_eq!(built.image_at([500.0, 0.0, 0.0]), None);
    }
    let heights = [20.0, 0.0, 5.0, 10.0, 25.0];
    let built = Phantom::new([12, 9], axial(&heights), ramp).build();
    let built = built.unwrap();
    let frame = |z| built.image_at([1.0, 1.0, z]).unwrap().frame;
    for (z, wanted) in [
        (1.0, Some(1)),
        (11.0, Some(3)),
        (15.0, None),
        (20.0, Some(0)),
        (26.0, Some(4)),
    ] {
        assert_eq!(frame(z), wanted, "{z}");
    }
}
