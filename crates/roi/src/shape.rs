use crate::{Layer, Mask, fill::ON_ELLIPSE};

/// Position on an image: `(column, row)`, integers at pixel centres.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

impl Point {
    pub const fn new(x: f64, y: f64) -> Self {
        Point { x, y }
    }

    pub fn is_finite(&self) -> bool {
        self.x.is_finite() && self.y.is_finite()
    }

    fn offset(self, dx: f64, dy: f64) -> Self {
        Point::new(self.x + dx, self.y + dy)
    }
}

/// Geometry of an ROI. Edits return a new shape and never change the variant.
///
/// Polygons and pencil are straight between their points here. Whether an ROI is
/// smooth is a property of the [`crate::Roi`], whose methods measure the curve.
#[derive(Clone, Debug, PartialEq)]
pub enum Shape {
    Length {
        a: Point,
        b: Point,
    },
    Angle {
        a: Point,
        vertex: Point,
        b: Point,
    },
    /// Angle between two separate lines (Horos "dynamic angle").
    Cobb {
        first: [Point; 2],
        second: [Point; 2],
    },
    /// Four points around a bone, in the order they were clicked. The lines through the middles
    /// of opposite sides are its axes, see [`axes`] (Horos "bone axis").
    Axis([Point; 4]),
    /// Two parallel lines that stand on a third one, and how far apart they are (Horos
    /// "TA-GT"). Only the far end of each is kept: [`Shape::feet`] has the other.
    Perpendicular {
        line: [Point; 2],
        ends: [Point; 2],
        /// The height of a pixel in widths of a pixel, so that the angles are right in the
        /// patient. Above 0.
        aspect: f64,
    },
    /// Any two opposite corners.
    Rect {
        a: Point,
        b: Point,
    },
    Oval {
        center: Point,
        rx: f64,
        ry: f64,
    },
    ClosedPolygon(Vec<Point>),
    OpenPolygon(Vec<Point>),
    /// Freehand outline, closed.
    Pencil(Vec<Point>),
    Point(Point),
    Text {
        at: Point,
        text: String,
    },
    Arrow {
        head: Point,
        tail: Point,
    },
    Brush(Mask),
    /// Has no handles: it is moved as a whole.
    Layer(Layer),
}

/// See [`Shape::flipped`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flip {
    /// Left and right change places.
    Horizontal,
    /// Top and bottom do.
    Vertical,
}

impl Shape {
    /// Draggable points. The index is what [`Hit::Handle`] and
    /// [`Shape::with_handle_moved`] use, and stays the same during a drag, except
    /// that an oval dragged through its centre is the same oval mirrored.
    pub fn handles(&self) -> Vec<Point> {
        match self {
            Shape::Length { a, b } => vec![*a, *b],
            Shape::Arrow { head, tail } => vec![*head, *tail],
            Shape::Angle { a, vertex, b } => vec![*a, *vertex, *b],
            Shape::Cobb { first, second } => [*first, *second].concat(),
            Shape::Axis(p) => p.to_vec(),
            Shape::Perpendicular { line, ends, .. } => [*line, *ends].concat(),
            Shape::Rect { a, b } => corners(*a, *b).to_vec(),
            Shape::Oval { center, rx, ry } => {
                corners(center.offset(-rx, -ry), center.offset(*rx, *ry)).to_vec()
            }
            Shape::ClosedPolygon(p) | Shape::OpenPolygon(p) | Shape::Pencil(p) => p.clone(),
            Shape::Point(p) => vec![*p],
            Shape::Text { at, .. } => vec![*at],
            Shape::Brush(_) | Shape::Layer(_) => Vec::new(),
        }
    }

    /// Points that the shape reaches to: its handles, or the corners of a layer. None for a
    /// brush, see [`Mask::bounds`].
    pub fn ends(&self) -> Vec<Point> {
        match self {
            Shape::Layer(layer) => layer.corners.to_vec(),
            other => other.handles(),
        }
    }

    /// Where the two lines of [`Shape::Perpendicular`] stand on the third, or beyond its ends.
    pub fn feet(&self) -> Option<[Point; 2]> {
        let Shape::Perpendicular { line, ends, aspect } = self else {
            return None;
        };
        let [a, b] = *line;
        let (dx, dy) = (b.x - a.x, (b.y - a.y) * aspect);
        let long = dx * dx + dy * dy;
        Some(ends.map(|p| {
            if long <= 0.0 {
                return a;
            }
            let along = ((p.x - a.x) * dx + (p.y - a.y) * aspect * dy) / long;
            a.offset(along * (b.x - a.x), along * (b.y - a.y))
        }))
    }

    /// Moves one handle. A rectangle keeps the opposite corner, an oval its centre.
    /// `None` if there is no such handle or `to` is not finite.
    pub fn with_handle_moved(&self, index: usize, to: Point) -> Option<Shape> {
        if !to.is_finite() {
            return None;
        }
        let mut shape = self.clone();
        match &mut shape {
            Shape::Rect { a, b } => match index {
                0 => *a = to,
                1 => (a.x, b.y) = (to.x, to.y),
                2 => *b = to,
                3 => (b.x, a.y) = (to.x, to.y),
                _ => return None,
            },
            Shape::Oval { center, rx, ry } if index < 4 => {
                (*rx, *ry) = ((to.x - center.x).abs(), (to.y - center.y).abs());
            }
            Shape::Oval { .. } | Shape::Layer(_) => return None,
            other => **other.points_mut().get_mut(index)? = to,
        }
        Some(shape)
    }

