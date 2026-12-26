use viewer_engine::{EdgeLabels, Line};
use viewer_mpr::*;
use viewer_types::Vec3;

use crate::common::*;

fn letters(l: &EdgeLabels) -> [&str; 4] {
    [&l.left, &l.right, &l.top, &l.bottom]
}

/// 100 x 80 pixels of 0.5 and 0.8 mm, 41 slices of 2 mm. It is centred on (0, 0, 0).
fn block() -> Grid {
    let first = plane(
        [-24.75, -31.6, -40.0],
        [1.0, 0.0, 0.0],
        [0.0, 1.0, 0.0],
        [0.5, 0.8],
    );
    Grid::new([100, 80, 41], first, [0.0, 0.0, 2.0]).unwrap()
}

fn planes(grid: Grid) -> MprPlanes {
    MprPlanes::new(grid, Start::Patient, [[200, 200], [300, 200], [200, 300]])
}

fn close(a: Vec3, b: Vec3) -> bool {
    dist(a, b) < 1e-9
}

#[test]
fn views_follow_the_radiological_convention() {
    let mpr = planes(block());
    // Left, right, top and bottom of the screen.
    let expected = [
        (View::Axial, ["R", "L", "A", "P"]),
        (View::Coronal, ["R", "L", "H", "F"]),
        (View::Sagittal, ["A", "P", "H", "F"]),
    ];
    for (view, letters_) in expected {
        let out = mpr.output(view, Quality::Full);
        assert_eq!(letters(&out.labels), letters_, "{view:?}");
        // The letters agree with the positions of the pixels themselves.
        let [w, h] = out.size.map(|n| f64::from(n) - 1.0);
        let (from, right) = (pixel(&out.plane, 0.0, 0.0), pixel(&out.plane, w, 0.0));
        let down = pixel(&out.plane, 0.0, h);
        let (across, below) = match view {
            View::Axial => (right[0] - from[0], down[1] - from[1]),
            View::Coronal => (right[0] - from[0], from[2] - down[2]),
            View::Sagittal => (right[1] - from[1], from[2] - down[2]),
        };
        assert!(across > 0.0 && below > 0.0, "{view:?}");
        // The middle of the screen shows the middle of the volume.
        assert!(close(pixel(&out.plane, w / 2.0, h / 2.0), [0.0; 3]));
        assert_eq!(
            out.crosshair.map(|v| (v * 1e6).round() / 1e6),
            [w / 2.0, h / 2.0]
        );
    }
    // 50 mm wide and 64 mm high in 200 x 200 pixels; 50 x 82 mm in 300 x 200.
    let spacing = |view| mpr.plane(view).col_spacing;
    assert!((spacing(View::Axial) - 0.32).abs() < 1e-12);
    assert!((spacing(View::Coronal) - 0.41).abs() < 1e-12);
}

#[test]
fn acquisition_planes_keep_the_letters_on_screen() {
    let (x, y, z) = ([1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]);
    let neg = |v: Vec3| v.map(|a| -a);
    let (s, c) = 20f64.to_radians().sin_cos();
    let tilt = |v: Vec3| [v[0], v[1] * c - v[2] * s, v[1] * s + v[2] * c];
    // Row and column directions of the images, and the view that is parallel to them.
    let cases = [
        (x, y, View::Axial),
        (neg(x), neg(y), View::Axial),
        (y, x, View::Axial),
        (x, neg(y), View::Axial),
        (x, neg(z), View::Coronal),
        (z, x, View::Coronal),
        (y, neg(z), View::Sagittal),
        (neg(z), neg(y), View::Sagittal),
    ];
    for turned in [false, true] {
        for (row, col, parallel) in cases {
            let (row, col) = if turned {
                (tilt(row), tilt(col))
            } else {
                (row, col)
            };
            let normal = [
                row[1] * col[2] - row[2] * col[1],
                row[2] * col[0] - row[0] * col[2],
                row[0] * col[1] - row[1] * col[0],
            ];
            let first = plane([3.0, -7.0, 11.0], row, col, [0.7, 0.9]);
            let grid = Grid::new([50, 40, 30], first, normal.map(|v| v * 3.0)).unwrap();
            let mpr = MprPlanes::new(grid, Start::Acquisition, [[200, 200]; 3]);
            assert!((dot3(mpr.normal(parallel), normal).abs() - 1.0).abs() < 1e-12);
            let first_letters = |view| {
                let labels = mpr.output(view, Quality::Full).labels;
                letters(&labels).map(|l| l.chars().next().unwrap_or(' '))
            };
            assert_eq!(first_letters(View::Axial), ['R', 'L', 'A', 'P']);
            assert_eq!(first_letters(View::Coronal), ['R', 'L', 'H', 'F']);
            assert_eq!(first_letters(View::Sagittal), ['A', 'P', 'H', 'F']);
        }
    }
}

