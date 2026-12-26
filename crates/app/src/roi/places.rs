//! Where the values of ROIs are written: beside each of them, never over the texts of the
//! image, nor over the lines of an ROI as long as there is another place, and with a bounded
//! amount of work, however many there are. Where another ROI is as near to them, a line goes to
//! the one that they belong to.

use eframe::egui::{Pos2, Rect, Vec2, pos2, vec2};
use std::collections::HashMap;
use std::sync::Arc;
use viewer_roi_tools::{ImageKey, RoiId};

/// With more ROIs than this on one image, only the values of selected ones are shown, and of
/// the one under the pointer.
pub const MANY: usize = 200;
/// No more values than this then. More would cover the image and each other.
pub const CHOSEN: usize = 20;
/// The same for all images on the screen together.
pub const IN_A_FRAME: usize = 2 * MANY;
/// Boxes that are compared in one frame, after which no other search of the whole image begins.
/// The labels that wait get a place beside their ROI, and have their turn in the next frames.
const COMPARED: usize = 300_000;
/// Places on the whole image, not more than about.
const SEARCHED: f32 = 3000.0;
/// Up to so many labels are also kept apart from each other by a search. More of them would
/// cover the image.
const APART: usize = 20;

/// What the user reads when values are left out.
pub fn left_out(rois: usize) -> String {
    format!("{rois} ROIs: only values of selected ones (up to {CHOSEN}) or under the pointer")
}

/// A box with values that needs a place.
#[derive(Clone, Debug, PartialEq)]
pub struct Wanted {
    pub id: Option<RoiId>,
    /// The ROI on the screen.
    pub of: Rect,
    pub size: Vec2,
    pub gap: f32,
    /// Where the user has put it, from [`Self::base`].
    pub moved: Option<Vec2>,
    /// Its outline in [`Scene::outlines`].
    pub own: Option<usize>,
    /// There is a line to its ROI wherever it is.
    pub tied: bool,
}

impl Wanted {
    /// Where it would be if it was in nobody's way.
    pub fn base(&self) -> Pos2 {
        self.of.right_bottom() + vec2(self.gap, 4.0)
    }

    fn beside(&self) -> [Pos2; 7] {
        let (of, size, gap) = (self.of, self.size, self.gap);
        [
            self.base(),
            pos2(of.right() + gap, of.top()),
            pos2(of.left(), of.bottom() + gap),
            pos2(of.left(), of.top() - size.y - gap),
            pos2(of.left() - size.x - gap, of.top()),
            pos2(of.left() - size.x - gap, of.bottom() + 4.0),
            pos2(of.right() + gap, of.top() - size.y - 4.0),
        ]
    }
}

/// The part of a line in a rectangle.
fn clip(near: Rect, a: Pos2, b: Pos2) -> Option<[Pos2; 2]> {
    let by = b - a;
    let (mut from, mut to) = (0.0_f32, 1.0_f32);
    for (start, way, least, most) in [
        (a.x, by.x, near.left(), near.right()),
        (a.y, by.y, near.top(), near.bottom()),
    ] {
        if way == 0.0 {
            if !(least..=most).contains(&start) {
                return None;
            }
            continue;
        }
        let ends = [(least - start) / way, (most - start) / way];
        from = from.max(ends[0].min(ends[1]));
        to = to.min(ends[0].max(ends[1]));
    }
    let is_there = (by.length() * (to - from)).is_finite() && to >= from;
    is_there.then(|| [a + by * from, a + by * to])
}

/// Not more points than about this for one of `rois` outlines.
pub fn points_of_each(rois: usize) -> usize {
    (20_000 / rois.max(1)).clamp(40, 400)
}

/// The outline of an ROI as it is drawn, as points that lie close together.
#[derive(Default)]
pub struct Trace(Vec<[Pos2; 2]>);

impl Trace {
    pub fn line(&mut self, room: Rect, a: Pos2, b: Pos2) {
        self.0.extend(clip(room, a, b));
    }

    pub fn points(self, most: usize) -> Vec<Pos2> {
        let length: f32 = self.0.iter().map(|[a, b]| a.distance(*b)).sum();
        let step = (length / most as f32).max(3.0);
        let mut points = Vec::new();
        // How far the last point is behind.
        let mut behind = step;
        for [a, b] in self.0 {
            let long = a.distance(b);
            let mut at = step - behind;
            while at <= long {
                points.push(a.lerp(b, if long > 0.0 { at / long } else { 0.0 }));
                at += step;
            }
            behind = long - (at - step);
        }
        points
    }
}

/// Whether a line goes through a box.
pub fn crosses([a, b]: [Pos2; 2], at: Rect) -> bool {
    // One without a place is nowhere.
    at.is_positive() && clip(at, a, b).is_some()
}

/// Farther than this from its outline nobody sees that a box belongs to it.
const FAR: f32 = 12.0;
/// The next outline has to be so much farther away.
const PLAINLY: f32 = 4.0;
/// A shorter line is not seen.
const SEEN: f32 = 8.0;

