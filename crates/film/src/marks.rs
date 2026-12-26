//! Measurements and drawings of the user over an image.
//!
//! Their places are places in the image, so they turn, flip and grow with it. Lines and text
//! have sizes in points of the screen; how large a point is on the paper follows the size of
//! the text in the corners.
//!
//! Where the text beside a drawing goes does not depend on the pixels of the image nor on the
//! resolution. So [`crate::Film::unseen`] knows before printing what has no room.

use crate::cell::{LINE, Style, Writer};
use crate::draw::Op;
use crate::leaders::{Leader, Outlines, goes_through, points_of_each, trace};
use crate::paper::Rect;
use crate::text::Typesetter;
use std::sync::Arc;
use viewer_engine::Affine2;

const BLACK: [u8; 3] = [0; 3];
/// Points in the font size of the text in the corners, as in the viewer.
const POINTS: f64 = 11.5;
/// Smaller letters cannot be read on paper, mm.
const LEAST: f64 = 1.0;
/// How dark the box of a text is, as in the viewer.
const GROUND: f64 = 215.0 / 255.0;

/// One of the drawings of an ROI, at image coordinates as in [`viewer_engine`]: whole numbers
/// are the middles of pixels.
#[derive(Clone, Debug, PartialEq)]
pub enum Mark {
    /// From point to point.
    Line {
        points: Vec<[f64; 2]>,
        closed: bool,
        ends: Ends,
        dashed: bool,
        /// In points.
        width: f64,
        color: [u8; 3],
        /// From 0 to 1.
        alpha: f64,
    },
    /// A dot with a circle around it.
    Ring {
        at: [f64; 2],
        width: f64,
        color: [u8; 3],
        alpha: f64,
    },
    /// Beside and below its point.
    Text {
        at: [f64; 2],
        text: String,
        /// Font size in points.
        size: f64,
        color: [u8; 3],
    },
    /// Whole pixels.
    Area {
        /// Column and row of the first one.
        at: [i32; 2],
        size: [u32; 2],
        /// Row by row, 0 where it is not covered.
        inside: Arc<[u8]>,
        color: [u8; 3],
        alpha: f64,
    },
    /// Name and values in a box, where they are in the way of nothing.
    Label {
        /// What they belong to.
        around: Vec<[f64; 2]>,
        lines: Vec<String>,
        color: [u8; 3],
        /// The way in the image from the usual place to where the user has put them.
        moved: Option<[f64; 2]>,
    },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Ends {
    #[default]
    Plain,
    /// A short line across each end.
    Across,
    /// An arrow at the last point.
    Arrow,
}

/// Drawings that are not on the paper as they should be.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Unseen {
    /// Beside the part of the image that is shown.
    pub outside: usize,
    /// There is no room for their text.
    pub no_room: usize,
}

impl std::ops::AddAssign for Unseen {
    fn add_assign(&mut self, other: Self) {
        self.outside += other.outside;
        self.no_room += other.no_room;
    }
}

/// Texts for which no room was found on an image, after which it is not looked for any more. All
/// that are missing are counted.
const TRIED: usize = 50;

/// Where the text beside a drawing goes.
pub(crate) struct Placed {
    /// Of these marks.
    of: usize,
    pub rect: Rect,
    size: f64,
    lines: Vec<String>,
    color: [u8; 3],
    /// From its drawing, where that is not plainly the nearest one.
    leader: Option<Leader>,
}

/// The cell of an image.
pub(crate) struct Place<'a> {
    pub rect: Rect,
    /// Pixels to mm in the cell.
    pub to_paper: Affine2,
    /// The way back.
    pub to_pixel: Affine2,
    /// Font size of the corners, mm.
    pub size: f64,
    pub marks: &'a [Vec<Mark>],
}

fn is_finite(p: &[f64; 2]) -> bool {
    p.iter().all(|v| v.is_finite())
}

fn covered(a: &Rect, b: &Rect) -> f64 {
    let common = a.meet(b);
    common.width.max(0.0) * common.height.max(0.0)
}