#[test]
fn moving_the_crosshair() {
    let mut mpr = planes(block());
    let coronal = mpr.plane(View::Coronal);
    // A click on the axial view, 10 mm to the patient's left and 5 mm to the back.
    let pixel_ = [99.5 + 10.0 / 0.32, 99.5 + 5.0 / 0.32];
    assert!(mpr.apply(Command::MoveInView {
        view: View::Axial,
        pixel: pixel_
    }));
    assert!(close(mpr.crosshair(), [10.0, 5.0, 0.0]));
    // The axial image stays where it is, and the coronal one goes 5 mm back.
    let out = mpr.output(View::Axial, Quality::Full);
    assert!((out.crosshair[0] - pixel_[0]).abs() < 1e-9);
    assert!((out.crosshair[1] - pixel_[1]).abs() < 1e-9);
    let moved = mpr.plane(View::Coronal).origin;
    let o = coronal.origin;
    assert!(close(moved, [o[0], o[1] + 5.0, o[2]]));

    // One slice of 2 mm towards the head, one row of 0.8 mm to the back, one column of
    // 0.5 mm to the right.
    for (view, change) in [
        (View::Axial, [0.0, 0.0, 2.0]),
        (View::Coronal, [0.0, 0.8, 0.0]),
        (View::Sagittal, [-0.5, 0.0, 0.0]),
    ] {
        let from = mpr.crosshair();
        assert!(mpr.apply(Command::Scroll { view, steps: 1.0 }));
        let to: Vec3 = std::array::from_fn(|i| from[i] + change[i]);
        assert!(close(mpr.crosshair(), to), "{view:?}");
    }
    // It stops at the last slice centre, and still moves along the edge.
    mpr.apply(Command::Scroll {
        view: View::Axial,
        steps: 1e6,
    });
    assert!((mpr.crosshair()[2] - 40.0).abs() < 1e-9);
    assert!(mpr.apply(Command::Scroll {
        view: View::Coronal,
        steps: 1.0
    }));
    assert!((mpr.crosshair()[2] - 40.0).abs() < 1e-9);
    // On the straight way to a point far outside, up to the last column at 24.75.
    mpr.apply(Command::MoveCrosshair { to: [0.0; 3] });
    mpr.apply(Command::MoveCrosshair {
        to: [2475.0, 1000.0, 0.0],
    });
    assert!(close(mpr.crosshair(), [24.75, 10.0, 0.0]));
    for to in [[f64::NAN, 0.0, 0.0], [0.0, f64::INFINITY, 0.0]] {
        assert!(!mpr.apply(Command::MoveCrosshair { to }));
    }
}

#[test]
fn a_tilted_stack_scrolls_slice_by_slice() {
    let (s, c) = 15f64.to_radians().sin_cos();
    let first = plane([0.0; 3], [1.0, 0.0, 0.0], [0.0, c, -s], [1.0; 2]);
    let grid = Grid::new([50, 50, 21], first, [0.0, 0.0, 5.0]).unwrap();
    let mut mpr = MprPlanes::new(grid, Start::Acquisition, [[100; 2]; 3]);
    let before = mpr.crosshair();
    mpr.apply(Command::Scroll {
        view: View::Axial,
        steps: 1.0,
    });
    // Slices that are 5 mm apart along the table are 5 cos 15 apart along their normal.
    assert!((dist(before, mpr.crosshair()) - 5.0 * c).abs() < 1e-9);
    let voxel = grid.to_voxel(mpr.crosshair());
    assert!((voxel[2] - 11.0).abs() < 1e-9);
}

