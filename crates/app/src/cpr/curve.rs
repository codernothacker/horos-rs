//! The path of a window and everything that is shown along it. No widgets.

use super::curved::Curved;
use super::files::Said;
use super::work::{Geometry, Kind, Order, Search, Shape, Trouble};
use crate::length::short;
use crate::mpr::draw::Drag;
use crate::mpr::gpu::Pictures;
use crate::mpr::scene::Scene;
use eframe::egui::{self, Pos2};
use serde::{Deserialize, Serialize};
use std::ops::RangeInclusive;
use std::sync::Arc;
use viewer_cpr::{
    CrossSection, CurvedSlab, Edit, Measurement, Path, PathEditor, PathError, SavedPath, ViewError,
};
use viewer_mpr::{Command, SeriesVolume, SlabMode, View, ViewOutput};
use viewer_render::RenderError;
use viewer_types::{Vec3, dot};

/// More pixels gain nothing on any screen, and take long.
const MOST_PIXELS: f64 = 6e6;
pub const ZOOM: [f64; 2] = [0.2, 40.0];
pub const WIDTH_MM: RangeInclusive<f64> = 5.0..=300.0;
const SLAB_MM: RangeInclusive<f64> = 0.0..=1000.0;
pub const APART_MM: RangeInclusive<f64> = 0.5..=100.0;
pub const FIELD_MM: RangeInclusive<f64> = 5.0..=300.0;
/// Names of the cross sections.
pub const NAMES: [&str; 3] = ["A", "B", "C"];
/// Between two places of the drawn path, mm.
const LINE_STEP: f64 = 0.5;

/// What a click does.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tool {
    /// Sets, moves and removes points.
    #[default]
    Path,
    /// Two clicks in a vessel.
    Automatic,
    Position,
    Measure,
    /// Nothing. A drag moves, zooms or changes the window, as [`Scene::tool`] says.
    View,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Layout {
    /// Two planes at the left, the third at the right, and the curved view below that.
    #[default]
    All,
    /// The third plane above the curved view.
    Horizontal,
    /// Two planes, and beside them the curved view, which is upright.
    Vertical,
    Planes,
    Curved,
}

impl Layout {
    /// The path runs from left to right in the curved view, else from top to bottom.
    pub fn lies(self) -> bool {
        self != Self::Vertical
    }
}

/// Where a line was drawn.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum On {
    /// In a curved view of this kind and turn, in places of the sheet.
    Curved(Kind, f64),
    /// In the cross section at this position along the path, mm from its middle.
    Cross { arc: f64, turn: f64 },
}

/// A line that measures something. It belongs to one path and is not shown with another.
#[derive(Clone, Debug, PartialEq)]
pub struct Measure {
    pub on: On,
    points: Vec<Vec3>,
    reference: Option<Vec3>,
    pub from: [f64; 2],
    pub to: [f64; 2],
    /// Its length, once it is done.
    pub said: Option<Length>,
}

