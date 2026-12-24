use crate::common::*;
use viewer_roi::{Mask, Point, Roi, Shape, Spacing};
use viewer_roi_tools::*;
use viewer_types::{PlaneGeometry, Vec3, cross, dot};

fn add(a: Vec3, b: Vec3, f: f64) -> Vec3 {
    std::array::from_fn(|i| a[i] + f * b[i])
}

fn plane(origin: Vec3, row_dir: Vec3, col_dir: Vec3, col: f64, row: f64) -> PlaneGeometry {
    PlaneGeometry {
        origin,
        row_dir,
        col_dir,
        col_spacing: col,
        row_spacing: row,
    }
}

/// Two directions that follow no axis.
fn oblique() -> (Vec3, Vec3) {
    let u = [2.0 / 3.0, -1.0 / 3.0, 2.0 / 3.0];
    let v = [2.0 / 3.0, 2.0 / 3.0, -1.0 / 3.0];
    (u, v)
}

fn close(a: Point, b: Point) -> bool {
    (a.x - b.x).abs() < 1e-9 && (a.y - b.y).abs() < 1e-9
}

fn only(doc: &Document, image: &ImageInfo) -> Roi {
    let rois: Vec<_> = doc.rois(image.key).collect();
    assert_eq!(rois.len(), 1);
    Roi::clone(rois[0].1)
}

#[test]
fn gantry_tilt_moves_the_pixels_but_not_the_position() {
    // The table moves along z, and the slices are tilted by 20 degrees about x. From
    // slice to slice of 5 mm the image content moves 5 sin 20 along the rows.
    let (s, c) = 20f64.to_radians().sin_cos();
    let (row, col) = ([1.0, 0.0, 0.0], [0.0, c, s]);
    let series: Vec<_> = (0..4)
        .map(|k| {
            let origin = [-100.0, -90.0, 5.0 * f64::from(k)];
            on_plane(k as u64, 64, 64, plane(origin, row, col, 0.8, 0.8))
        })
        .collect();
    let mut doc = Document::default();
    let shapes = all_shapes(&mut Rng::new(3));
    let ids = doc.load(series[1].key, shapes.iter().take(11).cloned().map(Roi::new));
    let result = propagate(&mut doc, &series[1], &ids, &series).unwrap();
    assert_eq!((result.placed.len(), result.refused.len()), (33, 0));
    assert!(result.placed.iter().all(|p| !p.converted));
    assert_eq!(doc.steps().0, 1);
    for (k, target) in series.iter().enumerate().filter(|(k, _)| *k != 1) {
        let shift = -5.0 * s / 0.8 * (k as f64 - 1.0);
        for ((_, roi), from) in doc.rois(target.key).zip(&shapes) {
            assert_eq!(
                std::mem::discriminant(&roi.shape),
                std::mem::discriminant(from)
            );
            for (p, q) in roi.shape.handles().into_iter().zip(from.handles()) {
                assert!(close(p, pt(q.x, q.y + shift)), "{p:?} {q:?} {shift}");
                // The patient positions differ along the normal only.
                let [a, b] = [(target, p), (&series[1], q)]
                    .map(|(i, p)| i.plane.unwrap().pixel_to_patient(p.x, p.y));
                let d = add(a, b, -1.0);
                assert!(dot(d, row).abs() < 1e-9 && dot(d, col).abs() < 1e-9);
            }
        }
    }
}