fn distance(at: Rect, points: &[Pos2]) -> f32 {
    let all = points.iter().map(|p| at.distance_sq_to_pos(*p));
    all.fold(f32::INFINITY, f32::min).sqrt()
}

/// Where the lines of ROIs are, in small squares. However many lines there are, a place is
/// compared with all of them at once.
#[derive(Clone, Debug, PartialEq)]
pub struct Lines {
    room: Rect,
    columns: usize,
    taken: Vec<bool>,
}

/// Width of a square.
const SQUARE: f32 = 8.0;
/// From the middle of a line, for its width and the ends that can be taken with the mouse.
const AWAY: f32 = 4.0;

impl Lines {
    pub fn new(room: Rect) -> Self {
        let squares = |v: f32| (v.max(0.0) / SQUARE).ceil() as usize + 1;
        let [columns, rows] = [room.width(), room.height()].map(squares);
        Self {
            room,
            columns,
            taken: vec![false; columns * rows],
        }
    }

    pub fn line(&mut self, a: Pos2, b: Pos2) {
        // Only what can be seen of it, however far it goes.
        let Some([a, b]) = clip(self.room.expand(SQUARE), a, b) else {
            return;
        };
        let steps = (a.distance(b) / (SQUARE / 2.0)).ceil().max(1.0) as u16;
        for i in 0..=steps {
            self.point(a.lerp(b, f32::from(i) / f32::from(steps)));
        }
    }

    fn point(&mut self, at: Pos2) {
        let at = (at - self.room.min) / SQUARE;
        if at.x < 0.0 || at.y < 0.0 {
            return;
        }
        let (x, y) = (at.x as usize, at.y as usize);
        if x < self.columns
            && let Some(square) = self.taken.get_mut(y * self.columns + x)
        {
            *square = true;
        }
    }

    /// For each corner, how many squares are taken above and left of it.
    fn sums(&self) -> Vec<u32> {
        let wide = self.columns + 1;
        let rows = self.taken.len() / self.columns;
        let mut sums = vec![0; wide * (rows + 1)];
        for (y, row) in self.taken.chunks(self.columns).enumerate() {
            let mut here = 0;
            for (x, taken) in row.iter().enumerate() {
                here += u32::from(*taken);
                sums[(y + 1) * wide + x + 1] = sums[y * wide + x + 1] + here;
            }
        }
        sums
    }

    /// Squares with a line at this place.
    fn below(&self, sums: &[u32], at: Rect) -> u32 {
        let wide = self.columns + 1;
        let rows = self.taken.len() / self.columns;
        let at = at.expand(AWAY).translate(-self.room.min.to_vec2());
        let low = |v: f32, most: usize| ((v.max(0.0) / SQUARE) as usize).min(most);
        let high = |v: f32, most: usize| ((v.max(0.0) / SQUARE).ceil() as usize).min(most);
        let (left, right) = (low(at.left(), self.columns), high(at.right(), self.columns));
        let (top, bottom) = (low(at.top(), rows), high(at.bottom(), rows));
        let sum = |x: usize, y: usize| sums[y * wide + x];
        (sum(right, bottom) + sum(left, top)).saturating_sub(sum(left, bottom) + sum(right, top))
    }
}

/// All that the places on one image follow from.
#[derive(Clone, Debug, PartialEq)]
pub struct Scene {
    pub room: Rect,
    /// Written on the image, and never covered.
    pub texts: Vec<Rect>,
    /// ROIs with an area. It is better not to cover them.
    pub boxes: Vec<Rect>,
    /// Outlines and lines of all ROIs. They are covered only where nothing else is left.
    pub lines: Lines,
    /// Points on the outline of each ROI, for the question which one is the nearest.
    pub outlines: Vec<Arc<Vec<Pos2>>>,
    /// There are so many ROIs that nobody knows all of their outlines.
    pub crowded: bool,
    pub wanted: Vec<Wanted>,
}

/// From a point on an outline to the box with its values. The middle is where it turns, if it
/// has to go round another box.
pub type Tie = Option<[Pos2; 3]>;

fn straight(from: Pos2, to: Pos2) -> [Pos2; 3] {
    [from, from.lerp(to, 0.5), to]
}

pub fn goes_through([from, middle, to]: [Pos2; 3], at: Rect) -> bool {
    crosses([from, middle], at) || crosses([middle, to], at)
}

struct Kept {
    scene: Scene,
    /// Of its lines.
    sums: Vec<u32>,
    /// The areas of the outlines.
    bounds: Vec<Rect>,
    places: Vec<Rect>,
    ties: Vec<Tie>,
    /// They cover a text, and the image was not searched for them yet.
    open: Vec<usize>,
}

/// The places are kept for as long as nothing moves.
#[derive(Default)]
pub struct Places {
    /// By tile and image.
    kept: HashMap<(usize, ImageKey), Kept>,
    used: Vec<(usize, ImageKey)>,
    /// Boxes that were compared in this frame, in searches of the whole image.
    searched: usize,
    /// And all of them, also of other frames.
    #[cfg(test)]
    pub work: usize,
}