fn slope(line: Line) -> f64 {
    let d = [line.to[0] - line.from[0], line.to[1] - line.from[1]];
    // The direction of a line has no sign.
    d[1].atan2(d[0]).to_degrees().rem_euclid(180.0)
}

fn line_to(out: &ViewOutput, view: View) -> PlaneLine {
    *out.lines.iter().find(|l| l.view == view).unwrap()
}

#[test]
fn lines_turn_clockwise_and_take_their_planes_along() {
    let mut mpr = planes(block());
    let start = mpr.output(View::Axial, Quality::Full);
    assert!(slope(line_to(&start, View::Coronal).center.unwrap()) < 1e-9);
    let upright = slope(line_to(&start, View::Sagittal).center.unwrap());
    assert!((upright - 90.0).abs() < 1e-9);

    mpr.apply(Command::MoveCrosshair {
        to: [10.0, -4.0, 6.0],
    });
    let axial = mpr.plane(View::Axial);
    mpr.apply(Command::RotateLines {
        view: View::Axial,
        radians: 30f64.to_radians(),
        only: None,
    });
    // The view itself does not turn.
    assert_eq!(mpr.plane(View::Axial), axial);
    let out = mpr.output(View::Axial, Quality::Full);
    for (view, degrees) in [(View::Coronal, 30.0), (View::Sagittal, 120.0)] {
        let line = line_to(&out, view).center.unwrap();
        assert!((slope(line) - degrees).abs() < 1e-9, "{view:?}");
        // It goes through the crosshair and ends on the border of the view.
        let [x, y] = out.crosshair;
        let (dx, dy) = (line.to[0] - line.from[0], line.to[1] - line.from[1]);
        assert!(((x - line.from[0]) * dy - (y - line.from[1]) * dx).abs() < 1e-7);
        for p in [line.from, line.to] {
            let on = |v: f64| (v + 0.5).abs() < 1e-9 || (v - 199.5).abs() < 1e-9;
            assert!(on(p[0]) || on(p[1]));
            assert!(p.iter().all(|v| (-0.5 - 1e-9..=199.5 + 1e-9).contains(v)));
        }
    }
    // Clockwise seen from the feet, x turns towards y. The head stays on top.
    let (s, c) = 30f64.to_radians().sin_cos();
    assert!(close(mpr.plane(View::Coronal).row_dir, [c, s, 0.0]));
    assert!(close(mpr.plane(View::Coronal).col_dir, [0.0, 0.0, -1.0]));
    assert!(close(mpr.normal(View::Coronal), [-s, c, 0.0]));
    assert!(close(mpr.plane(View::Sagittal).row_dir, [-s, c, 0.0]));
    // What was in the middle of the coronal view turns about the crosshair with the plane:
    // (0, -4, 0) is at -10 mm along its row, and 6 mm below.
    let p = mpr.plane(View::Coronal);
    let middle = pixel(&p, 149.5, 99.5);
    assert!(close(middle, [10.0 - 10.0 * c, -4.0 - 10.0 * s, 0.0]));

    // Alone: the sagittal plane stays.
    let sagittal = mpr.plane(View::Sagittal);
    assert!(mpr.is_linked());
    mpr.apply(Command::RotateLines {
        view: View::Axial,
        radians: 15f64.to_radians(),
        only: Some(View::Coronal),
    });
    assert_eq!(mpr.plane(View::Sagittal), sagittal);
    let (s, c) = 45f64.to_radians().sin_cos();
    assert!(close(mpr.normal(View::Coronal), [-s, c, 0.0]));
    assert!(!mpr.is_linked());
    // Until the coronal plane is parallel to the sagittal one: then they share no line.
    mpr.apply(Command::RotateLines {
        view: View::Axial,
        radians: 75f64.to_radians(),
        only: Some(View::Coronal),
    });
    let out = mpr.output(View::Coronal, Quality::Full);
    assert_eq!(line_to(&out, View::Sagittal).center, None);
    assert!(line_to(&out, View::Axial).center.is_some());

    let before = mpr.crosshair();
    for only in [Some(View::Axial), None] {
        let radians = if only.is_some() { 1.0 } else { f64::NAN };
        assert!(!mpr.apply(Command::RotateLines {
            view: View::Axial,
            radians,
            only,
        }));
    }
    assert_eq!(before, mpr.crosshair());
    assert!(mpr.apply(Command::Reset) && mpr.is_linked());
    assert_eq!(mpr.output(View::Axial, Quality::Full), start);
    assert!(!mpr.apply(Command::Reset));
}

