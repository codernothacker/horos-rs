//! The repulsor: a circle that pushes outlines away.
//!
//! Horos takes the nearest control point of an ROI for the size of the circle, and moves only
//! control points. A long side without one is then crossed by the circle, and stays. Here the
//! outline counts, and gets the points it needs first. The circle is round in the patient; in
//! Horos the way that a point is moved mixes both sizes of a pixel when they differ.

use viewer_roi::{Point, Roi, Shape, Spacing};

/// More control points are not added to one outline.
const MOST: usize = 1 << 12;
/// Parts of the radius: the longest way between two points beside the circle, and the
/// shortest.
const FAR: f64 = 0.5;
const CLOSE: f64 = 0.2;

/// Kinds whose outline can be pushed.
pub(crate) fn takes(roi: &Roi) -> bool {
    matches!(
        roi.shape,
        Shape::Length { .. } | Shape::OpenPolygon(_) | Shape::ClosedPolygon(_) | Shape::Pencil(_)
    )
}

/// How many columns are as wide as a row is high.
pub(crate) fn row_of(spacing: Spacing) -> f64 {
    let [col, row] = spacing.pixel();
    let ratio = row / col;
    if ratio.is_finite() && ratio > 0.0 {
        ratio
    } else {
        1.0
    }
}

/// The radius in columns for an outline at this distance, on an image of this width: so that it
/// does not touch what it does not push yet.
pub(crate) fn radius(distance: f64, width: u32) -> f64 {
    (distance * 0.8).clamp(2.0, (f64::from(width) / 2.0).max(2.0))
}

/// How far the outline is from a point, in columns.
pub(crate) fn distance(roi: &Roi, at: Point, row: f64) -> Option<f64> {
    let to_segment = |[a, b]: [Point; 2]| {
        let (ax, ay) = (a.x - at.x, (a.y - at.y) * row);
        let (dx, dy) = (b.x - a.x, (b.y - a.y) * row);
        let t = -(ax * dx + ay * dy) / (dx * dx + dy * dy);
        let t = if t.is_finite() {
            t.clamp(0.0, 1.0)
        } else {
            0.0
        };
        (ax + t * dx).hypot(ay + t * dy)
    };
    let segments = roi.outline().segments();
    segments.into_iter().map(to_segment).min_by(f64::total_cmp)
}

/// Moves the circle from one place to the other and pushes the outline. `false` when it was not
/// in the way.
pub(crate) fn push(roi: &mut Roi, from: Point, to: Point, radius: f64, row: f64) -> bool {
    let (dx, dy) = (to.x - from.x, (to.y - from.y) * row);
    let way = dx.hypot(dy);
    // So that nothing is jumped over.
    let steps = (way / (radius * FAR)).ceil().clamp(1.0, 4096.0) as u32;
    let ahead = if way > 0.0 {
        [dx / way, dy / way]
    } else {
        [0.0, -1.0]
    };
    let mut pushed = false;
    for i in 1..=steps {
        let t = f64::from(i) / f64::from(steps);
        let at = Point::new(from.x + (to.x - from.x) * t, from.y + (to.y - from.y) * t);
        pushed |= push_at(roi, at, ahead, radius, row);
    }
    pushed
}

fn push_at(roi: &mut Roi, center: Point, ahead: [f64; 2], radius: f64, row: f64) -> bool {
    match distance(roi, center, row) {
        Some(d) if d < radius * (1.0 - 1e-9) => {}
        _ => return false,
    }
    if let Some(more) = roi.refined(center, radius, radius * FAR, row, MOST) {
        *roi = more;
    }
    let (points, closed) = match &mut roi.shape {
        Shape::ClosedPolygon(p) | Shape::Pencil(p) => (p, true),
        Shape::OpenPolygon(p) => (p, false),
        // Shorter than the circle: both ends are in it or none.
        Shape::Length { a, b } => {
            let mut ends = vec![*a, *b];
            let moved = move_out(&mut ends, center, ahead, radius, row);
            [*a, *b] = [ends[0], ends[1]];
            return moved.iter().any(|m| *m);
        }
        _ => return false,
    };
    let moved = move_out(points, center, ahead, radius, row);
    // Where the outline is pushed together its points would heap up.
    let least = if closed { 3 } else { 2 };
    let mut left = points.len();
    let last = points.len() - 1;
    let mut kept: Vec<Point> = Vec::with_capacity(points.len());
    for (i, p) in points.iter().enumerate() {
        let is_end = !closed && (i == 0 || i == last);
        let close = |q: &Point| (p.x - q.x).hypot((p.y - q.y) * row) < radius * CLOSE;
        if moved[i] && !is_end && left > least && kept.last().is_some_and(close) {
            left -= 1;
            continue;
        }
        kept.push(*p);
    }
    *points = kept;
    moved.iter().any(|m| *m)
}

/// Every point inside of the circle goes to its border by the shortest way. Which ones went.
fn move_out(
    points: &mut [Point],
    center: Point,
    ahead: [f64; 2],
    radius: f64,
    row: f64,
) -> Vec<bool> {
    let out = |p: &mut Point| {
        let (dx, dy) = (p.x - center.x, (p.y - center.y) * row);
        let d = dx.hypot(dy);
        if d >= radius {
            return false;
        }
        // One in the middle goes the way of the circle.
        let [x, y] = if d > radius * 1e-6 {
            [dx / d, dy / d]
        } else {
            ahead
        };
        *p = Point::new(center.x + x * radius, center.y + y * radius / row);
        true
    };
    points.iter_mut().map(out).collect()
}
