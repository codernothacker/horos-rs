//! Which drawing a box with values is the nearest to, and the line to its own one where that is
//! not plain to see.

use crate::Rect;

type Point = [f64; 2];
type Line = [Point; 2];
/// From a point on an outline to a box. The middle is where it turns, if it has to go round
/// another box.
pub(crate) type Leader = [Point; 3];

/// Farther than this from its outline nobody sees that a box belongs to it. All in points.
const FAR: f64 = 12.0;
/// The next outline has to be so much farther away.
const PLAINLY: f64 = 4.0;
/// A shorter line is not seen.
const SEEN: f64 = 8.0;
/// Not more points than about this for one of `drawings` outlines.
pub(crate) fn points_of_each(drawings: usize) -> usize {
    (20_000 / drawings.max(1)).clamp(40, 400)
}

/// The part of a line in a rectangle.
fn clip(near: &Rect, [a, b]: Line) -> Option<Line> {
    let by = [b[0] - a[0], b[1] - a[1]];
    let (mut from, mut to) = (0.0_f64, 1.0_f64);
    for (i, least, most) in [(0, near.x, near.right()), (1, near.y, near.bottom())] {
        if by[i] == 0.0 {
            if !(least..=most).contains(&a[i]) {
                return None;
            }
            continue;
        }
        let ends = [(least - a[i]) / by[i], (most - a[i]) / by[i]];
        from = from.max(ends[0].min(ends[1]));
        to = to.min(ends[0].max(ends[1]));
    }
    let at = |t: f64| [a[0] + by[0] * t, a[1] + by[1] * t];
    let is_there = to >= from && at(from).iter().chain(&at(to)).all(|v| v.is_finite());
    is_there.then(|| [at(from), at(to)])
}

fn crosses(line: Line, at: &Rect) -> bool {
    clip(at, line).is_some()
}

pub(crate) fn goes_through([from, middle, to]: Leader, at: &Rect) -> bool {
    crosses([from, middle], at) || crosses([middle, to], at)
}

fn straight([from, to]: Line) -> Leader {
    let middle = [(from[0] + to[0]) / 2.0, (from[1] + to[1]) / 2.0];
    [from, middle, to]
}

fn clamp(at: &Rect, p: Point) -> Point {
    [p[0].clamp(at.x, at.right()), p[1].clamp(at.y, at.bottom())]
}

fn apart(a: Point, b: Point) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

fn distance(at: &Rect, points: &[Point]) -> f64 {
    let all = points.iter().map(|p| apart(*p, clamp(at, *p)));
    all.fold(f64::INFINITY, f64::min)
}

/// Points close together on lines, as far as they are in `room`.
pub(crate) fn trace(
    room: &Rect,
    lines: impl Iterator<Item = Line>,
    point: f64,
    most: usize,
) -> Vec<Point> {
    let lines: Vec<Line> = lines.filter_map(|l| clip(room, l)).collect();
    let length: f64 = lines.iter().map(|[a, b]| apart(*a, *b)).sum();
    let step = (length / most as f64).max(3.0 * point);
    let mut points = Vec::new();
    let mut next = 0.0;
    for [a, b] in lines {
        let long = apart(a, b);
        while next <= long {
            let t = if long > 0.0 { next / long } else { 0.0 };
            points.push([a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]);
            next += step;
        }
        next -= long;
    }
    points
}

/// The outlines of all drawings on an image, and the space that each one takes.
pub(crate) struct Outlines {
    pub all: Vec<(Vec<Point>, Option<Rect>)>,
    /// A point of the screen, mm.
    pub point: f64,
    pub room: Rect,
}

impl Outlines {
    fn is_unclear(&self, own: usize, at: &Rect, away: f64) -> bool {
        let reach = away + PLAINLY * self.point;
        let near = at.inset(-reach);
        let is_near = |b: &Rect| {
            b.x <= near.right()
                && b.right() >= near.x
                && b.y <= near.bottom()
                && b.bottom() >= near.y
        };
        away > FAR * self.point
            || self.all.iter().enumerate().any(|(i, (points, bounds))| {
                i != own && bounds.as_ref().is_some_and(is_near) && distance(at, points) < reach
            })
    }

    /// The line from the outline of a drawing to the box with its values, or None where the
    /// drawing is plainly the nearest one. Not through the `others`, when there is another way.
    /// `of` is where the drawing is when nothing of its outline is seen.
    pub fn leader(&self, own: usize, of: &Rect, at: &Rect, others: &[Rect]) -> Option<Leader> {
        let middle = [at.x + at.width / 2.0, at.y + at.height / 2.0];
        let points = &self.all[own].0;
        if points.is_empty() {
            let from = clamp(of, middle);
            return Some(straight([from, clamp(at, from)]));
        }
        if !self.is_unclear(own, at, distance(at, points)) {
            return None;
        }
        // Of a box that is on the outline itself, to a part of that beside it.
        let long = |p: &Point| {
            let long = apart(*p, clamp(at, *p));
            (long < SEEN * self.point, long)
        };
        let order = |a: &&Point, b: &&Point| {
            let (a, b) = (long(a), long(b));
            a.0.cmp(&b.0).then(a.1.total_cmp(&b.1))
        };
        let nearest = *points.iter().min_by(order)?;
        let usual = [nearest, clamp(at, nearest)];
        let is_free = |l: &Line| !others.iter().any(|o| crosses(*l, o));
        if is_free(&usual) {
            return Some(straight(usual));
        }
        let ends = |p: Point| {
            [
                clamp(at, p),
                [middle[0], at.y],
                [middle[0], at.bottom()],
                [at.x, middle[1]],
                [at.right(), middle[1]],
            ]
        };
        let from = points.iter().step_by(points.len().div_ceil(48));
        let all = from.flat_map(|p| ends(*p).map(|to| [*p, to]));
        // Nor through the box itself.
        let own = at.inset(self.point);
        let all = all.filter(|l| is_free(l) && !crosses(*l, &own));
        let best = all.min_by(|a, b| apart(a[0], a[1]).total_cmp(&apart(b[0], b[1])));
        if let Some(best) = best {
            return Some(straight(best));
        }
        // Round a corner of another box, of not too many.
        let corners = others.iter().take(40).flat_map(|o| {
            let o = o.inset(-4.0 * self.point);
            let (right, bottom) = (o.right(), o.bottom());
            [[o.x, o.y], [right, o.y], [right, bottom], [o.x, bottom]]
        });
        let corners = corners.filter(|c| clamp(&self.room, *c) == *c);
        let mut best = (straight(usual), f64::INFINITY);
        for corner in corners {
            let to = clamp(at, corner);
            if !is_free(&[corner, to]) {
                continue;
            }
            for from in points.iter().step_by(points.len().div_ceil(24)) {
                let first = [*from, corner];
                let long = apart(*from, corner) + apart(corner, to);
                if long < best.1 && is_free(&first) && !crosses(first, &own) {
                    best = ([*from, corner, to], long);
                }
            }
        }
        Some(best.0)
    }
}
