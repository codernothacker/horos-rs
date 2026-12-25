//! The pixel values under a line ("Plot" in Horos).

use crate::stats::Values;
use crate::{Channel, Point, Shape, Spacing, StatsError};
use viewer_types::Frame;

/// Longer lines, which no image has, get larger steps.
const MAX_STEPS: f64 = (1 << 20) as f64;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sample {
    /// Where on the line.
    pub at: Point,
    /// From its start, in the unit of the spacing.
    pub distance: f64,
    /// As it is stored for the pixel that this place is in, not interpolated. `None` outside the
    /// image, where Horos plots 0, and when the pixel has no finite value.
    pub value: Option<f64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Profile {
    /// In order along the line. Never empty.
    pub samples: Vec<Sample>,
    /// Of the samples with a value.
    pub min: f64,
    pub max: f64,
}

/// Values along a length or an open polygon.
///
/// The steps are those of Horos (`BresLine` in `DCMPix.m`): one pixel along the axis in which
/// the line goes further, so a line of 30 columns and 40 rows has 41 samples and none is of a
/// pixel that another one has. What differs from there: the steps begin at the end of the line
/// instead of at the middle of its pixel, and an open polygon is followed to its end.
pub fn profile(
    shape: &Shape,
    frame: &Frame,
    channel: Channel,
    spacing: Spacing,
) -> Result<Profile, StatsError> {
    if !matches!(shape, Shape::Length { .. } | Shape::OpenPolygon(_)) {
        return Err(StatsError::NoLine);
    }
    let values = Values::new(shape, frame, channel)?;
    let value = |p: Point| {
        let [col, row] = [p.x, p.y].map(|v| (v + 0.5).floor());
        let inside = |v: f64, size: u32| (0.0..f64::from(size)).contains(&v);
        let ok = inside(col, frame.width) && inside(row, frame.height);
        let at = ok.then(|| row as usize * frame.width as usize + col as usize)?;
        let value = f64::from(values.at(at)) / values.scale;
        value.is_finite().then_some(value)
    };
    let segments = shape.segments();
    let steps_of = |[a, b]: [Point; 2]| (b.x - a.x).abs().max((b.y - a.y).abs());
    let all: f64 = segments.iter().map(|s| steps_of(*s)).sum();
    let Some(first) = segments.first().filter(|_| all.is_finite()) else {
        return Err(StatsError::NoPixels);
    };
    let count = all.round().clamp(1.0, MAX_STEPS);
    let step = all / count;
    let mut samples = vec![Sample {
        at: first[0],
        distance: 0.0,
        value: value(first[0]),
    }];
    let (mut steps_before, mut distance_before) = (0.0, 0.0);
    for (i, &[a, b]) in segments.iter().enumerate() {
        let (steps, length) = (steps_of([a, b]), spacing.distance([a, b]));
        let is_last = i + 1 == segments.len();
        loop {
            let next = samples.len() as f64;
            // The last sample is the end, whatever has been rounded.
            let end = is_last && next >= count;
            let along = next * step - steps_before;
            if next > count || !end && along > steps {
                break;
            }
            let part = if end || steps == 0.0 {
                1.0
            } else {
                along / steps
            };
            let at = Point::new(a.x + (b.x - a.x) * part, a.y + (b.y - a.y) * part);
            samples.push(Sample {
                at,
                distance: distance_before + length * part,
                value: value(at),
            });
        }
        steps_before += steps;
        distance_before += length;
    }
    let found = samples.iter().filter_map(|s| s.value);
    let (min, max) = found.fold((f64::INFINITY, f64::NEG_INFINITY), |(low, high), v| {
        (low.min(v), high.max(v))
    });
    if min > max {
        return Err(StatsError::NoPixels);
    }
    Ok(Profile { samples, min, max })
}
