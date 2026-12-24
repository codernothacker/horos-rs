//! Smooth outlines, spacing, ultrasound regions, volumes over a series, statistics.

#[path = "common/horos_rule.rs"]
mod horos_rule;

use std::f64::consts::{PI, TAU};
use viewer_dicom_core::{PixelSpacing, SpacingSource, UsBounds, UsRegion, UsSpatialFormat, UsUnit};
use viewer_roi::*;
use viewer_types::{Frame, Pixels, PlaneGeometry};

fn p(x: f64, y: f64) -> Point {
    Point::new(x, y)
}

fn close(a: f64, b: f64) {
    assert!((a - b).abs() <= 1e-9 * b.abs().max(1.0), "{a} != {b}");
}

fn roi(shape: Shape, smooth: Option<bool>) -> Roi {
    Roi {
        smooth,
        ..Roi::new(shape)
    }
}

fn frame(width: u32, height: u32, pixels: Pixels) -> Frame {
    Frame {
        width,
        height,
        pixels,
        inverted: false,
        geometry: None,
        pixel_spacing: None,
        default_window: None,
        voi_function: Default::default(),
        voi_lut: None,
    }
}

fn gray(width: u32, height: u32, f: impl Fn(u32, u32) -> f32) -> Frame {
    let pixels: Vec<f32> = (0..width * height)
        .map(|i| f(i % width, i / width))
        .collect();
    frame(width, height, Pixels::Gray(pixels.into()))
}

fn ring(n: u32, r: f64) -> Vec<Point> {
    (0..n)
        .map(|i| (f64::from(i) * TAU / f64::from(n)).sin_cos())
        .map(|(s, c)| p(60.0 + r * c, 60.0 + r * s))
        .collect()
}

fn distance_to(shape: &Shape, q: Point) -> f64 {
    let distance = |[a, b]: [Point; 2]| {
        let (dx, dy) = (b.x - a.x, b.y - a.y);
        let t = ((q.x - a.x) * dx + (q.y - a.y) * dy) / (dx * dx + dy * dy);
        let t = t.clamp(0.0, 1.0);
        (a.x + t * dx - q.x).hypot(a.y + t * dy - q.y)
    };
    let all = shape.segments().into_iter().map(distance);
    all.fold(f64::INFINITY, f64::min)
}

#[test]
fn circle_from_few_points() {
    let r = 40.0;
    // Relative error of area and perimeter of the exact spline for each number of points,
    // from a dense linear system and 100 000 steps for each piece in numpy. A polygon
    // through the same points misses 10, 2.6 and 0.6 % of the area.
    for (n, area, around) in [
        (8, -2.868e-6, 2.436e-5),
        (16, 1.5631e-4, 8.538e-5),
        (32, 2.616e-5, 1.423e-5),
    ] {
        for shape in [Shape::ClosedPolygon(ring(n, r)), Shape::Pencil(ring(n, r))] {
            let smooth = roi(shape, Some(true));
            let a = smooth.area(Spacing::PIXELS).unwrap() / (PI * r * r) - 1.0;
            let l = smooth.perimeter(Spacing::PIXELS).unwrap() / (TAU * r) - 1.0;
            // The pieces are inside, by up to the tolerance.
            let most = 2.0 * CURVE_TOLERANCE / r;
            assert!((area - most..area + 1e-8).contains(&a), "{n}: {a}");
            assert!((around - most..around + 1e-8).contains(&l), "{n}: {l}");
        }
    }
    // An arc, open: 3/4 of the circle.
    let arc = roi(Shape::OpenPolygon(ring(32, r)[..25].to_vec()), Some(true));
    let length = arc.length(Spacing::PIXELS).unwrap() / (0.75 * TAU * r) - 1.0;
    assert!(length.abs() < 1e-3, "{length}");
}