/// A length with its meaning, or why there is none.
#[derive(Clone, Debug, PartialEq)]
pub enum Length {
    True { mm: f64, what: &'static str },
    NotTrue(&'static str),
}

impl Length {
    fn of(kind: Kind, measured: Measurement) -> Self {
        let (mm, what) = match measured {
            Measurement::Centreline(l) => (l.mm(), "along the centreline"),
            Measurement::Across(l) => (l.mm(), "across"),
            Measurement::Projection(l) => (l.mm(), "along the projection, no diameter"),
            Measurement::NotTrue { .. } => {
                return Self::NotTrue(match kind {
                    Kind::Straightened => {
                        "Not measured: here only lengths along the centreline and straight across \
                         it are true. Beside it a bend stretches or squeezes the tissue."
                    }
                    Kind::Stretched => {
                        "Not measured: here only lengths along the drawn centreline and along the \
                         green scale are true. For a diameter use a cross section."
                    }
                });
            }
        };
        Self::True { mm, what }
    }

    pub fn text(&self) -> String {
        match self {
            Self::True { mm, what } => format!("{} {what}", short(*mm)),
            Self::NotTrue(why) => (*why).into(),
        }
    }
}

/// What the mouse holds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Grab {
    /// A point of the path, and how far beside its middle it was taken, in pixels.
    Point(View, usize, [f64; 2]),
    Position,
    Window,
    Pan,
    Zoom(Pos2),
    Next,
    Measure,
}

pub struct Curve {
    editor: PathEditor,
    pub path: Option<Arc<Path>>,
    pub path_error: Option<PathError>,
    /// The last change that was refused.
    pub refused: Option<PathError>,
    /// About a file, until the path is changed.
    pub said: Option<Said>,
    /// Places close together, with their position along the path.
    pub line: Vec<(f64, Vec3)>,
    /// Normal, row and column of the view with the first point: the choice for `reference`.
    axes: Option<[Vec3; 3]>,
    /// The direction across the path at its start.
    reference: Option<Vec3>,
    pub tool: Tool,
    pub layout: Layout,
    /// The path and the positions of the cross sections are drawn in the curved view.
    pub axis: bool,
    pub selected: Option<usize>,
    pub shape: Shape,
    pub zoom: f64,
    /// Place of the sheet in the middle of the view. None is the middle of the sheet.
    pub center: Option<[f64; 2]>,
    /// Position along the path, mm.
    pub arc: f64,
    /// The crosshair to which `arc` belongs.
    seen: Option<Vec3>,
    /// Between the cross sections, mm.
    pub apart_mm: f64,
    /// Smaller side of the cross sections, mm.
    pub field_mm: f64,
    pub measures: Vec<Measure>,
    pub measuring: Option<Measure>,
    /// Why the last line was not measured.
    pub not_measured: Option<&'static str>,
    pub curved: Curved,
    pub cross: [Pictures; 3],
    pub search: Option<Search>,
    pub search_from: Option<Vec3>,
    pub search_error: Option<String>,
    /// Points that were found and not looked at since.
    proposed: Option<Vec<Vec3>>,
    pub grab: Option<Grab>,
    /// What the drag on a cross section does, when not the tool says it.
    pub section_drag: Option<Drag>,
    pub wheel: f32,
    /// Left, top, width and height of the curved view and of the cross sections, in screen
    /// pixels, when they were last drawn.
    pub place: Option<[u32; 4]>,
    pub cross_places: [Option<[u32; 4]>; 3],
}

impl Default for Curve {
    fn default() -> Self {
        Self {
            editor: PathEditor::default(),
            path: None,
            path_error: None,
            refused: None,
            said: None,
            line: Vec::new(),
            axes: None,
            reference: None,
            tool: Tool::Path,
            layout: Layout::All,
            axis: true,
            selected: None,
            shape: Shape {
                kind: Kind::Straightened,
                turn: 0.0,
                width_mm: 60.0,
                slab: CurvedSlab::default(),
            },
            zoom: 1.0,
            center: None,
            arc: 0.0,
            seen: None,
            apart_mm: 5.0,
            field_mm: 40.0,
            measures: Vec::new(),
            measuring: None,
            not_measured: None,
            curved: Curved::default(),
            cross: Default::default(),
            search: None,
            search_from: None,
            search_error: None,
            proposed: None,
            grab: None,
            section_drag: None,
            wheel: 0.0,
            place: None,
            cross_places: [None; 3],
        }
    }
}

/// Points have numbers from 1 on the screen, and from 0 in `viewer-cpr`.
pub fn words(error: PathError) -> String {
    let error = match error {
        PathError::NoSuchPoint(i) => PathError::NoSuchPoint(i + 1),
        PathError::BadPoint(i) => PathError::BadPoint(i + 1),
        PathError::EqualPoints(i) => PathError::EqualPoints(i + 1),
        PathError::TooSharp(i) => PathError::TooSharp(i + 1),
        e => e,
    };
    sentence(&error.to_string())
}

/// With a capital letter and a full stop.
pub fn sentence(text: &str) -> String {
    let mut letters = text.chars();
    let first = letters.next().map(|c| c.to_uppercase().to_string());
    format!("{}{}.", first.unwrap_or_default(), letters.as_str())
}

impl Curve {
    // The path

