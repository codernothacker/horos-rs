//! A smooth curve through points, measured by its length, with a frame that does not twist.

use std::fmt;

use viewer_types::{Vec3, cross, dot};

use crate::math::{along, finite, integrate, length, reject, root, scale, sub, turn, unit};
use crate::measure::CentrelineMm;

/// More points are refused.
pub const MAX_POINTS: usize = 1024;
/// Neighbouring points that are closer than this count as equal, mm.
pub const MIN_POINT_DISTANCE_MM: f64 = 0.01;
/// Points further from the origin of patient space than this in any axis are refused, mm.
pub const MAX_COORDINATE_MM: f64 = 1e5;
/// Longer paths are refused, mm.
pub const MAX_LENGTH_MM: f64 = 1e4;
/// The length along the path is that of the curve to better than this, mm. This says nothing
/// about how well the curve follows the vessel, which depends on the points.
pub const LENGTH_TOLERANCE_MM: f64 = 1e-3;
/// A bend with a smaller radius cannot be followed and is refused, mm.
pub const MIN_BEND_RADIUS_MM: f64 = 0.01;

/// Largest distance between two knots, mm.
const KNOT_STEP: f64 = 2.0;
/// Largest turn between two knots, radians.
const KNOT_TURN: f64 = 0.1;
/// Pieces of every span to begin with, so that no loop is overlooked. The direction of a cubic
/// turns by less than a full circle.
const FIRST_PIECES: u32 = 8;

/// Points are counted from 0. No message holds a coordinate.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum PathError {
    #[error("a path needs at least two points")]
    TooFewPoints,
    #[error("a path has at most {MAX_POINTS} points")]
    TooManyPoints,
    #[error("there is no point {0}")]
    NoSuchPoint(usize),
    #[error("point {0} is not a position in patient space")]
    BadPoint(usize),
    #[error("points {0} and {next} are at the same place", next = .0 + 1)]
    EqualPoints(usize),
    #[error("the path turns back on itself between points {0} and {next}", next = .0 + 1)]
    TooSharp(usize),
    #[error("the path is longer than ten metres")]
    TooLong,
}

/// A cubic from one point to the next: `a + b v + c v^2 + d v^3` for `v` in `0..=end`.
#[derive(Clone, Copy)]
struct Span {
    a: Vec3,
    b: Vec3,
    c: Vec3,
    d: Vec3,
    end: f64,
}

impl Span {
    fn point(&self, v: f64) -> Vec3 {
        std::array::from_fn(|i| self.a[i] + v * (self.b[i] + v * (self.c[i] + v * self.d[i])))
    }

    fn velocity(&self, v: f64) -> Vec3 {
        std::array::from_fn(|i| self.b[i] + v * (2.0 * self.c[i] + v * 3.0 * self.d[i]))
    }

    fn acceleration(&self, v: f64) -> Vec3 {
        std::array::from_fn(|i| 2.0 * self.c[i] + v * 6.0 * self.d[i])
    }

    fn arc(&self, from: f64, to: f64) -> f64 {
        integrate(|v| length(self.velocity(v)), from, to)
    }
}

/// The curve in small pieces, each of which turns very little.
#[derive(Clone, Copy)]
struct Knot {
    /// The piece after this knot runs from `v` to `to` on this span.
    span: usize,
    v: f64,
    to: f64,
    arc: f64,
    point: Vec3,
    tangent: Vec3,
    normal: Vec3,
}

/// A place on the curve: a piece and the parameter of its span.
#[derive(Clone, Copy, Debug)]
pub(crate) struct At {
    pub piece: usize,
    pub v: f64,
}

/// The curve at one position. The three directions are unit vectors at right angles, and
/// `binormal` is `tangent` x `normal`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PathFrame {
    /// Position along the path from its start, mm.
    pub arc: f64,
    pub point: Vec3,
    pub tangent: Vec3,
    pub normal: Vec3,
    pub binormal: Vec3,
    /// Points to the centre of the bend; its length is one over the radius, 1/mm.
    pub curvature: Vec3,
}

