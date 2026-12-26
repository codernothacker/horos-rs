//! Points, lengths and angles in the planes. They lie in the patient and not on an image, so
//! their values do not depend on the plane, and every plane through them shows them. They
//! belong to the study and are written as soon as they are made. All windows of a study that
//! are open have the same ones.

use super::draw::{Place, distance, image_text};
use super::look::reading;
use super::scene::{Scene, position};
use crate::feature::Request;
use crate::tasks::{Message, Services, lock};
use crate::theme;
use crate::toolbar::floating::settle;
use eframe::egui::{Align2, Color32, Painter, Pos2, Rect, Shape, Stroke, pos2, vec2};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use viewer_library::{SeriesId, SpaceMeasure, StudyId};
use viewer_mpr::{Command, Moment, SeriesVolume, View, ViewOutput, distances};
use viewer_types::{Vec3, cross, dot};

/// Ends that are nearer than this on the screen are one, in points.
const APART: f32 = 3.0;
/// How near the pointer has to be, in points.
const NEAR: f32 = 7.0;
/// Steps that can be undone.
const HISTORY: usize = 200;
/// Of a step to the next slice: as near as this a plane goes through a measurement.
const ON: f64 = 0.25;
/// Texts that go out of the way of each other, with those of the view. With more there is no
/// room for that.
const SETTLED: usize = 60;
const COLOR: Color32 = Color32::from_rgb(120, 230, 120);
const CHOSEN: Color32 = Color32::from_rgb(255, 235, 90);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Length,
    Angle,
    Point,
}

impl Kind {
    pub const ALL: [Self; 3] = [Self::Length, Self::Angle, Self::Point];

    pub fn of(points: usize) -> Self {
        match points {
            1 => Self::Point,
            2 => Self::Length,
            _ => Self::Angle,
        }
    }

    fn points(self) -> usize {
        match self {
            Self::Point => 1,
            Self::Length => 2,
            Self::Angle => 3,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Length => "Length",
            Self::Angle => "Angle",
            Self::Point => "Point",
        }
    }
}

/// The measurements of a study, for all of its windows and for the thread that writes them.
#[derive(Default)]
pub struct Store {
    all: Mutex<Vec<SpaceMeasure>>,
    /// Grows with every change of `all`.
    revision: AtomicU64,
    writing: AtomicUsize,
    /// What is shown is not what the library has.
    failed: AtomicBool,
}

impl Store {
    pub fn new(all: Vec<SpaceMeasure>) -> Self {
        Self {
            all: Mutex::new(all),
            ..Self::default()
        }
    }

    pub fn is_writing(&self) -> bool {
        self.writing.load(Ordering::Acquire) > 0
    }

    /// Those that have the coordinates of `space`, the oldest first.
    pub fn all(&self, space: &str) -> Vec<SpaceMeasure> {
        let all = lock(&self.all);
        all.iter().filter(|m| m.space == space).cloned().collect()
    }

    /// For the screen, before the library has it.
    pub fn change(&self, change: &Change) {
        let mut all = lock(&self.all);
        all.retain(|m| !change.remove.contains(&m.uid));
        for new in &change.put {
            match all.iter_mut().find(|m| m.uid == new.uid) {
                Some(old) => old.clone_from(new),
                None => all.push(new.clone()),
            }
        }
        self.revision.fetch_add(1, Ordering::AcqRel);
    }

    /// The same number as before means the same measurements.
    pub fn revision(&self) -> u64 {
        self.revision.load(Ordering::Acquire)
    }