#[test]
fn slab_edges_and_samples() {
    let mut mpr = planes(block());
    let out = mpr.output(View::Axial, Quality::Full);
    assert_eq!(line_to(&out, View::Coronal).slab_edges, [None, None]);
    assert_eq!(out.draw.slab.samples, Samples::ONE);
    mpr.apply(Command::SetSlab {
        view: None,
        thickness: 16.0,
        mode: SlabMode::Max,
    });
    // Every slice in 16 mm, 2, 0.8 and 0.5 mm apart, and the faces.
    let samples = |view| mpr.output(view, Quality::Full).draw.slab.samples;
    assert_eq!(samples(View::Axial), Samples::Slices(10));
    assert_eq!(samples(View::Coronal), Samples::Slices(22));
    assert_eq!(samples(View::Sagittal), Samples::Slices(34));
    let out = mpr.output(View::Axial, Quality::Full);
    // 8 mm in front of and behind the middle, at 0.32 mm per pixel.
    let [front, back] = line_to(&out, View::Coronal).slab_edges.map(Option::unwrap);
    assert!((front.from[1] - (99.5 - 25.0)).abs() < 1e-9 && slope(front) < 1e-9);
    assert!((back.to[1] - (99.5 + 25.0)).abs() < 1e-9);

    let slab = |thickness| Command::SetSlab {
        view: Some(View::Axial),
        thickness,
        mode: SlabMode::Min,
    };
    assert!(!mpr.apply(slab(f64::NAN)));
    mpr.apply(slab(1e9));
    // No thicker than the volume from corner to corner: 50, 64 and 82 mm.
    let longest = (50f64 * 50.0 + 64.0 * 64.0 + 82.0 * 82.0).sqrt();
    assert!((mpr.slab(View::Axial).0 - longest).abs() < 1e-9);
    mpr.apply(slab(-1.0));
    assert_eq!(mpr.slab(View::Axial), (0.0, SlabMode::Min));
    assert_eq!(mpr.slab(View::Coronal), (16.0, SlabMode::Max));
    assert_eq!(
        slab_samples(&block(), [0.6, 0.0, 0.8], 1e12),
        Samples::Even(MAX_SLAB_SAMPLES)
    );
    assert_eq!(
        slab_samples(&block(), [0.0, 0.0, 1.0], f64::NAN),
        Samples::ONE
    );
}

#[test]
fn reduced_quality_is_ten_times_cheaper_and_covers_the_same_area() {
    let grid = block();
    for size in [[512, 512], [513, 511], [1921, 1077], [64, 900], [33, 17]] {
        for thickness in [0.0, 0.5, 1.0, 3.0, 5.0, 16.0, 31.5, 100.0] {
            let mut mpr = MprPlanes::new(grid, Start::Patient, [size; 3]);
            mpr.apply(Command::SetSlab {
                view: None,
                thickness,
                mode: SlabMode::Mean,
            });
            for view in View::ALL {
                let full = mpr.output(view, Quality::Full);
                let fast = mpr.output(view, Quality::Reduced);
                let cost = |o: &ViewOutput| {
                    o.draw.size.iter().map(|n| u64::from(*n)).product::<u64>()
                        * u64::from(o.draw.slab.samples.count())
                };
                assert_eq!(cost(&full), full.draw.samples());
                assert!(cost(&fast) * 10 <= cost(&full), "{size:?} {thickness}");
                assert_eq!(fast.plane, full.plane);
                assert_eq!(fast.draw.slab.thickness, full.draw.slab.thickness);
                // Outer corners.
                for (x, y) in [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)] {
                    let corner = |d: &DrawPlane| {
                        let [w, h] = d.size.map(f64::from);
                        pixel(&d.geometry, x * w - 0.5, y * h - 0.5)
                    };
                    assert!(close(corner(&full.draw), corner(&fast.draw)));
                }
            }
        }
    }
    // The case that takes 870 ms on the software adapter: 65 samples of 512 x 512.
    let mut mpr = MprPlanes::new(grid, Start::Patient, [[512; 2]; 3]);
    mpr.apply(Command::SetSlab {
        view: None,
        thickness: 31.5,
        mode: SlabMode::Mean,
    });
    let full = mpr.output(View::Sagittal, Quality::Full).draw;
    let fast = mpr.output(View::Sagittal, Quality::Reduced).draw;
    assert_eq!(
        (full.slab.samples, fast.size, fast.slab.samples),
        (Samples::Slices(65), [256; 2], Samples::Even(26))
    );
    // Tiny and empty views still give a plane.
    mpr.resize(View::Axial, [0, 1]);
    assert_eq!(mpr.output(View::Axial, Quality::Reduced).draw.size, [1, 1]);
}