/// A smooth curve through all its points, in patient space.
///
/// It is the cubic spline with continuous curvature whose parameter is the distance between
/// the points; two points give a straight line. Moving one point changes the whole curve, but
/// quickly less with every further point.
///
/// Positions along the path ("arc") are millimetres from the first point. They follow the
/// curve to [`LENGTH_TOLERANCE_MM`].
#[derive(Clone)]
pub struct Path {
    points: Vec<Vec3>,
    spans: Vec<Span>,
    /// One more than there are pieces.
    knots: Vec<Knot>,
    /// Position of every point along the path.
    point_arcs: Vec<f64>,
}

/// Without coordinates, which do not belong in a log.
impl fmt::Debug for Path {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Path")
            .field("points", &self.points.len())
            .field("length_mm", &self.length().mm())
            .finish_non_exhaustive()
    }
}

pub(crate) fn check_point(index: usize, p: Vec3) -> Result<(), PathError> {
    if finite(p) && p.iter().all(|v| v.abs() <= MAX_COORDINATE_MM) {
        Ok(())
    } else {
        Err(PathError::BadPoint(index))
    }
}

/// All that is refused about points before a curve is laid through them, except that there may
/// be fewer than two.
pub(crate) fn check_points(points: &[Vec3]) -> Result<(), PathError> {
    if points.len() > MAX_POINTS {
        return Err(PathError::TooManyPoints);
    }
    for (i, p) in points.iter().enumerate() {
        check_point(i, *p)?;
    }
    match points
        .windows(2)
        .position(|w| length(sub(w[1], w[0])) < MIN_POINT_DISTANCE_MM)
    {
        Some(i) => Err(PathError::EqualPoints(i)),
        None => Ok(()),
    }
}

/// The cubic spline through at least two points. The curvature vector is constant over the
/// first and the last span, so that a path through points on an arc goes on as an arc.
fn spline(points: &[Vec3]) -> Vec<Span> {
    let n = points.len();
    let h: Vec<f64> = points.windows(2).map(|w| length(sub(w[1], w[0]))).collect();
    let slope: Vec<Vec3> = (0..n - 1)
        .map(|i| scale(sub(points[i + 1], points[i]), 1.0 / h[i]))
        .collect();
    // Second derivatives at the points, from a tridiagonal system for the inner ones.
    let mut second = vec![[0.0; 3]; n];
    if n > 2 {
        let inner = n - 2;
        let mut factor = vec![0.0; inner];
        for i in 0..inner {
            let mut diagonal = 2.0 * (h[i] + h[i + 1]);
            if i == 0 {
                diagonal += h[0];
            }
            if i + 1 == inner {
                diagonal += h[i + 1];
            }
            let mut right = scale(sub(slope[i + 1], slope[i]), 6.0);
            if i > 0 {
                diagonal -= h[i] * factor[i - 1];
                right = along(right, second[i], -h[i]);
            }
            factor[i] = h[i + 1] / diagonal;
            second[i + 1] = scale(right, 1.0 / diagonal);
        }
        for i in (0..inner - 1).rev() {
            second[i + 1] = along(second[i + 1], second[i + 2], -factor[i]);
        }
        second[0] = second[1];
        second[n - 1] = second[n - 2];
    }
    (0..n - 1)
        .map(|i| {
            let (m0, m1) = (second[i], second[i + 1]);
            Span {
                a: points[i],
                b: std::array::from_fn(|k| slope[i][k] - h[i] * (2.0 * m0[k] + m1[k]) / 6.0),
                c: scale(m0, 0.5),
                d: scale(sub(m1, m0), 1.0 / (6.0 * h[i])),
                end: h[i],
            }
        })
        .collect()
}

/// Carries a normal from one place on the curve to a near one without turning it about the
/// curve: two reflections, as in Wang and others, "Computation of rotation minimizing frames",
/// ACM Transactions on Graphics 27 (2008).
fn carry(normal: Vec3, from: (Vec3, Vec3), to: (Vec3, Vec3)) -> Vec3 {
    let reflect = |v: Vec3, across: Vec3| {
        let square = dot(across, across);
        if square > 1e-24 {
            along(v, across, -2.0 * dot(v, across) / square)
        } else {
            v
        }
    };
    let step = sub(to.0, from.0);
    let (n, t) = (reflect(normal, step), reflect(from.1, step));
    let n = reflect(n, sub(to.1, t));
    // Rounding must not add up over a long path.
    unit(reject(n, to.1)).unwrap_or(normal)
}