    /// Writes on another thread, one after the other.
    pub fn write(self: &Arc<Self>, study: StudyId, change: Change, services: Services) {
        self.writing.fetch_add(1, Ordering::AcqRel);
        let (store, library) = (Arc::clone(self), services.library.clone());
        services.tasks.query(move |bus| {
            let done = library.change_space_measures(study, &change.put, &change.remove);
            if let Err(e) = done {
                store.failed.store(true, Ordering::Release);
                let text = format!("The measurement was not saved: {e}");
                bus.send(Message::Request(Request::Trouble(text)));
            }
            // Nothing stays on the screen that is not in the library.
            if store.writing.load(Ordering::Acquire) == 1
                && store.failed.swap(false, Ordering::AcqRel)
                && let Ok(all) = library.space_measures(study)
            {
                *lock(&store.all) = all;
                store.revision.fetch_add(1, Ordering::AcqRel);
            }
            store.writing.fetch_sub(1, Ordering::AcqRel);
            bus.ctx().request_repaint_of(eframe::egui::ViewportId::ROOT);
        });
    }
}

/// For the library.
pub struct Change {
    put: Vec<SpaceMeasure>,
    remove: Vec<String>,
}

impl Change {
    pub fn new(before: &[SpaceMeasure], after: &[SpaceMeasure]) -> Self {
        let gone = |m: &&SpaceMeasure| after.iter().all(|a| a.uid != m.uid);
        Self {
            put: after.to_vec(),
            remove: before.iter().filter(gone).map(|m| m.uid.clone()).collect(),
        }
    }
}

/// Names the coordinates of a volume.
pub fn space_of(volume: &SeriesVolume, series: SeriesId) -> String {
    let uid = volume.space().frame_of_reference_uid;
    uid.unwrap_or_else(|| format!("series {}", series.0))
}

/// One for undo: the same measurements before and afterwards, as far as they were there.
struct Step {
    at: Moment,
    before: Vec<SpaceMeasure>,
    after: Vec<SpaceMeasure>,
}

/// One that is not complete.
#[derive(Clone, Debug, PartialEq)]
pub struct Begun {
    kind: Kind,
    view: View,
    points: Vec<Vec3>,
    /// Where the pointer is.
    next: Vec3,
}

/// How a plane lies to a measurement that it shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lies {
    On,
    /// The next slice, inside the slab, or at another time.
    Beside,
}

/// Those of a window.
#[derive(Default)]
pub struct Measures {
    pub store: Option<(StudyId, Arc<Store>)>,
    /// What the mouse makes.
    tool: Option<Kind>,
    pub begun: Option<Begun>,
    /// One that is being changed, as it was, and which of its points.
    held: Option<(SpaceMeasure, usize)>,
    pub chosen: Option<String>,
    pub hidden: bool,
    undo: Vec<Step>,
    redo: Vec<Step>,
    /// To be written.
    pub changes: Vec<Change>,
}

fn sub(a: Vec3, b: Vec3) -> Vec3 {
    std::array::from_fn(|i| a[i] - b[i])
}

fn length(a: Vec3) -> f64 {
    dot(a, a).sqrt()
}

/// `None` for one that has nearly no length.
fn unit(a: Vec3) -> Option<Vec3> {
    let l = length(a);
    (l > 1e-9).then(|| a.map(|v| v / l))
}

/// The value in the patient: mm, or degrees. A point has none.
pub fn value(points: &[Vec3]) -> Option<f64> {
    match points {
        [a, b] => Some(length(sub(*b, *a))),
        [a, corner, b] => {
            let (a, b) = (sub(*a, *corner), sub(*b, *corner));
            // Right for all angles, also for very small ones.
            Some(length(cross(a, b)).atan2(dot(a, b)).to_degrees())
        }
        _ => None,
    }
}

fn words(points: &[Vec3]) -> Option<String> {
    let value = value(points)?;
    Some(if points.len() == 2 {
        format!("{value:.1} mm")
    } else {
        format!("{value:.1}°")
    })
}

/// The shortest and the longest that a length can be, when its ends are not certain.
pub fn range(m: &SpaceMeasure) -> Option<[f64; 2]> {
    let [a, b] = m.sight.as_ref()?.reach[..] else {
        return None;
    };
    let range = distances(a, b);
    // What is less than the last digit that is shown is no doubt.
    (range[1] - range[0] >= 0.05).then_some(range)
}