/// The whole block is above what covers a fifth of the view, and moving, turning and zooming
/// keep to the middle of what is free. By hand: 200 pixels high, 160 of them free.
#[test]
fn the_volume_fits_above_what_covers_a_view() {
    let mut mpr = planes(block());
    for view in View::ALL {
        let before = mpr.output(view, Quality::Full);
        mpr.leave_free(view, 0.2);
        let after = mpr.output(view, Quality::Full);
        assert_eq!(before.size, after.size);
        let [w, h] = after.size.map(f64::from);
        assert!((mpr.middle(view)[1] - (0.8 * h - 1.0) / 2.0).abs() < 1e-9);
        let center = mpr.grid().center();
        let (c, r, _) = after.plane.patient_to_pixel(center);
        assert!((c - (w - 1.0) / 2.0).abs() < 1e-9 && (r - (0.8 * h - 1.0) / 2.0).abs() < 1e-9);
        let mut most = 0.0f64;
        for corner in mpr.grid().corners() {
            let (c, r, _) = after.plane.patient_to_pixel(corner);
            assert!((-0.5 - 1e-9..=w - 0.5 + 1e-9).contains(&c), "{view:?} {c}");
            assert!(
                (-0.5 - 1e-9..=0.8 * h - 0.5 + 1e-9).contains(&r),
                "{view:?} {r}"
            );
            most = most.max((r + 0.5) / (0.8 * h)).max((c + 0.5) / w);
        }
        assert!((most - 1.0).abs() < 1e-9, "as large as it can be: {most}");
        let anchor = mpr.middle(view);
        mpr.apply(Command::Zoom {
            view,
            factor: 2.0,
            anchor,
        });
        let (_, r, _) = mpr.plane(view).patient_to_pixel(center);
        assert!((r - anchor[1]).abs() < 1e-9);
        // It is no step of its own.
        assert!(mpr.undo() && !mpr.can_undo());
        mpr.leave_free(view, 0.0);
        assert_eq!(mpr.output(view, Quality::Full), before);
    }
}

/// By hand: after a quarter turn clockwise what was up is right, and what was right is down.
/// Position, normal and what lies in the middle stay, also of an oblique plane.
#[test]
fn a_view_turns_in_its_own_plane() {
    let mut mpr = planes(block());
    let view = View::Coronal;
    let before = mpr.output(view, Quality::Full);
    let others = view.others().map(|v| mpr.output(v, Quality::Full));
    let quarter = std::f64::consts::FRAC_PI_2;
    assert!(mpr.apply(Command::Turn {
        view,
        radians: quarter
    }));
    let after = mpr.output(view, Quality::Full);
    let l = |o: &viewer_mpr::ViewOutput| {
        let l = o.labels.clone();
        [l.left, l.right, l.top, l.bottom]
    };
    assert_eq!(l(&before), ["R", "L", "H", "F"]);
    assert_eq!(l(&after), ["F", "H", "R", "L"]);
    let middle = mpr.middle(view);
    let at = |o: &viewer_mpr::ViewOutput| pixel(&o.plane, middle[0], middle[1]);
    assert!(close(at(&before), at(&after)));
    assert!(close(before.plane.normal(), after.plane.normal()));
    assert_eq!(others, view.others().map(|v| mpr.output(v, Quality::Full)));
    assert!(mpr.is_linked());

    mpr.apply(Command::RotateLines {
        view: View::Axial,
        radians: 0.4,
        only: None,
    });
    let normals = View::ALL.map(|v| mpr.normal(v));
    for _ in 0..100 {
        mpr.apply(Command::Turn {
            view,
            radians: 0.31,
        });
    }
    for (v, normal) in View::ALL.into_iter().zip(normals) {
        assert!(close(mpr.normal(v), normal), "{v:?}");
    }
    assert!(!mpr.apply(Command::Turn {
        view,
        radians: f64::NAN
    }));
    mpr.apply(Command::Reset);
    assert!(close(mpr.plane(view).row_dir, before.plane.row_dir));
}