    pub fn points(&self) -> &[Vec3] {
        self.editor.points()
    }

    pub fn editor(&self) -> &PathEditor {
        &self.editor
    }

    /// All changes until the end of a drag are one step to undo.
    pub fn begin_drag(&mut self) {
        self.editor.begin_drag();
    }

    pub fn end_drag(&mut self) {
        self.editor.end_drag();
    }

    pub fn edit(&mut self, edit: Edit) -> bool {
        let result = self.editor.apply(edit);
        self.refused = result.err();
        self.said = None;
        if result.is_err() {
            return false;
        }
        // The result of a search must not replace what was changed since.
        self.stop_search();
        self.search_error = None;
        self.rebuild();
        true
    }

    /// `view` is the plane in which the point is set.
    pub fn add(&mut self, point: Vec3, view: &ViewOutput) -> bool {
        if self.points().is_empty() {
            self.axes = Some([view.plane.normal(), view.plane.row_dir, view.plane.col_dir]);
            self.reference = None;
        }
        let added = self.edit(Edit::Add(point));
        if added {
            self.selected = Some(self.points().len() - 1);
        }
        added
    }

    /// Puts a new point on the path.
    pub fn insert(&mut self, arc: f64) -> bool {
        let Some(path) = &self.path else {
            return false;
        };
        let (index, point) = (path.insert_index(arc), path.at(arc).point);
        let done = self.edit(Edit::Insert(index, point));
        if done {
            self.selected = Some(index);
        }
        done
    }

    pub fn delete(&mut self, index: usize) {
        if self.edit(Edit::Delete(index)) {
            self.selected = None;
        }
    }

    pub fn clear(&mut self) {
        self.edit(Edit::Clear);
        self.selected = None;
    }

    /// All points anew, as one step to undo. Changes nothing when they are refused.
    pub fn replace(&mut self, points: &[Vec3]) -> bool {
        let refused = PathEditor::from_points(points.to_vec()).err();
        if refused.is_none() {
            self.editor.begin_drag();
            let edits = points.iter().map(|p| Edit::Add(*p));
            for edit in std::iter::once(Edit::Clear).chain(edits) {
                // They were checked all together.
                let _ = self.editor.apply(edit);
            }
            self.editor.end_drag();
            self.selected = None;
            self.rebuild();
        }
        self.refused = refused;
        self.said = None;
        refused.is_none()
    }

    pub fn reverse(&mut self) {
        let points: Vec<Vec3> = self.points().iter().rev().copied().collect();
        self.stop_search();
        self.replace(&points);
    }

    pub fn undo(&mut self) {
        if self.editor.undo() {
            self.undone();
        }
    }

    pub fn redo(&mut self) {
        if self.editor.redo() {
            self.undone();
        }
    }

    fn undone(&mut self) {
        self.stop_search();
        self.refused = None;
        self.said = None;
        self.selected = None;
        self.rebuild();
    }

    /// The direction across the path must not change suddenly while a point is dragged, and it
    /// must not run along the path. So one is kept for as long as it is good.
    fn choose_reference(&mut self) {
        let (Some(first), Some(second)) = (self.points().first(), self.points().get(1)) else {
            return;
        };
        let to: Vec3 = std::array::from_fn(|i| second[i] - first[i]);
        let length = dot(to, to).sqrt().max(1e-9);
        let to = to.map(|v| v / length);
        let along = |v: &Vec3| dot(*v, to).abs();
        if let Some(old) = self.reference {
            if along(&old) < 0.7 {
                return;
            }
            // Before it is of no use any more: its part across the path, which is the direction
            // that the picture has now.
            let part = dot(old, to);
            let across: Vec3 = std::array::from_fn(|i| old[i] - part * to[i]);
            let size = dot(across, across).sqrt();
            if size > 0.05 {
                self.reference = Some(across.map(|v| v / size));
                return;
            }
        }
        let patient = [[0.0, 1.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]];
        let axes = self.axes.unwrap_or(patient);
        // The normal of the view is the best as long as it is well across the path.
        let good = axes.iter().find(|a| along(a) < 0.7);
        self.reference = good.or(axes.first()).copied();
    }