/// How far a place is uncertain in the line of sight, mm.
pub fn depth(reach: &[Vec3; 2]) -> f64 {
    length(sub(reach[1], reach[0]))
}

/// What is not certain about points that were found in a 3D picture.
pub fn unsure(m: &SpaceMeasure) -> Option<String> {
    if let Some([low, high]) = range(m) {
        return Some(format!("Ends not certain: {low:.1} to {high:.1} mm"));
    }
    let deepest = m.sight.as_ref()?.reach.iter().map(depth);
    let deepest = deepest.fold(0.0, f64::max);
    (deepest > 0.0).then(|| format!("Depth not certain: {deepest:.1} mm"))
}

/// Where it was made, when that was not in a plane.
fn source(m: &SpaceMeasure) -> Option<&'static str> {
    Some(match m.sight.as_ref()?.projection {
        true => "Made in a 3D projection",
        false => "Made in a volume rendering",
    })
}

/// Puts an end to a place in a plane, which is certain.
fn moved(m: &mut SpaceMeasure, end: usize, to: Vec3) {
    m.points[end] = to;
    if let Some(sight) = &mut m.sight {
        sight.reach[end] = [to; 2];
    }
    m.sight.take_if(|s| s.reach.iter().all(|[a, b]| a == b));
}

/// What a slab does to a measurement: it lies in the plane in its middle, and what is seen can
/// be anywhere between its faces.
fn doubt(kind: Kind) -> &'static str {
    match kind {
        Kind::Length => "the true length can be greater",
        Kind::Angle => "the true angle can be another one",
        Kind::Point => "the depth is not certain",
    }
}

impl Measures {
    pub fn is_possible(&self) -> bool {
        self.store.is_some()
    }

    pub fn tool(&self) -> Option<Kind> {
        self.tool.filter(|_| self.is_possible())
    }

    pub fn set_tool(&mut self, tool: Option<Kind>) {
        (self.tool, self.begun) = (tool, None);
        if tool.is_some() {
            self.hidden = false;
        }
    }

    /// False when there was nothing to stop.
    pub fn stop(&mut self) -> bool {
        let begun = self.begun.take().is_some();
        begun || self.tool.take().is_some()
    }

    fn keep(&mut self, at: Moment, before: Vec<SpaceMeasure>, after: Vec<SpaceMeasure>) {
        self.redo.clear();
        if self.undo.len() == HISTORY {
            self.undo.remove(0);
        }
        self.write(&before, &after);
        self.undo.push(Step { at, before, after });
    }

    fn write(&mut self, before: &[SpaceMeasure], after: &[SpaceMeasure]) {
        let change = Change::new(before, after);
        if let Some((_, store)) = &self.store {
            store.change(&change);
        }
        self.changes.push(change);
    }

    fn step(&mut self, back: bool, now: Moment) -> bool {
        let steps = if back { &mut self.undo } else { &mut self.redo };
        let Some(step) = steps.pop() else {
            return false;
        };
        if back {
            self.write(&step.after, &step.before);
        } else {
            self.write(&step.before, &step.after);
        }
        let other = if back { &mut self.redo } else { &mut self.undo };
        other.push(Step { at: now, ..step });
        true
    }
}

impl Scene {
    /// Names the coordinates of the base.
    fn space(&self) -> Option<String> {
        Some(space_of(self.base.volume.as_ref()?, self.base.series))
    }

    fn phase(&self) -> Option<u32> {
        self.time.as_ref().map(|t| t.store.current() as u32)
    }

    /// Those of the study that have the coordinates of the base, the oldest first.
    pub fn measured(&self) -> Vec<SpaceMeasure> {
        let (Some((_, store)), Some(space)) = (&self.measures.store, self.space()) else {
            return Vec::new();
        };
        store.all(&space)
    }

    /// The distance from a plane to the next slice.
    fn step_mm(&self, view: View) -> f64 {
        let planes = self.planes.get();
        planes.grid().voxel_size_along(planes.normal(view))
    }