/// Three points at a right angle, 100 pixels apart. The system for half the second
/// derivatives of x (in units of the distance), with the added points (1, 0) on both
/// sides, is 4a + b = 6, a + 4b + c = -3, b + 4c = 0, so a, b, c = 51/28, -36/28,
/// 9/28. For y it is the same backwards with the other sign. Halfway between two
/// points the curve is their middle minus an eighth of the sum of their values.
#[test]
fn small_spline_by_hand() {
    let points = vec![p(0.0, 0.0), p(100.0, 0.0), p(100.0, 100.0)];
    let curve = roi(Shape::OpenPolygon(points.clone()), Some(true));
    let outline = curve.outline();
    let d = 100.0 / 224.0;
    for q in [
        p(50.0 - 15.0 * d, -27.0 * d),
        p(100.0 + 27.0 * d, 50.0 + 15.0 * d),
    ] {
        assert!(distance_to(&outline, q) <= CURVE_TOLERANCE, "{q:?}");
    }
    // Control points are on the outline, and it ends at the last one.
    let Shape::OpenPolygon(all) = &*outline else {
        panic!("the kind changed")
    };
    assert_eq!((all.first(), all.last()), (points.first(), points.last()));
    assert!(points.iter().all(|q| all.contains(q)));
    // Handles do not change.
    assert_eq!(curve.shape.handles(), points);
}

/// Against the second implementation, made for the comparison with Horos.
#[test]
fn closed_spline_equals_the_other_implementation() {
    let points = [
        [38.0, 19.0],
        [89.5, 28.0],
        [102.0, 57.5],
        [64.0, 76.0],
        [32.0, 52.0],
    ];
    let shape = Shape::ClosedPolygon(points.iter().map(|q| p(q[0], q[1])).collect());
    let ours = roi(shape, Some(true));
    let other = horos_rule::smooth_closed(&points, [false; 2]);
    let outline = ours.outline();
    for q in &other {
        assert!(distance_to(&outline, p(q[0], q[1])) <= 1.01 * CURVE_TOLERANCE);
    }
    let other = Shape::ClosedPolygon(other.iter().map(|q| p(q[0], q[1])).collect());
    let (a, b) = (
        ours.area(Spacing::PIXELS).unwrap(),
        area(&other, Spacing::PIXELS).unwrap(),
    );
    assert!((a / b - 1.0).abs() < 1e-4, "{a} {b}");
}

/// Length of an open spline in pixels, from `steps` points per pixel of the parameter. The
/// equations are solved by repeated sweeps, not as in `src/spline.rs`. Only with `to_end` the
/// last point is reached.
fn open_length(points: &[[f64; 2]], steps: f64, to_end: bool) -> f64 {
    let n = points.len();
    let mut q = vec![points[n - 2]];
    q.extend_from_slice(points);
    q.push(points[1]);
    let gap = |w: &[[f64; 2]]| (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1]);
    let h: Vec<f64> = q.windows(2).map(gap).collect();
    let mut second = vec![[0.0; 2]; n + 2];
    for _ in 0..200 {
        for i in 1..=n {
            for k in 0..2 {
                let bend = (q[i + 1][k] - q[i][k]) / h[i] - (q[i][k] - q[i - 1][k]) / h[i - 1];
                let sides = h[i - 1] * second[i - 1][k] + h[i] * second[i + 1][k];
                second[i][k] = (6.0 * bend - sides) / (2.0 * (h[i - 1] + h[i]));
            }
        }
    }
    let mut out = Vec::new();
    for i in 1..n {
        for step in 0..=(h[i] * steps).floor() as u64 {
            let (b, h) = (step as f64 / steps, h[i]);
            let a = h - b;
            out.push([0, 1].map(|k| {
                let (m, n) = (second[i][k], second[i + 1][k]);
                (m * a.powi(3) + n * b.powi(3)) / (6.0 * h)
                    + (q[i][k] / h - m * h / 6.0) * a
                    + (q[i + 1][k] / h - n * h / 6.0) * b
            }));
        }
    }
    if to_end {
        out.push(points[n - 1]);
    }
    out.windows(2).map(gap).sum()
}

