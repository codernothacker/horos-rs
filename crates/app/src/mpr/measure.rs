//! Points, lengths and angles in the planes. They lie in the patient and not on an image, so
//! their values do not depend on the plane, and every plane through them shows them. They
//! belong to the study and are written as soon as they are made. All windows of a study that
//! are open have the same ones.

use super::draw::{Place, distance, image_text};
use super::look::reading;
use super::scene::{Scene, position};
use super::shapes::{self, Size, Values};
use crate::feature::Request;
use crate::roi::{Drawing, InVolume, area_text, length_text, number_text};
use crate::tasks::{Message, Services, lock};
use crate::theme;
use crate::toolbar::floating::settle;
use eframe::egui::{Align2, Color32, Key, Painter, Pos2, Rect, Shape, Stroke, pos2, vec2};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Weak};
use viewer_engine::PixelUnit;
use viewer_library::{MOST_POINTS, SeriesId, SpaceMeasure, SpaceShape, StudyId};
use viewer_mpr::{Command, Moment, Sample, SeriesVolume, View, ViewOutput, distances};
use viewer_types::{PlaneGeometry, Vec3, cross, dot};

/// Ends that are nearer than this on the screen are one, in points.
const APART: f32 = 3.0;
/// How near the pointer has to be, in points.
const NEAR: f32 = 7.0;
/// Steps that can be undone.
const HISTORY: usize = 200;
/// Of a step to the next slice: as near as this a plane goes through a measurement.
const ON: f64 = 0.25;
/// Between two points of an outline that is drawn by hand, in points.
const DRAWN: f32 = 2.0;
/// Outlines whose values are read in one frame, at most. The others follow in the next ones.
const READ: u32 = 2;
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
    Shape(SpaceShape),
}

/// How a tool is used, and its key in the viewer, which it has here, too.
pub const TOOLS: [(Kind, Key, &str); 10] = [
    (Kind::Length, Key::L, "Length (L): drag from end to end"),
    (
        Kind::Angle,
        Key::A,
        "Angle (A): drag the first side, then click the end of the second",
    ),
    (Kind::Point, Key::X, "Point (X): the value at a place"),
    (
        Kind::Shape(SpaceShape::Rectangle),
        Key::Q,
        "Rectangle (Q): drag from corner to corner",
    ),
    (
        Kind::Shape(SpaceShape::Oval),
        Key::C,
        "Oval (C): drag from the centre",
    ),
    (
        Kind::Shape(SpaceShape::ClosedPolygon),
        Key::G,
        "Closed polygon (G): click for every point, twice for the last",
    ),
    (
        Kind::Shape(SpaceShape::OpenPolygon),
        Key::U,
        "Open polygon (U): click for every point, twice for the last",
    ),
    (
        Kind::Shape(SpaceShape::Pencil),
        Key::D,
        "Pencil (D): drag along the outline",
    ),
    (
        Kind::Shape(SpaceShape::Arrow),
        Key::W,
        "Arrow (W): drag from the head to the tail",
    ),
    (
        Kind::Shape(SpaceShape::Text),
        Key::T,
        "Text (T): click, then write",
    ),
];

impl Kind {
    pub fn of(m: &SpaceMeasure) -> Self {
        match (m.shape, m.points.len()) {
            (Some(shape), _) => Self::Shape(shape),
            (None, 1) => Self::Point,
            (None, 2) => Self::Length,
            (None, _) => Self::Angle,
        }
    }

    /// Points that end it. `None` when the user says where it ends.
    fn points(self) -> Option<usize> {
        use SpaceShape as S;
        match self {
            Self::Point | Self::Shape(S::Text) => Some(1),
            Self::Length | Self::Shape(S::Arrow | S::Rectangle | S::Oval) => Some(2),
            Self::Angle => Some(3),
            Self::Shape(S::OpenPolygon | S::ClosedPolygon | S::Pencil) => None,
        }
    }