    /// `None` when the plane has nothing to do with it.
    pub fn lies(&self, view: View, m: &SpaceMeasure) -> Option<Lies> {
        let planes = self.planes.get();
        let (plane, step) = (planes.plane(view), self.step_mm(view));
        let away = m.points.iter().map(|p| plane.patient_to_pixel(*p).2.abs());
        let away = away.fold(0.0, f64::max);
        let same_time = m.phase.is_none() || m.phase == self.phase();
        let beside = step.max(planes.slab(view).0 / 2.0) + 1e-6;
        match away {
            _ if away <= ON * step && same_time => Some(Lies::On),
            _ if away <= beside => Some(Lies::Beside),
            _ => None,
        }
    }

    /// The value of a measurement: a length, an angle, or what the volume holds there.
    pub fn value_of(&self, points: &[Vec3]) -> String {
        words(points).unwrap_or_else(|| {
            let point = points[0];
            let sample = match (&self.over, &self.base.volume) {
                (Some(over), Some(_)) if self.show == super::Show::Over => {
                    over.fusion.read(point).overlay
                }
                (_, Some(base)) => base.sample(point),
                _ => None,
            };
            sample.map_or_else(|| "Outside the images".into(), |s| reading(&s))
        })
    }

    // Undo

    pub fn can_undo(&self) -> bool {
        self.planes.get().can_undo() || !self.measures.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        self.planes.get().can_redo() || !self.measures.redo.is_empty()
    }

    /// The planes and the measurements have one order: a measurement is undone when the planes
    /// are again as they were when it was made.
    pub fn undo(&mut self) {
        self.measures.begun = None;
        let now = self.planes.get().moment();
        let here = self.measures.undo.last().is_some_and(|s| s.at == now);
        if !here && self.planes.undo() {
            return;
        }
        self.measures.step(true, now);
    }

    pub fn redo(&mut self) {
        self.measures.begun = None;
        let now = self.planes.get().moment();
        let here = self.measures.redo.last().is_some_and(|s| s.at == now);
        if !here && self.planes.redo() {
            return;
        }
        self.measures.step(false, now);
    }

    // The mouse

    /// The end of a measurement of this very plane that is under the pointer.
    fn end_at(&self, view: View, place: Place, at: Pos2) -> Option<(SpaceMeasure, usize)> {
        let plane = self.planes.output(view).plane;
        let mut nearest: Option<(f32, SpaceMeasure, usize)> = None;
        for m in self.seen(view) {
            if m.1 != Lies::On {
                continue;
            }
            for (i, p) in m.0.points.iter().enumerate() {
                let (c, r, _) = plane.patient_to_pixel(*p);
                let d = place.point([c, r]).distance(at);
                if d <= NEAR && nearest.as_ref().is_none_or(|(n, ..)| d < *n) {
                    nearest = Some((d, m.0.clone(), i));
                }
            }
        }
        nearest.map(|(_, m, i)| (m, i))
    }

    fn seen(&self, view: View) -> Vec<(SpaceMeasure, Lies)> {
        if self.measures.hidden {
            return Vec::new();
        }
        let all = self.measured().into_iter();
        all.filter_map(|m| self.lies(view, &m).map(|l| (m, l)))
            .collect()
    }

    /// Whether a drag takes an end that lies there.
    pub fn take_end(&mut self, view: View, place: Place, at: Pos2) -> bool {
        let Some((m, i)) = self.end_at(view, place, at) else {
            return false;
        };
        self.measures.chosen = Some(m.uid.clone());
        self.measures.held = Some((m, i));
        true
    }

    pub fn is_on_end(&self, view: View, place: Place, at: Pos2) -> bool {
        self.measures.begun.is_none() && self.end_at(view, place, at).is_some()
    }

