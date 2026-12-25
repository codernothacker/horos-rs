//! Generated ROIs against bodies whose sections and volumes are known.

use std::f64::consts::PI;
use viewer_roi::{GENERATED, Mask, Point, Roi, Shape, Spacing, missing_rois, volume_over_series};
use viewer_types::PlaneGeometry;

const SIZE: [u32; 2] = [256, 256];
const SPACING: [f64; 2] = [0.5, 0.8];

fn plane(z: f64) -> PlaneGeometry {
    PlaneGeometry {
        origin: [0.0, 0.0, z],
        row_dir: [1.0, 0.0, 0.0],
        col_dir: [0.0, 1.0, 0.0],
        col_spacing: SPACING[0],
        row_spacing: SPACING[1],
    }
}

/// An ellipse as a polygon with so many corners, begun at an angle.
fn ellipse(c: [f64; 2], r: [f64; 2], corners: u32, start: f64) -> Roi {
    let point = |i: u32| {
        let a = start + 2.0 * PI * f64::from(i) / f64::from(corners);
        Point::new(c[0] + r[0] * a.cos(), c[1] + r[1] * a.sin())
    };
    let shape = Shape::ClosedPolygon((0..corners).map(point).collect());
    Roi {
        smooth: Some(false),
        name: "body".into(),
        ..Roi::new(shape)
    }
}

fn disc(c: [f64; 2], r: [f64; 2]) -> Roi {
    let center = Point::new(c[0], c[1]);
    let shape = Shape::Oval {
        center,
        rx: r[0],
        ry: r[1],
    };
    let mask = Mask::from_shape(&shape, SIZE[0], SIZE[1]).unwrap();
    Roi::new(Shape::Brush(mask))
}

/// The volume with ROIs on some slices, 2 mm apart, and with the missing ones.
fn volumes(slices: usize, given: &[(usize, Roi)]) -> (f64, f64, Vec<(usize, Roi)>) {
    let planes: Vec<_> = (0..slices).map(|i| plane(2.0 * i as f64)).collect();
    let at: Vec<f64> = planes.iter().map(|p| p.origin[2]).collect();
    let rois: Vec<_> = given.iter().map(|(i, r)| (*i, r)).collect();
    let made = missing_rois(&at, &rois, SIZE);
    let before = volume_over_series(&planes, &rois).unwrap();
    let all: Vec<_> = rois
        .iter()
        .copied()
        .chain(made.iter().map(|(i, r)| (*i, r)))
        .collect();
    let after = volume_over_series(&planes, &all).unwrap();
    assert!(after.missing.is_empty(), "{:?}", after.missing);
    (before.mm3, after.mm3, made)
}

fn near(a: f64, b: f64, part: f64) {
    assert!((a / b - 1.0).abs() < part, "{a} and not {b}");
}

const MM2: f64 = SPACING[0] * SPACING[1];

#[test]
fn a_cone_from_its_first_and_last_slice() {
    // 21 slices over 40 mm, the radius goes from 60 to 10 pixels.
    let radius = |i: usize| 60.0 - 2.5 * i as f64;
    let frustum = PI * MM2 * 40.0 * (3600.0 + 600.0 + 100.0) / 3.0;
    // Trapezoids over 20 steps are a little more than the body.
    let trapezoid: f64 = (0..20)
        .map(|i| 2.0 * PI * MM2 * (radius(i).powi(2) + radius(i + 1).powi(2)) / 2.0)
        .sum();
    near(trapezoid, frustum, 0.001);
    // The starts are at different angles, one runs the other way round, and the numbers of
    // corners differ: the outline must not twist.
    let mut last = ellipse([128.0, 100.0], [10.0, 10.0], 300, 2.3);
    if let Shape::ClosedPolygon(points) = &mut last.shape {
        points.reverse();
    }
    let given = [
        (0, ellipse([128.0, 100.0], [60.0, 60.0], 360, 0.0)),
        (20, last),
    ];
    let (before, after, made) = volumes(21, &given);
    // Without them the volume is that of a wedge, far too large.
    near(before, PI * MM2 * 40.0 * 3700.0 / 2.0, 0.001);
    near(after, trapezoid, 0.0005);
    assert_eq!(made.len(), 19);
    for (i, roi) in &made {
        let area = roi.area(Spacing::PIXELS).unwrap();
        near(area, PI * radius(*i).powi(2), 0.001);
        assert!(roi.is_generated() && roi.name == "body" && roi.comments == GENERATED);
        // Every point is on the circle.
        for p in roi.shape.handles() {
            let r = (p.x - 128.0).hypot(p.y - 100.0);
            assert!((r - radius(*i)).abs() < 0.02, "{r} on slice {i}");
        }
    }
}