#[test]
fn zoom_keeps_the_anchor_and_pan_follows_the_mouse() {
    let mut mpr = planes(block());
    mpr.apply(Command::RotateLines {
        view: View::Axial,
        radians: 0.4,
        only: None,
    });
    let view = View::Coronal;
    let anchor = [170.0, 80.0];
    let point = pixel(&mpr.plane(view), anchor[0], anchor[1]);
    let spacing = mpr.plane(view).col_spacing;
    mpr.apply(Command::Zoom {
        view,
        factor: 2.5,
        anchor,
    });
    assert!(close(pixel(&mpr.plane(view), anchor[0], anchor[1]), point));
    assert!((mpr.plane(view).col_spacing - spacing / 2.5).abs() < 1e-12);
    assert_eq!((mpr.zoom(view), mpr.zoom(View::Axial)), (2.5, 1.0));

    mpr.apply(Command::Pan {
        view,
        by: [12.0, -7.0],
    });
    assert!(close(pixel(&mpr.plane(view), 182.0, 73.0), point));
    assert!(close(mpr.crosshair(), [0.0; 3]));
    // The volume stays in sight however far it is pulled.
    mpr.apply(Command::Pan {
        view,
        by: [1e9, 1e9],
    });
    let middle = pixel(&mpr.plane(view), 149.5, 99.5);
    let v = block().to_voxel(middle);
    let dims = [100.0, 80.0, 41.0];
    let inside = |i: usize| v[i] > -1e-5 && v[i] < dims[i] - 1.0 + 1e-5;
    assert!((0..3).all(inside), "{v:?}");
    for factor in [0.0, -1.0, f64::NAN] {
        assert!(!mpr.apply(Command::Zoom {
            view,
            factor,
            anchor
        }));
    }
}

#[test]
fn a_drag_is_one_step() {
    let mut mpr = planes(block());
    let start = mpr.output(View::Axial, Quality::Full);
    assert!(!mpr.undo() && !mpr.can_undo());
    mpr.begin_drag();
    for i in 1..=20 {
        mpr.apply(Command::MoveCrosshair {
            to: [f64::from(i), 0.0, 0.0],
        });
    }
    assert!(mpr.can_undo());
    mpr.end_drag();
    // A drag without a change is no step.
    mpr.begin_drag();
    mpr.end_drag();
    assert!(mpr.undo());
    assert_eq!(mpr.output(View::Axial, Quality::Full), start);
    assert!(!mpr.undo());
    assert!(mpr.redo());
    assert!(close(mpr.crosshair(), [20.0, 0.0, 0.0]));
    assert!(!mpr.redo());
    // A new change clears what could be redone.
    mpr.undo();
    mpr.apply(Command::Reset);
    assert!(
        mpr.can_redo(),
        "a reset that changes nothing keeps the redo steps"
    );
    mpr.apply(Command::MoveCrosshair {
        to: [0.0, 1.0, 0.0],
    });
    assert!(!mpr.can_redo());
}