#[test]
fn flipped_and_turned_images_keep_a_brush_exactly() {
    let (u, v) = oblique();
    let n = cross(u, v);
    let neg = |a: Vec3| a.map(|x| -x);
    let origin = [12.0, -7.0, 55.0];
    let (w, h) = (23u32, 17u32);
    let source = on_plane(0, w, h, plane(origin, u, v, 0.7, 0.7));
    let (last_col, last_row) = (0.7 * f64::from(w - 1), 0.7 * f64::from(h - 1));
    let (wi, hi) = (i64::from(w), i64::from(h));
    type Move = Box<dyn Fn(i64, i64) -> (i64, i64)>;
    // Each target is 3 mm away and has the same pixels in another order.
    let o = add(origin, n, 3.0);
    let cases: Vec<(PlaneGeometry, u32, u32, Move)> = vec![
        (plane(o, u, v, 0.7, 0.7), w, h, Box::new(|c, r| (c, r))),
        // Left and right change places, so the image is seen from behind.
        (
            plane(add(o, u, last_col), neg(u), v, 0.7, 0.7),
            w,
            h,
            Box::new(move |c, r| (wi - 1 - c, r)),
        ),
        (
            plane(add(o, v, last_row), u, neg(v), 0.7, 0.7),
            w,
            h,
            Box::new(move |c, r| (c, hi - 1 - r)),
        ),
        (
            plane(
                add(add(o, u, last_col), v, last_row),
                neg(u),
                neg(v),
                0.7,
                0.7,
            ),
            w,
            h,
            Box::new(move |c, r| (wi - 1 - c, hi - 1 - r)),
        ),
        // Transposed, and turned by 90 degrees.
        (plane(o, v, u, 0.7, 0.7), h, w, Box::new(|c, r| (r, c))),
        (
            plane(add(o, v, last_row), neg(v), u, 0.7, 0.7),
            h,
            w,
            Box::new(move |c, r| (hi - 1 - r, c)),
        ),
    ];
    let mut rng = Rng::new(11);
    let set = (0..hi)
        .flat_map(|r| (0..wi).map(move |c| (c, r)))
        .filter(|_| rng.chance(0.4))
        .collect();
    for (n, (g, tw, th, expected)) in cases.into_iter().enumerate() {
        let target = on_plane(1, tw, th, g);
        let mut doc = Document::default();
        let oval = Shape::Oval {
            center: pt(9.3, 6.1),
            rx: 3.2,
            ry: 4.7,
        };
        let rect = Shape::Rect {
            a: pt(2.2, 3.4),
            b: pt(9.1, 11.7),
        };
        let shapes = [Shape::Brush(mask_of(&set, w, h)), oval, rect];
        let ids = doc.load(source.key, shapes.map(Roi::new));
        let result = propagate(&mut doc, &source, &ids, std::slice::from_ref(&target)).unwrap();
        assert!(result.refused.is_empty() && result.placed.iter().all(|p| !p.converted));
        let copies: Vec<_> = doc.rois(target.key).map(|(_, r)| r.clone()).collect();
        // The masks of the oval and the rectangle move like the pixels themselves.
        for (copy, id) in copies.iter().zip(ids) {
            let before = pixels(&doc.get(id).unwrap().mask(w, h).unwrap());
            let want = before.into_iter().map(|(c, r)| expected(c, r)).collect();
            assert_eq!(pixels(&copy.mask(tw, th).unwrap()), want, "case {n}");
        }
    }
}

#[test]
fn other_pixel_sizes_keep_the_size_in_the_patient() {
    let (u, v) = oblique();
    let a = on_plane(0, 60, 60, plane([0.0; 3], u, v, 1.0, 1.0));
    // Turned by 30 degrees in the plane, finer and not square.
    let (s, c) = 30f64.to_radians().sin_cos();
    let turned = |p: f64, q: f64| std::array::from_fn(|i| p * u[i] + q * v[i]);
    let g = plane(turned(0.0, -30.0), turned(c, s), turned(-s, c), 0.4, 0.5);
    let b = on_plane(1, 200, 240, g);
    let mut doc = Document::default();
    let ids = doc.load(
        a.key,
        [
            Shape::Rect {
                a: pt(20.0, 20.0),
                b: pt(30.0, 26.0),
            },
            Shape::Oval {
                center: pt(25.0, 25.0),
                rx: 8.0,
                ry: 8.0,
            },
            Shape::Oval {
                center: pt(25.0, 25.0),
                rx: 8.0,
                ry: 4.0,
            },
            Shape::Length {
                a: pt(20.0, 20.0),
                b: pt(23.0, 24.0),
            },
            Shape::ClosedPolygon(vec![pt(20.0, 20.0), pt(30.0, 20.0), pt(20.0, 30.0)]),
        ]
        .map(|s| Roi {
            smooth: Some(false),
            ..Roi::new(s)
        }),
    );
    let result = propagate(&mut doc, &a, &ids, std::slice::from_ref(&b)).unwrap();
    let converted: Vec<_> = result.placed.iter().map(|p| p.converted).collect();
    assert_eq!(converted, [true, false, true, false, false]);
    let area = |n: usize| {
        doc.get(result.placed[n].id)
            .unwrap()
            .area(b.spacing)
            .unwrap()
    };
    assert!((area(0) - 60.0).abs() < 1e-9);
    assert!((area(1) - 64.0 * std::f64::consts::PI).abs() < 1e-9);
    assert!((area(2) / (32.0 * std::f64::consts::PI) - 1.0).abs() < 5e-4);
    assert!((area(4) - 50.0).abs() < 1e-9);
    let line = doc.get(result.placed[3].id).unwrap();
    assert!((line.length(b.spacing).unwrap() - 5.0).abs() < 1e-9);
}