#[test]
fn a_sphere_from_every_fourth_slice() {
    // Radius 40 mm, cut at -32, -24 .. 32 mm, and slices each 2 mm.
    let radius = |z: f64| (1600.0 - z * z).sqrt();
    let roi = |z: f64| {
        let r = radius(z);
        ellipse([128.0, 128.0], [r / SPACING[0], r / SPACING[1]], 400, 0.0)
    };
    let given: Vec<_> = (0..9)
        .map(|i| (4 * i, roi(8.0 * i as f64 - 32.0)))
        .collect();
    let (_, after, made) = volumes(33, &given);
    assert_eq!(made.len(), 24);
    // The radius goes in a straight line between the cuts, so this is a row of frustums, by
    // trapezoids of 2 mm each.
    let mut expected = 0.0;
    for i in 0..8 {
        let (a, b) = (
            radius(8.0 * f64::from(i) - 32.0),
            radius(8.0 * f64::from(i) - 24.0),
        );
        let at = |k: i32| PI * (a + (b - a) * f64::from(k) / 4.0).powi(2);
        expected += (0..4).map(|k| at(k) + at(k + 1)).sum::<f64>();
    }
    near(after, expected, 0.0005);
    // The sphere between -32 and 32 mm: PI (2 R^2 h - 2 h^3 / 3).
    let sphere = PI * (3200.0 * 32.0 - 2.0 * 32.0_f64.powi(3) / 3.0);
    near(after, sphere, 0.015);
    assert!(after < sphere, "chords lie inside");
}

#[test]
fn a_shifted_ellipse() {
    // An oblique cylinder: the section stays, its middle goes 70 columns and 40 rows.
    let area = PI * 30.0 * 18.0;
    let given = [
        (0, ellipse([60.0, 60.0], [30.0, 18.0], 200, 0.4)),
        (10, ellipse([130.0, 100.0], [30.0, 18.0], 200, 4.0)),
    ];
    let (_, after, made) = volumes(11, &given);
    near(after, area * MM2 * 20.0, 0.001);
    for (i, roi) in &made {
        let p = roi.shape.handles();
        let n = p.len() as f64;
        let x = p.iter().map(|p| p.x).sum::<f64>() / n;
        let y = p.iter().map(|p| p.y).sum::<f64>() / n;
        let t = *i as f64 / 10.0;
        assert!((x - 60.0 - 70.0 * t).abs() < 0.3 && (y - 60.0 - 40.0 * t).abs() < 0.3);
        near(roi.area(Spacing::PIXELS).unwrap(), area, 0.002);
    }
}

#[test]
fn corners_stay() {
    let square = |x: f64, a: f64| {
        let p = [(x, 10.0), (x + a, 10.0), (x + a, 10.0 + a), (x, 10.0 + a)];
        let points = p.iter().map(|(x, y)| Point::new(*x, *y)).collect();
        Roi {
            smooth: Some(false),
            ..Roi::new(Shape::ClosedPolygon(points))
        }
    };
    let (a, b) = (square(10.0, 20.0), square(50.0, 40.0));
    let made = missing_rois(&[0.0, 1.0, 2.0], &[(0, &a), (2, &b)], SIZE);
    near(made[0].1.area(Spacing::PIXELS).unwrap(), 900.0, 1e-3);
}

#[test]
fn ovals_and_rectangles_keep_their_kind() {
    let oval = |x: f64, rx: f64| {
        let center = Point::new(x, 50.0);
        Roi::new(Shape::Oval {
            center,
            rx,
            ry: 10.0,
        })
    };
    let made = missing_rois(
        &[0.0, 1.0, 4.0],
        &[(0, &oval(10.0, 4.0)), (2, &oval(50.0, 12.0))],
        SIZE,
    );
    let Shape::Oval { center, rx, ry } = &made[0].1.shape else {
        panic!("{:?}", made[0].1.shape);
    };
    // By the distance, not by the number of the slice.
    assert_eq!((center.x, *rx, *ry), (20.0, 6.0, 10.0));
    let rect = |a: [f64; 2], b: [f64; 2]| {
        let [a, b] = [a, b].map(|p| Point::new(p[0], p[1]));
        Roi::new(Shape::Rect { a, b })
    };
    // Drawn from opposite corners.
    let (a, b) = (
        rect([0.0, 0.0], [10.0, 10.0]),
        rect([30.0, 40.0], [10.0, 20.0]),
    );
    let made = missing_rois(&[0.0, 1.0, 2.0], &[(0, &a), (2, &b)], SIZE);
    let expected = Shape::Rect {
        a: Point::new(5.0, 10.0),
        b: Point::new(20.0, 25.0),
    };
    assert_eq!(made[0].1.shape, expected);
}