    fn rebuild(&mut self) {
        self.choose_reference();
        let path = self.editor.path(self.reference);
        self.path_error = path.as_ref().err().copied();
        self.path = path.ok().map(Arc::new);
        self.line.clear();
        self.measuring = None;
        self.not_measured = None;
        let Some(path) = &self.path else {
            self.curved.clear();
            self.arc = 0.0;
            return;
        };
        let length = path.length().mm();
        let steps = (length / LINE_STEP.max(length / 600.0)).ceil().max(1.0) as u32;
        self.line = (0..=steps)
            .map(|i| length * f64::from(i) / f64::from(steps))
            .map(|arc| (arc, path.at(arc).point))
            .collect();
        if let Some(crosshair) = self.seen.take() {
            self.follow(crosshair);
        }
    }

    pub fn length_mm(&self) -> f64 {
        self.path.as_ref().map_or(0.0, |p| p.length().mm())
    }

    // The position, which is that of the crosshair

    /// The crosshair may have moved in one of the planes.
    pub fn follow(&mut self, crosshair: Vec3) {
        if self.seen == Some(crosshair) {
            return;
        }
        self.seen = Some(crosshair);
        if let Some((frame, _)) = self.path.as_ref().and_then(|p| p.nearest(crosshair)) {
            self.arc = frame.arc;
        }
    }

    /// To a position along the path, and to a point that is shown there, by default on the
    /// path itself.
    pub fn go(&mut self, scene: &mut Scene, arc: f64, point: Option<Vec3>) {
        let Some(path) = &self.path else {
            return;
        };
        let frame = path.at(arc);
        self.arc = frame.arc;
        let to = point.unwrap_or(frame.point);
        scene.apply(Command::MoveCrosshair { to });
        self.seen = Some(scene.planes.get().crosshair());
    }

    pub fn select(&mut self, scene: &mut Scene, index: usize) {
        let Some(to) = self.points().get(index).copied() else {
            return;
        };
        self.selected = Some(index);
        match self.path.as_ref().and_then(|p| p.arc_of_point(index)) {
            Some(arc) => self.go(scene, arc, Some(to)),
            None => {
                scene.apply(Command::MoveCrosshair { to });
            }
        }
    }

    /// Positions of the cross sections. None beyond an end of the path.
    pub fn sections(&self) -> [Option<f64>; 3] {
        let length = self.length_mm();
        [-1.0, 0.0, 1.0].map(|side| {
            let arc = self.arc + side * self.apart_mm;
            (self.path.is_some() && (0.0..=length).contains(&arc)).then_some(arc)
        })
    }

    pub fn section(&self, which: usize, size: [u32; 2]) -> Option<CrossSection> {
        let (path, arc) = (self.path.as_ref()?, self.sections()[which]?);
        let pixel = self.field_mm / f64::from(size[0].min(size[1]).max(1));
        CrossSection::new(path, arc, self.shape.turn, size, pixel).ok()
    }

    // The curved picture

    /// Width and height of the sheet, mm.
    pub fn extent(&self) -> Result<[f64; 2], ViewError> {
        let path = self.path.as_ref().ok_or(ViewError::BadNumber)?;
        if self.shape.kind == Kind::Straightened {
            return Ok([self.shape.width_mm, self.length_mm()]);
        }
        // One millimetre, or more for a path that is longer than the largest picture.
        let pixel = (self.length_mm() / 8000.0).max(1.0);
        let shape = Shape {
            slab: CurvedSlab::default(),
            ..self.shape
        };
        let size = Geometry::new(path, &shape, pixel)?.view().size();
        Ok(size.map(|n| f64::from(n) * pixel))
    }

    /// The picture for a view in which a screen pixel is this large. None without a path.
    pub fn order(
        &self,
        volume: &Arc<SeriesVolume>,
        screen_mm: f64,
        [width, height]: [f64; 2],
    ) -> Option<Order> {
        let finest = volume.grid().smallest_voxel_side() / 4.0;
        let room = (width * height / MOST_PIXELS).sqrt();
        let longest = width.max(height) / 16_000.0;
        Some(Order {
            path: Arc::clone(self.path.as_ref()?),
            volume: Arc::clone(volume),
            shape: self.shape,
            pixel_mm: screen_mm.max(finest).max(room).max(longest),
        })
    }