/// The area that two have in common. Quick when it is nothing, as nearly always.
fn covered(a: Rect, b: Rect) -> f32 {
    let width = a.max.x.min(b.max.x) - a.min.x.max(b.min.x);
    let height = a.max.y.min(b.max.y) - a.min.y.max(b.min.y);
    if width > 0.0 && height > 0.0 {
        width * height
    } else {
        0.0
    }
}

impl Places {
    /// After a frame: what was not shown is forgotten. True when there is more to do.
    pub fn end_frame(&mut self) -> bool {
        let used = std::mem::take(&mut self.used);
        self.kept.retain(|key, _| used.contains(key));
        self.searched = 0;
        self.is_open()
    }

    pub fn is_open(&self) -> bool {
        self.kept.values().any(|k| !k.open.is_empty())
    }

    /// One for each that is wanted.
    pub fn of(&mut self, tile: usize, image: ImageKey, scene: Scene) -> Vec<Rect> {
        let key = (tile, image);
        self.used.push(key);
        let before = self.kept.remove(&key);
        let kept = match before {
            Some(kept) if kept.scene == scene => self.go_on(kept),
            before => self.begin(scene, before),
        };
        let places = kept.places.clone();
        self.kept.insert(key, kept);
        places
    }

    /// The lines to the ROIs, as [`Self::of`] has placed the boxes.
    pub fn ties(&self, tile: usize, image: ImageKey) -> &[Tie] {
        self.kept.get(&(tile, image)).map_or(&[], |k| &k.ties)
    }

    fn begin(&mut self, scene: Scene, before: Option<Kept>) -> Kept {
        // In the middle of a movement, a label that was searched for stays where it is beside
        // its ROI.
        let before: HashMap<RoiId, Vec2> = before
            .iter()
            .flat_map(|k| k.scene.wanted.iter().zip(&k.places))
            .filter_map(|(w, at)| Some((w.id?, at.min - w.base())))
            .collect();
        let sums = scene.lines.sums();
        let bounds = scene.outlines.iter().map(|o| Rect::from_points(o));
        let bounds: Vec<Rect> = bounds.collect();
        let mut places: Vec<Rect> = Vec::with_capacity(scene.wanted.len());
        let mut ties: Vec<Tie> = Vec::with_capacity(scene.wanted.len());
        let mut open = Vec::new();
        for (i, wanted) in scene.wanted.iter().enumerate() {
            let at = if let Some(moved) = wanted.moved {
                scene.inside(wanted, wanted.base() + moved)
            } else {
                let all = wanted.beside().into_iter();
                let there = There {
                    scene: &scene,
                    sums: &sums,
                    bounds: &bounds,
                    labels: &places,
                    ties: &ties,
                };
                let near = self.best(&there, wanted, all, false).0;
                let is_free = |at: Rect| {
                    !scene.covers_text(at)
                        && scene.lines.below(&sums, at) == 0
                        && !scene.covers_box(wanted, at)
                        && there.confuses(wanted, at).0 < CROSSED
                        && (scene.wanted.len() > APART
                            || places.iter().all(|other| covered(at, *other) == 0.0))
                };
                if is_free(near) {
                    near
                } else if self.searched < COMPARED {
                    self.search(&there, wanted)
                } else {
                    open.push(i);
                    let old = wanted.id.and_then(|id| before.get(&id));
                    let old = old.map(|by| scene.inside(wanted, wanted.base() + *by));
                    old.filter(|at| is_free(*at)).unwrap_or(near)
                }
            };
            ties.push(scene.tie(&bounds, wanted, at, &[]));
            places.push(at);
        }
        let mut kept = Kept {
            scene,
            sums,
            bounds,
            places,
            ties,
            open,
        };
        kept.tie_all();
        kept
    }

    fn go_on(&mut self, mut kept: Kept) -> Kept {
        if kept.open.is_empty() {
            return kept;
        }
        while self.searched < COMPARED && !kept.open.is_empty() {
            let i = kept.open.remove(0);
            // Not in its own way.
            kept.places[i] = Rect::NOTHING;
            kept.ties[i] = None;
            let wanted = &kept.scene.wanted[i];
            let there = There {
                scene: &kept.scene,
                sums: &kept.sums,
                bounds: &kept.bounds,
                labels: &kept.places,
                ties: &kept.ties,
            };
            let at = self.search(&there, wanted);
            kept.ties[i] = kept.scene.tie(&kept.bounds, wanted, at, &[]);
            kept.places[i] = at;
        }
        kept.tie_all();
        kept
    }

