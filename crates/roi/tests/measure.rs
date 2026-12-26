use std::f64::consts::{PI, SQRT_2};
use viewer_roi::*;
use viewer_types::{Frame, Pixels, PlaneGeometry};

fn p(x: f64, y: f64) -> Point {
    Point::new(x, y)
}

fn close(a: f64, b: f64) {
    assert!((a - b).abs() <= 1e-9 * b.abs().max(1.0), "{a} != {b}");
}

fn frame(width: u32, height: u32, f: impl Fn(u32, u32) -> f32) -> Frame {
    let pixels: Vec<f32> = (0..width * height)
        .map(|i| f(i % width, i / width))
        .collect();
    Frame {
        width,
        height,
        pixels: Pixels::Gray(pixels.into()),
        inverted: false,
        geometry: None,
        pixel_spacing: None,
        default_window: None,
        voi_function: Default::default(),
        voi_lut: None,
    }
}

fn count(shape: &Shape) -> usize {
    statistics(shape, &frame(64, 64, |_, _| 1.0), Channel::Value).map_or(0, |s| s.count)
}

fn circle(r: f64) -> Shape {
    Shape::Oval {
        center: p(30.0, 30.0),
        rx: r,
        ry: r,
    }
}

/// 0.5 mm between columns, 2 mm between rows.
fn mm() -> Spacing {
    Spacing::millimetres(0.5, 2.0).unwrap()
}

#[test]
fn lengths_and_angles_with_non_square_pixels() {
    let line = Shape::Length {
        a: p(0.0, 0.0),
        b: p(6.0, 2.0),
    };
    close(length(&line, mm()).unwrap(), 5.0); // 3 mm by 4 mm
    close(length(&line, Spacing::PIXELS).unwrap(), 40f64.sqrt());

    // 45 degrees in mm, not in pixels.
    let angle = Shape::Angle {
        a: p(4.0, 0.0),
        vertex: p(0.0, 0.0),
        b: p(4.0, 1.0),
    };
    close(angle_degrees(&angle, mm()).unwrap(), 45.0);
    close(
        angle_degrees(&angle, Spacing::PIXELS).unwrap(),
        0.25f64.atan().to_degrees(),
    );
    let straight = Shape::Angle {
        a: p(-3.0, 0.0),
        vertex: p(0.0, 0.0),
        b: p(7.0, 0.0),
    };
    close(angle_degrees(&straight, mm()).unwrap(), 180.0);
    let none = Shape::Angle {
        a: p(1.0, 1.0),
        vertex: p(1.0, 1.0),
        b: p(7.0, 0.0),
    };
    assert_eq!(angle_degrees(&none, mm()), None);

    // Cobb: always the acute angle, however the lines are drawn.
    for degrees in (0..360).step_by(15) {
        let (s, c) = f64::from(degrees).to_radians().sin_cos();
        let end = p(20.0 + 10.0 * c / 0.5, 9.0 + 10.0 * s / 2.0);
        let cobb = Shape::Cobb {
            first: [p(0.0, 0.0), p(5.0, 0.0)],
            second: [p(20.0, 9.0), end],
        };
        let folded = f64::from(degrees % 180);
        close(
            angle_degrees(&cobb, mm()).unwrap(),
            folded.min(180.0 - folded),
        );
    }
}