/// A direction across `tangent`: the part of `wanted` across it, or, when that is missing or
/// (nearly) along the path, of the patient axis furthest from it.
fn first_normal(tangent: Vec3, wanted: Option<Vec3>) -> Vec3 {
    if let Some(w) = wanted.filter(|w| finite(*w)).and_then(unit) {
        let across = reject(w, tangent);
        if length(across) > 1e-3
            && let Some(n) = unit(across)
        {
            return n;
        }
    }
    let axis = (0..3)
        .min_by(|a, b| tangent[*a].abs().total_cmp(&tangent[*b].abs()))
        .unwrap_or(0);
    let mut e = [0.0; 3];
    e[axis] = 1.0;
    unit(reject(e, tangent)).unwrap_or(e)
}

impl Path {
    /// `reference` is the wanted direction across the path at its start, for instance the
    /// normal of the view the points were set in. It becomes the horizontal direction of the
    /// straightened view. Without one, or when it runs along the path, it is the patient axis
    /// that is furthest from the direction of the path. That choice can change suddenly while
    /// a point is moved, so an application should give a reference.
    pub fn new(points: &[Vec3], reference: Option<Vec3>) -> Result<Self, PathError> {
        check_points(points)?;
        if points.len() < 2 {
            return Err(PathError::TooFewPoints);
        }
        let chords: f64 = points.windows(2).map(|w| length(sub(w[1], w[0]))).sum();
        if chords > MAX_LENGTH_MM {
            return Err(PathError::TooLong);
        }
        let spans = spline(points);
        let mut knots: Vec<Knot> = Vec::new();
        let mut point_arcs = vec![0.0];
        let mut arc = 0.0;
        for (index, span) in spans.iter().enumerate() {
            let direction = |v: f64| unit(span.velocity(v)).ok_or(PathError::TooSharp(index));
            let step = span.end / f64::from(FIRST_PIECES);
            for piece in 0..FIRST_PIECES {
                let end = if piece + 1 == FIRST_PIECES {
                    span.end
                } else {
                    step * f64::from(piece + 1)
                };
                // Ends of pieces still to do, the nearest last.
                let mut ends = vec![end];
                let mut from = step * f64::from(piece);
                let mut tangent = direction(from)?;
                while let Some(&to) = ends.last() {
                    let long = span.arc(from, to);
                    let after = direction(to)?;
                    let middle = direction((from + to) / 2.0)?;
                    let bend = dot(tangent, middle)
                        .min(dot(middle, after))
                        .clamp(-1.0, 1.0);
                    let turned = 2.0 * bend.acos();
                    if turned > KNOT_TURN && long < MIN_BEND_RADIUS_MM * KNOT_TURN {
                        return Err(PathError::TooSharp(index));
                    }
                    if turned > KNOT_TURN || long > KNOT_STEP {
                        ends.push((from + to) / 2.0);
                        continue;
                    }
                    knots.push(Knot {
                        span: index,
                        v: from,
                        to,
                        arc,
                        point: span.point(from),
                        tangent,
                        normal: [0.0; 3],
                    });
                    arc += long;
                    if arc > MAX_LENGTH_MM {
                        return Err(PathError::TooLong);
                    }
                    (from, tangent) = (to, after);
                    ends.pop();
                }
            }
            point_arcs.push(arc);
        }
        // There is at least one span.
        let last = spans.len() - 1;
        let span = &spans[last];
        knots.push(Knot {
            span: last,
            v: span.end,
            to: span.end,
            arc,
            point: span.point(span.end),
            tangent: unit(span.velocity(span.end)).ok_or(PathError::TooSharp(last))?,
            normal: [0.0; 3],
        });
        knots[0].normal = first_normal(knots[0].tangent, reference);
        for i in 1..knots.len() {
            let (a, b) = (knots[i - 1], knots[i]);
            knots[i].normal = carry(a.normal, (a.point, a.tangent), (b.point, b.tangent));
        }
        Ok(Self {
            points: points.to_vec(),
            spans,
            knots,
            point_arcs,
        })
    }

