use viewer_cpr::*;

use crate::common::*;

fn stretched(path: &std::sync::Arc<Path>, direction: [f64; 3], margin_mm: f64) -> Stretched {
    Stretched::new(
        path.clone(),
        StretchedOptions {
            pixel_mm: 0.25,
            direction,
            margin_mm,
            slab: THIN,
        },
    )
    .unwrap()
}

/// Integral with many small steps.
fn sum(f: impl Fn(f64) -> f64, end: f64) -> f64 {
    let n = 100_000;
    let step = end / f64::from(n);
    (0..n).map(|i| f((f64::from(i) + 0.5) * step) * step).sum()
}

#[test]
fn length_is_kept_along_the_drawn_path() {
    let h = HELIX;
    let path = path(&h.points(33), [0.0, 0.0, 1.0]);
    let view = stretched(&path, [2.0, 0.0, 0.0], 10.0);
    // The shadow of the helix across x: (a sin t, b t).
    let shadow = sum(|t| (h.a * t.cos()).hypot(h.b), h.end);
    let height = f64::from(view.size()[1]) * 0.25;
    assert!((height - shadow).abs() < 0.3, "{height} {shadow}");
    // From -a to a, and the margins.
    assert!((f64::from(view.size()[0]) * 0.25 - 60.0).abs() < 0.3);

    // The drawn curve has the length of the helix, measured with a ruler on the picture.
    let drawn: f64 = view
        .centreline()
        .windows(2)
        .map(|w| (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1]) * 0.25)
        .sum();
    let (first, last) = (view.pixel_at(0.0), view.pixel_at(1e9));
    let along = view.along(first, last).unwrap().mm();
    println!(
        "stretched helix: length off by {:.4} %, drawn {:.4} %",
        (along / h.length() - 1.0) * 100.0,
        (drawn / h.length() - 1.0) * 100.0
    );
    assert!((along / h.length() - 1.0).abs() < 0.01);
    assert!((drawn / h.length() - 1.0).abs() < 0.01);
    // A quarter turn later.
    let place = |t: f64| view.pixel_at(h.speed() * t);
    match view.measure(place(1.0), place(1.0 + std::f64::consts::FRAC_PI_2)) {
        Some(Measurement::Centreline(l)) => {
            assert!((l.mm() / (h.speed() * std::f64::consts::FRAC_PI_2) - 1.0).abs() < 0.01);
        }
        other => panic!("{other:?}"),
    }
}

/// Along the projection direction a slanted tube is too wide by one over the sine of the angle
/// between them. The view gives this as a distance along the projection, never as a diameter.
#[test]
fn rows_are_true_but_no_diameter() {
    let slant = 50f64.to_radians();
    let direction = [slant.cos(), 0.0, slant.sin()];
    let start = [3.0, 4.0, 5.0];
    let volume = tilted(add(start, direction, 25.0), [32.0, 15.0, 30.0], |p| {
        tube(5.0, norm(cross(add(p, start, -1.0), direction)))
    });
    let path = path(&[start, add(start, direction, 50.0)], [0.0, 1.0, 0.0]);
    let view = stretched(&path, [1.0, 0.0, 0.0], 12.0);
    assert_eq!(view.axes().horizontal, AxisDistance::AlongProjection);
    assert_eq!(view.axes().vertical, AxisDistance::Neither);
    let image = image(&view, &volume);
    let row = view.size()[1] / 2;
    let middle = view.pixel_at(25.0)[0];
    let [left, right] = edges(&image, row, middle);
    let row = f64::from(row);
    match view.measure([left, row], [right, row]) {
        Some(Measurement::Projection(l)) => {
            assert!((l.mm() / (10.0 / slant.sin()) - 1.0).abs() < 0.01);
        }
        other => panic!("{other:?}"),
    }
    // Beside the path nothing is a length down the picture.
    match view.measure([middle + 30.0, row], [middle + 30.0, row + 40.0]) {
        Some(Measurement::NotTrue { straight }) => assert!((straight.mm() - 10.0).abs() < 1e-6),
        other => panic!("{other:?}"),
    }
}

#[test]
fn pixels_map_there_and_back() {
    let h = HELIX;
    let path = path(&h.points(17), [0.0, 0.0, 1.0]);
    let mut random = Random(5);
    let mut worst: f64 = 0.0;
    // Directions in which the shadow does not cross itself.
    for direction in [[1.0, 0.0, 0.0], [0.6, 0.8, 0.1]] {
        let view = stretched(&path, direction, 10.0);
        let size = view.size().map(f64::from);
        for _ in 0..3000 {
            let pixel = size.map(|n| random.within(-0.5, n - 0.5));
            let p = view.to_patient(pixel).unwrap();
            let back = view.locate(p).unwrap();
            let off = (back.pixel[0] - pixel[0]).hypot(back.pixel[1] - pixel[1]) * 0.25;
            worst = worst.max(off).max(back.depth_mm.abs());
        }
    }
    println!("stretched: there and back within {worst:.1e} mm");
    assert!(worst < 0.01);
}

/// Seen along its axis the shadow of a helix covers itself: a point has several pixels, and the
/// one nearest to the path is given.
#[test]
fn of_several_pixels_the_one_at_the_path_is_given() {
    let h = HELIX;
    let path = path(&h.points(41), [1.0, 0.0, 0.0]);
    let view = stretched(&path, [0.0, 0.0, 1.0], 5.0);
    for i in 1..50 {
        let arc = path.length().mm() * f64::from(i) / 50.0;
        let (expected, found) = (
            view.pixel_at(arc),
            view.locate(path.at(arc).point).unwrap().pixel,
        );
        assert!((expected[0] - found[0]).hypot(expected[1] - found[1]) < 0.05);
    }
}

#[test]
fn a_part_along_the_direction_keeps_its_length() {
    // Down z, a bend, then along x, which is the projection direction.
    let points = [
        [0.0, 0.0, 0.0],
        [0.0, 0.0, 10.0],
        [0.0, 0.0, 20.0],
        [10.0, 0.0, 30.0],
        [20.0, 0.0, 30.0],
        [30.0, 0.0, 30.0],
    ];
    let path = path(&points, [0.0, 1.0, 0.0]);
    let view = stretched(&path, [1.0, 0.0, 0.0], 5.0);
    let (a, b) = (path.arc_of_point(4).unwrap(), path.length().mm());
    let along = view.along(view.pixel_at(a), view.pixel_at(b)).unwrap();
    assert!((along.mm() - (b - a)).abs() < 0.02);
    assert!((along.mm() - 10.0).abs() < 0.1);
}

#[test]
fn a_path_along_the_direction_is_refused() {
    let path = path(&[[0.0; 3], [0.0, 0.0, 30.0]], [1.0, 0.0, 0.0]);
    let options = |direction| StretchedOptions {
        pixel_mm: 0.5,
        direction,
        margin_mm: 10.0,
        slab: THIN,
    };
    let error = |d| Stretched::new(path.clone(), options(d)).unwrap_err();
    assert_eq!(error([0.0, 0.0, 1.0]), ViewError::AlongProjection);
    assert_eq!(error([0.0; 3]), ViewError::BadNumber);
    assert_eq!(error([f64::NAN, 0.0, 1.0]), ViewError::BadNumber);
    // The direction of the path itself never is that.
    for i in 0..12 {
        let d = path.projection_direction(f64::from(i) * 0.5);
        assert!(d[2].abs() < 1e-12);
        assert!((d[0] - (f64::from(i) * 0.5).cos()).abs() < 1e-12);
        assert!(Stretched::new(path.clone(), options(d)).is_ok());
    }
}