/// Every edge of a pixel between paint and no paint, also at holes and at the border of the mask.
#[test]
fn the_perimeter_of_paint_has_every_edge() {
    let mut random = 7_u32;
    for (width, height) in [(1, 1), (1, 9), (9, 1), (23, 17)] {
        let data = (0..width * height).map(|_| {
            random = random.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            u8::from(random >> 16 & 3 != 0) * 255
        });
        let mask = Mask::new(-4, 6, width, height, data.collect()).unwrap();
        let (mut rows, mut columns) = (0.0, 0.0);
        for y in 0..40 {
            for x in -10..40 {
                if mask.contains(x, y) {
                    let free = |x, y| f64::from(u8::from(!mask.contains(x, y)));
                    columns += free(x, y - 1) + free(x, y + 1);
                    rows += free(x - 1, y) + free(x + 1, y);
                }
            }
        }
        let expected = columns * mm().pixel()[0] + rows * mm().pixel()[1];
        close(perimeter(&Shape::Brush(mask), mm()).unwrap(), expected);
    }
    let none = Shape::Brush(Mask::empty());
    close(perimeter(&none, mm()).unwrap(), 0.0);
}

#[test]
fn areas_and_perimeters() {
    let rect = Shape::Rect {
        a: p(12.0, 3.0),
        b: p(2.0, 8.0),
    };
    close(area(&rect, mm()).unwrap(), 50.0);
    close(perimeter(&rect, mm()).unwrap(), 2.0 * (5.0 + 10.0));

    // A circle of 4 mm drawn on non-square pixels.
    let round = Shape::Oval {
        center: p(20.0, 20.0),
        rx: 8.0,
        ry: 2.0,
    };
    close(area(&round, mm()).unwrap(), 16.0 * PI);
    close(perimeter(&round, mm()).unwrap(), 8.0 * PI);
    // Known value of the complete elliptic integral: axes 2 and 1.
    let ellipse = Shape::Oval {
        center: p(0.0, 0.0),
        rx: 2.0,
        ry: 1.0,
    };
    close(
        perimeter(&ellipse, Spacing::PIXELS).unwrap(),
        9.688448220547676,
    );
    let flat = Shape::Oval {
        center: p(0.0, 0.0),
        rx: 3.0,
        ry: 0.0,
    };
    close(perimeter(&flat, Spacing::PIXELS).unwrap(), 12.0);

    let triangle = vec![p(1e6, 1e6), p(1e6 + 6.0, 1e6), p(1e6, 1e6 + 8.0)];
    close(
        area(&Shape::ClosedPolygon(triangle.clone()), Spacing::PIXELS).unwrap(),
        24.0,
    );
    close(
        perimeter(&Shape::Pencil(triangle.clone()), Spacing::PIXELS).unwrap(),
        24.0,
    );
    // Open: same area, but the closing side is not part of the length.
    let open = Shape::OpenPolygon(triangle);
    close(area(&open, Spacing::PIXELS).unwrap(), 24.0);
    close(length(&open, Spacing::PIXELS).unwrap(), 16.0);
    assert_eq!(perimeter(&open, Spacing::PIXELS), None);

    let brush = Shape::Brush(Mask::new(0, 0, 3, 2, vec![1, 1, 0, 1, 0, 0]).unwrap());
    close(area(&brush, mm()).unwrap(), 3.0);
    close(perimeter(&brush, mm()).unwrap(), 4.0 * 0.5 + 4.0 * 2.0);
}