fn around(points: impl Iterator<Item = [f64; 2]>) -> Option<Rect> {
    let mut ends = [[f64::INFINITY; 2], [f64::NEG_INFINITY; 2]];
    for p in points.filter(is_finite) {
        for i in 0..2 {
            ends[0][i] = ends[0][i].min(p[i]);
            ends[1][i] = ends[1][i].max(p[i]);
        }
    }
    let [[x, y], [right, bottom]] = ends;
    (x <= right).then_some(Rect {
        x,
        y,
        width: right - x,
        height: bottom - y,
    })
}

/// Breaks a line between words. None when a word is too long.
fn wrap(texts: &mut Typesetter, text: &str, size: f64, width: f64) -> Option<Vec<String>> {
    if texts.width(text, size) <= width {
        return Some(vec![text.to_owned()]);
    }
    let mut lines: Vec<String> = Vec::new();
    for word in text.split_whitespace() {
        if texts.width(word, size) > width {
            return None;
        }
        let longer = lines.last().map(|l| format!("{l} {word}"));
        match longer.filter(|l| texts.width(l, size) <= width) {
            Some(longer) => {
                lines.pop();
                lines.push(longer);
            }
            None => lines.push(word.to_owned()),
        }
    }
    Some(lines)
}

/// Of a line that would go through another box, in points.
const CROSSED: f64 = 5e3;
/// Of a place where another drawing is as near. A line says it there as well.
const UNCLEAR: f64 = 150.0;

/// What is on an image when a place is looked for.
struct Taken<'a> {
    /// They have to stay free.
    areas: &'a [Rect],
    /// Of the drawings.
    boxes: &'a [Rect],
    outlines: &'a Outlines,
    placed: &'a [Placed],
}

impl Taken<'_> {
    /// The cost of what makes it hard to see what a box belongs to.
    fn confuses(&self, own: usize, of: &Rect, at: &Rect) -> f64 {
        let leader = self.outlines.leader(own, of, at, &[]);
        let through = self.placed.iter().filter_map(|p| p.leader);
        let mut crossed = through.filter(|l| goes_through(*l, at)).count();
        if let Some(leader) = leader {
            crossed += self
                .areas
                .iter()
                .filter(|a| goes_through(leader, a))
                .count();
        }
        let unclear = if leader.is_some() { UNCLEAR } else { 0.0 };
        crossed as f64 * CROSSED + unclear
    }
}

/// Points on the edge of an area and some in it, of not too many rows and columns.
fn edge_of(size: [u32; 2], inside: &[u8]) -> Vec<[f64; 2]> {
    const EACH: usize = 100;
    const MOST: usize = 1000;
    let [wide, high] = size.map(|v| v as usize);
    let is_on = |col: usize, row: usize| inside.get(row * wide + col).is_some_and(|v| *v != 0);
    let mut points = Vec::new();
    let mut along = |length: usize, on: &dyn Fn(usize) -> bool, to: &dyn Fn(f64) -> [f64; 2]| {
        let between = length.div_ceil(10).max(1);
        let mut before = false;
        for i in 0..=length {
            let on = i < length && on(i);
            if on != before || on && i % between == 0 {
                points.push(to(i as f64));
            }
            before = on;
        }
    };
    for row in (0..high).step_by(high.div_ceil(EACH).max(1)) {
        along(wide, &|col| is_on(col, row), &|v| [v, row as f64 + 0.5]);
    }
    for col in (0..wide).step_by(wide.div_ceil(EACH).max(1)) {
        along(high, &|row| is_on(col, row), &|v| [col as f64 + 0.5, v]);
    }
    let step = points.len().div_ceil(MOST).max(1);
    points.into_iter().step_by(step).collect()
}