    fn shape(self) -> Option<SpaceShape> {
        match self {
            Self::Shape(shape) => Some(shape),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Length => "Length",
            Self::Angle => "Angle",
            Self::Point => "Point",
            Self::Shape(SpaceShape::Rectangle) => "Rectangle",
            Self::Shape(SpaceShape::Oval) => "Oval",
            Self::Shape(SpaceShape::OpenPolygon) => "Open polygon",
            Self::Shape(SpaceShape::ClosedPolygon) => "Closed polygon",
            Self::Shape(SpaceShape::Pencil) => "Pencil",
            Self::Shape(SpaceShape::Text) => "Text",
            Self::Shape(SpaceShape::Arrow) => "Arrow",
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

/// What the mouse has of one that is being changed.
#[derive(Clone, Copy, Debug)]
enum Grip {
    Point(usize),
    /// All of it, from where the mouse went down.
    All(Vec3),
}

/// What the values of an outline were read from.
struct Read {
    points: Vec<Vec3>,
    from: Weak<SeriesVolume>,
    values: Option<Values>,
}

/// Those of a window.
#[derive(Default)]
pub struct Measures {
    pub store: Option<(StudyId, Arc<Store>)>,
    /// What the mouse makes.
    tool: Option<Kind>,
    pub begun: Option<Begun>,
    /// One that is being changed, as it was.
    held: Option<(SpaceMeasure, Grip)>,
    /// The one whose name is being written, and what it is now.
    pub naming: Option<(SpaceMeasure, String)>,
    /// By UID, the values of outlines that are in sight.
    read: RefCell<HashMap<String, Read>>,
    /// Outlines whose values were read in this frame.
    reads: Cell<u32>,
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
        crate::length::short(value)
    } else {
        format!("{value:.1}°")
    })
}

/// The size of an outline, or the length of a line. Nothing for a text and an arrow.
pub fn sizes(shape: SpaceShape, points: &[Vec3]) -> Vec<String> {
    let mm = viewer_roi::Spacing::millimetres(1.0, 1.0);
    match (shapes::size(shape, points), mm) {
        (Some(Size::Length(v)), Some(mm)) => vec![format!("Length {}", length_text(v, mm))],
        (Some(Size::Area { area, .. }), Some(mm)) => vec![format!("Area {}", area_text(area, mm))],
        _ => Vec::new(),
    }
}

/// `Mean 40.10 SUVbw   SD 3.20`, and the extremes below it.
fn statistics(values: &Values) -> [String; 2] {
    let (stats, one) = (&values.stats, &values.one);
    // The factor of the SUV is the same everywhere.
    let suv = one.suv.zip(Some(one.value)).filter(|v| v.1 != 0.0);
    let factor = suv.map_or(1.0, |(suv, value)| suv / value);
    let unit = match (suv, &one.unit) {
        (Some(_), _) | (None, PixelUnit::SuvBodyWeight) => " SUVbw".into(),
        (None, unit) if unit.label().is_empty() => String::new(),
        (None, unit) => format!(" {}", unit.label()),
    };
    let text = |v: f64| number_text(v * factor);
    let mut mean = format!("Mean {}{unit}", text(stats.mean));
    if let Some(sd) = stats.sd {
        mean += &format!("   SD {}", text(sd));
    }
    [
        mean,
        format!("Min {}   Max {}", text(stats.min), text(stats.max)),
    ]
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
        return Some(format!(
            "Ends not certain: {} to {}",
            crate::length::short(low),
            crate::length::short(high)
        ));
    }
    let deepest = m.sight.as_ref()?.reach.iter().map(depth);
    let deepest = deepest.fold(0.0, f64::max);
    (deepest > 0.0).then(|| format!("Depth not certain: {}", crate::length::short(deepest)))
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
    if let Some(points) = shapes::with_point_at(m, end, to) {
        m.points = points;
    }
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
        Kind::Shape(SpaceShape::Text | SpaceShape::Arrow) => "what it shows can lie deeper",
        Kind::Shape(SpaceShape::OpenPolygon) => "the true length can be greater",
        Kind::Shape(_) => "size and values are those of its middle",
    }
}

impl Begun {
    fn can_end(&self) -> bool {
        let has = self.points.len();
        match self.kind {
            Kind::Shape(SpaceShape::Rectangle | SpaceShape::Oval) => has == 2,
            Kind::Shape(shape) => shape.points().contains(&has),
            kind => kind.points() == Some(has),
        }
    }