    /// Anywhere on the image, but not far.
    fn search(&mut self, there: &There, wanted: &Wanted) -> Rect {
        let scene = there.scene;
        let (room, size) = (scene.room, wanted.size);
        let step = (room.width() * room.height() / SEARCHED).sqrt().max(16.0);
        let mut found = (Rect::NOTHING, f32::INFINITY);
        // Small gaps are looked for only where that is little work.
        let few = scene.wanted.len() <= APART;
        for step in [Some(step), few.then_some(step / 3.0)]
            .into_iter()
            .flatten()
        {
            let steps = |from: f32, to: f32| {
                (0..=((to - from) / step).max(0.0) as u16).map(move |i| from + f32::from(i) * step)
            };
            let all = steps(room.top(), room.bottom() - size.y)
                .flat_map(|y| steps(room.left(), room.right() - size.x).map(move |x| pos2(x, y)));
            let best = self.best(there, wanted, all, true);
            if best.1 < found.1 {
                found = best;
            }
            let at = found.0;
            let is_free = !scene.covers_text(at)
                && scene.lines.below(there.sums, at) == 0
                && there.labels.iter().all(|other| covered(at, *other) == 0.0);
            if is_free {
                break;
            }
        }
        found.0
    }

    /// The first of the best, and what it costs. Text over text cannot be read. The line of an
    /// ROI is hidden only for that, and what lies in one for another label.
    fn best(
        &mut self,
        there: &There,
        wanted: &Wanted,
        all: impl Iterator<Item = Pos2>,
        far: bool,
    ) -> (Rect, f32) {
        const NEVER: f32 = 1e9;
        /// For each square of a line.
        const LINE: f32 = 2e4;
        let There {
            scene,
            sums,
            labels,
            ..
        } = *there;
        let boxes: Vec<Rect> = scene.boxes_for(wanted).collect();
        let mut work = 0;
        let mut best = (scene.inside(wanted, wanted.base()), f32::INFINITY);
        for at in all {
            let at = scene.inside(wanted, at);
            let mut cost = if far {
                at.center().distance(wanted.of.center())
            } else {
                0.0
            };
            for text in &scene.texts {
                work += 1;
                if covered(at, *text) > 0.0 {
                    cost += NEVER;
                }
            }
            work += 1;
            cost += scene.lines.below(sums, at) as f32 * LINE;
            for (others, weight) in [(labels, 100.0), (&boxes[..], 1.0)] {
                for other in others {
                    // It cannot become the best any more.
                    if cost >= best.1 {
                        break;
                    }
                    work += 1;
                    cost += covered(at, *other) * weight;
                }
            }
            // Looked at only for those that would be the best without it.
            if cost < best.1 {
                let (more, steps) = there.confuses(wanted, at);
                work += steps;
                cost += more;
            }
            if cost < best.1 {
                best = (at, cost);
            }
        }
        #[cfg(test)]
        {
            self.work += work;
        }
        if far {
            self.searched += work;
        }
        best
    }
}

/// Of a line that would go through another box.
const CROSSED: f32 = 5e3;
/// Of a place where another ROI is as near. A line says it there as well.
const UNCLEAR: f32 = 150.0;

/// All that is there when a place is looked for.
#[derive(Clone, Copy)]
struct There<'a> {
    scene: &'a Scene,
    sums: &'a [u32],
    bounds: &'a [Rect],
    labels: &'a [Rect],
    ties: &'a [Tie],
}

impl There<'_> {
    /// The cost of what makes it hard to see which ROI the values are of, and the work for it.
    fn confuses(&self, wanted: &Wanted, at: Rect) -> (f32, usize) {
        let Some(own) = wanted.own.and_then(|i| self.scene.outlines.get(i)) else {
            return (0.0, 0);
        };
        let tie = self.scene.tie(self.bounds, wanted, at, &[]);
        let through = self.ties.iter().flatten().filter(|t| goes_through(**t, at));
        let mut crossed = through.count();
        if let Some(tie) = tie {
            crossed += self
                .labels
                .iter()
                .filter(|l| goes_through(tie, **l))
                .count();
        }
        let unclear = match (tie, wanted.own) {
            // It has a line in any case, and is farther away than a small box.
            (Some(_), Some(i)) if wanted.tied && !self.scene.crowded => {
                let away = distance(at, own);
                self.scene.is_other_nearer(self.bounds, i, at, away)
            }
            (tie, _) => tie.is_some(),
        };
        let cost = crossed as f32 * CROSSED + if unclear { UNCLEAR } else { 0.0 };
        let others = self.labels.len() + self.ties.len();
        if self.scene.crowded {
            return (cost, 2 * own.len() + others);
        }
        let reach = at.expand(FAR + PLAINLY);
        let near = self.bounds.iter().zip(&self.scene.outlines);
        let near = near.filter(|(b, _)| b.intersects(reach));
        let near: usize = near.map(|(_, points)| points.len()).sum();
        (cost, 2 * own.len() + self.bounds.len() + near + others)
    }
}

impl Kept {
    /// When all have their places: no line goes through another box if it can go elsewhere.
    fn tie_all(&mut self) {
        for (i, wanted) in self.scene.wanted.iter().enumerate() {
            let at = self.places[i];
            self.places[i] = Rect::NOTHING;
            self.ties[i] = self.scene.tie(&self.bounds, wanted, at, &self.places);
            self.places[i] = at;
        }
    }
}