    // Measuring

    fn on_curved(&self) -> On {
        On::Curved(self.shape.kind, self.shape.turn)
    }

    /// Whether a line belongs to this curved view, or to this cross section.
    pub fn is_on(&self, m: &Measure, section: Option<usize>) -> bool {
        let here = match (m.on, section) {
            (On::Curved(..), None) => m.on == self.on_curved(),
            (On::Cross { arc, turn }, Some(which)) => {
                let there = self.sections()[which].is_some_and(|s| (s - arc).abs() < 0.05);
                turn == self.shape.turn && there
            }
            _ => false,
        };
        here && self.is_of_this_path(m)
    }

    pub fn is_of_this_path(&self, m: &Measure) -> bool {
        m.points == self.points() && m.reference == self.reference
    }

    pub fn is_shown(&self, m: &Measure) -> bool {
        self.is_on(m, None) || (0..3).any(|s| self.is_on(m, Some(s)))
    }

    pub fn begin_measure(&mut self, section: Option<usize>, from: [f64; 2]) {
        self.not_measured = None;
        let on = match section.map(|s| self.sections()[s]) {
            None => self.on_curved(),
            Some(Some(arc)) => On::Cross {
                arc,
                turn: self.shape.turn,
            },
            Some(None) => return,
        };
        self.measuring = Some(Measure {
            on,
            points: self.points().to_vec(),
            reference: self.reference,
            from,
            to: from,
            said: None,
        });
    }

    /// What a line means, by the geometry of the picture that is on the screen.
    pub fn length_of(&self, m: &Measure) -> Option<Length> {
        match m.on {
            On::Curved(kind, _) => {
                let made = self.curved.made.as_ref()?;
                let [a, b] = [m.from, m.to].map(|p| made.sheet.pixel_of(p));
                Some(Length::of(kind, made.geometry.view().measure(a, b)?))
            }
            On::Cross { arc, turn } => {
                // Places are in millimetres already, so the size does not matter.
                let path = self.path.as_ref()?;
                let section = CrossSection::new(path, arc, turn, [1, 1], 1.0).ok()?;
                let across = Measurement::Across(section.distance(m.from, m.to)?);
                Some(Length::of(Kind::Straightened, across))
            }
        }
    }

    /// Keeps the line when it measures something true.
    pub fn end_measure(&mut self) {
        let Some(mut m) = self.measuring.take() else {
            return;
        };
        match self.length_of(&m) {
            // Less is a click.
            Some(length @ Length::True { mm, .. }) if mm > 0.05 => {
                m.said = Some(length);
                self.measures.push(m);
            }
            Some(Length::NotTrue(why)) => self.not_measured = Some(why),
            _ => {}
        }
    }

    // The search

    pub fn start_search(
        &mut self,
        volume: &Arc<SeriesVolume>,
        ends: [Vec3; 2],
        ctx: &egui::Context,
    ) {
        self.stop_search();
        self.search_error = None;
        let ctx = ctx.clone();
        let wake = move || ctx.request_repaint_of(egui::ViewportId::ROOT);
        match Search::start(Arc::clone(volume), ends, wake) {
            Ok(search) => self.search = Some(search),
            Err(e) => self.search_error = Some(sentence(&e)),
        }
    }

    pub fn stop_search(&mut self) {
        self.search = None;
        self.search_from = None;
    }

    fn follow_search(&mut self) {
        let Some(found) = self.search.as_ref().and_then(Search::poll) else {
            return;
        };
        self.search = None;
        match found {
            Ok(found) => {
                self.reference = None;
                if self.replace(&found.points) {
                    self.proposed = Some(found.points);
                    self.tool = Tool::Path;
                }
            }
            Err(e) => self.search_error = Some(sentence(&e.to_string())),
        }
    }