    pub fn points(&self) -> &[Vec3] {
        &self.points
    }

    /// Along the curve from the first point to the last.
    pub fn length(&self) -> CentrelineMm {
        CentrelineMm(self.end())
    }

    pub(crate) fn end(&self) -> f64 {
        self.knots[self.knots.len() - 1].arc
    }

    /// Between two positions, along the curve. Positions beyond an end count as that end.
    pub fn length_between(&self, a: f64, b: f64) -> CentrelineMm {
        CentrelineMm((self.clamp(a) - self.clamp(b)).abs())
    }

    fn clamp(&self, arc: f64) -> f64 {
        if arc.is_nan() {
            0.0
        } else {
            arc.clamp(0.0, self.end())
        }
    }

    /// Position of a point along the path.
    pub fn arc_of_point(&self, index: usize) -> Option<f64> {
        self.point_arcs.get(index).copied()
    }

    /// Where a new point at this position belongs: before the point with this index.
    pub fn insert_index(&self, arc: f64) -> usize {
        let arc = self.clamp(arc);
        self.point_arcs
            .partition_point(|a| *a <= arc)
            .clamp(1, self.points.len() - 1)
    }

    /// The curve at a position, which is taken as the nearest end when it is beyond one.
    pub fn at(&self, arc: f64) -> PathFrame {
        self.frame(self.find(self.clamp(arc)))
    }

    /// The nearest place on the curve, and how far away it is, mm.
    pub fn nearest(&self, patient: Vec3) -> Option<(PathFrame, f64)> {
        if !finite(patient) {
            return None;
        }
        self.closest(patient, None)
            .into_iter()
            .map(|at| self.frame(at))
            .map(|f| (f, length(sub(patient, f.point))))
            .min_by(|a, b| a.1.total_cmp(&b.1))
    }

    /// The smallest radius of the curve and its position. `None` for a straight line.
    pub fn tightest_bend(&self) -> Option<(f64, f64)> {
        (0..self.knots.len())
            .map(|k| self.frame(self.at_knot(k)))
            .map(|f| (f.arc, 1.0 / length(f.curvature)))
            .filter(|(_, radius)| *radius < 1e9)
            .min_by(|a, b| a.1.total_cmp(&b.1))
    }

    /// A direction across the line from the first point to the last, for the stretched view:
    /// the one that is `radians` about that line from the reference direction of the path.
    pub fn projection_direction(&self, radians: f64) -> Vec3 {
        let (first, last) = (&self.knots[0], &self.knots[self.knots.len() - 1]);
        // For a closed path its direction at the start.
        let chord = sub(last.point, first.point);
        let axis = if length(chord) > MIN_POINT_DISTANCE_MM {
            unit(chord).unwrap_or(first.tangent)
        } else {
            first.tangent
        };
        let angle = if radians.is_finite() { radians } else { 0.0 };
        turn(first_normal(axis, Some(first.normal)), axis, angle)
    }

    pub(crate) fn knot_count(&self) -> usize {
        self.knots.len()
    }

    pub(crate) fn at_knot(&self, k: usize) -> At {
        let last = self.knots.len() - 2;
        if k > last {
            At {
                piece: last,
                v: self.knots[last].to,
            }
        } else {
            At {
                piece: k,
                v: self.knots[k].v,
            }
        }
    }

    pub(crate) fn piece_end(&self, piece: usize) -> At {
        At {
            piece,
            v: self.knots[piece].to,
        }
    }

    /// Position, point and unit tangent at a knot, without computing.
    pub(crate) fn knot(&self, k: usize) -> (f64, Vec3, Vec3) {
        let k = &self.knots[k];
        (k.arc, k.point, k.tangent)
    }

    /// `arc` is within the path.
    pub(crate) fn find(&self, arc: f64) -> At {
        let piece = self
            .knots
            .partition_point(|k| k.arc <= arc)
            .saturating_sub(1)
            .min(self.knots.len() - 2);
        let (k, next) = (&self.knots[piece], self.knots[piece + 1].arc);
        let span = &self.spans[k.span];
        let target = arc - k.arc;
        let guess = k.v + (k.to - k.v) * target / (next - k.arc);
        let v = root(
            |v| (span.arc(k.v, v) - target, length(span.velocity(v))),
            k.v,
            k.to,
            guess,
        );
        At { piece, v }
    }