    /// Moves the end that was taken. In the end it is a step for undo.
    pub fn drag_end(&mut self, view: View, place: Place, at: Option<Pos2>, last: bool) {
        let Some((before, i)) = &self.measures.held else {
            return;
        };
        let Some((_, store)) = &self.measures.store else {
            return;
        };
        let now = lock(&store.all)
            .iter()
            .find(|m| m.uid == before.uid)
            .cloned();
        // Another window can have removed it.
        let Some(mut after) = now else {
            self.measures.held = None;
            return;
        };
        if let Some(at) = at {
            moved(&mut after, *i, self.point_at(view, place, at));
        }
        after.slab = after.slab.max(self.planes.get().slab(view).0);
        if !last {
            // On the screen at once, in the library when it stays there.
            let change = Change {
                put: vec![after],
                remove: Vec::new(),
            };
            store.change(&change);
            return;
        }
        if let Some((before, _)) = self.measures.held.take()
            && before != after
        {
            let now = self.planes.get().moment();
            self.measures.keep(now, vec![before], vec![after]);
        }
    }

    #[cfg(test)]
    pub fn put_end(&mut self, m: &SpaceMeasure, end: usize, to: Vec3) {
        let mut after = m.clone();
        moved(&mut after, end, to);
        let now = self.planes.get().moment();
        self.measures.keep(now, vec![m.clone()], vec![after]);
    }

    fn point_at(&self, view: View, place: Place, at: Pos2) -> Vec3 {
        let [c, r] = place.pixel(at.clamp(place.rect.min, place.rect.max));
        let plane = self.planes.output(view).plane;
        plane.pixel_to_patient(c, r)
    }

    /// The mouse goes down on, or clicks, a place with a tool.
    pub fn begin_measure(&mut self, view: View, place: Place, at: Pos2) {
        let Some(kind) = self.measures.tool() else {
            return;
        };
        let point = self.point_at(view, place, at);
        self.forget_begun(view);
        if self.measures.begun.is_none() {
            self.measures.begun = Some(Begun {
                kind,
                view,
                points: vec![point],
                next: point,
            });
        }
        self.aim(view, place, at);
    }

    /// One that was begun ends in the same plane or not at all.
    fn forget_begun(&mut self, view: View) {
        let plane = self.planes.get().plane(view);
        let near = self.step_mm(view) * ON;
        self.measures.begun.take_if(|b| {
            let off = b.points.iter().map(|p| plane.patient_to_pixel(*p).2.abs());
            b.view != view || off.fold(0.0, f64::max) > near
        });
    }

    /// The pointer is there now.
    pub fn aim(&mut self, view: View, place: Place, at: Pos2) {
        let next = self.point_at(view, place, at);
        if let Some(begun) = &mut self.measures.begun
            && begun.view == view
        {
            begun.next = next;
        }
    }

    /// The mouse was let go, or has clicked.
    pub fn go_on_measure(&mut self, view: View, place: Place) {
        self.forget_begun(view);
        let plane = self.planes.output(view).plane;
        let Some(begun) = &mut self.measures.begun else {
            return;
        };
        let on_screen = |p: Vec3| {
            let (c, r, _) = plane.patient_to_pixel(p);
            place.point([c, r])
        };
        let next = on_screen(begun.next);
        let new = begun
            .points
            .iter()
            .all(|p| on_screen(*p).distance(next) >= APART);
        if new && begun.points.len() < begun.kind.points() {
            begun.points.push(begun.next);
        }
        if begun.points.len() < begun.kind.points() {
            return;
        }
        let points = std::mem::take(&mut begun.points);
        self.measures.begun = None;
        self.keep_measure(view, points);
    }

    /// One, two or three points that were chosen in a view.
    pub fn keep_measure(&mut self, view: View, points: Vec<Vec3>) {
        let (Some(space), Ok(uid)) = (self.space(), crate::volume3d::save::new_uid()) else {
            return;
        };
        let made = SpaceMeasure {
            uid,
            space,
            points,
            slab: self.planes.get().slab(view).0,
            phase: self.phase(),
            name: String::new(),
            sight: None,
        };
        self.measures.chosen = Some(made.uid.clone());
        let now = self.planes.get().moment();
        self.measures.keep(now, Vec::new(), vec![made]);
    }