#[test]
fn a_brush_on_finer_pixels_covers_the_same_area() {
    let axes = |s| plane([0.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], s, s);
    let coarse = on_plane(0, 20, 20, axes(1.0));
    // Pixel centres of the finer image lie at 0, 0.25, 0.5 of the coarse one.
    let fine = on_plane(1, 80, 80, axes(0.25));
    let mut doc = Document::default();
    let mask = mask_of(&[(3, 4), (4, 4)].into(), 20, 20);
    let ids = doc.load(coarse.key, [Roi::new(Shape::Brush(mask))]);
    propagate(&mut doc, &coarse, &ids, std::slice::from_ref(&fine)).unwrap();
    // Centres from 2.5 up to, but not including, 4.5; and from 3.5 to 4.5.
    let expected = (14..18)
        .flat_map(|r| (10..18).map(move |c| (c, r)))
        .collect();
    let copy = only(&doc, &fine);
    assert_eq!(pixels(&copy.mask(80, 80).unwrap()), expected);
    assert_eq!(copy.area(fine.spacing), Some(2.0));
}

#[test]
fn typed_refusals() {
    let (u, v) = oblique();
    let good = plane([0.0; 3], u, v, 1.0, 1.0);
    let with = |g| on_plane(1, 64, 64, g);
    let mut source = on_plane(0, 64, 64, good);
    source.frame_of_reference = Some("1.2.3".into());
    let mut doc = Document::default();
    let ids = doc.load(source.key, [Roi::new(Shape::Point(pt(5.0, 5.0)))]);

    let localizer = with(plane([0.0; 3], u, cross(u, v), 1.0, 1.0));
    let far = with(PlaneGeometry {
        origin: add([0.0; 3], u, 500.0),
        ..good
    });
    let mut elsewhere = with(good);
    elsewhere.frame_of_reference = Some("1.2.4".into());
    let none = image(1, 64, 64, Spacing::PIXELS);
    let nan = ImageInfo {
        plane: Some(PlaneGeometry {
            origin: [f64::NAN; 3],
            ..good
        }),
        ..none.clone()
    };
    let flat = ImageInfo {
        plane: Some(PlaneGeometry {
            col_spacing: 0.0,
            ..good
        }),
        ..none.clone()
    };
    for (target, reason) in [
        (localizer.clone(), Refusal::NotParallel),
        (far, Refusal::OutsideImage),
        (elsewhere, Refusal::DifferentFrameOfReference),
        (none.clone(), Refusal::NoGeometry),
        (nan, Refusal::NoGeometry),
        (flat, Refusal::NoGeometry),
    ] {
        // The good one still gets its copy.
        let mut second = with(good);
        second.key = ImageKey(2);
        let targets = [target.clone(), second.clone()];
        let result = propagate(&mut doc, &source, &ids, &targets).unwrap();
        assert_eq!(result.refused, [(target.key, 0, reason)]);
        assert_eq!(result.placed.len(), 1);
        assert_eq!(only(&doc, &second).shape, Shape::Point(pt(5.0, 5.0)));
        assert!(doc.undo());
    }
    // Nothing possible: no undo step.
    let steps = doc.steps();
    propagate(&mut doc, &source, &ids, &[localizer]).unwrap();
    assert_eq!(doc.steps(), steps);
    let result = propagate(&mut doc, &source, &[], &[none]);
    assert_eq!(result, Err(Refusal::NoSuchRoi));
}

#[test]
fn paste_on_the_same_image_and_by_pixels() {
    let a = image(0, 64, 64, Spacing::PIXELS);
    let b = image(1, 64, 64, Spacing::PIXELS);
    let small = image(2, 64, 32, Spacing::PIXELS);
    let mut doc = Document::default();
    let mask = Mask::new(50, 3, 2, 2, vec![1, 0, 1, 1]).unwrap();
    let shapes = [Shape::Point(pt(5.0, 60.0)), Shape::Brush(mask)];
    let ids = doc.load(a.key, shapes.map(Roi::new));
    let copied = Clipboard::copy(&doc, &a, &ids).unwrap();
    edit::remove(&mut doc, &ids).unwrap();
    let targets = [a.clone(), b.clone(), small.clone()];
    let result = copied.paste(&mut doc, &targets, Placement::SamePixels);
    let refused = |n| (small.key, n, Refusal::DifferentSize);
    assert_eq!(result.refused, [refused(0), refused(1)]);
    let shapes =
        |i: &ImageInfo| -> Vec<_> { doc.rois(i.key).map(|(_, r)| r.shape.clone()).collect() };
    // Moved, but not off the image.
    assert_eq!(shapes(&a)[0], Shape::Point(pt(15.0, 50.0)));
    assert!(matches!(&shapes(&a)[1], Shape::Brush(m) if m.bounds() == (60, 13, 2, 2)));
    assert_eq!(shapes(&b)[0], Shape::Point(pt(5.0, 60.0)));
    assert!(
        matches!(&shapes(&b)[1], Shape::Brush(m) if pixels(m) == [(50, 3), (50, 4), (51, 4)].into())
    );
}
