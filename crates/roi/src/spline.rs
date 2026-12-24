//! Smooth outline through the control points of a polygon.
//!
//! The curve is the one Horos draws (`spline()` and `splinePoints:` in `ROI.m`): a
//! cubic spline for x and one for y, whose parameter grows by the distance in pixels
//! between neighbouring points. One point is added before the first and one after the
//! last, and the second derivative is zero at these two:
//! - closed: the last point comes before the first, and the second after it;
//! - open: the last but one comes before the first, and the second after the last.
//!
//! Two consequences, kept so that ROIs measure the same as in Horos:
//! - A closed curve is not quite periodic. It has a slight corner at its first point,
//!   and starting the same outline at another point changes the area a little (0.4 to
//!   1 % between this and a periodic spline for the five-point test polygon).
//! - The two ends of an open curve influence each other.
//!
//! One difference: Horos stops up to 0.2 pixel before the end of an open curve, since
//! it samples at fixed steps. Here the curve ends at the last point.

use crate::Point;

/// Largest distance, in pixels, between the exact curve and the straight pieces that
/// stand for it. It does not depend on the zoom, so neither do measurements. All pieces
/// cut to the same side, so the area is too small by up to this times the length: with
/// 1e-3 it was further from the exact value than the area of Horos.
pub const CURVE_TOLERANCE: f64 = 1e-4;

/// Limit for the points added to one outline. Only outlines much larger than an image
/// reach it; they are then less accurate, but never use more memory.
const MAX_ADDED: usize = 1 << 20;

/// Points on the curve. The control points are among them, unchanged.
pub(crate) struct Curve {
    pub points: Vec<Point>,
    /// For each point, the index of the control point at or before it.
    pub from: Vec<usize>,
}

/// `None` where Horos keeps the straight outline: fewer than three points, or two
/// neighbouring points that coincide. Also for coordinates that are not finite or too
/// large to compute with. A closed curve does not repeat its first point.
pub(crate) fn curve(points: &[Point], closed: bool) -> Option<Curve> {
    let n = points.len();
    if n < 3 {
        return None;
    }
    let mut q = Vec::with_capacity(n + 3);
    q.push(if closed { points[n - 1] } else { points[n - 2] });
    q.extend_from_slice(points);
    if closed {
        q.push(points[0]);
    }
    q.push(points[1]);

    let h: Vec<f64> = q
        .windows(2)
        .map(|w| (w[1].x - w[0].x).hypot(w[1].y - w[0].y))
        .collect();
    if !h.iter().all(|d| d.is_finite() && *d > 0.0) {
        return None;
    }

    // Half the second derivative at every point, from the usual tridiagonal system,
    // solved by elimination. The diagonal dominates, so this is stable.
    let last = q.len() - 1;
    let mut c = vec![Point::new(0.0, 0.0); q.len()];
    let mut upper = vec![0.0; q.len()];
    for i in 1..last {
        let (before, after) = (h[i - 1], h[i]);
        let sum = before + after;
        let (lo, up) = (before / sum, after / sum);
        let right = |a: f64, b: f64, d: f64| 3.0 * ((d - b) / after - (b - a) / before) / sum;
        let pivot = 2.0 - lo * upper[i - 1];
        upper[i] = up / pivot;
        c[i] = Point::new(
            (right(q[i - 1].x, q[i].x, q[i + 1].x) - lo * c[i - 1].x) / pivot,
            (right(q[i - 1].y, q[i].y, q[i + 1].y) - lo * c[i - 1].y) / pivot,
        );
    }
    for i in (1..last).rev() {
        c[i] = Point::new(
            c[i].x - upper[i] * c[i + 1].x,
            c[i].y - upper[i] * c[i + 1].y,
        );
    }

    let segments = if closed { n } else { n - 1 };
    let most = (MAX_ADDED / segments).max(1) as f64;
    let mut out = Curve {
        points: Vec::with_capacity(4 * n),
        from: Vec::with_capacity(4 * n),
    };
    for i in 0..segments {
        let (p, r, d) = (q[i + 1], q[i + 2], h[i + 1]);
        let (c0, c1) = (c[i + 1], c[i + 2]);
        // A chord over a step t is at most t^2 / 8 times the second derivative away,
        // which is largest at one end of the segment.
        let bend = c0.x.hypot(c0.y).max(c1.x.hypot(c1.y));
        let steps = (d * (bend / (4.0 * CURVE_TOLERANCE)).sqrt()).ceil();
        let steps = steps.clamp(1.0, most) as u32; // NaN gives 0
        let cubic = |p: f64, r: f64, c0: f64, c1: f64, t: f64| {
            let slope = (r - p) / d - d / 3.0 * (c1 + 2.0 * c0);
            p + t * (slope + t * (c0 + t * (c1 - c0) / (3.0 * d)))
        };
        out.points.push(p);
        out.from.push(i);
        for s in 1..steps {
            let f = f64::from(s) / f64::from(steps);
            out.points.push(Point::new(
                cubic(p.x, r.x, c0.x, c1.x, f * d),
                cubic(p.y, r.y, c0.y, c1.y, f * d),
            ));
            out.from.push(i);
        }
        if !bend.is_finite() {
            return None;
        }
    }
    if !closed {
        out.points.push(points[n - 1]);
        out.from.push(n - 1);
    }
    out.points.iter().all(Point::is_finite).then_some(out)
}