    /// The part of the curve's length in the plane across `direction`, from the start of a
    /// piece to a place on it.
    pub(crate) fn projected_arc(&self, at: At, direction: Vec3) -> f64 {
        let k = &self.knots[at.piece];
        let span = &self.spans[k.span];
        integrate(|v| length(reject(span.velocity(v), direction)), k.v, at.v)
    }

    /// The place on a piece with the given [`Self::projected_arc`]; `whole` is that of the
    /// piece.
    pub(crate) fn find_projected(
        &self,
        piece: usize,
        target: f64,
        whole: f64,
        direction: Vec3,
    ) -> At {
        let k = &self.knots[piece];
        let span = &self.spans[k.span];
        let part = if whole > 0.0 { target / whole } else { 0.0 };
        let v = root(
            |v| {
                (
                    self.projected_arc(At { piece, v }, direction) - target,
                    length(reject(span.velocity(v), direction)),
                )
            },
            k.v,
            k.to,
            k.v + (k.to - k.v) * part,
        );
        At { piece, v }
    }

    pub(crate) fn frame(&self, at: At) -> PathFrame {
        let k = &self.knots[at.piece];
        let span = &self.spans[k.span];
        let (point, velocity) = (span.point(at.v), span.velocity(at.v));
        let tangent = unit(velocity).unwrap_or(k.tangent);
        let normal = carry(k.normal, (k.point, k.tangent), (point, tangent));
        PathFrame {
            arc: k.arc + span.arc(k.v, at.v),
            point,
            tangent,
            normal,
            binormal: cross(tangent, normal),
            curvature: scale(
                reject(span.acceleration(at.v), tangent),
                1.0 / dot(velocity, velocity),
            ),
        }
    }

    /// Places where the distance to a point is smallest, at least one. With `direction`, only
    /// the distance across it counts. The number is limited, so that a point in the middle of
    /// a circle does not take long.
    pub(crate) fn closest(&self, p: Vec3, direction: Option<Vec3>) -> Vec<At> {
        const MOST: usize = 64;
        let flat = |v: Vec3| match direction {
            Some(d) => reject(v, d),
            None => v,
        };
        // Negative while the point is still ahead.
        let behind = |point: Vec3, tangent: Vec3| -dot(flat(sub(p, point)), flat(tangent));
        let state: Vec<(f64, f64)> = self
            .knots
            .iter()
            .map(|k| (behind(k.point, k.tangent), length(flat(sub(p, k.point)))))
            .collect();
        let last = self.knots.len() - 2;
        let mut found: Vec<(f64, At, bool)> = Vec::new();
        if state[0].0 >= 0.0 {
            found.push((state[0].1, self.at_knot(0), false));
        }
        if state[last + 1].0 <= 0.0 {
            found.push((state[last + 1].1, self.at_knot(last + 1), false));
        }
        for piece in 0..=last {
            let (a, b) = (state[piece], state[piece + 1]);
            if a.0 <= 0.0 && b.0 >= 0.0 {
                found.push((a.1.min(b.1), self.at_knot(piece), true));
            }
        }
        found.sort_by(|a, b| a.0.total_cmp(&b.0));
        // Between two knots the distance cannot fall by more than their distance.
        let limit = found.first().map_or(0.0, |f| f.0) + KNOT_STEP;
        found
            .into_iter()
            .take_while(|f| f.0 <= limit)
            .take(MOST)
            .map(|(_, at, inside)| {
                if !inside {
                    return at;
                }
                let k = &self.knots[at.piece];
                let span = &self.spans[k.span];
                let v = root(
                    |v| {
                        let velocity = flat(span.velocity(v));
                        let to = flat(sub(p, span.point(v)));
                        let slope = dot(velocity, velocity) - dot(to, span.acceleration(v));
                        (-dot(to, velocity), slope)
                    },
                    k.v,
                    k.to,
                    (k.v + k.to) / 2.0,
                );
                At { piece: at.piece, v }
            })
            .collect()
    }
}