fn random_command(random: &mut Random, alone: bool) -> Command {
    let view = View::ALL[random.index(3)];
    let mode = [SlabMode::Mean, SlabMode::Max, SlabMode::Min][random.index(3)];
    match random.index(if alone { 9 } else { 8 }) {
        0 => Command::MoveCrosshair {
            to: [0, 1, 2].map(|_| random.between(-60.0, 60.0)),
        },
        1 => Command::MoveInView {
            view,
            pixel: [random.between(-20.0, 320.0), random.between(-20.0, 320.0)],
        },
        2 => Command::Scroll {
            view,
            steps: random.between(-5.0, 5.0),
        },
        3 | 4 => Command::RotateLines {
            view,
            radians: random.between(-3.0, 3.0),
            only: None,
        },
        5 => Command::SetSlab {
            view: Some(view),
            thickness: random.between(0.0, 50.0),
            mode,
        },
        6 => Command::Zoom {
            view,
            factor: random.between(0.5, 2.0),
            anchor: [random.between(0.0, 200.0), random.between(0.0, 200.0)],
        },
        7 => Command::Pan {
            view,
            by: [random.between(-50.0, 50.0), random.between(-50.0, 50.0)],
        },
        _ => Command::RotateLines {
            view,
            radians: random.between(-3.0, 3.0),
            only: Some(View::ALL[random.index(3)]),
        },
    }
}

/// Each plane has perpendicular unit axes and goes through the crosshair.
fn check(mpr: &MprPlanes) {
    let center = mpr.crosshair();
    let voxel = mpr.grid().to_voxel(center);
    let dims = mpr.grid().dims();
    assert!((0..3).all(|i| voxel[i] > -1e-5 && voxel[i] < f64::from(dims[i]) - 1.0 + 1e-5));
    let normals = View::ALL.map(|view| {
        let p = mpr.plane(view);
        let (r, c) = (p.row_dir, p.col_dir);
        assert!((dot3(r, r) - 1.0).abs() < 1e-9 && (dot3(c, c) - 1.0).abs() < 1e-9);
        assert!(dot3(r, c).abs() < 1e-9);
        let n = [
            r[1] * c[2] - r[2] * c[1],
            r[2] * c[0] - r[0] * c[2],
            r[0] * c[1] - r[1] * c[0],
        ];
        let off: Vec3 = std::array::from_fn(|i| center[i] - p.origin[i]);
        assert!(
            dot3(off, n).abs() < 1e-9,
            "{view:?} misses by {}",
            dot3(off, n)
        );
        n
    });
    if mpr.is_linked() {
        for (a, b) in [(0, 1), (0, 2), (1, 2)] {
            assert!(dot3(normals[a], normals[b]).abs() < 1e-9);
        }
    }
}

#[test]
fn ten_thousand_random_commands_and_back() {
    for alone in [false, true] {
        let mut mpr = planes(block());
        let mut random = Random(if alone { 11 } else { 42 });
        let all = |mpr: &MprPlanes| View::ALL.map(|v| mpr.output(v, Quality::Full));
        let start = all(&mpr);
        let mut steps = 0;
        // Commands without an effect, such as moving on beyond the edge, do not count.
        while steps < 10_000 {
            steps += usize::from(mpr.apply(random_command(&mut random, alone)));
            check(&mpr);
        }
        assert_eq!(mpr.is_linked(), !alone);
        let end = all(&mpr);
        assert_ne!(start, end);
        let mut undone = 0;
        while mpr.undo() {
            undone += 1;
        }
        assert_eq!(undone, steps);
        // Equal in every bit, not nearly.
        assert_eq!(all(&mpr), start);
        while mpr.redo() {}
        assert_eq!(all(&mpr), end);
        assert!(mpr.apply(Command::Reset));
        assert_eq!(all(&mpr), start);
    }
}

#[test]
fn a_grid_must_span_space() {
    let good = plane([0.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [1.0; 2]);
    let step = [0.0, 0.0, 1.0];
    assert!(Grid::new([2, 2, 2], good, step).is_some());
    assert!(Grid::new([2, 0, 2], good, step).is_none());
    assert!(Grid::new([2, 2, 2], good, [1.0, 1.0, 0.0]).is_none());
    assert!(Grid::new([2, 2, 2], good, [f64::NAN; 3]).is_none());
    let mut bad = good;
    bad.col_spacing = -1.0;
    assert!(Grid::new([2, 2, 2], bad, step).is_none());
}