    /// Chooses what is under the pointer, or nothing.
    pub fn choose_measure(&mut self, view: View, place: Place, at: Pos2) {
        let plane = self.planes.output(view).plane;
        let mut nearest: Option<(f32, String)> = None;
        for (m, _) in self.seen(view) {
            let points = m.points.iter().map(|p| {
                let (c, r, _) = plane.patient_to_pixel(*p);
                place.point([c, r])
            });
            let points: Vec<Pos2> = points.collect();
            let lines = points.windows(2).map(|w| distance(at, w[0], w[1]));
            let d = lines.fold(points[0].distance(at), f32::min);
            if d <= NEAR && nearest.as_ref().is_none_or(|n| d < n.0) {
                nearest = Some((d, m.uid));
            }
        }
        self.measures.chosen = nearest.map(|n| n.1);
    }

    pub fn remove_measures(&mut self, which: impl Fn(&SpaceMeasure) -> bool) -> bool {
        let gone: Vec<_> = self.measured().into_iter().filter(|m| which(m)).collect();
        if gone.is_empty() {
            return false;
        }
        let now = self.planes.get().moment();
        self.measures.keep(now, gone, Vec::new());
        self.measures.chosen = None;
        true
    }

    pub fn remove_chosen(&mut self) -> bool {
        let Some(chosen) = self.measures.chosen.clone() else {
            return false;
        };
        self.remove_measures(|m| m.uid == chosen)
    }

    // To a measurement

    /// Moves the crosshair to it. When it lies in none of the planes then, they are turned
    /// until one of them goes through all of it. One step for undo.
    pub fn show_measure(&mut self, m: &SpaceMeasure) {
        self.measures.chosen = Some(m.uid.clone());
        self.measures.hidden = false;
        if let (Some(time), Some(phase)) = (&mut self.time, m.phase) {
            time.playing = false;
            time.go((phase as usize).min(time.len().saturating_sub(1)));
        }
        let n = m.points.len() as f64;
        let middle = std::array::from_fn(|i| m.points.iter().map(|p| p[i]).sum::<f64>() / n);
        self.planes.begin_drag();
        self.apply(Command::MoveCrosshair { to: middle });
        let on = |s: &Self, v: &View| s.lies(*v, m) == Some(Lies::On);
        let mut view = View::ALL.into_iter().find(|v| on(self, v));
        if view.is_none() && self.planes.get().is_linked() {
            let (nearest, normal) = self.plane_through(&m.points);
            self.turn_to(nearest, normal);
            view = Some(nearest);
        }
        self.planes.end_drag();
        if let Some(view) = view {
            self.active = view;
            self.enlarged = self.enlarged.map(|_| view);
        }
    }

    /// The view that has to be turned least to hold the points, and its normal then.
    fn plane_through(&self, points: &[Vec3]) -> (View, Vec3) {
        let normal = |v| self.planes.get().normal(v);
        let axis = points.get(1).and_then(|p| unit(sub(*p, points[0])));
        let flat = match points {
            [a, corner, b] => unit(cross(sub(*a, *corner), sub(*b, *corner))),
            _ => None,
        };
        let wanted = View::ALL.map(|v| {
            let n = normal(v);
            let to = match (flat, axis) {
                (Some(f), _) if dot(f, n) < 0.0 => Some(f.map(|x| -x)),
                (Some(f), _) => Some(f),
                (None, Some(a)) => {
                    let along = dot(n, a);
                    unit(std::array::from_fn(|i| n[i] - a[i] * along))
                }
                (None, None) => Some(n),
            };
            (v, to.unwrap_or(n), to.map_or(-1.0, |to| dot(to, n)))
        });
        let best = wanted.into_iter().max_by(|a, b| a.2.total_cmp(&b.2));
        best.map_or((View::Axial, normal(View::Axial)), |b| (b.0, b.1))
    }