/// Horos samples an open curve every fifth of a pixel and stops before the last point, so its
/// length is up to a fifth of a pixel too small. Ours is that of the whole curve.
#[test]
fn an_open_spline_is_measured_to_its_last_point() {
    let points = [[70.0, 20.0], [85.0, 30.0], [80.0, 45.0], [100.0, 52.0]];
    let shape = Shape::OpenPolygon(points.iter().map(|q| p(q[0], q[1])).collect());
    let ours = roi(shape, Some(true)).length(Spacing::PIXELS).unwrap();
    let exact = open_length(&points, 2000.0, true);
    assert!((ours - exact).abs() < 2e-4, "{ours} {exact}");
    // What Horos does, without and with the piece that it leaves out.
    let short = open_length(&points, 5.0, false);
    assert!((0.1..0.2).contains(&(exact - short)), "{short} {exact}");
    let mended = open_length(&points, 5.0, true);
    assert!((mended - exact).abs() < 2e-3, "{mended} {exact}");
}

#[test]
fn where_the_outline_stays_straight() {
    let square = vec![p(0.0, 0.0), p(10.0, 0.0), p(10.0, 10.0), p(0.0, 10.0)];
    let same = |points: Vec<Point>, smooth| {
        [
            Shape::ClosedPolygon(points.clone()),
            Shape::OpenPolygon(points.clone()),
            Shape::Pencil(points),
        ]
        .into_iter()
        .all(|s| *roi(s.clone(), smooth).outline() == s)
    };
    assert!(same(square.clone(), Some(false)));
    assert!(!same(square.clone(), Some(true)));
    // Unknown is taken as smooth, and reported.
    assert!(!same(square.clone(), None));
    let unknown = roi(Shape::Pencil(square.clone()), None);
    assert!(unknown.smoothing_unknown());
    assert!(!roi(Shape::Pencil(square.clone()), Some(true)).smoothing_unknown());
    assert!(!roi(Shape::Point(p(0.0, 0.0)), None).smoothing_unknown());

    // Coincident neighbours, too few points, values that cannot be used.
    let mut twice = square.clone();
    twice.insert(1, square[0]);
    assert!(same(twice, Some(true)));
    assert!(same(square[..2].to_vec(), Some(true)));
    assert!(same(vec![], Some(true)));
    let mut huge = square.clone();
    huge[2] = p(1e300, -1e300);
    huge[3] = p(-1e308, 1e308);
    let _ = roi(Shape::ClosedPolygon(huge), Some(true)).perimeter(Spacing::PIXELS);
    let nan = roi(
        Shape::ClosedPolygon(vec![p(0.0, 0.0), p(f64::NAN, 1.0), p(5.0, 5.0)]),
        Some(true),
    );
    assert_eq!(nan.outline().segments().len(), 3);
    // Coordinates far outside any image do not use unlimited memory.
    let far = (0..1000).map(|i| p(f64::from(i % 2) * 1e12, f64::from(i) * 1e9));
    let far = roi(Shape::OpenPolygon(far.collect()), Some(true));
    assert!(far.outline().segments().len() < 1 << 21);

    // Points on one line stay on it, and the length is the distance.
    let line = [0.0, 1.0, 10.0, 90.0].map(|x| p(3.0 * x, 4.0 * x)).to_vec();
    let line = roi(Shape::OpenPolygon(line), Some(true));
    close(line.length(Spacing::PIXELS).unwrap(), 450.0);
    assert!(line.area(Spacing::PIXELS).unwrap() < 1e-6);
    let flat = roi(
        Shape::ClosedPolygon(vec![p(0.0, 0.0), p(5.0, 0.0), p(9.0, 0.0)]),
        Some(true),
    );
    assert!(flat.area(Spacing::PIXELS).unwrap() < 1e-9);
}