    /// The path is what the search has found, and nobody has changed or checked it.
    pub fn is_proposed(&self) -> bool {
        self.proposed.as_deref() == Some(self.points())
    }

    pub fn accept(&mut self) {
        self.proposed = None;
    }

    // Each frame

    /// `visible` says whether the tab was drawn in the last frame. What only a visible tab
    /// needs takes no time of the processor otherwise.
    pub fn logic(&mut self, visible: bool) {
        if let Some(search) = &self.search {
            search.pause(!visible);
        }
        if visible {
            self.follow_search();
        } else {
            self.curved.stop();
        }
    }

    pub fn settled(&self, needs_gpu: bool) -> bool {
        if self.search.is_some() {
            return false;
        }
        if self.path.is_none() || self.layout == Layout::Planes {
            return true;
        }
        let done = |(arc, p): (&Option<f64>, &Pictures)| {
            !needs_gpu || arc.is_none() || p.is_full() || p.error().is_some()
        };
        // A path that was found after the last drawing has no picture yet.
        let path = self.path.as_ref();
        let old = path.is_some_and(|p| self.curved.is_of_another(p));
        self.sections().iter().zip(&self.cross).all(done) && !old && self.curved.settled()
    }

    pub fn error(&self) -> Option<String> {
        let cross = self.cross.iter().filter_map(Pictures::error).next();
        let curved = self.curved.failure().map(|t| t.to_string());
        curved.or(cross.map(|e| e.to_string()))
    }

    pub fn lost_device(&self) -> bool {
        let cross = self.cross.iter().filter_map(Pictures::error);
        let curved = match self.curved.failure() {
            Some(Trouble::Gpu(e)) => Some(e),
            _ => None,
        };
        cross.chain(curved).any(|e| e == RenderError::DeviceLost)
    }

    // Saving

    /// The path and how it is seen, for a file.
    pub fn to_file(&self) -> SavedPath {
        SavedPath {
            points: self.points().to_vec(),
            across: self.reference,
            turn: self.shape.turn,
            slab_mm: self.shape.slab.thickness,
            apart_mm: self.apart_mm,
            unchecked: self.is_proposed(),
        }
    }

    /// The path of a file, as one step to undo. False when it cannot be used.
    pub fn take_file(&mut self, saved: SavedPath) -> bool {
        self.stop_search();
        self.search_error = None;
        // The direction across the path has to be there before the picture is made.
        let before = std::mem::replace(&mut self.reference, saved.across);
        if !self.replace(&saved.points) {
            self.reference = before;
            return false;
        }
        let half = std::f64::consts::PI;
        if (-half..=half).contains(&saved.turn) {
            self.shape.turn = saved.turn;
        }
        if SLAB_MM.contains(&saved.slab_mm) {
            self.shape.slab.thickness = saved.slab_mm;
        }
        if APART_MM.contains(&saved.apart_mm) {
            self.apart_mm = saved.apart_mm;
        }
        self.proposed = saved.unchecked.then(|| self.points().to_vec());
        true
    }

    pub fn save(&self) -> SavedCurve {
        let mode = MODES.iter().position(|m| *m == self.shape.slab.mode);
        SavedCurve {
            points: self.points().to_vec(),
            axes: self.axes,
            reference: self.reference,
            kind: self.shape.kind,
            turn: self.shape.turn,
            width_mm: self.shape.width_mm,
            slab_mm: self.shape.slab.thickness,
            slab_mode: mode.unwrap_or(0),
            apart_mm: self.apart_mm,
            field_mm: self.field_mm,
            layout: self.layout,
            arc: self.arc,
        }
    }