#[test]
fn inclusion_rule() {
    // Edges on pixel borders: exactly the pixels covered.
    assert_eq!(
        count(&Shape::Rect {
            a: p(9.5, 19.5),
            b: p(19.5, 24.5)
        }),
        50
    );
    // Edges on pixel centres: left and top are in, right and bottom are out.
    let corners = |x0, y0, x1, y1| vec![p(x0, y0), p(x1, y0), p(x1, y1), p(x0, y1)];
    let left = Shape::ClosedPolygon(corners(10.0, 10.0, 20.0, 20.0));
    let mask = Mask::from_shape(&left, 64, 64).unwrap();
    assert_eq!(mask.bounds(), (10, 10, 10, 10));
    assert_eq!(
        mask.count(),
        count(&Shape::Rect {
            a: p(10.0, 10.0),
            b: p(20.0, 20.0)
        })
    );

    // Two halves of a square split by a slanted line share no pixel and miss none.
    let (a, b) = (p(13.3, 10.0), p(16.1, 20.0));
    let one = Shape::ClosedPolygon(vec![p(10.0, 10.0), a, b, p(10.0, 20.0)]);
    let two = Shape::ClosedPolygon(vec![a, p(20.0, 10.0), p(20.0, 20.0), b]);
    let (one, two) = (
        Mask::from_shape(&one, 64, 64).unwrap(),
        Mask::from_shape(&two, 64, 64).unwrap(),
    );
    for (c, r) in (0..64).flat_map(|c| (0..64).map(move |r| (c, r))) {
        assert_eq!(mask.contains(c, r), one.contains(c, r) ^ two.contains(c, r));
    }

    // `contains` follows the same rule as the fill, for a self-crossing star too.
    let star: Vec<_> = (0..5)
        .map(|i| (f64::from(i) * 0.8 * PI).sin_cos())
        .map(|(s, c)| p(30.0 + 20.0 * s, 30.0 - 20.0 * c))
        .collect();
    for shape in [left, circle(7.0), Shape::Pencil(star)] {
        let mask = Mask::from_shape(&shape, 64, 64).unwrap();
        for (c, r) in (0..64).flat_map(|c| (0..64).map(move |r| (c, r))) {
            assert_eq!(mask.contains(c, r), shape.contains(p(c as f64, r as f64)));
        }
    }

    // Off the image, not finite, too small.
    assert_eq!(
        count(&Shape::Rect {
            a: p(-10.0, -10.0),
            b: p(1.5, 0.5)
        }),
        2
    );
    assert_eq!(
        count(&Shape::Rect {
            a: p(1e300, 0.0),
            b: p(-1e300, 0.5)
        }),
        64
    );
    assert_eq!(
        count(&Shape::Pencil(vec![
            p(f64::NAN, 0.0),
            p(9.0, 9.0),
            p(0.0, 9.0)
        ])),
        0
    );
    assert_eq!(
        count(&Shape::Rect {
            a: p(10.1, 10.1),
            b: p(10.9, 10.9)
        }),
        0
    );
    assert_eq!(count(&Shape::Point(p(63.4, 0.0))), 1);
    assert_eq!(count(&Shape::Point(p(63.5, 0.0))), 0);
}

/// Second column: pixel counts printed by the unmodified `ras_FillPolygon` of Horos
/// (compiled from DCMPix.m) for the same outline in Horos coordinates (+0.5).
#[test]
fn difference_from_horos_fill() {
    let square = Shape::Rect {
        a: p(9.5, 19.5),
        b: p(19.5, 24.5),
    };
    let triangle = Shape::ClosedPolygon(vec![p(9.5, 9.5), p(29.5, 9.5), p(9.5, 29.5)]);
    let table = [
        (square, 66, 50),
        (triangle, 231, 190),
        (circle(2.0), 19, 13),
        (circle(5.0), 95, 81),
        (circle(10.0), 343, 317),
        (circle(20.0), 1313, 1257),
    ];
    for (shape, horos, ours) in table {
        assert_eq!(count(&shape), ours, "{shape:?}");
        let exact = area(&shape, Spacing::PIXELS).unwrap();
        assert!((ours as f64 - exact).abs() < (horos as f64 - exact).abs());
    }
}