#[test]
fn everything_uses_one_outline() {
    let points = vec![p(20.0, 20.0), p(80.0, 25.0), p(60.0, 90.0)];
    let smooth = roi(Shape::ClosedPolygon(points.clone()), Some(true));
    let straight = roi(Shape::ClosedPolygon(points.clone()), Some(false));
    // Half a pixel above the top side is outside the triangle and inside the curve.
    let bulge = p(50.0, 21.0);
    assert!(smooth.contains(bulge) && !straight.contains(bulge));

    let mask = smooth.mask(128, 128).unwrap();
    let image = gray(128, 128, |c, r| (c + r) as f32);
    let stats = smooth.statistics(&image, Channel::Value).unwrap();
    assert_eq!(stats.count, mask.count());
    for (c, r) in (0..128).flat_map(|c| (0..128).map(move |r| (c, r))) {
        assert_eq!(mask.contains(c, r), smooth.contains(p(c as f64, r as f64)));
    }
    let area = smooth.area(Spacing::PIXELS).unwrap();
    assert!((stats.count as f64 / area - 1.0).abs() < 0.01);
    assert!(area > 1.2 * straight.area(Spacing::PIXELS).unwrap());

    let params = HitParams {
        scale_x: 1.0,
        scale_y: 1.0,
        radius: 2.0,
    };
    assert_eq!(smooth.hit_test(points[1], params), Some(Hit::Handle(1)));
    // The top of the curve is an edge, and the straight side is now inside.
    let top = smooth.outline().segments();
    let top = top.iter().map(|s| s[0]).find(|q| q.x > 50.0).unwrap();
    assert_eq!(smooth.hit_test(top, params), Some(Hit::Edge(0)));
    assert_eq!(straight.hit_test(top, params), None);
    assert_eq!(smooth.hit_test(p(50.0, 40.0), params), Some(Hit::Inside));
    // The last edge returns to the first point; a point added there goes last.
    let left = smooth.outline().segments().last().unwrap()[0];
    let left = p(left.x - 1.0, left.y + 3.0);
    assert_eq!(smooth.hit_test(left, params), Some(Hit::Edge(2)));
    let added = smooth.shape.with_point_inserted(2, left).unwrap();
    assert_eq!(added.handles().last(), Some(&left));
}

#[test]
fn length_across_slices() {
    let spacing = Spacing::millimetres(0.5, 0.5).unwrap();
    let points = vec![p(0.0, 0.0), p(40.0, 30.0), p(80.0, 0.0), p(120.0, 30.0)];
    let curve = roi(Shape::OpenPolygon(points), Some(true));
    let flat = curve.length(spacing).unwrap();
    close(curve.length_3d_mm(&[7.0; 4], spacing).unwrap(), flat);
    // Straight line in 3D: 3-4-5 with the length along the image.
    let line = roi(
        Shape::OpenPolygon(vec![p(0.0, 0.0), p(20.0, 0.0), p(80.0, 0.0)]),
        Some(true),
    );
    close(line.length_3d_mm(&[0.0, 7.5, 30.0], spacing).unwrap(), 50.0);
    assert_eq!(line.length_3d_mm(&[0.0], spacing), None);
    assert_eq!(line.length_3d_mm(&[0.0; 3], Spacing::PIXELS), None);
}

/// Pixel counts that the unmodified `ras_FillPolygon` of Horos printed, as in
/// `difference_from_horos_fill`: the imitation used for the comparison gives the same.
#[test]
fn imitated_horos_rule() {
    let circle = |r| horos_rule::oval([30.5, 30.5], [r, r]);
    let table = [
        (
            vec![[10.0, 20.0], [10.0, 25.0], [20.0, 25.0], [20.0, 20.0]],
            66,
        ),
        (vec![[10.0, 10.0], [30.0, 10.0], [10.0, 30.0]], 231),
        (circle(2.0), 19),
        (circle(5.0), 95),
        (circle(10.0), 343),
        (circle(20.0), 1313),
    ];
    let image = vec![1.0; 64 * 64];
    for (outline, count) in table {
        let runs = horos_rule::runs(&outline, 64, 64).unwrap();
        assert_eq!(horos_rule::statistics(&runs, &image, 64).0, count);
    }
}