    /// Moves the whole shape. A brush mask moves by whole pixels (rounded).
    pub fn translated(&self, dx: f64, dy: f64) -> Shape {
        let mut shape = self.clone();
        match &mut shape {
            Shape::Oval { center, .. } => *center = center.offset(dx, dy),
            Shape::Brush(m) => m.translate(dx.round() as i32, dy.round() as i32),
            other => other
                .points_mut()
                .into_iter()
                .for_each(|p| *p = p.offset(dx, dy)),
        }
        shape
    }

    /// Mirrored in the box around it, so that it stays in its place. A rectangle and an oval stay
    /// as they are. Horos takes the mean of the points, which moves an outline to the side where
    /// it has fewer of them.
    pub fn flipped(&self, flip: Flip) -> Shape {
        let mut shape = self.clone();
        if let Shape::Brush(mask) = &mut shape {
            *mask = mask.flipped(flip);
            return shape;
        }
        let mut points = shape.points_mut();
        let middle = |of: fn(&Point) -> f64| {
            let all = points.iter().map(|p| of(p));
            let (low, high) = all.fold((f64::MAX, f64::MIN), |(l, h), v| (l.min(v), h.max(v)));
            low / 2.0 + high / 2.0
        };
        let (x, y) = (middle(|p| p.x), middle(|p| p.y));
        for p in &mut points {
            match flip {
                Flip::Horizontal => p.x = 2.0 * x - p.x,
                Flip::Vertical => p.y = 2.0 * y - p.y,
            }
        }
        shape
    }

    /// Adds a vertex after vertex `edge` (see [`Hit::Edge`]) of a polygon or pencil.
    pub fn with_point_inserted(&self, edge: usize, p: Point) -> Option<Shape> {
        let mut shape = self.clone();
        let points = shape
            .polygon_mut()
            .filter(|v| edge < v.len() && p.is_finite())?;
        points.insert(edge + 1, p);
        Some(shape)
    }

    /// Removes a vertex of a polygon or pencil. `None` if it is the only one.
    pub fn with_point_removed(&self, index: usize) -> Option<Shape> {
        let mut shape = self.clone();
        let points = shape
            .polygon_mut()
            .filter(|v| index < v.len() && v.len() > 1)?;
        points.remove(index);
        Some(shape)
    }

    /// Straight segments that make up the outline. An oval is approximated by 128.
    /// Empty for point, text and brush.
    pub fn segments(&self) -> Vec<[Point; 2]> {
        match self {
            Shape::Length { a, b } => vec![[*a, *b]],
            Shape::Arrow { head, tail } => vec![[*head, *tail]],
            Shape::Angle { a, vertex, b } => vec![[*a, *vertex], [*vertex, *b]],
            Shape::Cobb { first, second } => vec![*first, *second],
            Shape::Axis(p) => [chain(p, true), axes(p).to_vec()].concat(),
            Shape::Perpendicular { line, ends, .. } => {
                let [a, b] = self.feet().unwrap_or(*ends);
                vec![*line, [a, ends[0]], [b, ends[1]]]
            }
            Shape::Rect { a, b } => chain(&corners(*a, *b), true),
            Shape::Oval { center, rx, ry } => {
                let ring: Vec<Point> = (0..128)
                    .map(|i| {
                        let (s, c) = (f64::from(i) * std::f64::consts::TAU / 128.0).sin_cos();
                        center.offset(rx * c, ry * s)
                    })
                    .collect();
                chain(&ring, true)
            }
            Shape::OpenPolygon(p) => chain(p, false),
            Shape::ClosedPolygon(p) | Shape::Pencil(p) => chain(p, true),
            Shape::Layer(layer) => chain(&layer.corners, true),
            Shape::Point(_) | Shape::Text { .. } | Shape::Brush(_) => Vec::new(),
        }
    }

    /// Whether a position is inside, by the crate's pixel-inclusion rule applied to a
    /// position instead of a pixel centre. Always `false` for an open polygon and
    /// for shapes without area.
    pub fn contains(&self, p: Point) -> bool {
        match self {
            Shape::Rect { a, b } => {
                (a.x.min(b.x)..a.x.max(b.x)).contains(&p.x)
                    && (a.y.min(b.y)..a.y.max(b.y)).contains(&p.y)
            }
            Shape::Oval { center, rx, ry } => {
                let (u, v) = ((p.x - center.x) / rx, (p.y - center.y) / ry);
                u * u + v * v <= ON_ELLIPSE
            }
            Shape::ClosedPolygon(_) | Shape::Pencil(_) | Shape::Layer(_) => {
                self.segments().iter().fold(false, |inside, &[a, b]| {
                    let (t, u) = if a.y <= b.y { (a, b) } else { (b, a) };
                    let crosses = t.y <= p.y
                        && p.y < u.y
                        && t.x + (p.y - t.y) * ((u.x - t.x) / (u.y - t.y)) <= p.x;
                    inside ^ crosses
                })
            }
            Shape::Brush(m) => {
                p.is_finite() && m.contains((p.x + 0.5).floor() as i64, (p.y + 0.5).floor() as i64)
            }
            _ => false,
        }
    }

