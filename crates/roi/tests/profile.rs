//! Values along lines, against positions worked out by hand and the loop of Horos.

use viewer_roi::*;
use viewer_types::{Frame, Pixels};

fn p(x: f64, y: f64) -> Point {
    Point::new(x, y)
}

fn frame(pixels: Pixels, [width, height]: [u32; 2]) -> Frame {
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

/// The value of column 7 in row 3 is 703.
fn numbered() -> Frame {
    let pixels: Vec<f32> = (0..64 * 48)
        .map(|i| (i % 64 * 100 + i / 64) as f32)
        .collect();
    frame(Pixels::Gray(pixels.into()), [64, 48])
}

fn line(a: Point, b: Point) -> Shape {
    Shape::Length { a, b }
}

fn values(shape: &Shape) -> Vec<Option<f64>> {
    let profile = profile(shape, &numbered(), Channel::Value, Spacing::PIXELS).unwrap();
    profile.samples.iter().map(|s| s.value).collect()
}

/// 3 columns of 0.5 mm and 2 rows of 2 mm: 1.5 mm by 4 mm.
#[test]
fn distances_are_those_of_the_pixels() {
    let mm = Spacing::millimetres(0.5, 2.0).unwrap();
    let shape = line(p(10.0, 20.0), p(13.0, 22.0));
    let profile = profile(&shape, &numbered(), Channel::Value, mm).unwrap();
    assert_eq!(profile.samples.len(), 4);
    let whole = 18.25_f64.sqrt();
    for (i, sample) in profile.samples.iter().enumerate() {
        let part = i as f64 / 3.0;
        assert!((sample.distance - whole * part).abs() < 1e-12);
        assert!((sample.at.x - (10.0 + i as f64)).abs() < 1e-12);
        assert!((sample.at.y - (20.0 + 2.0 * part)).abs() < 1e-12);
    }
    // Rows 20, 20.67, 21.33 and 22.
    let found: Vec<_> = profile.samples.iter().map(|s| s.value.unwrap()).collect();
    assert_eq!(found, [1020.0, 1121.0, 1221.0, 1322.0]);
    assert_eq!((profile.min, profile.max), (1020.0, 1322.0));
}

/// `BresLine` of `DCMPix.m`, which has the decision at half of a pixel.
fn as_horos([ax, ay]: [i32; 2], [bx, by]: [i32; 2]) -> Vec<[i32; 2]> {
    let (dx, dy) = ((bx - ax).abs(), (by - ay).abs());
    let (sx, sy) = (if ax > bx { -1 } else { 1 }, if ay > by { -1 } else { 1 });
    let (long, short) = (dx.max(dy), dx.min(dy));
    let mut decision = 2 * short - long;
    let mut at = [ax, ay];
    let mut out = Vec::new();
    for _ in 0..=long {
        out.push(at);
        let both = decision > 0;
        decision += if both {
            2 * short - 2 * long
        } else {
            2 * short
        };
        if dx >= dy || both {
            at[0] += sx;
        }
        if dx < dy || both {
            at[1] += sy;
        }
    }
    out
}

/// The longer side is odd, so that no place is in the middle of two pixels: there Horos stays in
/// the pixel before, whichever way it goes, and here it is always the next one.
#[test]
fn the_pixels_are_those_of_horos() {
    let ends = [
        ([5, 5], [36, 12]),
        ([36, 12], [5, 5]),
        ([40, 3], [33, 30]),
        ([2, 40], [2, 1]),
        ([2, 40], [42, 0]),
        ([10, 10], [10, 10]),
        ([60, 7], [1, 24]),
    ];
    for (a, b) in ends {
        let [from, to] = [a, b].map(|[x, y]| p(x.into(), y.into()));
        let expected: Vec<_> = (as_horos(a, b).iter())
            .map(|[x, y]| Some(f64::from(x * 100 + y)))
            .collect();
        let mut found = values(&line(from, to));
        // A click has the same pixel twice.
        if a == b {
            assert_eq!(found.pop(), found.first().copied());
        }
        assert_eq!(found, expected, "{a:?} {b:?}");
    }
}

#[test]
fn an_open_polygon_is_followed_to_its_end() {
    let shape = Shape::OpenPolygon(vec![p(3.0, 4.0), p(6.0, 4.0), p(6.0, 4.0), p(6.0, 8.0)]);
    let mm = Spacing::millimetres(2.0, 3.0).unwrap();
    let profile = profile(&shape, &numbered(), Channel::Value, mm).unwrap();
    let found: Vec<_> = profile.samples.iter().map(|s| s.value.unwrap()).collect();
    assert_eq!(
        found,
        [304.0, 404.0, 504.0, 604.0, 605.0, 606.0, 607.0, 608.0]
    );
    let distances: Vec<_> = profile.samples.iter().map(|s| s.distance).collect();
    assert_eq!(distances, [0.0, 2.0, 4.0, 6.0, 9.0, 12.0, 15.0, 18.0]);
}

/// A smooth line is sampled along its curve, whose length is measured as well.
#[test]
fn a_curve_ends_at_its_length() {
    let points = vec![p(5.0, 5.0), p(20.0, 30.0), p(40.0, 8.0), p(55.0, 40.0)];
    let roi = Roi::new(Shape::OpenPolygon(points));
    let mm = Spacing::millimetres(0.7, 0.9).unwrap();
    let profile = roi.profile(&numbered(), Channel::Value, mm).unwrap();
    let last = profile.samples.last().unwrap();
    assert!((last.distance - roi.length(mm).unwrap()).abs() < 1e-9);
    assert_eq!(last.at, p(55.0, 40.0));
    for pair in profile.samples.windows(2) {
        let step = (pair[1].at.x - pair[0].at.x).abs();
        let step = step.max((pair[1].at.y - pair[0].at.y).abs());
        assert!(step < 1.01 && pair[1].distance > pair[0].distance);
    }
}

#[test]
fn outside_there_is_nothing() {
    let found = values(&line(p(61.0, 0.0), p(66.0, 0.0)));
    assert_eq!(
        found,
        [Some(6100.0), Some(6200.0), Some(6300.0), None, None, None]
    );
    // Half a pixel belongs to the first one.
    assert_eq!(values(&line(p(-0.5, 0.0), p(-1.5, 0.0))), [Some(0.0), None]);
    let far = line(p(1e300, 0.0), p(-1e300, 0.0));
    let result = profile(&far, &numbered(), Channel::Value, Spacing::PIXELS);
    assert!(result.is_err() || result.unwrap().samples.len() <= (1 << 20) + 1);
    for shape in [
        line(p(f64::NAN, 0.0), p(1.0, 1.0)),
        line(p(-9.0, -9.0), p(-1.0, -1.0)),
        Shape::OpenPolygon(vec![p(1.0, 1.0)]),
    ] {
        let result = profile(&shape, &numbered(), Channel::Value, Spacing::PIXELS);
        assert_eq!(result, Err(StatsError::NoPixels));
    }
    let area = Shape::Rect {
        a: p(1.0, 1.0),
        b: p(5.0, 5.0),
    };
    let result = profile(&area, &numbered(), Channel::Value, Spacing::PIXELS);
    assert_eq!(result, Err(StatsError::NoLine));
}

#[test]
fn colours_have_their_own_lines() {
    let pixels: Vec<u8> = (0..8u8).flat_map(|i| [i * 10, 100, 7, 255]).collect();
    let frame = frame(Pixels::Rgba8(pixels.into()), [8, 1]);
    let of = |channel| {
        let shape = line(p(0.0, 0.0), p(7.0, 0.0));
        profile(&shape, &frame, channel, Spacing::PIXELS).unwrap()
    };
    assert_eq!((of(Channel::Red).min, of(Channel::Red).max), (0.0, 70.0));
    assert_eq!(of(Channel::Green).min, 100.0);
    let mean = of(Channel::Value).samples[4].value.unwrap();
    assert!((mean - 49.0).abs() < 1e-9);
}