    pub fn restore(saved: SavedCurve) -> Self {
        let start = Self::default();
        let good = |v: f64, range: RangeInclusive<f64>, start: f64| {
            if range.contains(&v) { v } else { start }
        };
        let half = std::f64::consts::PI;
        let mut curve = Self {
            editor: PathEditor::from_points(saved.points).unwrap_or_default(),
            axes: saved.axes,
            reference: saved.reference,
            shape: Shape {
                kind: saved.kind,
                turn: good(saved.turn, -half..=half, 0.0),
                width_mm: good(saved.width_mm, WIDTH_MM, start.shape.width_mm),
                slab: CurvedSlab {
                    mode: MODES.get(saved.slab_mode).copied().unwrap_or_default(),
                    thickness: good(saved.slab_mm, SLAB_MM, 0.0),
                },
            },
            apart_mm: good(saved.apart_mm, APART_MM, start.apart_mm),
            field_mm: good(saved.field_mm, FIELD_MM, start.field_mm),
            layout: saved.layout,
            ..start
        };
        curve.rebuild();
        curve.arc = good(saved.arc, 0.0..=curve.length_mm(), 0.0);
        curve
    }

    /// After [`Self::restore`]: the crosshair of the planes that belongs to the position.
    pub fn starts_at(&mut self, crosshair: Vec3) {
        if self.seen.is_none() {
            self.seen = Some(crosshair);
        }
    }
}

pub const MODES: [SlabMode; 3] = [SlabMode::Mean, SlabMode::Max, SlabMode::Min];

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SavedCurve {
    points: Vec<Vec3>,
    axes: Option<[Vec3; 3]>,
    reference: Option<Vec3>,
    kind: Kind,
    turn: f64,
    width_mm: f64,
    slab_mm: f64,
    slab_mode: usize,
    apart_mm: f64,
    field_mm: f64,
    layout: Layout,
    arc: f64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refusals_count_points_as_the_screen_does() {
        let mut c = Curve::default();
        for x in [0.0, 10.0] {
            assert!(c.edit(Edit::Add([x, 0.0, 0.0])));
        }
        assert!(!c.edit(Edit::Add([10.0, 0.0, 0.0])));
        assert_eq!(
            words(c.refused.unwrap()),
            "Points 2 and 3 are at the same place."
        );
        assert_eq!(c.points().len(), 2);
        assert!((c.length_mm() - 10.0).abs() < 1e-9);
        // The next change that works takes the message away.
        assert!(c.insert(5.0));
        assert_eq!((c.refused, c.points().len()), (None, 3));
        c.reverse();
        assert_eq!(c.points()[0], [10.0, 0.0, 0.0]);
        c.undo();
        assert_eq!(c.points()[0], [0.0; 3]);
        c.undo();
        assert_eq!(c.points().len(), 2);
    }

    #[test]
    fn the_direction_across_the_path_does_not_jump() {
        let mut c = Curve {
            axes: Some([[0.0, 0.0, 1.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]]),
            ..Default::default()
        };
        // Along the normal of the view, as for a vessel that is followed through the slices.
        c.replace(&[[0.0, 0.0, 0.0], [0.0, 0.0, 20.0], [0.0, 0.0, 40.0]]);
        let mut before = c.path.as_ref().unwrap().at(0.0).normal;
        assert_eq!(before, [1.0, 0.0, 0.0]);
        for i in 1..=60 {
            let x = f64::from(i);
            assert!(c.edit(Edit::Move(1, [x / 2.0, 0.0, 20.0 - x / 4.0])));
            let normal = c.path.as_ref().unwrap().at(0.0).normal;
            assert!(dot(normal, before) > 0.9, "{i}: {before:?} {normal:?}");
            before = normal;
        }
    }

    #[test]
    fn a_saved_path_is_the_same() {
        let mut c = Curve::default();
        c.replace(&[[0.0, 0.0, 0.0], [10.0, 5.0, 20.0], [0.0, 0.0, 45.0]]);
        c.shape.kind = Kind::Stretched;
        c.shape.turn = 0.7;
        c.arc = 12.0;
        let text = serde_json::to_string(&c.save()).unwrap();
        let again = Curve::restore(serde_json::from_str(&text).unwrap());
        assert_eq!(again.save(), c.save());
        assert_eq!(again.length_mm(), c.length_mm());
        // Nonsense does no harm.
        let odd = Curve::restore(SavedCurve {
            points: vec![[1.0; 3]; 2],
            width_mm: -3.0,
            ..Default::default()
        });
        assert!(odd.points().is_empty());
        assert_eq!(odd.shape.width_mm, 60.0);
    }
}