    fn points_mut(&mut self) -> Vec<&mut Point> {
        match self {
            Shape::Length { a, b } | Shape::Rect { a, b } => vec![a, b],
            Shape::Arrow { head, tail } => vec![head, tail],
            Shape::Angle { a, vertex, b } => vec![a, vertex, b],
            Shape::Cobb { first, second } => first.iter_mut().chain(second).collect(),
            Shape::Axis(p) => p.iter_mut().collect(),
            Shape::Perpendicular { line, ends, .. } => line.iter_mut().chain(ends).collect(),
            Shape::ClosedPolygon(p) | Shape::OpenPolygon(p) | Shape::Pencil(p) => {
                p.iter_mut().collect()
            }
            Shape::Point(p) | Shape::Text { at: p, .. } => vec![p],
            Shape::Oval { center, .. } => vec![center],
            Shape::Layer(layer) => layer.corners.iter_mut().collect(),
            Shape::Brush(_) => Vec::new(),
        }
    }

    fn polygon_mut(&mut self) -> Option<&mut Vec<Point>> {
        match self {
            Shape::ClosedPolygon(p) | Shape::OpenPolygon(p) | Shape::Pencil(p) => Some(p),
            _ => None,
        }
    }
}

/// The two axes of [`Shape::Axis`], from the middle of one side to that of the opposite one:
/// first from the side between the first two points.
pub fn axes([a, b, c, d]: &[Point; 4]) -> [[Point; 2]; 2] {
    let middle = |p: &Point, q: &Point| Point::new((p.x + q.x) / 2.0, (p.y + q.y) / 2.0);
    [[middle(a, b), middle(c, d)], [middle(b, c), middle(d, a)]]
}

fn corners(a: Point, b: Point) -> [Point; 4] {
    [a, Point::new(a.x, b.y), b, Point::new(b.x, a.y)]
}

fn chain(points: &[Point], closed: bool) -> Vec<[Point; 2]> {
    let mut out: Vec<_> = points.windows(2).map(|w| [w[0], w[1]]).collect();
    if let (true, [first, _, .., last]) = (closed, points) {
        out.push([*last, *first]);
    }
    out
}

/// How image pixels map to the screen, and how close counts as a hit.
#[derive(Clone, Copy, Debug)]
pub struct HitParams {
    /// Screen units per image column.
    pub scale_x: f64,
    /// Screen units per image row. Differs from `scale_x` when pixels are not square.
    pub scale_y: f64,
    /// Hit distance in screen units.
    pub radius: f64,
}

impl HitParams {
    /// Offset of `q` from `p` on the screen.
    fn screen(&self, q: Point, p: Point) -> (f64, f64) {
        ((q.x - p.x) * self.scale_x, (q.y - p.y) * self.scale_y)
    }

    /// Index of the smallest distance within reach.
    fn nearest(&self, distances: impl Iterator<Item = f64>) -> Option<usize> {
        distances
            .enumerate()
            .filter(|(_, d)| *d <= self.radius)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(i, _)| i)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
    /// Index into [`Shape::handles`].
    Handle(usize),
    /// Index into [`Shape::segments`]; for polygons also the vertex it starts at.
    Edge(usize),
    Inside,
}

/// What lies at `p`: the nearest handle in reach, else the nearest edge, else inside.
/// The extent of text is not known here; only its anchor can be hit.
pub fn hit_test(shape: &Shape, p: Point, params: HitParams) -> Option<Hit> {
    nearest_handle(shape, p, params)
        .map(Hit::Handle)
        .or_else(|| nearest_edge(shape, p, params).map(Hit::Edge))
        .or_else(|| shape.contains(p).then_some(Hit::Inside))
}

pub(crate) fn nearest_handle(shape: &Shape, p: Point, params: HitParams) -> Option<usize> {
    let distance = |h: Point| {
        let (x, y) = params.screen(h, p);
        x.hypot(y)
    };
    params.nearest(shape.handles().into_iter().map(distance))
}

pub(crate) fn nearest_edge(shape: &Shape, p: Point, params: HitParams) -> Option<usize> {
    let distance = |[a, b]: [Point; 2]| {
        let ((ax, ay), (bx, by)) = (params.screen(a, p), params.screen(b, p));
        let (dx, dy) = (bx - ax, by - ay);
        let len2 = dx * dx + dy * dy;
        let t = if len2 > 0.0 {
            (-(ax * dx + ay * dy) / len2).clamp(0.0, 1.0)
        } else {
            0.0
        };
        (ax + t * dx).hypot(ay + t * dy)
    };
    params.nearest(shape.segments().into_iter().map(distance))
}
