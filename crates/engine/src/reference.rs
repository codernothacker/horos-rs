//! Reference lines and the 3D cursor.

use viewer_types::{Vec3, cross, dot};

use crate::spatial::{Refusal, SeriesGeometry, Slice, SpaceRules, nearest};

/// Planes closer to parallel than this have no line, as in Horos. Radians.
const PARALLEL: f64 = 0.01;

/// A segment in image coordinates of the image it is drawn on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Line {
    pub from: [f64; 2],
    pub to: [f64; 2],
}

/// Where the plane of `of` cuts the image `on`, clipped to both image rectangles. `None` for
/// planes within 0.01 rad of parallel, and when the images do not meet. The caller is
/// responsible for the Frame of Reference; [`reference_lines`] checks it.
pub fn reference_line(on: &Slice, of: &Slice) -> Option<Line> {
    if on.angle_to(of) < PARALLEL {
        return None;
    }
    let (n1, n2) = (on.normal(), of.normal());
    let along = cross(n1, n2);
    let length_sq = dot(along, along);
    // The point of the line nearest to the origin of `on`.
    let height = -of.distance(on.plane.origin);
    let side = cross(along, n1);
    let start: Vec3 =
        std::array::from_fn(|i| on.plane.origin[i] + side[i] * height / length_sq);
    let end: Vec3 = std::array::from_fn(|i| start[i] + along[i] / length_sq.sqrt());

    // Each image limits the parameter t of start + t * (end - start) in both directions.
    let (mut low, mut high) = (f64::NEG_INFINITY, f64::INFINITY);
    for slice in [on, of] {
        let (c0, r0, _) = slice.plane.patient_to_pixel(start);
        let (c1, r1, _) = slice.plane.patient_to_pixel(end);
        for (p0, p1, size) in [(c0, c1, slice.size[0]), (r0, r1, slice.size[1])] {
            let (min, max, step) = (-0.5, f64::from(size) - 0.5, p1 - p0);
            if step.abs() < 1e-12 {
                if p0 < min || p0 > max {
                    return None;
                }
                continue;
            }
            let (a, b) = ((min - p0) / step, (max - p0) / step);
            low = low.max(a.min(b));
            high = high.min(a.max(b));
        }
    }
    // Also false for values that are not finite. Images that only touch have no line.
    if !(high - low > 1e-9 && (high - low).is_finite()) {
        return None;
    }
    let at = |t: f64| {
        let p = std::array::from_fn(|i| start[i] + t * (end[i] - start[i]));
        let (c, r, _) = on.plane.patient_to_pixel(p);
        [c, r]
    };
    Some(Line {
        from: at(low),
        to: at(high),
    })
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ReferenceLines {
    pub current: Option<Line>,
    /// The outermost slices parallel to the current one, in series order. `None` when the
    /// current slice has no parallel neighbours.
    pub first: Option<Line>,
    pub last: Option<Line>,
}

/// Lines of `of`, whose current frame is `current`, on frame `on_index` of `on`.
pub fn reference_lines(
    on: &SeriesGeometry,
    on_index: usize,
    of: &SeriesGeometry,
    current: usize,
    rules: &SpaceRules,
) -> Result<ReferenceLines, Refusal> {
    rules.check(on, of)?;
    let image = on.slice(on_index).ok_or(Refusal::NoGeometry)?;
    let shown = *of.slice(current).ok_or(Refusal::NoGeometry)?;
    let stack: Vec<(usize, f64)> = of
        .parallel(shown, PARALLEL)
        .map(|(i, s)| (i, shown.distance(s.center())))
        .collect();
    let lowest = stack.iter().min_by(|a, b| a.1.total_cmp(&b.1));
    let highest = stack.iter().max_by(|a, b| a.1.total_cmp(&b.1));
    let ends = match (lowest, highest) {
        (Some(a), Some(b)) if a.0 != b.0 => Some((a.0.min(b.0), a.0.max(b.0))),
        _ => None,
    };
    let line = |i: usize| reference_line(image, of.slice(i)?);
    Ok(ReferenceLines {
        current: line(current),
        first: ends.and_then(|e| line(e.0)),
        last: ends.and_then(|e| line(e.1)),
    })
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CursorHit {
    pub index: usize,
    /// Image coordinate, not rounded.
    pub pixel: [f64; 2],
    /// Signed distance from the slice to the point in mm, along the slice normal.
    pub distance: f64,
}

/// The slice of `target` nearest to a point of `source`, and the point's projection on it.
/// Only slices whose image contains the projection count. Among slices at the same distance,
/// as in a dynamic series, the one nearest to `current` is taken.
///
/// Get the point from [`viewer_types::PlaneGeometry::pixel_to_patient`] and
/// [`crate::Viewport::screen_to_pixel`].
pub fn locate_point(
    point: Vec3,
    source: &SeriesGeometry,
    target: &SeriesGeometry,
    current: usize,
    rules: &SpaceRules,
) -> Result<CursorHit, Refusal> {
    if target.slices.is_empty() {
        return Err(Refusal::Empty);
    }
    rules.check(source, target)?;
    if target.slices.iter().all(Option::is_none) {
        return Err(Refusal::NoGeometry);
    }
    let project = |s: &Slice| {
        let (c, r, _) = s.plane.patient_to_pixel(point);
        [c, r]
    };
    let candidates = target
        .slices
        .iter()
        .enumerate()
        .filter_map(|(i, s)| Some((i, s.as_ref()?)))
        .filter(|(_, s)| s.contains(project(s)))
        .map(|(i, s)| (i, s.distance(point)));
    let (index, distance) = nearest(candidates, current).ok_or(Refusal::OutsideImage)?;
    rules.check_distance(target, index, distance)?;
    let slice = target.slice(index).ok_or(Refusal::NoGeometry)?;
    Ok(CursorHit {
        index,
        pixel: project(slice),
        distance,
    })
}