#[test]
fn spacing_says_where_it_comes_from() {
    let mut image = gray(1, 1, |_, _| 0.0);
    let of = Spacing::of_frame(&image);
    assert_eq!((of, of.unit()), (Spacing::PIXELS, LengthUnit::Pixel));
    assert_eq!(of.origin(), SpacingOrigin::None);

    let ten = Shape::Length {
        a: p(0.0, 0.0),
        b: p(0.0, 10.0),
    };
    image.pixel_spacing = Some([0.5, 2.0]);
    let of = Spacing::of_frame(&image);
    close(length(&ten, of).unwrap(), 20.0);
    assert_eq!(of.origin(), SpacingOrigin::Frame);
    assert!(of.may_be_magnified());

    image.geometry = Some(plane(0.0));
    let of = Spacing::of_frame(&image);
    close(length(&ten, of).unwrap(), 10.0);
    assert_eq!(
        (of.origin(), of.may_be_magnified()),
        (SpacingOrigin::Plane, false)
    );

    // An unusable value falls through to the next source.
    image.geometry.as_mut().unwrap().row_spacing = 0.0;
    assert_eq!(Spacing::of_frame(&image).origin(), SpacingOrigin::Frame);
    image.pixel_spacing = Some([f64::NAN, 1.0]);
    assert_eq!(Spacing::of_frame(&image), Spacing::PIXELS);

    for (source, origin, magnified) in [
        (
            SpacingSource::PixelSpacing,
            SpacingOrigin::PixelSpacing,
            false,
        ),
        (
            SpacingSource::ImagerPixelSpacing,
            SpacingOrigin::Detector,
            true,
        ),
    ] {
        let header = PixelSpacing {
            row: 2.0,
            column: 0.5,
            source,
        };
        let of = Spacing::of_header(&header).unwrap();
        close(length(&ten, of).unwrap(), 20.0);
        assert_eq!((of.origin(), of.may_be_magnified()), (origin, magnified));
    }
}

/// A 2D region with these pixels (first and last) and cm per pixel.
fn region(x: [u32; 2], y: [u32; 2], cm: f64, low: bool) -> UsRegion {
    UsRegion {
        bounds: Some(UsBounds {
            min_column: x[0],
            min_row: y[0],
            max_column: x[1],
            max_row: y[1],
        }),
        spatial_format: UsSpatialFormat::TwoD,
        data_type: Some(1),
        flags: Some(low.into()),
        units: [UsUnit::Centimetre; 2],
        deltas: [Some(cm), Some(-cm)],
        reference_pixel: None,
        reference_values: [None; 2],
    }
}