    /// Turns all planes until this one has that normal: about the normal of one of the others,
    /// and then about that of the third, which is perpendicular to both by then.
    fn turn_to(&mut self, view: View, normal: Vec3) {
        let [first, second] = view.others();
        for (other, last) in [(first, false), (second, true)] {
            let planes = self.planes.get();
            let (axis, now) = (planes.normal(other), planes.normal(view));
            let along = if last { 0.0 } else { dot(normal, axis) };
            let Some(to) = unit(std::array::from_fn(|i| normal[i] - axis[i] * along)) else {
                continue;
            };
            let radians = dot(cross(now, to), axis).atan2(dot(now, to));
            self.apply(Command::RotateLines {
                view: other,
                radians,
                only: None,
            });
        }
    }

    // Texts

    /// In front of the reader as long as a tool is chosen for a view with a slab.
    pub fn slab_warning(&self, view: View) -> Option<String> {
        let kind = self.measures.tool()?;
        let thickness = self.planes.get().slab(view).0;
        (thickness > 0.0).then(|| {
            format!(
                "Measured in the middle of a {thickness:.1} mm slab: {}",
                doubt(kind)
            )
        })
    }

    /// For the list: what it is, and what has to be known about it.
    pub fn about(&self, m: &SpaceMeasure) -> (String, String) {
        let kind = Kind::of(m.points.len());
        let name = if m.name.is_empty() {
            kind.name()
        } else {
            &m.name
        };
        let title = format!("{name}   {}", self.value_of(&m.points));
        let n = m.points.len() as f64;
        let middle = std::array::from_fn(|i| m.points.iter().map(|p| p[i]).sum::<f64>() / n);
        let mut about = position(middle);
        if let (Some(time), Some(phase)) = (&self.time, m.phase) {
            about += &format!("\nPhase {} of {}", phase + 1, time.len());
        }
        if m.slab > 0.0 {
            about += &format!("\nMade in a {:.1} mm slab: {}", m.slab, doubt(kind));
        }
        for line in source(m).map(str::to_owned).into_iter().chain(unsure(m)) {
            about += &format!("\n{line}");
        }
        if View::ALL.iter().all(|v| self.lies(*v, m).is_none()) {
            about += "\nNot in sight. Click to go there";
        }
        (title, about)
    }

    /// For screen readers, what a view shows.
    pub fn spoken(&self, view: View) -> String {
        let mut text = String::new();
        for (m, lies) in self.seen(view) {
            let kind = Kind::of(m.points.len()).name();
            text += &format!(". {kind} {}", self.value_of(&m.points));
            if lies == Lies::Beside {
                text += ", beside this plane";
            }
            if m.slab > 0.0 {
                text += ", made in a slab";
            }
            if let Some(unsure) = unsure(&m) {
                text += &format!(", {}", unsure.to_lowercase());
            }
        }
        text
    }

    /// Labels stay beside what is `taken`: the texts of the view.
    pub fn paint_measures(
        &self,
        painter: &Painter,
        out: &ViewOutput,
        place: Place,
        names: bool,
        taken: &mut Vec<Rect>,
    ) {
        let on_screen = |p: &Vec3| {
            let (c, r, _) = out.plane.patient_to_pixel(*p);
            place.point([c, r])
        };
        for (m, lies) in self.seen(out.view) {
            let points: Vec<Pos2> = m.points.iter().map(on_screen).collect();
            let chosen = self.measures.chosen.as_ref() == Some(&m.uid);
            let mut text = vec![(self.value_of(&m.points), None)];
            if names && !m.name.is_empty() {
                text.insert(0, (m.name.clone(), None));
            }
            text.extend(unsure(&m).map(|t| (t, Some(theme::WARN))));
            if m.slab > 0.0 {
                let doubt = doubt(Kind::of(m.points.len()));
                text.push((format!("{:.1} mm slab: {doubt}", m.slab), Some(theme::WARN)));
            }
            if lies == Lies::Beside {
                text.push(("Beside this plane".into(), Some(theme::DIM)));
            }
            let color = if chosen { CHOSEN } else { COLOR };
            draw(painter, &points, lies, color, &text, taken);
        }
        if let Some(begun) = self.measures.begun.as_ref().filter(|b| b.view == out.view) {
            let mut points = begun.points.clone();
            if points.len() < begun.kind.points() {
                points.push(begun.next);
            }
            let text = words(&points).map(|w| (w, None));
            let points: Vec<Pos2> = points.iter().map(on_screen).collect();
            draw(painter, &points, Lies::On, CHOSEN, text.as_slice(), taken);
        }
    }
}