impl Place<'_> {
    /// A point of the screen on the paper, mm.
    fn point(&self) -> f64 {
        self.size / POINTS
    }

    fn on_paper(&self, pixel: [f64; 2]) -> [f64; 2] {
        let [x, y] = self.to_paper.apply(pixel);
        [self.rect.x + x, self.rect.y + y]
    }

    /// What a drawing covers without its text.
    fn extent(&self, marks: &[Mark]) -> Option<Rect> {
        let points = marks.iter().flat_map(|mark| match mark {
            Mark::Line { points, .. } => points.clone(),
            Mark::Label { around, .. } => around.clone(),
            Mark::Ring { at, .. } | Mark::Text { at, .. } => vec![*at],
            Mark::Area { at, size, .. } => {
                let [l, t] = at.map(|v| f64::from(v) - 0.5);
                let [r, b] = [l + f64::from(size[0]), t + f64::from(size[1])];
                vec![[l, t], [r, t], [r, b], [l, b]]
            }
        });
        around(points.map(|p| self.on_paper(p)))
    }

    /// Finds room for all text. `fixed` are areas that have to stay free.
    pub fn plan(&self, texts: &mut Typesetter, fixed: &[Rect]) -> (Vec<Placed>, Unseen) {
        let extents: Vec<_> = self.marks.iter().map(|m| self.extent(m)).collect();
        let boxes: Vec<Rect> = extents.iter().flatten().copied().collect();
        // What somebody has typed on the image is not covered either.
        let typed = self.marks.iter().flatten().filter_map(|mark| match mark {
            Mark::Text { at, text, size, .. } => Some(self.text(texts, *at, text, *size)),
            _ => None,
        });
        let fixed: Vec<Rect> = fixed.iter().copied().chain(typed).collect();
        let outlines = self.marks.iter().zip(&extents);
        let outlines = outlines.map(|(marks, of)| (self.outline(texts, marks), *of));
        let outlines = Outlines {
            all: outlines.collect(),
            point: self.point(),
            room: self.rect,
        };
        let mut placed: Vec<Placed> = Vec::new();
        let mut taken = fixed.clone();
        let mut refused = 0;
        let mut unseen = Unseen::default();
        let is_moved = |m: &Mark| matches!(m, Mark::Label { moved: Some(_), .. });
        // Those that the user has put somewhere come first, the others get out of their way.
        let mut order: Vec<usize> = (0..self.marks.len()).collect();
        order.sort_by_key(|i| !self.marks[*i].iter().any(is_moved));
        for i in order {
            let Some(of) = extents[i] else {
                unseen.outside += 1;
                continue;
            };
            let seen = of.x <= self.rect.right()
                && of.right() >= self.rect.x
                && of.y <= self.rect.bottom()
                && of.bottom() >= self.rect.y;
            if !seen {
                unseen.outside += 1;
                continue;
            }
            let mut fits = true;
            for mark in &self.marks[i] {
                match mark {
                    Mark::Text { at, text, size, .. } => {
                        let area = self.text(texts, *at, text, *size);
                        let inside = area.meet(&self.rect);
                        fits &= inside.width >= area.width - 0.1;
                        fits &= inside.height >= area.height - 0.1;
                    }
                    Mark::Label {
                        lines,
                        color,
                        moved,
                        ..
                    } if !lines.is_empty() => {
                        // The image is full by then, and each search takes its time.
                        let found = (refused < TRIED)
                            .then(|| {
                                let taken = Taken {
                                    areas: &taken,
                                    boxes: &boxes,
                                    outlines: &outlines,
                                    placed: &placed,
                                };
                                self.label(texts, lines, *moved, (i, of), &taken)
                            })
                            .flatten();
                        fits &= found.is_some();
                        refused += usize::from(found.is_none());
                        taken.extend(found.iter().map(|p| p.rect));
                        placed.extend(found.map(|p| Placed { color: *color, ..p }));
                    }
                    _ => {}
                }
            }
            unseen.no_room += usize::from(!fits);
        }
        // Now that all have their places.
        for i in 0..placed.len() {
            let label = &placed[i];
            let of = extents[label.of].unwrap_or(label.rect);
            let others = placed.iter().enumerate().filter(|(n, _)| *n != i);
            let others: Vec<Rect> = others.map(|(_, p)| p.rect).chain(fixed.clone()).collect();
            placed[i].leader = outlines.leader(label.of, &of, &label.rect, &others);
        }
        (placed, unseen)
    }

    /// Points on what is drawn of an ROI, on the paper.
    fn outline(&self, texts: &mut Typesetter, marks: &[Mark]) -> Vec<[f64; 2]> {
        let most = points_of_each(self.marks.len());
        let mut lines: Vec<[[f64; 2]; 2]> = Vec::new();
        let mut points = Vec::new();
        let edges = |r: Rect| {
            let [left, top, right, bottom] = [r.x, r.y, r.right(), r.bottom()];
            let corners = [[left, top], [right, top], [right, bottom], [left, bottom]];
            [0, 1, 2, 3].map(|i| [corners[i], corners[(i + 1) % 4]])
        };
        for mark in marks {
            match mark {
                Mark::Line { points, closed, .. } => {
                    let all: Vec<_> = points.iter().map(|p| self.on_paper(*p)).collect();
                    lines.extend(all.windows(2).map(|w| [w[0], w[1]]));
                    if let (true, Some(a), Some(b)) = (*closed, all.last(), all.first()) {
                        lines.push([*a, *b]);
                    }
                }
                Mark::Ring { at, width, .. } => {
                    let r = (width + 4.0) * self.point();
                    let [x, y] = self.on_paper(*at);
                    lines.extend(edges(Rect {
                        x: x - r,
                        y: y - r,
                        width: 2.0 * r,
                        height: 2.0 * r,
                    }));
                }
                Mark::Text { at, text, size, .. } => {
                    lines.extend(edges(self.text(texts, *at, text, *size)));
                }
                Mark::Area {
                    at, size, inside, ..
                } => {
                    let to = |p: [f64; 2]| {
                        let [x, y] = [0, 1].map(|i| f64::from(at[i]) - 0.5 + p[i]);
                        self.on_paper([x, y])
                    };
                    let is_seen = |[x, y]: &[f64; 2]| {
                        let r = &self.rect;
                        (r.x..=r.right()).contains(x) && (r.y..=r.bottom()).contains(y)
                    };
                    let edge = edge_of(*size, inside);
                    let step = edge.len().div_ceil(2 * most).max(1);
                    let edge = edge.into_iter().step_by(step).map(to);
                    points.extend(edge.filter(is_seen));
                }
                Mark::Label { .. } => {}
            }
        }
        if lines.is_empty() && points.is_empty() {
            // Only the text is on the paper.
            for mark in marks {
                if let Mark::Label { around, .. } = mark {
                    let all: Vec<_> = around.iter().map(|p| self.on_paper(*p)).collect();
                    lines.extend(
                        all.iter()
                            .zip(all.iter().cycle().skip(1))
                            .map(|(a, b)| [*a, *b]),
                    );
                }
            }
        }
        points.extend(trace(&self.rect, lines.into_iter(), self.point(), most));
        points
    }

    /// The room that text at a point takes.
    fn text(&self, texts: &mut Typesetter, at: [f64; 2], text: &str, size: f64) -> Rect {
        let [x, y] = self.on_paper(at);
        let size = size * self.point();
        let width = |line| texts.width(line, size);
        Rect {
            x,
            y,
            width: text.lines().map(width).fold(0.0, f64::max),
            height: size * LINE * text.lines().count() as f64,
        }
    }

    fn label(
        &self,
        texts: &mut Typesetter,
        lines: &[String],
        moved: Option<[f64; 2]>,
        of: (usize, Rect),
        taken: &Taken,
    ) -> Option<Placed> {
        let point = self.point();
        let room = self.rect.inset(2.0 * point);
        let edge = [4.0 * point, 2.0 * point];
        // Smaller letters when there is little room.
        for part in [1.0, 0.85, 0.7] {
            let size = self.size * part;
            if size < LEAST {
                break;
            }
            let mut broken = Vec::new();
            let mut whole = true;
            for line in lines {
                match wrap(texts, line, size, room.width - 2.0 * edge[0]) {
                    Some(parts) => broken.extend(parts),
                    None => whole = false,
                }
            }
            let widths = broken.iter().map(|l| texts.width(l, size));
            let width = widths.fold(0.0, f64::max) + 2.0 * edge[0];
            let height = broken.len() as f64 * size * LINE + 2.0 * edge[1];
            if !whole || width > room.width || height > room.height {
                continue;
            }
            if let Some(rect) = self.spot(moved, of, taken, room, [width, height]) {
                return Some(Placed {
                    of: of.0,
                    rect,
                    size,
                    lines: broken,
                    color: BLACK,
                    leader: taken.outlines.leader(of.0, &of.1, &rect, &[]),
                });
            }
        }
        None
    }

    /// A place for a box.
    fn spot(
        &self,
        moved: Option<[f64; 2]>,
        (own, of): (usize, Rect),
        taken: &Taken,
        room: Rect,
        [width, height]: [f64; 2],
    ) -> Option<Rect> {
        let point = self.point();
        let (near, gap) = (4.0 * point, 6.0 * point);
        let inside = |[x, y]: [f64; 2]| Rect {
            x: x.min(room.right() - width).max(room.x),
            y: y.min(room.bottom() - height).max(room.y),
            width,
            height,
        };
        let sum = |at: &Rect, of: &[Rect]| of.iter().map(|b| covered(at, b)).sum::<f64>();
        let is_free = |at: &Rect| taken.areas.iter().all(|b| covered(at, b) < 1e-9);
        let base = [of.right() + gap, of.bottom() + near];
        // Inside a larger ROI there is often no place outside of that.
        let around = |b: &Rect| {
            let holds = b.x <= of.x && b.y <= of.y;
            let holds = holds && b.right() >= of.right() && b.bottom() >= of.bottom();
            holds && b.width * b.height > of.width * of.height
        };
        let boxes = taken.boxes.iter();
        let boxes: Vec<Rect> = boxes.filter(|b| !around(b)).copied().collect();
        let boxes = &boxes[..];
        let mut near_but_covers = None;
        let wanted = match moved {
            Some(moved) => {
                let by = self.to_paper.vector(moved);
                let at = inside([base[0] + by[0], base[1] + by[1]]);
                if is_free(&at) {
                    return Some(at);
                }
                at
            }
            None => {
                // The first of the best, as in the viewer.
                let places = [
                    base,
                    [of.right() + gap, of.y],
                    [of.x, of.bottom() + gap],
                    [of.x, of.y - height - gap],
                    [of.x - width - gap, of.y],
                    [of.x - width - gap, of.bottom() + near],
                    [of.right() + gap, of.y - height - near],
                ];
                let places = places.map(inside).into_iter().filter(is_free);
                let cost = |r: &Rect| sum(r, boxes);
                // Then the one where it is plain what it belongs to.
                let all = places.map(|r| (r, cost(&r), taken.confuses(own, &of, &r)));
                let less = |b: &(Rect, f64, f64), a: &(Rect, f64, f64)| {
                    b.1 < a.1 || b.1 == a.1 && b.2 < a.2
                };
                let best = all.reduce(|a, b| if less(&b, &a) { b } else { a });
                match best {
                    Some((best, covers, confuses)) if covers > 0.0 || confuses >= CROSSED => {
                        near_but_covers = Some(best);
                        best
                    }
                    Some((best, ..)) => return Some(best),
                    None => inside(base),
                }
            }
        };
        // Anywhere, as near as can be. Text over text cannot be read.
        const STEPS: u32 = 24;
        let step = |i: u32, room: f64, of: f64| (room - of) * f64::from(i) / f64::from(STEPS);
        let all = (0..=STEPS).flat_map(|j| (0..=STEPS).map(move |i| [i, j]));
        let all = all.map(|[i, j]| {
            inside([
                room.x + step(i, room.width, width),
                room.y + step(j, room.height, height),
            ])
        });
        let far = |r: &Rect| (r.x - wanted.x).hypot(r.y - wanted.y);
        let free = all.filter(is_free);
        let free = free.filter(|r| near_but_covers.is_none() || sum(r, boxes) == 0.0);
        let mut best: Option<(Rect, f64)> = None;
        for at in free {
            let least = best.as_ref().map_or(f64::INFINITY, |b| b.1);
            let cost = far(&at) / point;
            if cost < least {
                let cost = cost + taken.confuses(own, &of, &at);
                if cost < least {
                    best = Some((at, cost));
                }
            }
        }
        // Over another ROI only where nothing else is left.
        best.map(|best| best.0).or(near_but_covers)
    }

    /// Everything but the text of [`Self::plan`].
    pub fn draw(&self, writer: &mut Writer, shade: &mut dyn FnMut(&mut Writer, Rect)) {
        let point = self.point();
        for mark in self.marks.iter().flatten() {
            match mark {
                Mark::Line {
                    points,
                    closed,
                    ends,
                    dashed,
                    width,
                    color,
                    alpha,
                } => {
                    let mut points: Vec<_> = points.iter().map(|p| self.on_paper(*p)).collect();
                    if points.len() < 2 || !points.iter().all(is_finite) {
                        continue;
                    }
                    if *closed {
                        points.push(points[0]);
                    }
                    let pen = Pen {
                        width: width * point,
                        color: *color,
                        alpha: *alpha,
                    };
                    let last = points.len() - 1;
                    let (first, before) =
                        ([points[0], points[1]], [points[last], points[last - 1]]);
                    if *dashed {
                        let dashes = points.windows(2).flat_map(|w| dashes([w[0], w[1]], point));
                        self.lines(writer, dashes.map(Vec::from).collect(), &pen);
                        continue;
                    }
                    let mut all = vec![points];
                    match ends {
                        Ends::Plain => {}
                        Ends::Across => {
                            for [end, inwards] in [first, before] {
                                let [x, y] = direction(end, inwards);
                                let reach = (width + 4.0) * point;
                                let across = [-y * reach, x * reach];
                                let ends = [1.0, -1.0]
                                    .map(|s| [end[0] + s * across[0], end[1] + s * across[1]]);
                                all.push(ends.to_vec());
                            }
                        }
                        Ends::Arrow => {
                            let [head, inwards] = before;
                            let [x, y] = direction(head, inwards);
                            let back = (width * 3.0 + 8.0) * point;
                            for side in [0.45, -0.45] {
                                let end = [
                                    head[0] + (x - y * side) * back,
                                    head[1] + (y + x * side) * back,
                                ];
                                all.push(vec![head, end]);
                            }
                        }
                    }
                    self.lines(writer, all, &pen);
                }
                Mark::Ring {
                    at,
                    width,
                    color,
                    alpha,
                } => {
                    let at = self.on_paper(*at);
                    if !is_finite(&at) {
                        continue;
                    }
                    let r = (width + 4.0) * point;
                    let ring = (0..=48).map(|i| {
                        let (s, c) = (f64::from(i) * std::f64::consts::TAU / 48.0).sin_cos();
                        [at[0] + r * c, at[1] + r * s]
                    });
                    let pen = Pen {
                        width: width.min(4.0) * point,
                        color: *color,
                        alpha: *alpha,
                    };
                    self.lines(writer, vec![ring.collect()], &pen);
                    writer.ops.push(Op::Path {
                        points: vec![at, at],
                        width: 3.0 * point,
                        color: *color,
                        alpha: *alpha,
                        clip: self.rect,
                    });
                }
                Mark::Text {
                    at,
                    text,
                    size,
                    color,
                } => {
                    let area = self.text(writer.texts, *at, text, *size);
                    if !is_finite(&[area.x, area.y]) {
                        continue;
                    }
                    let style = Style {
                        size: size * point,
                        color: *color,
                        halo: true,
                    };
                    shade(writer, area);
                    for (i, line) in text.lines().enumerate() {
                        let at = [area.x, area.y + i as f64 * style.size * LINE];
                        writer.text(at, 0.0, line, &style, self.rect);
                    }
                }
                Mark::Area {
                    at,
                    size,
                    inside,
                    color,
                    alpha,
                } => {
                    let Some(bounds) = self.extent(std::slice::from_ref(mark)) else {
                        continue;
                    };
                    writer.ops.push(Op::Pixels {
                        first: *at,
                        size: *size,
                        inside: Arc::clone(inside),
                        to_pixel: self.to_pixel,
                        origin: [self.rect.x, self.rect.y],
                        bounds: bounds.meet(&self.rect),
                        color: *color,
                        alpha: *alpha,
                    });
                }
                Mark::Label { .. } => {}
            }
        }
    }

    /// The text of [`Self::plan`].
    pub fn write(&self, writer: &mut Writer, labels: &[Placed]) {
        let point = self.point();
        for label in labels {
            if let Some(leader) = label.leader {
                writer.ops.push(Op::Path {
                    points: leader.to_vec(),
                    width: point,
                    color: label.color,
                    alpha: 0.6,
                    clip: self.rect,
                });
                // Which of two lines it belongs to.
                writer.ops.push(Op::Path {
                    points: vec![leader[0]; 2],
                    width: 4.0 * point,
                    color: label.color,
                    alpha: 1.0,
                    clip: self.rect,
                });
            }
        }
        for label in labels {
            writer.fill(label.rect, BLACK, GROUND);
            // In the colour of the ROI, so that nobody reads it for another one.
            let r = label.rect.inset(point / 2.0);
            writer.ops.push(Op::Path {
                points: vec![
                    [r.x, r.y],
                    [r.right(), r.y],
                    [r.right(), r.bottom()],
                    [r.x, r.bottom()],
                    [r.x, r.y],
                ],
                width: point,
                color: label.color,
                alpha: 1.0,
                clip: self.rect,
            });
            let style = Style {
                size: label.size,
                color: label.color,
                halo: false,
            };
            let mut at = [label.rect.x + 4.0 * point, label.rect.y + 2.0 * point];
            for line in &label.lines {
                writer.text(at, 0.0, line, &style, self.rect);
                at[1] += label.size * LINE;
            }
        }
    }

    /// With a dark edge, so that they are seen on white as well. No edge is over a line.
    fn lines(&self, writer: &mut Writer, lines: Vec<Vec<[f64; 2]>>, pen: &Pen) {
        let edge = 1.5 * self.point();
        for (width, color, alpha) in [
            (pen.width + edge, BLACK, pen.alpha / 2.0),
            (pen.width, pen.color, pen.alpha),
        ] {
            writer.ops.extend(lines.iter().map(|points| Op::Path {
                points: points.clone(),
                width,
                color,
                alpha,
                clip: self.rect,
            }));
        }
    }
}