impl Scene {
    /// Whether the ROI of a box is not plainly the nearest one to it.
    fn is_unclear(&self, bounds: &[Rect], own: usize, at: Rect, away: f32) -> bool {
        away > FAR || self.crowded || self.is_other_nearer(bounds, own, at, away + PLAINLY)
    }

    fn is_other_nearer(&self, bounds: &[Rect], own: usize, at: Rect, than: f32) -> bool {
        let near = at.expand(than);
        self.outlines
            .iter()
            .zip(bounds)
            .enumerate()
            .any(|(i, o)| i != own && o.1.intersects(near) && distance(at, o.0) < than)
    }

    /// The line from the outline of an ROI to the box with its values, or None where that is
    /// not needed. Not through the `others`, when there is another way.
    fn tie(&self, bounds: &[Rect], wanted: &Wanted, at: Rect, others: &[Rect]) -> Tie {
        let own = wanted.own.and_then(|i| Some((i, self.outlines.get(i)?)));
        let Some((own, points)) = own.filter(|(_, points)| !points.is_empty()) else {
            // Its outline is beside the image or not known.
            let from = wanted.of.clamp(at.center());
            return Some(straight(from, at.clamp(from)));
        };
        let away = distance(at, points);
        if !wanted.tied && !self.is_unclear(bounds, own, at, away) {
            return None;
        }
        // Of a box that is on the outline itself, to a part of that beside it.
        let long = |p: &Pos2| {
            let long = at.distance_to_pos(*p);
            (long < SEEN, long)
        };
        let order = |a: &&Pos2, b: &&Pos2| {
            let (a, b) = (long(a), long(b));
            a.0.cmp(&b.0).then(a.1.total_cmp(&b.1))
        };
        let nearest = points.iter().min_by(order)?;
        let tie = [*nearest, at.clamp(*nearest)];
        let is_free = |tie: &[Pos2; 2]| !others.iter().any(|o| crosses(*tie, *o));
        let usual = straight(tie[0], tie[1]);
        if is_free(&tie) {
            return Some(usual);
        }
        let few = if self.wanted.len() > APART { 8 } else { 48 };
        let from = points.iter().step_by(points.len().div_ceil(few));
        let ends = |p: Pos2| {
            let (x, y) = (at.center().x, at.center().y);
            [
                at.clamp(p),
                pos2(x, at.top()),
                pos2(x, at.bottom()),
                pos2(at.left(), y),
                pos2(at.right(), y),
            ]
        };
        let all = from.flat_map(|p| ends(*p).map(|to| [*p, to]));
        // Nor through the box itself.
        let all = all.filter(|t| is_free(t) && !crosses(*t, at.shrink(1.0)));
        let long = |t: &[Pos2; 2]| t[0].distance_sq(t[1]);
        if let Some([from, to]) = all.min_by(|a, b| long(a).total_cmp(&long(b))) {
            return Some(straight(from, to));
        }
        if self.wanted.len() > APART {
            return Some(usual);
        }
        // Round a corner of another box.
        let corners = others.iter().filter(|o| o.is_positive());
        let corners = corners.flat_map(|o| {
            let o = o.expand(5.0);
            [
                o.left_top(),
                o.right_top(),
                o.right_bottom(),
                o.left_bottom(),
            ]
        });
        let corners = corners.filter(|c| self.room.contains(*c));
        let length = |t: &[Pos2; 3]| t[0].distance(t[1]) + t[1].distance(t[2]);
        let mut best = (usual, f32::INFINITY);
        for corner in corners {
            let to = at.clamp(corner);
            if !is_free(&[corner, to]) {
                continue;
            }
            for from in points.iter().step_by(points.len().div_ceil(24)) {
                let round = [*from, corner, to];
                let long = length(&round);
                if long < best.1
                    && is_free(&[*from, corner])
                    && !crosses([*from, corner], at.shrink(1.0))
                {
                    best = (round, long);
                }
            }
        }
        Some(best.0)
    }

    fn inside(&self, wanted: &Wanted, at: Pos2) -> Rect {
        let (room, size) = (self.room, wanted.size);
        let x = at.x.min(room.right() - size.x).max(room.left());
        let y = at.y.min(room.bottom() - size.y).max(room.top());
        Rect::from_min_size(pos2(x, y), size)
    }

    fn covers_text(&self, at: Rect) -> bool {
        self.texts.iter().any(|t| covered(at, *t) > 0.0)
    }

    /// Those that a label of this ROI should not cover. Inside a larger ROI there is often no
    /// place outside of that.
    fn boxes_for(&self, wanted: &Wanted) -> impl Iterator<Item = Rect> {
        let of = wanted.of;
        let around = move |b: &Rect| b.contains_rect(of) && !of.contains_rect(*b);
        self.boxes.iter().copied().filter(move |b| !around(b))
    }

    fn covers_box(&self, wanted: &Wanted, at: Rect) -> bool {
        self.boxes_for(wanted).any(|b| covered(at, b) > 0.0)
    }
}