#[test]
fn brushes_as_a_cone_that_leans() {
    let given = [
        (0, disc([60.0, 60.0], [40.0, 40.0])),
        (10, disc([120.0, 90.0], [20.0, 20.0])),
    ];
    let (_, after, made) = volumes(11, &given);
    let at = |i: i32| PI * (40.0 - 2.0 * f64::from(i)).powi(2) * MM2;
    let expected: f64 = (0..10).map(|i| at(i) + at(i + 1)).sum();
    near(after, expected, 0.01);
    assert!(made.iter().all(|(_, r)| matches!(r.shape, Shape::Brush(_))));
    let Shape::Brush(mask) = &made[4].1.shape else {
        panic!()
    };
    assert!(mask.contains(90, 75) && mask.contains(90 + 29, 75) && !mask.contains(90 + 31, 75));
}

#[test]
fn a_brush_with_a_hole_keeps_it() {
    let ring = |inner: f64| {
        let within = |r: f64, x: u32, y: u32| (f64::from(x) - 50.0).hypot(f64::from(y) - 50.0) <= r;
        let on = |i: u32| {
            let (x, y) = (i % 101, i / 101);
            u8::from(within(40.0, x, y) && !within(inner, x, y))
        };
        let mask = Mask::new(0, 0, 101, 101, (0..101 * 101).map(on).collect()).unwrap();
        Roi::new(Shape::Brush(mask))
    };
    let made = missing_rois(
        &[0.0, 1.0, 2.0],
        &[(0, &ring(10.0)), (2, &ring(20.0))],
        SIZE,
    );
    let expected = PI * (1600.0 - 225.0);
    near(made[0].1.area(Spacing::PIXELS).unwrap(), expected, 0.01);
    let Shape::Brush(mask) = &made[0].1.shape else {
        panic!()
    };
    assert!(!mask.contains(50, 64) && mask.contains(50, 67));
}

#[test]
fn several_rois_on_a_slice() {
    let one = |x: f64| ellipse([x, 60.0], [10.0, 10.0], 60, 0.0);
    // The same two structures in another order.
    let rois = [
        (0, one(30.0)),
        (0, one(100.0)),
        (2, one(104.0)),
        (2, one(34.0)),
    ];
    let rois: Vec<_> = rois.iter().map(|(i, r)| (*i, r)).collect();
    let made = missing_rois(&[0.0, 1.0, 2.0], &rois, SIZE);
    let x = |r: &Roi| {
        let p = r.shape.handles();
        p.iter().map(|p| p.x).sum::<f64>() / p.len() as f64
    };
    assert_eq!(made.len(), 2);
    assert!((x(&made[0].1) - 32.0).abs() < 0.1 && (x(&made[1].1) - 102.0).abs() < 0.1);
    // One divides into two: as one brush.
    let rois = [(0, one(65.0)), (2, one(80.0)), (2, one(50.0))];
    let rois: Vec<_> = rois.iter().map(|(i, r)| (*i, r)).collect();
    let made = missing_rois(&[0.0, 1.0, 2.0], &rois, SIZE);
    assert_eq!(made.len(), 1);
    assert!(matches!(made[0].1.shape, Shape::Brush(_)));
}

#[test]
fn only_where_something_is_missing() {
    let a = ellipse([60.0, 60.0], [10.0, 10.0], 60, 0.0);
    let line = Roi::new(Shape::Length {
        a: Point::new(0.0, 0.0),
        b: Point::new(9.0, 0.0),
    });
    let slices = |rois: &[(usize, &Roi)], at: &[f64]| -> Vec<usize> {
        missing_rois(at, rois, SIZE).iter().map(|m| m.0).collect()
    };
    // Slices in reverse, and nothing before the first or after the last.
    assert_eq!(
        slices(&[(1, &a), (4, &a)], &[5.0, 4.0, 3.0, 2.0, 1.0, 0.0]),
        [3, 2]
    );
    assert!(slices(&[(1, &a), (2, &a)], &[0.0, 1.0, 2.0]).is_empty());
    assert!(slices(&[(1, &a)], &[0.0, 1.0, 2.0]).is_empty());
    assert!(slices(&[(0, &line), (2, &line)], &[0.0, 1.0, 2.0]).is_empty());
    // Two images at each position, as with two phases.
    assert_eq!(
        slices(&[(0, &a), (5, &a)], &[0.0, 0.0, 1.0, 1.0, 2.0, 2.0]),
        [2]
    );
}