#[test]
fn statistics_of_known_images() {
    // Horizontal ramp: columns 10..=19 have mean 14.5 and population variance 99/12.
    let ramp = frame(64, 64, |c, _| c as f32);
    let s = statistics(
        &Shape::Rect {
            a: p(9.5, 19.5),
            b: p(19.5, 24.5),
        },
        &ramp,
        Channel::Value,
    )
    .unwrap();
    assert_eq!((s.count, s.min, s.max, s.sum), (50, 10.0, 19.0, 725.0));
    close(s.mean, 14.5);
    close(s.sd.unwrap(), (50.0 * 8.25 / 49.0f64).sqrt());

    // Symmetric shape on a tilted plane: the mean is the value at the centre.
    let plane = frame(64, 64, |c, r| 2.0 * c as f32 - r as f32 - 1000.0);
    close(
        statistics(&circle(12.0), &plane, Channel::Value)
            .unwrap()
            .mean,
        -970.0,
    );

    let one = statistics(&Shape::Point(p(3.2, 4.0)), &ramp, Channel::Value).unwrap();
    assert_eq!((one.count, one.mean, one.sd), (1, 3.0, None));

    let nan = frame(4, 1, |c, _| if c == 1 { f32::NAN } else { c as f32 });
    let all = Shape::Rect {
        a: p(-0.5, -0.5),
        b: p(3.5, 0.5),
    };
    let s = statistics(&all, &nan, Channel::Value).unwrap();
    assert_eq!((s.count, s.sum, s.max), (3, 5.0, 3.0));

    let mut colour = frame(1, 1, |_, _| 0.0);
    colour.pixels = Pixels::Rgba8(vec![10, 20, 60, 255].into());
    assert_eq!(
        statistics(&all, &colour, Channel::Value).unwrap().mean,
        30.0
    );

    let line = Shape::Length {
        a: p(0.0, 0.0),
        b: p(3.0, 0.0),
    };
    assert_eq!(
        statistics(&line, &ramp, Channel::Value),
        Err(StatsError::NoArea)
    );
    assert_eq!(
        statistics(&Shape::Point(p(-5.0, 0.0)), &ramp, Channel::Value),
        Err(StatsError::NoPixels)
    );
    colour.width = 2;
    assert_eq!(
        statistics(&all, &colour, Channel::Value),
        Err(StatsError::BadFrame)
    );
}

/// Horos ROI.m: "3D Length" is `distance3d` (mm) * 10 when the 2D length is below 1 cm.
#[test]
fn regression_3d_length_below_one_cm() {
    let points = [p(0.0, 0.0), p(6.0, 0.0), p(6.0, 0.0)];
    let mm = length_3d_mm(&points, &[0.0, 4.0, 5.0], mm()).unwrap();
    close(mm, 6.0); // 3-4-5, then 1 mm straight through
    assert_eq!(format_length_mm(mm), "6.000 mm"); // Horos: "60.000 mm"
    // 2D length still 3 mm, 3D above 1 cm: the unit follows the printed value.
    assert_eq!(
        format_length_mm(length_3d_mm(&points, &[0.0, 4.0, 24.0], self::mm()).unwrap()),
        "2.500 cm"
    );
    assert_eq!(format_length_mm(0.05), "50.0 \u{b5}m");
    assert_eq!(length_3d_mm(&points, &[0.0], self::mm()), None);
    assert_eq!(length_3d_mm(&points, &[0.0; 3], Spacing::PIXELS), None);
}

fn plane(z: f64) -> PlaneGeometry {
    PlaneGeometry {
        origin: [-50.0, 7.0 * z, z],
        row_dir: [1.0, 0.0, 0.0],
        col_dir: [0.0, 1.0, 0.0],
        col_spacing: 0.5,
        row_spacing: 2.0,
    }
}

/// Horos computeVolume: tests `preLocation != 0`, which also skips the segment that
/// starts at slice 0.
#[test]
fn regression_volume_from_slice_zero() {
    // A 5 x 10 mm box from slice 0 to 3, 3 mm apart (sheared, as with gantry tilt).
    let rect = Shape::Rect {
        a: p(0.0, 0.0),
        b: p(10.0, 5.0),
    };
    let slices: Vec<_> = (0..4).map(|i| (&rect, plane(3.0 * f64::from(i)))).collect();
    let v = volume_from_slices(&slices).unwrap();
    close(v.mm3, 50.0 * 9.0); // Horos: 300
    assert_eq!((v.slices, v.max_gap_mm), (4, 3.0));

    // Only two slices, the first at 0: Horos reports that no volume is possible.
    close(volume_from_slices(&slices[..2]).unwrap().mm3, 150.0);
    // Same result wherever the stack starts, and in reverse order.
    let mut moved: Vec<_> = (0..4)
        .map(|i| (&rect, plane(3.0 * f64::from(i) - 6.0)))
        .collect();
    moved.reverse();
    close(volume_from_slices(&moved).unwrap().mm3, v.mm3);
}