    /// The points that are kept: of a rectangle all of its corners, with sides along the view.
    fn shaped(&self, plane: &PlaneGeometry) -> Vec<Vec3> {
        let &[a, b, ..] = &self.points[..] else {
            return self.points.clone();
        };
        let ([ac, ar], [bc, br]) = (on_plane(plane, a), on_plane(plane, b));
        let corners = match self.kind {
            Kind::Shape(SpaceShape::Rectangle) => [[ac, ar], [bc, ar], [bc, br], [ac, br]],
            // From its centre.
            Kind::Shape(SpaceShape::Oval) => {
                let (w, h) = ((bc - ac).abs(), (br - ar).abs());
                let (left, right, top, low) = (ac - w, ac + w, ar - h, ar + h);
                [[left, top], [right, top], [right, low], [left, low]]
            }
            _ => return self.points.clone(),
        };
        let there = corners.map(|[c, r]| plane.pixel_to_patient(c, r));
        there.to_vec()
    }
}

fn on_plane(plane: &PlaneGeometry, p: Vec3) -> [f64; 2] {
    let (c, r, _) = plane.patient_to_pixel(p);
    [c, r]
}

impl Measures {
    /// Before the views are drawn.
    pub fn new_frame(&self) {
        self.reads.set(0);
    }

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

    /// What the volume that is shown holds at a place.
    fn sample(&self, point: Vec3) -> Option<Sample> {
        match (&self.over, &self.base.volume) {
            (Some(over), Some(_)) if self.is_over() => over.fusion.read(point).overlay,
            (_, Some(base)) => base.sample(point),
            _ => None,
        }
    }

    /// The values of points and outlines are those of the series on top.
    fn is_over(&self) -> bool {
        self.show == super::Show::Over
    }

    /// The value of a measurement: a length, an angle, a size, or what the volume holds there.
    pub fn value_of(&self, m: &SpaceMeasure) -> String {
        if let Some(shape) = m.shape {
            return sizes(shape, &m.points).concat();
        }
        words(&m.points).unwrap_or_else(|| {
            let sample = self.sample(m.points[0]);
            sample.map_or_else(|| "Outside the images".into(), |s| reading(&s))
        })
    }

    /// The values inside an outline, once they are read: `Some(None)` when it has none there.
    fn values_of(&self, m: &SpaceMeasure, now: bool) -> Option<Option<Values>> {
        let over = self.over.as_ref().filter(|_| self.is_over());
        let layer = over.map_or(&self.base, |o| &o.layer);
        let volume = layer.volume.as_ref()?;
        let from = Arc::downgrade(volume);
        let mut read = self.measures.read.borrow_mut();
        if let Some(known) = read.get(&m.uid)
            && known.points == m.points
            && known.from.ptr_eq(&from)
        {
            return Some(known.values.clone());
        }
        if !now {
            if self.measures.reads.get() >= READ {
                return None;
            }
            self.measures.reads.update(|n| n + 1);
        }
        // Those of volumes that are gone are not kept.
        read.retain(|_, r| r.from.strong_count() > 0);
        let side = shapes::directions(&m.points)?.map(|a| volume.grid().voxel_size_along(a));
        let values = shapes::values(m, side[0].min(side[1]), |p| self.sample(p));
        let known = Read {
            points: m.points.clone(),
            from,
            values: values.clone(),
        };
        read.insert(m.uid.clone(), known);
        Some(values)
    }