#[test]
fn ultrasound_regions() {
    let line = |a: Point, b: Point| roi(Shape::Length { a, b }, None);
    // Side by side with different scales, and a trace below.
    let mut trace = region([0, 199], [100, 149], 0.1, false);
    trace.spatial_format = UsSpatialFormat::Spectral;
    let regions = [
        region([0, 99], [0, 99], 0.01, false),
        region([100, 199], [0, 99], 0.03, false),
        trace,
    ];
    let mm = |r: &Roi| r.us_spacing(&regions).map(|s| r.length(s).unwrap());
    let left = line(p(10.0, 10.0), p(40.0, 50.0));
    close(mm(&left).unwrap(), 5.0);
    let right = line(p(110.0, 10.0), p(140.0, 50.0));
    close(mm(&right).unwrap(), 15.0);
    let spacing = left.us_spacing(&regions).unwrap();
    assert_eq!(spacing.origin(), SpacingOrigin::Ultrasound);
    use UsSpacingError::*;
    assert_eq!(
        mm(&line(p(10.0, 10.0), p(110.0, 10.0))),
        Err(SeveralRegions)
    );
    assert_eq!(
        mm(&line(p(10.0, 110.0), p(20.0, 110.0))),
        Err(NotCalibrated)
    );
    assert_eq!(
        mm(&line(p(10.0, 200.0), p(20.0, 10.0))),
        Err(OutsideRegions)
    );
    assert_eq!(
        mm(&line(p(f64::NAN, 0.0), p(1.0, 1.0))),
        Err(OutsideRegions)
    );
    assert_eq!(left.us_spacing(&[]), Err(OutsideRegions));
    // To the last pixel's edge, and past it.
    assert!(mm(&line(p(-0.5, 0.0), p(99.5, 99.5))).is_ok());
    assert_eq!(mm(&line(p(0.0, 0.0), p(99.6, 0.0))), Err(SeveralRegions));

    // A smooth outline can leave a region that holds all its control points.
    let points = vec![p(2.0, 2.0), p(97.0, 2.0), p(97.0, 97.0), p(2.0, 97.0)];
    let polygon = |smooth| roi(Shape::ClosedPolygon(points.clone()), Some(smooth));
    assert!(polygon(false).us_spacing(&regions).is_ok());
    assert_eq!(polygon(true).us_spacing(&regions), Err(SeveralRegions));

    // Another region inside this one: passed by, crossed, and enclosed.
    for (inner, error) in [
        (region([40, 59], [40, 59], 0.02, false), AmbiguousScale),
        (region([40, 59], [40, 59], 0.01, false), SeveralRegions),
    ] {
        let mut outer = region([0, 99], [0, 99], 0.01, error == SeveralRegions);
        // Same priority, or the inner one is drawn on top.
        let get = |r: &Roi, outer: &UsRegion| r.us_spacing(&[outer.clone(), inner.clone()]);
        assert!(get(&line(p(0.0, 20.0), p(99.0, 20.0)), &outer).is_ok());
        let across = line(p(0.0, 50.0), p(99.0, 50.0));
        assert_eq!(get(&across, &outer), Err(error));
        assert_eq!(get(&polygon(false), &outer), Err(error));
        let open = roi(Shape::OpenPolygon(points.clone()), Some(false));
        assert_eq!(get(&open, &outer), Err(error));
        let brush = roi(Shape::Brush(polygon(false).mask(100, 100).unwrap()), None);
        assert_eq!(get(&brush, &outer), Err(error));
        // With no scale of its own and the same rank it changes nothing.
        outer.flags = None;
        let mut graphics = inner.clone();
        graphics.spatial_format = UsSpatialFormat::Graphics;
        assert!(across.us_spacing(&[outer, graphics]).is_ok());
    }
    let brush = roi(Shape::Brush(Mask::empty()), None);
    assert_eq!(brush.us_spacing(&regions), Err(NoOutline));
    assert!(
        roi(Shape::Point(p(3.0, 3.0)), None)
            .us_spacing(&regions)
            .is_ok()
    );
}

fn plane(z: f64) -> PlaneGeometry {
    PlaneGeometry {
        origin: [-50.0, 7.0 * z, z],
        row_dir: [1.0, 0.0, 0.0],
        col_dir: [0.0, 1.0, 0.0],
        col_spacing: 0.5,
        row_spacing: 1.0,
    }
}