#[test]
fn volume_of_a_sphere_and_errors() {
    // Radius 20 mm, slices every 0.5 mm including both poles (area 0).
    let slices: Vec<_> = (-40..=40)
        .map(|i| 0.5 * f64::from(i))
        .map(|z| SliceArea {
            position_mm: z,
            area_mm2: PI * (400.0 - z * z),
        })
        .collect();
    let exact = 4.0 / 3.0 * PI * 8000.0;
    assert!((volume_from_areas(&slices).unwrap().mm3 / exact - 1.0).abs() < 2e-4);

    let s = |position_mm, area_mm2| SliceArea {
        position_mm,
        area_mm2,
    };
    let error = |slices: &[SliceArea]| volume_from_areas(slices).unwrap_err();
    assert_eq!(error(&[s(1.0, 1.0)]), VolumeError::TooFewSlices);
    assert_eq!(error(&[s(1.0, 1.0), s(1.0, 2.0)]), VolumeError::SameSlice);
    assert_eq!(
        error(&[s(f64::NAN, 1.0), s(1.0, 2.0)]),
        VolumeError::InvalidValue
    );
    let line = Shape::Length {
        a: p(0.0, 0.0),
        b: p(1.0, 1.0),
    };
    let rect = Shape::Rect {
        a: p(0.0, 0.0),
        b: p(1.0, 1.0),
    };
    let no_area = volume_from_slices(&[(&rect, plane(0.0)), (&line, plane(1.0))]);
    assert_eq!(no_area, Err(VolumeError::NoArea));
    let mut tilted = plane(1.0);
    tilted.col_dir = [0.0, SQRT_2 / 2.0, SQRT_2 / 2.0];
    let result = volume_from_slices(&[(&rect, plane(0.0)), (&rect, tilted)]);
    assert_eq!(result, Err(VolumeError::SlicesNotParallel));
}

#[test]
fn hit_testing_uses_screen_distance() {
    // Rows are 4 times as tall as columns on screen.
    let params = HitParams {
        scale_x: 1.0,
        scale_y: 4.0,
        radius: 5.0,
    };
    let line = Shape::Length {
        a: p(10.0, 10.0),
        b: p(50.0, 10.0),
    };
    let hit = |x, y| hit_test(&line, p(x, y), params);
    assert_eq!(hit(14.0, 10.0), Some(Hit::Handle(0)));
    assert_eq!(hit(47.0, 10.5), Some(Hit::Handle(1)));
    assert_eq!(hit(30.0, 11.0), Some(Hit::Edge(0)));
    assert_eq!(hit(30.0, 11.5), None);
    assert_eq!(hit(56.0, 10.0), None);

    let square = Shape::ClosedPolygon(vec![p(0.0, 0.0), p(40.0, 0.0), p(40.0, 40.0), p(0.0, 40.0)]);
    let near = HitParams {
        scale_x: 1.0,
        scale_y: 1.0,
        radius: 3.0,
    };
    assert_eq!(hit_test(&square, p(1.0, 20.0), near), Some(Hit::Edge(3)));
    assert_eq!(hit_test(&square, p(20.0, 20.0), near), Some(Hit::Inside));
    assert_eq!(hit_test(&square, p(50.0, 20.0), near), None);
    assert!(matches!(
        hit_test(&circle(10.0), p(40.0, 30.0), near),
        Some(Hit::Edge(_))
    ));
    let brush = Shape::Brush(Mask::from_shape(&square, 64, 64).unwrap());
    assert_eq!(hit_test(&brush, p(0.0, 0.0), near), Some(Hit::Inside));
}