/// The nearest place to `wanted` in `room` where nothing else is, above or below it or at the
/// sides of the room. `wanted` when there is none.
pub fn beside(wanted: Rect, room: Rect, taken: &[Rect]) -> Rect {
    let is_free = |at: &Rect| !taken.iter().any(|t| t.expand(4.0).intersects(*at));
    let columns = [
        wanted.left(),
        room.center().x - wanted.width() / 2.0,
        room.left(),
        room.right() - wanted.width(),
    ];
    // The edges of what is there are where a free place begins.
    let rows = taken
        .iter()
        .flat_map(|t| [t.top() - 5.0 - wanted.height(), t.bottom() + 5.0]);
    let rows: Vec<f32> = rows.chain([wanted.top()]).collect();
    let all = columns
        .iter()
        .flat_map(|x| rows.iter().map(move |y| pos2(*x, *y)));
    let all = all.map(|min| Rect::from_min_size(min, wanted.size()));
    let away = |at: &Rect| (at.min - wanted.min).length();
    all.filter(|at| room.contains_rect(*at) && is_free(at))
        .min_by(|a, b| away(a).total_cmp(&away(b)))
        .unwrap_or(wanted)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROOM: Rect = Rect::from_min_max(pos2(0.0, 0.0), pos2(1600.0, 1000.0));

    fn wanted(of: Rect) -> Wanted {
        Wanted {
            id: None,
            of,
            size: vec2(150.0, 60.0),
            gap: 6.0,
            moved: None,
            own: None,
            tied: false,
        }
    }

    fn square(x: f32, y: f32) -> Rect {
        Rect::from_min_size(pos2(x, y), Vec2::splat(20.0))
    }

    /// All labels on one spot, beside texts in its corners.
    fn scene(labels: usize, of: Rect, texts: Vec<Rect>) -> Scene {
        Scene {
            room: ROOM,
            texts,
            boxes: vec![of; labels],
            lines: Lines::new(ROOM),
            outlines: Vec::new(),
            crowded: false,
            wanted: vec![wanted(of); labels],
        }
    }

    /// The whole image but one corner is covered by texts.
    fn full() -> Vec<Rect> {
        let left = Rect::from_min_max(ROOM.min, pos2(1300.0, 1000.0));
        vec![left, Rect::from_min_max(ROOM.min, pos2(1600.0, 700.0))]
    }

    #[test]
    fn labels_do_not_cover_each_other_or_a_text() {
        let mut places = Places::default();
        let of = square(800.0, 500.0);
        let all = places.of(0, ImageKey(0), scene(3, of, vec![]));
        // To the right and below, then two others beside it.
        assert_eq!(all[0].min, pos2(826.0, 524.0));
        for (i, a) in all.iter().enumerate() {
            assert!(all[i + 1..].iter().all(|b| covered(*a, *b) == 0.0));
            assert_eq!(covered(*a, of), 0.0);
        }
        // The places beside it are all taken by text.
        places.end_frame();
        let all = places.of(0, ImageKey(0), scene(1, of, full()));
        assert!(all[0].left() >= 1300.0 && all[0].top() >= 700.0, "{all:?}");
    }

    /// As on a narrow window: the place beside a line has another line in it, and what is free
    /// is further away.
    #[test]
    fn labels_do_not_cover_the_line_of_another_roi() {
        let mut places = Places::default();
        let of = Rect::from_min_max(pos2(300.0, 200.0), pos2(500.0, 260.0));
        let mut two = scene(1, of, vec![]);
        two.boxes.clear();
        let usual = places.of(0, ImageKey(0), two.clone())[0];
        // Right through where it would be, and through all other places at the right.
        let line = [pos2(700.0, 100.0), pos2(506.0, 420.0)];
        two.lines.line(line[0], line[1]);
        let on_line = |at: Rect| {
            let steps = (0..=1000_u16).map(|i| line[0].lerp(line[1], f32::from(i) / 1000.0));
            steps.filter(|p| at.contains(*p)).count()
        };
        assert!(on_line(usual) > 0);
        let at = places.of(0, ImageKey(0), two.clone())[0];
        assert_eq!(on_line(at), 0, "{at:?}");
        assert!(ROOM.contains_rect(at));
        // One gap is left in the whole image, which is not much larger than the label.
        for i in 0..200_u16 {
            let y = f32::from(i) * 5.0;
            let gap = (610.0..690.0).contains(&y);
            let end = if gap { 1200.0 } else { 1600.0 };
            two.lines.line(pos2(0.0, y), pos2(end, y));
            two.lines.line(pos2(end.max(1380.0), y), pos2(1600.0, y));
        }
        let at = places.of(0, ImageKey(0), two.clone())[0];
        let gap = Rect::from_min_max(pos2(1200.0, 605.0), pos2(1380.0, 690.0));
        assert!(gap.contains_rect(at), "{at:?}");
    }

    #[test]
    fn a_label_stays_inside_a_larger_roi_but_not_over_a_smaller_one() {
        let mut places = Places::default();
        let of = square(800.0, 500.0);
        let mut nested = scene(1, of, vec![]);
        // Around it, the whole anatomy.
        nested.boxes.push(ROOM.shrink(20.0));
        let at = places.of(0, ImageKey(0), nested.clone())[0];
        assert_eq!(at.min, pos2(826.0, 524.0));
        // Its neighbour is where the label would be.
        let neighbour = square(900.0, 540.0);
        nested.boxes.push(neighbour);
        let at = places.of(0, ImageKey(0), nested)[0];
        assert_eq!(covered(at, neighbour), 0.0);
        assert!(at.distance_to_pos(of.center()) < 40.0, "{at:?}");
    }

    #[test]
    fn a_line_far_outside_is_little_work() {
        let mut lines = Lines::new(ROOM);
        lines.line(pos2(-1e7, 500.0), pos2(1e7, 500.0));
        let sums = lines.sums();
        let at = |y: f32| {
            lines.below(
                &sums,
                Rect::from_min_size(pos2(1500.0, y), vec2(50.0, 40.0)),
            )
        };
        assert!(at(480.0) > 0);
        assert_eq!((at(400.0), at(520.0)), (0, 0));
        lines.line(pos2(f32::NAN, 0.0), pos2(1.0, 1.0));
    }

    #[test]
    fn a_few_do_not_cover_each_other() {
        // Seven ROIs on one spot of a narrow image: there are not seven places beside them.
        let mut places = Places::default();
        let mut crowd = scene(7, square(300.0, 400.0), vec![]);
        crowd.room = Rect::from_min_max(pos2(0.0, 0.0), pos2(560.0, 900.0));
        for wanted in &mut crowd.wanted {
            wanted.size = vec2(180.0, 90.0);
        }
        let mut all = places.of(0, ImageKey(0), crowd.clone());
        while places.end_frame() {
            all = places.of(0, ImageKey(0), crowd.clone());
        }
        for (i, a) in all.iter().enumerate() {
            assert!(crowd.room.contains_rect(*a), "{a:?}");
            for b in &all[..i] {
                assert_eq!(covered(*a, *b), 0.0, "{all:?}");
            }
        }
    }

    #[test]
    fn the_work_of_a_frame_is_bounded() {
        let mut places = Places::default();
        let of = square(300.0, 300.0);
        // As many as there can be: each is compared at 7 places with all before it and all
        // ROIs. On one spot this never leads to a search of the whole image.
        let crowd = scene(MANY, of, vec![]);
        places.of(0, ImageKey(0), crowd.clone());
        assert!(places.work <= 7 * MANY * 2 * MANY, "{}", places.work);
        assert!(!places.end_frame());
        // The next frames do nothing.
        places.work = 0;
        places.of(0, ImageKey(0), crowd);
        assert_eq!(places.work, 0);
        places.end_frame();

        // Every one of them needs the search. It is for few in one frame.
        let crowd = scene(MANY, of, full());
        let one_search = SEARCHED as usize * 11 / 10 * (2 * MANY + 2);
        let mut frames = 0;
        loop {
            places.work = 0;
            let all = places.of(0, ImageKey(0), crowd.clone());
            let beside = 7 * MANY * (2 * MANY + 2);
            assert!(places.work <= beside + COMPARED + one_search);
            frames += 1;
            if !places.end_frame() {
                assert!(all.iter().all(|at| !crowd.covers_text(*at)));
                break;
            }
        }
        assert!((2..=MANY).contains(&frames), "{frames}");
        places.work = 0;
        places.of(0, ImageKey(0), crowd);
        assert_eq!(places.work, 0);
    }

    /// Points on the edge of a rectangle.
    fn outline(of: Rect) -> Arc<Vec<Pos2>> {
        let corners = [
            of.left_top(),
            of.right_top(),
            of.right_bottom(),
            of.left_bottom(),
        ];
        let mut trace = Trace::default();
        for i in 0..4 {
            trace.line(ROOM, corners[i], corners[(i + 1) % 4]);
        }
        Arc::new(trace.points(400))
    }

    #[test]
    fn values_are_where_their_own_roi_is_the_nearest() {
        let mut places = Places::default();
        let of = square(800.0, 500.0);
        let mut two = scene(1, of, vec![]);
        two.outlines.push(outline(of));
        two.wanted[0].own = Some(0);
        let usual = places.of(0, ImageKey(0), two.clone())[0];
        // Plainly beside the only one.
        assert_eq!(places.ties(0, ImageKey(0)), [None]);
        // Another one just beside that, and none below it.
        let other = Rect::from_min_size(usual.right_top() + vec2(3.0, 0.0), vec2(40.0, 60.0));
        two.boxes.push(other);
        two.outlines.push(outline(other));
        let at = places.of(0, ImageKey(0), two.clone())[0];
        assert_ne!(at, usual);
        assert!(at.distance_to_pos(of.center()) < 40.0, "{at:?}");
        assert_eq!(places.ties(0, ImageKey(0)), [None]);
        // Around it on all sides: not a must, but then there is a line to its outline.
        let around = Rect::from_center_size(of.center(), vec2(350.0, 170.0));
        two.outlines.push(outline(around));
        let at = places.of(0, ImageKey(0), two.clone())[0];
        let [from, _, to] = places.ties(0, ImageKey(0))[0].expect("a line");
        assert!(two.outlines[0].contains(&from), "{from:?}");
        assert!(at.distance_to_pos(to) < 0.01 && from.distance(to) >= SEEN);
        // A corner of the space of a circle is far from the circle.
        let ring = (0..100_u8).map(|i| of.center() + 200.0 * Vec2::angled(f32::from(i) * 0.0628));
        let mut round = scene(
            1,
            Rect::from_center_size(of.center(), Vec2::splat(400.0)),
            vec![],
        );
        round.outlines.push(Arc::new(ring.collect()));
        round.wanted[0].own = Some(0);
        places.of(0, ImageKey(0), round);
        let [from, ..] = places.ties(0, ImageKey(0))[0].expect("a line");
        assert!((from.distance(of.center()) - 200.0).abs() < 0.1);
    }

    /// Outlines on one spot, and values with a line each.
    #[test]
    fn lines_go_through_no_other_values() {
        let mut places = Places::default();
        let of = square(800.0, 500.0);
        let mut crowd = scene(8, of, vec![]);
        crowd.outlines = vec![outline(of); 8];
        for (i, wanted) in crowd.wanted.iter_mut().enumerate() {
            wanted.own = Some(i);
        }
        let mut at = places.of(0, ImageKey(0), crowd.clone());
        while places.end_frame() {
            at = places.of(0, ImageKey(0), crowd.clone());
        }
        let ties = places.ties(0, ImageKey(0));
        assert_eq!(ties.len(), 8);
        for (i, tie) in ties.iter().enumerate() {
            let tie = tie.expect("a line");
            let through = (0..8).filter(|n| *n != i && goes_through(tie, at[*n]));
            assert_eq!(through.count(), 0, "{i}: {tie:?} {at:?}");
        }
    }

    /// Long outlines round each other, as many as there can be.
    #[test]
    fn to_find_the_nearest_is_little_work() {
        let mut places = Places::default();
        let each = points_of_each(MANY);
        let mut crowd = scene(MANY, square(800.0, 500.0), vec![]);
        for (i, wanted) in crowd.wanted.iter_mut().enumerate() {
            let size = Vec2::splat(100.0 + 4.0 * i as f32);
            wanted.of = Rect::from_center_size(pos2(800.0, 500.0), size);
            wanted.own = Some(i);
            let all = outline(wanted.of);
            let step = all.len().div_ceil(each);
            let few = all.iter().step_by(step).copied().collect();
            crowd.outlines.push(Arc::new(few));
        }
        places.of(0, ImageKey(0), crowd);
        assert!(places.work < 40_000_000, "{}", places.work);
    }

    #[test]
    fn labels_keep_their_places_beside_rois_that_move() {
        let mut document = viewer_roi_tools::Document::default();
        let roi = viewer_roi::Roi::new(viewer_roi::Shape::Point(viewer_roi::Point::new(0.0, 0.0)));
        let ids = document.load(ImageKey(0), vec![roi; MANY]);
        let mut places = Places::default();
        let at = |y: f32| {
            let mut scene = scene(MANY, square(1300.0, y), full());
            for (wanted, id) in scene.wanted.iter_mut().zip(&ids) {
                wanted.id = Some(*id);
            }
            scene
        };
        let mut before = places.of(0, ImageKey(0), at(850.0));
        while places.end_frame() {
            before = places.of(0, ImageKey(0), at(850.0));
        }
        let after = places.of(0, ImageKey(0), at(845.0));
        // The last one has no turn in this frame, and moves along if there is room.
        let (a, b) = (before.last().unwrap(), after.last().unwrap());
        let along = a.translate(vec2(0.0, -5.0));
        assert!(!at(845.0).covers_text(*b));
        assert!(*b == along || along.top() < 700.0, "{a:?} {b:?}");
    }

    #[test]
    fn a_note_is_where_nothing_else_is() {
        let rect = |x: f32, y: f32, w: f32, h: f32| Rect::from_min_size(pos2(x, y), vec2(w, h));
        let room = rect(0.0, 0.0, 400.0, 300.0);
        let wanted = rect(100.0, 100.0, 200.0, 20.0);
        assert_eq!(beside(wanted, room, &[]), wanted);
        // It goes above the card, whose lower end is further away.
        let card = rect(150.0, 90.0, 100.0, 80.0);
        assert_eq!(
            beside(wanted, room, &[card]),
            rect(100.0, 65.0, 200.0, 20.0)
        );
        // Another card is there, so below.
        let above = rect(0.0, 0.0, 400.0, 80.0);
        let below = beside(wanted, room, &[card, above]);
        assert_eq!(below, rect(100.0, 175.0, 200.0, 20.0));
        assert_eq!(beside(wanted, room, &[room]), wanted);
    }
}