struct Pen {
    width: f64,
    color: [u8; 3],
    alpha: f64,
}

/// One long.
fn direction(from: [f64; 2], to: [f64; 2]) -> [f64; 2] {
    let by = [to[0] - from[0], to[1] - from[1]];
    let length = by[0].hypot(by[1]);
    if length > 0.0 {
        by.map(|v| v / length)
    } else {
        [0.0; 2]
    }
}

/// Four points long, with as much between them.
fn dashes([from, to]: [[f64; 2]; 2], point: f64) -> Vec<[[f64; 2]; 2]> {
    let length = (to[0] - from[0]).hypot(to[1] - from[1]);
    let [x, y] = direction(from, to);
    let at = |d: f64| [from[0] + x * d, from[1] + y * d];
    let step = 8.0 * point;
    // An image can be enlarged so far that there is no end.
    let count = (length / step).ceil().min(4000.0) as usize;
    let dash = |i| {
        let begin = i as f64 * step;
        [at(begin), at((begin + step / 2.0).min(length))]
    };
    (0..count).map(dash).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const GREEN: [u8; 3] = [0, 255, 0];

    fn drawing(points: &[[f64; 2]], closed: bool, value: &str) -> Vec<Mark> {
        let line = Mark::Line {
            points: points.to_vec(),
            closed,
            ends: Ends::Plain,
            dashed: false,
            width: 1.5,
            color: GREEN,
            alpha: 1.0,
        };
        let label = Mark::Label {
            around: points.to_vec(),
            lines: vec![value.into(), "Mean 100.0".into()],
            color: GREEN,
            moved: None,
        };
        vec![line, label]
    }

    fn ring([x, y]: [f64; 2], rx: f64, ry: f64) -> Vec<[f64; 2]> {
        let at = |i: u8| (f64::from(i) * 0.1).sin_cos();
        let all = (0..63).map(at);
        all.map(|(s, c)| [x + rx * c, y + ry * s]).collect()
    }

    /// Each box of an image is plainly beside its own drawing, or has a line to that.
    fn check(marks: &[Vec<Mark>], width: f64) -> (usize, usize) {
        let zoom = width / 200.0;
        let affine = |by: f64| Affine2 {
            m: [[by, 0.0], [0.0, by]],
            t: [0.0; 2],
        };
        let place = Place {
            rect: Rect {
                x: 10.0,
                y: 10.0,
                width,
                height: 0.8 * width,
            },
            to_paper: affine(zoom),
            to_pixel: affine(1.0 / zoom),
            size: 3.0,
            marks,
        };
        let (placed, unseen) = place.plan(&mut Typesetter::default(), &[]);
        assert_eq!(unseen, Unseen::default());
        assert_eq!(placed.len(), marks.len());
        let away = |marks: &[Mark], from: &Rect| {
            let mut least = f64::INFINITY;
            for mark in marks {
                let Mark::Line { points, closed, .. } = mark else {
                    continue;
                };
                let next = points.iter().cycle().skip(1);
                let count = points.len() - usize::from(!closed);
                for (a, b) in points.iter().zip(next).take(count) {
                    for i in 0..=200 {
                        let t = f64::from(i) / 200.0;
                        let p = [0, 1].map(|i| a[i] + (b[i] - a[i]) * t);
                        let [x, y] = place.on_paper(p);
                        let near = [
                            x.clamp(from.x, from.right()),
                            y.clamp(from.y, from.bottom()),
                        ];
                        least = least.min((x - near[0]).hypot(y - near[1]));
                    }
                }
            }
            least / place.point()
        };
        let mut lines = 0;
        for (i, label) in placed.iter().enumerate() {
            let own = away(&marks[label.of], &label.rect);
            let others = marks.iter().enumerate().filter(|(n, _)| *n != label.of);
            let next = others.map(|(_, m)| away(m, &label.rect));
            let next = next.fold(f64::INFINITY, f64::min);
            let Some(leader) = label.leader else {
                assert!(own < next && own < 13.0, "{:?} {own} {next}", label.lines);
                continue;
            };
            lines += 1;
            let end = Rect {
                x: leader[0][0],
                y: leader[0][1],
                width: 0.0,
                height: 0.0,
            };
            assert!(away(&marks[label.of], &end) < 2.0, "{:?}", label.lines);
            for (n, other) in placed.iter().enumerate() {
                assert!(
                    n == i || !goes_through(leader, &other.rect),
                    "{:?}",
                    label.lines
                );
            }
        }
        (placed.len(), lines)
    }

    #[test]
    fn a_box_beside_another_drawing_has_a_line_to_its_own() {
        let corners =
            |[x, y]: [f64; 2], w: f64, h: f64| vec![[x, y], [x + w, y], [x + w, y + h], [x, y + h]];
        let scene = [
            drawing(&[[10.0, 12.0], [50.0, 32.0]], false, "Length 22.3 mm"),
            drawing(
                &corners([9.5, 55.5], 30.0, 15.0),
                true,
                "Area 1.800 cm\u{b2}",
            ),
            drawing(&ring([75.0, 65.0], 17.0, 10.0), true, "Area 2.136 cm\u{b2}"),
            drawing(
                &[[110.0, 55.0], [140.0, 58.0], [135.0, 80.0], [112.0, 76.0]],
                true,
                "Area 3.521 cm\u{b2}",
            ),
            drawing(
                &[[155.0, 58.0], [170.0, 75.0], [180.0, 58.0], [192.0, 75.0]],
                false,
                "Length 30.1 mm",
            ),
            drawing(
                &ring([28.0, 112.0], 14.0, 12.0),
                true,
                "Area 2.351 cm\u{b2}",
            ),
        ];
        for width in [80.0, 120.0, 180.0] {
            check(&scene, width);
        }
        // In rows close to each other.
        let row = |i: u32| {
            let at = [
                45.0 + f64::from(i % 4) * 26.0,
                40.0 + f64::from(i / 4) * 26.0,
            ];
            drawing(
                &ring(at, 11.0, 11.0),
                true,
                &format!("Area {i}.00 cm\u{b2}"),
            )
        };
        let rows: Vec<_> = (0..12).map(row).collect();
        let (all, lines) = check(&rows, 180.0);
        assert!(all == 12 && lines > 0, "{lines}");
        // One alone needs none.
        assert_eq!(check(&scene[1..2], 180.0), (1, 0));
    }
}