#[test]
fn editing() {
    let rect = Shape::Rect {
        a: p(1.0, 2.0),
        b: p(5.0, 8.0),
    };
    for i in 0..4 {
        let old = rect.handles();
        let new = rect.with_handle_moved(i, p(20.0, 30.0)).unwrap().handles();
        assert_eq!(new[i], p(20.0, 30.0));
        assert_eq!(new[(i + 2) % 4], old[(i + 2) % 4]); // opposite corner stays
    }
    assert_eq!(rect.with_handle_moved(4, p(0.0, 0.0)), None);
    assert_eq!(rect.with_handle_moved(0, p(f64::NAN, 0.0)), None);

    let oval = circle(5.0).with_handle_moved(2, p(33.0, 37.0)).unwrap();
    assert_eq!(
        oval,
        Shape::Oval {
            center: p(30.0, 30.0),
            rx: 3.0,
            ry: 7.0
        }
    );

    let open = Shape::OpenPolygon(vec![p(0.0, 0.0), p(10.0, 0.0)]);
    let three = open.with_point_inserted(0, p(5.0, 1.0)).unwrap();
    assert_eq!(three.handles(), [p(0.0, 0.0), p(5.0, 1.0), p(10.0, 0.0)]);
    assert_eq!(three.with_point_removed(1), Some(open.clone()));
    assert_eq!(open.with_point_inserted(2, p(0.0, 0.0)), None);
    assert_eq!(rect.with_point_removed(0), None);

    let moved = open.translated(1.5, -2.0);
    assert_eq!(moved.handles(), [p(1.5, -2.0), p(11.5, -2.0)]);
    assert_eq!(circle(5.0).translated(1.0, 1.0).handles().len(), 4);
}

#[test]
fn brush_painting() {
    let mut mask = Mask::empty();
    let at = |x, y| p(x, y);
    mask.stroke(at(30.0, 30.0), at(30.0, 30.0), (5.0, 5.0), true, 64, 64);
    assert_eq!(mask, Mask::from_shape(&circle(5.0), 64, 64).unwrap());
    // Growing up and to the left keeps what was there; the frame limits the mask.
    mask.stroke(at(20.0, 30.0), at(-20.0, 30.0), (5.0, 5.0), true, 64, 64);
    assert_eq!(mask.bounds(), (0, 25, 36, 11));
    assert!((0..=35).all(|c| mask.contains(c, 30)));
    // Erasing never grows the mask.
    let before = mask.bounds();
    mask.stroke(at(30.0, 30.0), at(63.0, 63.0), (9.0, 9.0), false, 64, 64);
    assert_eq!(mask.bounds(), before);
    assert!(!mask.contains(30, 30) && mask.contains(5, 30));
    assert_eq!(Mask::new(0, 0, 2, 2, vec![1; 3]), None);
    // A mask partly outside the image counts only pixels inside it.
    let outside = Shape::Brush(Mask::new(-1, -1, 2, 2, vec![1; 4]).unwrap());
    assert_eq!(count(&outside), 1);
    // Positions and offsets at the numeric limits do not overflow.
    assert!(!outside.contains(p(1e300, -1e300)));
    assert_eq!(count(&outside.translated(1e300, -1e300)), 0);
}