#[test]
fn volume_of_a_series() {
    let rect = |x: f64, y: f64| {
        roi(
            Shape::Rect {
                a: p(x, y),
                b: p(x + 10.0, y + 10.0),
            },
            None,
        )
    }; // 50 mm2
    // Uneven spacing, sheared as with gantry tilt, and two images at 3 mm.
    let series: Vec<_> = [0.0, 1.0, 3.0, 3.0, 7.0, 8.0].map(plane).to_vec();
    let (a, b, touching) = (rect(5.0, 5.0), rect(40.0, 5.0), rect(15.0, 5.0));
    let v = volume_over_series(&series, &[(4, &a), (0, &a), (0, &b), (0, &touching)]).unwrap();
    close(v.mm3, 7.0 * (150.0 + 50.0) / 2.0);
    assert_eq!((v.slices, v.rois, v.max_gap_mm), (2, 4, 7.0));
    assert_eq!(v.missing, [1, 2]); // the two images at 3 mm are one slice
    let v = volume_over_series(&series, &[(2, &a), (0, &a), (1, &a), (4, &a)]).unwrap();
    assert_eq!(v.missing, []);
    close(v.mm3, 350.0);
    // Negative positions, and a localizer in the series.
    let mut other: Vec<_> = [-3.0, -2.0, -1.0].map(plane).to_vec();
    let mut localizer = plane(-1.5);
    localizer.col_dir = [0.0, 0.0, 1.0];
    other.push(localizer);
    let v = volume_over_series(&other, &[(0, &a), (2, &a)]).unwrap();
    assert_eq!(v.missing, [1]);

    let error = |rois: &[(usize, &Roi)]| volume_over_series(&series, rois).unwrap_err();
    let inside = roi(
        Shape::Oval {
            center: p(12.0, 12.0),
            rx: 4.0,
            ry: 4.0,
        },
        None,
    );
    let overlapping = VolumeError::Overlap { slice: 1 };
    assert_eq!(error(&[(0, &a), (1, &a), (1, &inside)]), overlapping);
    // Outside the image too, and for brushes.
    let (c, d) = (rect(-500.0, -500.0), rect(-495.0, -495.0));
    assert_eq!(error(&[(0, &a), (1, &c), (1, &d)]), overlapping);
    let brush = Mask::new(10, 10, 1, 1, vec![1]).unwrap();
    let brush = roi(Shape::Brush(brush), None);
    assert_eq!(error(&[(0, &a), (1, &a), (1, &brush)]), overlapping);
    assert_eq!(error(&[]), VolumeError::TooFewSlices);
    assert_eq!(error(&[(0, &a), (0, &b)]), VolumeError::TooFewSlices);
    assert_eq!(error(&[(2, &a), (3, &a)]), VolumeError::SameSlice);
    assert_eq!(error(&[(0, &a), (6, &a)]), VolumeError::NoSuchSlice);
    let point = roi(Shape::Point(p(1.0, 1.0)), None);
    assert_eq!(error(&[(0, &a), (1, &point)]), VolumeError::NoArea);
    let huge = roi(
        Shape::Rect {
            a: p(-1e6, -1e6),
            b: p(1e6, 1e6),
        },
        None,
    );
    assert_eq!(
        error(&[(0, &a), (1, &a), (1, &huge)]),
        VolumeError::TooLarge
    );
    let result = volume_over_series(&other, &[(0, &a), (3, &a)]);
    assert_eq!(result, Err(VolumeError::SlicesNotParallel));
}

/// The whole of a frame.
fn all() -> Shape {
    Shape::Rect {
        a: p(-0.5, -0.5),
        b: p(9999.5, 9999.5),
    }
}