/// Lines from point to point, and the text beside the lowest one, inside the view.
/// Below what is there already, or above it where there is no room.
pub fn free(text: Rect, view: Rect, taken: &[Rect]) -> Rect {
    let clear = |r: &Rect| !taken.iter().any(|t| t.shrink(0.5).intersects(*r));
    let below = settle(text, view, false, taken);
    let up = text.translate(vec2(0.0, -text.height() - 10.0));
    let above = || Some(settle(up, view, true, taken)).filter(clear);
    match clear(&below) {
        true => below,
        false => above().unwrap_or(below),
    }
}

fn draw(
    painter: &Painter,
    points: &[Pos2],
    lies: Lies,
    color: Color32,
    text: &[(String, Option<Color32>)],
    taken: &mut Vec<Rect>,
) {
    let (width, faint) = match lies {
        Lies::On => (1.6, color),
        Lies::Beside => (1.2, color.gamma_multiply(0.75)),
    };
    let shadow = Stroke::new(width + 1.6, Color32::from_black_alpha(150));
    let line = Stroke::new(width, faint);
    match lies {
        Lies::On => {
            painter.line(points.to_vec(), shadow);
            painter.line(points.to_vec(), line);
        }
        Lies::Beside => painter.extend(Shape::dashed_line(points, line, 4.0, 4.0)),
    }
    for p in points {
        if points.len() == 1 {
            for by in [vec2(6.0, 0.0), vec2(0.0, 6.0)] {
                let gap = by / 3.0;
                painter.line_segment([*p + gap, *p + by], line);
                painter.line_segment([*p - gap, *p - by], line);
            }
        }
        if lies == Lies::On {
            painter.circle_filled(*p, 3.4, Color32::from_black_alpha(150));
            painter.circle_filled(*p, 2.4, faint);
        } else {
            painter.circle_stroke(*p, 2.4, line);
        }
    }
    let Some(lowest) = points.iter().max_by(|a, b| a.y.total_cmp(&b.y)) else {
        return;
    };
    let view = painter.clip_rect().shrink(4.0);
    if text.is_empty() || !points.iter().any(|p| view.contains(*p)) {
        return;
    }
    let size = 12.0;
    let widths = text.iter().map(|(t, _)| {
        let galley = painter.layout_no_wrap(t.clone(), theme::font(size), faint);
        galley.size().x
    });
    let all = vec2(widths.fold(0.0, f32::max), text.len() as f32 * (size + 3.0));
    let x = (lowest.x + 8.0).min(view.right() - all.x).max(view.left());
    let y = (lowest.y + 5.0).min(view.bottom() - all.y).max(view.top());
    let behind = Rect::from_min_size(pos2(x, y), all).expand(2.0);
    // Two that end at the same place are read one below the other.
    let behind = match taken.len() < SETTLED {
        true => free(behind, view, taken),
        false => behind,
    };
    let (x, y) = (behind.left() + 2.0, behind.top() + 2.0);
    taken.push(behind);
    painter.rect_filled(behind, theme::RADIUS, Color32::from_black_alpha(170));
    for (i, (text, own)) in text.iter().enumerate() {
        let at = pos2(x, y + i as f32 * (size + 3.0));
        let color = own.unwrap_or(faint);
        image_text(painter, at, Align2::LEFT_TOP, text, size, color);
    }
}