#[test]
fn a_line_of_known_length_calibrates() {
    let square = Spacing::PIXELS;
    let line = |x: f64, y: f64| [Point::new(10.0, 20.0), Point::new(10.0 + x, 20.0 + y)];
    // 3, 4, 5: 50 pixels are 25 mm.
    assert_eq!(
        viewer_roi::calibrated(line(30.0, 40.0), 25.0, square),
        Some([0.5, 0.5])
    );
    // Rows twice as far apart as columns: the line is hypot(30, 80) columns long.
    let tall = Spacing::millimetres(0.7, 1.4).unwrap();
    let [col, row] = viewer_roi::calibrated(line(30.0, 40.0), 25.0, tall).unwrap();
    assert!((col - 25.0 / 7300.0_f64.sqrt()).abs() < 1e-12 && (row - 2.0 * col).abs() < 1e-12);
    // And measured again it has the length that was typed.
    let by_hand = Spacing::by_hand(col, row, true).unwrap();
    let [a, b] = line(30.0, 40.0);
    let again = viewer_roi::length(&Shape::Length { a, b }, by_hand).unwrap();
    assert!((again - 25.0).abs() < 1e-9);
    assert!(by_hand.is_by_hand() && by_hand.may_be_magnified());
    let in_patient = Spacing::by_hand(col, row, false).unwrap();
    assert!(in_patient.is_by_hand() && !in_patient.may_be_magnified());
    for (l, mm) in [
        ((0.0, 0.0), 5.0),
        ((9.0, 0.0), 0.0),
        ((9.0, 0.0), -1.0),
        ((9.0, 0.0), f64::NAN),
    ] {
        assert_eq!(viewer_roi::calibrated(line(l.0, l.1), mm, square), None);
    }
}

/// By hand: pixels of 0.5 x 0.75 mm.
#[test]
fn axes_and_perpendiculars() {
    let mm = Spacing::millimetres(0.5, 0.75).unwrap();
    // The middles of the sides are (10, 0), (12, 40), (22, 21) and (0, 19).
    let axis = Shape::Axis([
        Point::new(0.0, 0.0),
        Point::new(20.0, 0.0),
        Point::new(24.0, 42.0),
        Point::new(0.0, 38.0),
    ]);
    let found = parts(&axis, mm);
    let close = |a: f64, b: f64| assert!((a - b).abs() < 1e-12, "{a} {b}");
    assert_eq!(
        found.iter().map(|f| f.0).collect::<Vec<_>>(),
        ["Axis 1", "Axis 2"]
    );
    // 2 columns and 40 rows; 22 columns and 2 rows.
    close(found[0].1, (1.0f64 + 900.0).sqrt());
    close(found[1].1, (121.0f64 + 2.25).sqrt());
    let angle = 30f64.atan2(1.0) - 1.5f64.atan2(11.0);
    close(angle_degrees(&axis, mm).unwrap(), angle.to_degrees());

    // The line goes 30 mm across and 30 mm down, so 60 columns and 40 rows.
    let shape = Shape::Perpendicular {
        line: [Point::new(10.0, 10.0), Point::new(70.0, 50.0)],
        ends: [Point::new(30.0, 10.0), Point::new(10.0, 90.0)],
        aspect: 1.5,
    };
    // 10 mm across and nothing down: 5 mm both ways along the line. And 60 mm down: 30 mm.
    let [b, c] = shape.feet().unwrap();
    let feet = [b.x, b.y, c.x, c.y];
    for (foot, expected) in feet.into_iter().zip([20.0, 10.0 + 20.0 / 3.0, 70.0, 50.0]) {
        close(foot, expected);
    }
    let found = parts(&shape, mm);
    let half = 0.5f64.sqrt();
    for ((name, value), expected) in found.iter().zip([
        ("A", 60.0 * half),
        ("B", 10.0 * half),
        ("C", 60.0 * half),
        ("B-C", 50.0 * half),
    ]) {
        assert_eq!(*name, expected.0);
        close(*value, expected.1);
    }
    // The line is moved, and both still stand on it.
    let moved = shape.with_handle_moved(1, Point::new(70.0, 10.0)).unwrap();
    assert_eq!(moved.feet().unwrap()[0], Point::new(30.0, 10.0));
    assert_eq!(moved.feet().unwrap()[1], Point::new(10.0, 10.0));
}