#[test]
fn moments_and_median() {
    let of = |values: &[f32]| {
        let image = frame(values.len() as u32, 1, Pixels::Gray(values.into()));
        statistics(&all(), &image, Channel::Value).unwrap()
    };
    // m2 = 3/16, m3 = 3/32, m4 = 21/256.
    let s = of(&[0.0, 0.0, 1.0, 0.0]);
    close(s.skewness.unwrap(), 2.0 / 3f64.sqrt());
    close(s.kurtosis.unwrap(), 7.0 / 3.0 - 3.0);
    assert_eq!((s.median, s.count), (0.0, 4));
    // Ten equal steps, far from zero: symmetric, known kurtosis.
    let steps: Vec<f32> = (0..10).map(|i| 1e6 - i as f32).collect();
    let s = of(&steps);
    assert!(s.skewness.unwrap().abs() < 1e-9);
    close(s.kurtosis.unwrap(), -6.0 * 101.0 / (5.0 * 99.0));
    assert_eq!(s.median, 1e6 - 4.5);
    let s = of(&[3.0; 5]);
    assert_eq!((s.median, s.sd), (3.0, Some(0.0)));
    assert_eq!((s.skewness, s.kurtosis), (None, None));
    assert_eq!(of(&[-7.5]).median, -7.5);

    // Against sorting, with signs, repeats, tiny and large values, and gaps.
    let mut x = 1u32;
    for n in [2, 3, 1000, 1001] {
        let values: Vec<f32> = (0..n)
            .map(|_| {
                x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let v = (x >> 16) as f32 - 32768.0;
                match x >> 8 & 7 {
                    0 => v * 1e30,
                    1 => v * 1e-42,
                    2 => f32::NAN,
                    3 => -0.0,
                    _ => v,
                }
            })
            .collect();
        let mut sorted: Vec<f64> = values.iter().map(|v| f64::from(*v)).collect();
        sorted.retain(|v| v.is_finite());
        sorted.sort_by(f64::total_cmp);
        let k = sorted.len();
        let s = of(&values);
        assert_eq!(s.count, k);
        assert_eq!(s.median, (sorted[(k - 1) / 2] + sorted[k / 2]) / 2.0);
    }
}

#[test]
fn colour_channels() {
    let pixels = vec![10, 20, 60, 255, 40, 50, 0, 0];
    let image = frame(2, 1, Pixels::Rgba8(pixels.into()));
    let mean = |c| statistics(&all(), &image, c).unwrap().mean;
    assert_eq!(mean(Channel::Value), 30.0);
    assert_eq!(mean(Channel::Red), 25.0);
    assert_eq!(mean(Channel::Green), 35.0);
    assert_eq!(mean(Channel::Blue), 30.0);
    let s = statistics(&all(), &image, Channel::Blue).unwrap();
    assert_eq!((s.min, s.max, s.median), (0.0, 60.0, 30.0));
    let grey = gray(1, 1, |_, _| 0.0);
    let red = statistics(&all(), &grey, Channel::Red);
    assert_eq!(red, Err(StatsError::NoChannel));
}

#[test]
fn histograms() {
    let image = gray(10, 1, |c, _| c as f32); // 0 to 9
    let of = |bins, range| {
        let spec = HistogramSpec { bins, range };
        histogram(&all(), &image, Channel::Value, spec)
    };
    let h = of(3, None).unwrap();
    // Edges 0, 3, 6, 9; the last bin includes 9.
    assert_eq!((h.first, h.width), (0.0, 3.0));
    assert_eq!((h.counts, h.below, h.above), (vec![3, 3, 4], 0, 0));
    let h = of(2, Some([2.0, 6.0])).unwrap();
    assert_eq!((h.counts, h.below, h.above), (vec![2, 3], 2, 3));
    let h = of(4, Some([5.0, 5.0])).unwrap();
    assert_eq!((h.counts, h.below, h.above), (vec![1, 0, 0, 0], 5, 4));
    for (bins, range) in [
        (0, None),
        (usize::MAX, None),
        (2, Some([1.0, 0.0])),
        (2, Some([f64::NAN, 1.0])),
        (2, Some([0.0, f64::INFINITY])),
    ] {
        assert_eq!(of(bins, range), Err(StatsError::BadHistogram));
    }
    let spec = HistogramSpec {
        bins: 2,
        range: None,
    };
    let far = Shape::Point(p(500.0, 0.0));
    let none = histogram(&far, &image, Channel::Value, spec);
    assert_eq!(none, Err(StatsError::NoPixels));
}