    /// The lines about an outline: its size, and the values inside.
    fn lines_of(&self, m: &SpaceMeasure, now: bool) -> Vec<String> {
        let mut lines: Vec<String> = Some(self.value_of(m)).into_iter().collect();
        lines.retain(|l| !l.is_empty());
        if !m.shape.is_some_and(shapes::is_area) {
            return lines;
        }
        match self.values_of(m, now) {
            Some(Some(values)) => {
                lines.extend(statistics(&values));
                if values.outside > 0 {
                    lines.push("Partly outside the images".into());
                }
            }
            Some(None) => lines.push("Outside the images".into()),
            None => lines.push("Reading the values\u{2026}".into()),
        }
        lines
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

    /// The end of a measurement of this very plane that is under the pointer. An outline that
    /// was drawn by hand has none.
    fn end_at(&self, view: View, place: Place, at: Pos2) -> Option<(SpaceMeasure, Grip)> {
        let plane = self.planes.output(view).plane;
        let on_screen = |p: &Vec3| {
            let (c, r, _) = plane.patient_to_pixel(*p);
            place.point([c, r])
        };
        let mut nearest: Option<(f32, SpaceMeasure, Grip)> = None;
        for (m, lies) in self.seen(view) {
            if lies != Lies::On {
                continue;
            }
            // One that is chosen can be moved by its line.
            let chosen = self.measures.chosen.as_ref() == Some(&m.uid);
            let line: Vec<Pos2> = match m.shape {
                Some(_) if chosen => shapes::line(&m).iter().map(on_screen).collect(),
                _ => Vec::new(),
            };
            let on_line = |w: &[Pos2]| distance(at, w[0], w[1]) <= NEAR;
            if nearest.is_none() && line.windows(2).any(on_line) {
                let from = self.point_at(view, place, at);
                nearest = Some((f32::INFINITY, m.clone(), Grip::All(from)));
            }
            if m.shape == Some(SpaceShape::Pencil) {
                continue;
            }
            for (i, p) in m.points.iter().enumerate() {
                let d = on_screen(p).distance(at);
                if d <= NEAR && nearest.as_ref().is_none_or(|(n, ..)| d < *n) {
                    nearest = Some((d, m.clone(), Grip::Point(i)));
                }
            }
        }
        nearest.map(|(_, m, grip)| (m, grip))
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
        let Some((before, grip)) = &self.measures.held else {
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
            let to = self.point_at(view, place, at);
            match grip {
                Grip::Point(i) => moved(&mut after, *i, to),
                Grip::All(from) => {
                    let by = sub(to, *from);
                    let there = before.points.iter();
                    let there = there.map(|p| std::array::from_fn(|i| p[i] + by[i]));
                    after.points = there.collect();
                }
            }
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
        self.aim(view, place, at, false);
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

    /// The pointer is there now. `drawing` while a button is down.
    pub fn aim(&mut self, view: View, place: Place, at: Pos2, drawing: bool) {
        let next = self.point_at(view, place, at);
        let plane = self.planes.output(view).plane;
        let Some(begun) = self.measures.begun.as_mut().filter(|b| b.view == view) else {
            return;
        };
        begun.next = next;
        if drawing && begun.kind == Kind::Shape(SpaceShape::Pencil) {
            let on_screen = |p: Vec3| {
                let (c, r, _) = plane.patient_to_pixel(p);
                place.point([c, r])
            };
            let far = begun
                .points
                .last()
                .is_none_or(|last| on_screen(*last).distance(on_screen(next)) >= DRAWN);
            if far && begun.points.len() < MOST_POINTS {
                begun.points.push(next);
            }
        }
    }

    /// The mouse was let go, or has clicked.
    pub fn go_on_measure(&mut self, view: View, place: Place) {
        self.forget_begun(view);
        let plane = self.planes.output(view).plane;
        let Some(begun) = &mut self.measures.begun else {
            return;
        };
        if begun.kind == Kind::Shape(SpaceShape::Pencil) {
            self.end_measure();
            return;
        }
        let on_screen = |p: Vec3| {
            let (c, r, _) = plane.patient_to_pixel(p);
            place.point([c, r])
        };
        let next = on_screen(begun.next);
        let far = |p: &Vec3| on_screen(*p).distance(next) >= APART;
        let Some(points) = begun.kind.points() else {
            // A click on the last point ends it, and so does one on the first of an outline.
            let closes = begun.kind == Kind::Shape(SpaceShape::ClosedPolygon);
            let is_new = begun.points.last().is_some_and(far)
                && !(closes && begun.points.first().is_some_and(|p| !far(p)));
            if is_new && begun.points.len() < MOST_POINTS {
                begun.points.push(begun.next);
            } else if begun.can_end() {
                self.end_measure();
            }
            return;
        };
        let sided = match begun.kind {
            Kind::Shape(SpaceShape::Rectangle | SpaceShape::Oval) => {
                let by = next - on_screen(begun.points[0]);
                by.x.abs() >= APART && by.y.abs() >= APART
            }
            _ => true,
        };
        if begun.points.len() < points && sided && begun.points.iter().all(far) {
            begun.points.push(begun.next);
        }
        if begun.points.len() >= points {
            self.end_measure();
        }
    }

    /// Keeps what was begun, or forgets it when it has not enough points. Enter does this, too.
    pub fn end_measure(&mut self) {
        let Some(begun) = self.measures.begun.take() else {
            return;
        };
        if begun.can_end() {
            let points = begun.shaped(&self.planes.output(begun.view).plane);
            self.keep_shape(begun.view, points, begun.kind.shape());
        }
    }

    /// One, two or three points that were chosen in a view.
    pub fn keep_measure(&mut self, view: View, points: Vec<Vec3>) {
        self.keep_shape(view, points, None);
    }

    /// The points of a shape, or without one those of a point, a length or an angle.
    pub fn keep_shape(&mut self, view: View, points: Vec<Vec3>, shape: Option<SpaceShape>) {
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
            shape,
        };
        self.measures.chosen = Some(made.uid.clone());
        if shape == Some(SpaceShape::Text) {
            self.measures.naming = Some((made.clone(), String::new()));
        }
        let now = self.planes.get().moment();
        self.measures.keep(now, Vec::new(), vec![made]);
    }

    /// Writes the name that was typed. A text without one is taken away.
    pub fn end_naming(&mut self) {
        let Some((m, name)) = self.measures.naming.take() else {
            return;
        };
        let name = name.trim().to_owned();
        let there = self.measured().into_iter().find(|now| now.uid == m.uid);
        let Some(before) = there else {
            return;
        };
        let now = self.planes.get().moment();
        // To put a text somewhere and to write it is one step.
        let is_text = m.shape == Some(SpaceShape::Text);
        let is_new = |s: &Step| s.before.is_empty() && s.after[..] == [before.clone()];
        let first = is_text && self.measures.undo.last().is_some_and(is_new);
        if name.is_empty() && is_text {
            if first {
                self.measures.undo.pop();
                self.measures.write(&[before], &[]);
            } else {
                self.measures.keep(now, vec![before], Vec::new());
            }
            self.measures.chosen = None;
            return;
        }
        if name == before.name {
            return;
        }
        let after = SpaceMeasure {
            name,
            ..before.clone()
        };
        if let Some(step) = self.measures.undo.last_mut().filter(|_| first) {
            step.after = vec![after.clone()];
            self.measures.write(&[before], &[after]);
        } else {
            self.measures.keep(now, vec![before], vec![after]);
        }
    }

    /// Chooses what is under the pointer, or nothing.
    pub fn choose_measure(&mut self, view: View, place: Place, at: Pos2) {
        let plane = self.planes.output(view).plane;
        let mut nearest: Option<(f32, String)> = None;
        for (m, _) in self.seen(view) {
            let line = shapes::line(&m);
            let points = line.iter().map(|p| {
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
            [_, _, _, _, ..] => shapes::normal(points),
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

    fn size_of(&self, m: &SpaceMeasure) -> Option<Size> {
        shapes::size(m.shape?, &m.points)
    }

    /// For the list: what it is, and what has to be known about it.
    pub fn about(&self, m: &SpaceMeasure) -> (String, String) {
        let kind = Kind::of(m);
        let name = if m.name.is_empty() {
            kind.name()
        } else {
            &m.name
        };
        let title = format!("{name}   {}", self.value_of(m))
            .trim_end()
            .to_owned();
        let n = m.points.len() as f64;
        let middle = std::array::from_fn(|i| m.points.iter().map(|p| p[i]).sum::<f64>() / n);
        let mut about = position(middle);
        if let (Some(time), Some(phase)) = (&self.time, m.phase) {
            about += &format!("\nPhase {} of {}", phase + 1, time.len());
        }
        if m.slab > 0.0 {
            about += &format!("\nMade in a {:.1} mm slab: {}", m.slab, doubt(kind));
        }
        if m.shape.is_some() {
            if let Some(Size::Area { around, .. }) = self.size_of(m) {
                about += &format!("\nPerimeter {}", crate::length::short(around));
            }
            for line in self.lines_of(m, false).into_iter().skip(1) {
                about += &format!("\n{line}");
            }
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
            let kind = Kind::of(&m).name();
            let value = match m.shape {
                Some(_) => self.lines_of(&m, false).join(", "),
                None => self.value_of(&m),
            };
            text += format!(". {kind} {value}").trim_end();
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

    /// What stands beside one, without its name, and in which colour. `None` is that of its
    /// line. `now` reads all values, however long it takes.
    fn texts_of(&self, m: &SpaceMeasure, lies: Lies, now: bool) -> Vec<(String, Option<Color32>)> {
        let lines = match m.shape {
            Some(_) => self.lines_of(m, now),
            None => vec![self.value_of(m)],
        };
        let mut text: Vec<_> = lines.into_iter().map(|t| (t, None)).collect();
        text.extend(unsure(m).map(|t| (t, Some(theme::WARN))));
        if m.slab > 0.0 {
            let doubt = doubt(Kind::of(m));
            text.push((format!("{:.1} mm slab: {doubt}", m.slab), Some(theme::WARN)));
        }
        if lies == Lies::Beside {
            text.push(("Beside this plane".into(), Some(theme::DIM)));
        }
        text
    }

    /// What the window draws of them in a view, for a picture with this plane.
    pub fn drawings(&self, view: View, plane: &PlaneGeometry) -> Vec<Drawing> {
        let drawing = |(m, lies): (SpaceMeasure, Lies)| {
            let line = shapes::line(&m).into_iter().map(|p| {
                let (c, r, _) = plane.patient_to_pixel(p);
                [c, r]
            });
            let text = self.texts_of(&m, lies, true).into_iter();
            Drawing::in_volume(InVolume {
                shape: m.shape,
                line: line.collect(),
                dashed: lies == Lies::Beside,
                name: m.name.clone(),
                values: text.map(|t| t.0).collect(),
                color: [COLOR.r(), COLOR.g(), COLOR.b()],
            })
        };
        self.seen(view).into_iter().map(drawing).collect()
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
            let line = shapes::line(&m);
            let drawn = Drawn {
                line: line.iter().map(on_screen).collect(),
                ends: match m.shape {
                    Some(SpaceShape::Pencil) => Vec::new(),
                    _ => m.points.iter().map(on_screen).collect(),
                },
                kind: Kind::of(&m),
            };
            let chosen = self.measures.chosen.as_ref() == Some(&m.uid);
            let mut text = self.texts_of(&m, lies, false);
            if names && !m.name.is_empty() {
                text.insert(0, (m.name.clone(), None));
            } else if m.shape == Some(SpaceShape::Text) && !names {
                // Texts are what somebody has typed.
                text.insert(0, ("Text".into(), None));
            }
            let color = if chosen { CHOSEN } else { COLOR };
            draw(painter, &drawn, lies, color, &text, taken);
        }
        if let Some(begun) = self.measures.begun.as_ref().filter(|b| b.view == out.view) {
            let mut now = begun.clone();
            let open = begun.kind.points().is_none_or(|n| begun.points.len() < n);
            let pencil = begun.kind == Kind::Shape(SpaceShape::Pencil);
            if open && !pencil {
                now.points.push(begun.next);
            }
            let points = now.shaped(&out.plane);
            let shape = begun
                .kind
                .shape()
                .filter(|s| s.points().contains(&points.len()));
            let text = match (begun.kind.shape(), shape) {
                (None, _) => words(&points).into_iter().collect(),
                (_, Some(shape)) => sizes(shape, &points),
                _ => Vec::new(),
            };
            let text: Vec<_> = text.into_iter().map(|w| (w, None)).collect();
            let as_kept = SpaceMeasure {
                uid: String::new(),
                space: String::new(),
                points,
                slab: 0.0,
                phase: None,
                name: String::new(),
                sight: None,
                shape,
            };
            let drawn = Drawn {
                line: shapes::line(&as_kept).iter().map(on_screen).collect(),
                ends: match pencil {
                    true => Vec::new(),
                    false => begun.points.iter().map(on_screen).collect(),
                },
                kind: begun.kind,
            };
            draw(painter, &drawn, Lies::On, CHOSEN, &text, taken);
        }
        if self.measures.reads.get() >= READ {
            painter.ctx().request_repaint();
        }
    }
}

/// One measurement on the screen.
struct Drawn {
    line: Vec<Pos2>,
    ends: Vec<Pos2>,
    kind: Kind,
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
    drawn: &Drawn,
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
    let points = &drawn.line;
    let line = Stroke::new(width, faint);
    match lies {
        Lies::On => {
            painter.line(points.to_vec(), shadow);
            painter.line(points.to_vec(), line);
        }
        Lies::Beside => painter.extend(Shape::dashed_line(points, line, 4.0, 4.0)),
    }
    if let (Kind::Shape(SpaceShape::Arrow), [head, tail, ..]) = (drawn.kind, &points[..]) {
        let back = (*tail - *head).normalized() * 13.0;
        let side = back.rot90() * 0.45;
        for end in [*head + back + side, *head + back - side] {
            painter.line_segment([*head, end], shadow);
            painter.line_segment([*head, end], line);
        }
    }
    for p in &drawn.ends {
        if drawn.kind == Kind::Point {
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
