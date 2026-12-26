use crate::edit::{self, by_hand, check, moved, unlocked};
use crate::image::pixel_size;
use crate::repulsor;
use crate::transform::trimmed;
use crate::{Applied, Change, Document, ImageInfo, ImageKey, Radius, Refusal, RoiId};
use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;
use viewer_roi::{Hit, HitParams, Mask, Point, Roi, Shape};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Tool {
    /// Select, move, resize and edit points.
    #[default]
    Select,
    /// Drag from end to end.
    Length,
    /// Drag from the head to the tail.
    Arrow,
    /// Three clicks, the vertex second.
    Angle,
    /// Four clicks, two for each line.
    Cobb,
    /// Four clicks around a bone: two for one end, two for the other.
    Axis,
    /// Drag the line that the two others stand on. A click makes one of a usual size.
    Perpendicular,
    /// Drag from corner to corner.
    Rect,
    /// Drag from the centre, as in Horos.
    Oval,
    /// A click for every point. A click on the last point, a double click or
    /// [`Event::Finish`] ends it, for the closed one also a click on the first point.
    ClosedPolygon,
    OpenPolygon,
    /// Drag along the outline.
    Pencil,
    Point,
    Text,
    /// Paints on the selected brush if there is exactly one, else makes a new one.
    Brush,
    /// Erases from the selected brushes, else from the topmost one under the pointer.
    Eraser,
    /// Pushes the outlines of the selected polygons and lines away, or of all when none of them is
    /// selected.
    Repulsor,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Modifiers {
    /// Drawing and handles: lines at multiples of 45 degrees, squares and circles, all in
    /// the patient if the spacing is known. Held at the press of a drawing tool: a new ROI,
    /// also on another one. Moving: along one axis. Selecting: adds to the selection or takes
    /// out of it.
    pub shift: bool,
    /// Pressed after the drag began: rectangles from the centre, ovals from corner to corner.
    /// Held at the press it is for the viewer, or on an ROI: a click on an outline adds a
    /// point, a click on a point removes it.
    pub alt: bool,
    /// Brush and eraser change places, on what is painted already. Elsewhere it is for the
    /// viewer.
    pub command: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pointer {
    /// In pixels of the image.
    pub at: Point,
    pub modifiers: Modifiers,
}

/// Input for [`Editor::handle`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Event {
    Down(Pointer),
    /// With or without a button held down.
    Move(Pointer),
    Up(Pointer),
    /// Beside the `Down` and `Up` of its clicks, or in place of the second `Down`.
    DoubleClick(Pointer),
    /// Gives up what is being drawn or dragged, else clears the selection. Send it also
    /// when the window loses the pointer.
    Escape,
    /// Enter key: ends a polygon.
    Finish,
    /// Delete key: takes back the last point of an outline that is being drawn, else
    /// removes the point that was clicked last, else the selected ROIs.
    Delete,
}

/// The image under the pointer and how it is shown.
#[derive(Clone, Copy, Debug)]
pub struct View<'a> {
    pub image: &'a ImageInfo,
    /// Screen units per column and per row. Rotation and mirroring do not matter.
    pub scale: [f64; 2],
}

/// What new ROIs look like.
#[derive(Clone, Debug, PartialEq)]
pub struct Style {
    pub name: String,
    /// Without a name of its own, each is called after its kind, with a number that no other ROI
    /// of the document has with it, as in Horos: "Oval 1".
    pub numbered: bool,
    pub color: [f32; 3],
    pub opacity: f32,
    pub thickness: f32,
    pub smooth: bool,
}

impl Default for Style {
    /// As [`Roi::new`].
    fn default() -> Self {
        let roi = Roi::new(Shape::Point(Point::new(0.0, 0.0)));
        Style {
            name: roi.name,
            numbered: false,
            color: roi.color,
            opacity: roi.opacity,
            thickness: roi.thickness,
            smooth: true,
        }
    }
}

impl Style {
    pub fn roi(&self, shape: Shape) -> Roi {
        Roi {
            name: self.name.clone(),
            color: self.color,
            opacity: self.opacity,
            thickness: self.thickness,
            smooth: Some(self.smooth),
            ..Roi::new(shape)
        }
    }

    /// The name of a new ROI in this document.
    pub(crate) fn name_in(&self, document: &Document, shape: &Shape) -> String {
        let kind = match shape {
            _ if !self.numbered || !self.name.is_empty() => return self.name.clone(),
            Shape::Length { .. } => "Measurement",
            Shape::Arrow { .. } => "Arrow",
            Shape::Angle { .. } => "Angle",
            Shape::Cobb { .. } => "Dynamic Angle",
            Shape::Axis(_) => "Bone Axis",
            Shape::Perpendicular { .. } => "Perpendicular Distance",
            Shape::Rect { .. } => "Rectangle",
            Shape::Oval { .. } => "Oval",
            Shape::ClosedPolygon(_) | Shape::OpenPolygon(_) => "Polygon",
            Shape::Pencil(_) | Shape::Brush(_) => "ROI",
            Shape::Point(_) => "Point",
            // It has words of its own.
            Shape::Text { .. } | Shape::Layer(_) => return String::new(),
        };
        let rois = document.images().flat_map(|image| document.rois(image));
        let numbers = rois.filter_map(|(_, roi)| {
            let number = roi.name.strip_prefix(kind)?.strip_prefix(' ')?;
            number.parse().ok()
        });
        let taken: BTreeSet<u64> = numbers.collect();
        let free = (1..).find(|n| !taken.contains(n)).unwrap_or(1);
        format!("{kind} {free}")
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    /// How close to a handle or outline counts as a hit, in screen units.
    pub hit_radius: f64,
    /// A drag starts when the pointer has moved this far, in screen units.
    pub drag_distance: f64,
    /// If it is too small to reach a pixel centre everywhere, the brush paints a line one
    /// pixel wide.
    pub brush: Radius,
    pub style: Style,
    /// Text of new text ROIs.
    pub text: String,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            hit_radius: 6.0,
            drag_distance: 3.0,
            brush: Radius::Pixels(5.0),
            style: Style::default(),
            text: String::new(),
        }
    }
}

/// What an event did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Nothing. The event is free for other uses.
    Ignored,
    /// Something is being drawn or dragged: draw again.
    Preview,
    /// The selection may have changed.
    Selection,
    /// The document changed. [`Applied::added`] has the new ROI.
    Applied(Applied),
    /// What was drawn or dragged is gone.
    Cancelled,
    /// Double click on this ROI: show its properties.
    Open(RoiId),
    Refused(Refusal),
}

/// One ROI to draw.
#[derive(Clone, Copy, Debug)]
pub struct Shown<'a> {
    /// `None` while it is new.
    pub id: Option<RoiId>,
    /// During a drag this is the state it will have.
    pub roi: &'a Roi,
    /// Draw its handles.
    pub selected: bool,
}

/// An ROI of the document while it is changed.
#[derive(Debug)]
struct Edited {
    id: RoiId,
    /// To see whether somebody else changed it meanwhile.
    original: Arc<Roi>,
    /// Drags start from this.
    base: Roi,
    now: Roi,
}

impl Edited {
    fn new(id: RoiId, original: &Arc<Roi>) -> Self {
        Edited {
            id,
            original: Arc::clone(original),
            base: Roi::clone(original),
            now: Roi::clone(original),
        }
    }
}

#[derive(Debug)]
enum Gesture {
    /// A click on an ROI, or moving the selection.
    Move {
        start: Point,
        moving: bool,
        items: Vec<Edited>,
        /// Select only this one if it was a click.
        only: Option<RoiId>,
    },
    Handle {
        start: Point,
        moving: bool,
        item: Box<Edited>,
        index: usize,
        /// Where the handle was.
        from: Point,
    },
    /// Selection rectangle.
    Frame {
        start: Point,
        end: Point,
    },
    /// Length, arrow, rectangle, oval, point and text.
    Drag {
        start: Point,
        moving: bool,
    },
    /// Angle, Cobb and polygons.
    Clicks {
        points: Vec<Point>,
        cursor: Point,
        down: bool,
    },
    Pencil {
        points: Vec<Point>,
    },
    Stroke {
        last: Point,
        on: bool,
        /// Empty for a new brush, which is in `Editor::draft`.
        items: Vec<Edited>,
    },
    Push {
        at: Point,
        /// In columns.
        radius: f64,
        /// Only these can be pushed. Otherwise all.
        selected: Option<BTreeSet<RoiId>>,
        /// Those that the circle has touched.
        items: Vec<Edited>,
    },
}

#[cfg(test)]
thread_local! {
    /// ROIs whose outline was tested against a point.
    static TESTED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// So many ROIs at one point are looked at for an outline there, when the point is inside one.
const MAX_TESTED: usize = 200;
/// More points are not added to one outline.
const MAX_POINTS: usize = 1 << 16;
/// Shortest distance between two points of a pencil, in pixels.
const PENCIL_STEP: f64 = 0.05;
/// Pointer positions further away are ignored, in pixels. Images have at most 65535 rows
/// and columns.
const FARTHEST: f64 = 200_000.0;

/// The drawing and editing state of one window. The document is only changed when a
/// gesture is complete.
#[derive(Debug, Default)]
pub struct Editor {
    pub settings: Settings,
    tool: Tool,
    selection: BTreeSet<RoiId>,
    /// The handle that was clicked last. It counts only as long as the ROI is the same.
    point: Option<(RoiId, Arc<Roi>, usize)>,
    gesture: Option<(ImageKey, Gesture)>,
    /// The new ROI that is being drawn.
    draft: Option<Roi>,
    /// Added by this click or the one before: the rest of a double click opens nothing.
    fresh: [Option<RoiId>; 2],
    /// See [`Editor::draw_anew`].
    anew: bool,
}

impl Editor {
    pub fn new(settings: Settings) -> Self {
        Editor {
            settings,
            ..Default::default()
        }
    }

    pub fn tool(&self) -> Tool {
        self.tool
    }

    /// Gives up what is being drawn.
    pub fn set_tool(&mut self, tool: Tool) {
        self.cancel();
        self.tool = tool;
    }

    /// `true` from the start of a gesture to its end.
    pub fn is_active(&self) -> bool {
        self.gesture.is_some()
    }

    /// May name ROIs that no longer exist until the next event.
    pub fn selection(&self) -> &BTreeSet<RoiId> {
        &self.selection
    }

    pub fn select(&mut self, ids: impl IntoIterator<Item = RoiId>) {
        self.cancel();
        self.selection = ids.into_iter().collect();
        self.point = None;
    }

    /// The control point that [`Event::Delete`] would remove.
    pub fn active_point(&self, document: &Document) -> Option<(RoiId, usize)> {
        let (id, roi, index) = self.point.as_ref()?;
        let same = Arc::ptr_eq(document.get(*id)?, roi);
        let polygon = matches!(
            roi.shape,
            Shape::ClosedPolygon(_) | Shape::OpenPolygon(_) | Shape::Pencil(_)
        );
        (same && polygon).then_some((*id, *index))
    }

    /// Gives up a running gesture, else takes back the last step.
    pub fn undo(&mut self, document: &mut Document) -> bool {
        self.cancel() || document.undo()
    }

    pub fn redo(&mut self, document: &mut Document) -> bool {
        self.cancel();
        document.redo()
    }

    /// What to draw on an image, the lowest first.
    pub fn shown<'a>(
        &'a self,
        document: &'a Document,
        image: ImageKey,
    ) -> impl Iterator<Item = Shown<'a>> {
        let here = self.gesture.as_ref().filter(|(key, _)| *key == image);
        let edited: &[Edited] = match here {
            Some((
                _,
                Gesture::Move { items, .. }
                | Gesture::Stroke { items, .. }
                | Gesture::Push { items, .. },
            )) => items,
            Some((_, Gesture::Handle { item, .. })) => std::slice::from_ref(&**item),
            _ => &[],
        };
        let edited: HashMap<RoiId, &Roi> = edited.iter().map(|e| (e.id, &e.now)).collect();
        let stored = document.rois(image).map(move |(id, roi)| Shown {
            id: Some(id),
            roi: edited.get(&id).copied().unwrap_or(&**roi),
            selected: self.selection.contains(&id),
        });
        let draft = self.draft.as_ref().filter(|_| here.is_some());
        stored.chain(draft.map(|roi| Shown {
            id: None,
            roi,
            selected: true,
        }))
    }

    /// Two opposite corners of the selection rectangle.
    pub fn selection_frame(&self, image: ImageKey) -> Option<[Point; 2]> {
        match &self.gesture {
            Some((key, Gesture::Frame { start, end })) if *key == image => Some([*start, *end]),
            _ => None,
        }
    }

    /// Middle of the repulsor while it is used, and its radius in columns and in rows.
    pub fn repulsor(&self, image: &ImageInfo) -> Option<(Point, [f64; 2])> {
        match &self.gesture {
            Some((key, Gesture::Push { at, radius, .. })) if *key == image.key => {
                Some((*at, [*radius, *radius / repulsor::row_of(image.spacing)]))
            }
            _ => None,
        }
    }

    /// What a click with the select tool would hit: handles of selected ROIs first, then
    /// outlines, then the inside, each from the top. A handle of an ROI that is not
    /// selected counts as its outline, since it is not drawn.
    pub fn hit(&self, document: &Document, view: View<'_>, at: Point) -> Option<(RoiId, Hit)> {
        let params = self.params(view)?;
        let mut edge = None;
        let mut inside = None;
        let mut tested = 0;
        let reach = [params.scale_x, params.scale_y].map(|s| params.radius / s);
        for (id, roi) in document.near(view.image.key, at, reach).rev() {
            if !roi.selectable {
                continue;
            }
            let selected = self.selection.contains(&id);
            // What was found lies above all others. Only a handle would still be before it.
            if edge.is_some() || (inside.is_some() && tested >= MAX_TESTED) {
                let on_handle = |h: &Point| on_screen(view, *h, at) <= params.radius;
                if !selected || !roi.shape.handles().iter().any(on_handle) {
                    continue;
                }
            }
            tested += 1;
            #[cfg(test)]
            TESTED.set(TESTED.get() + 1);
            match roi.hit_test(at, params) {
                Some(hit @ Hit::Handle(_)) if selected => return Some((id, hit)),
                Some(hit @ (Hit::Handle(_) | Hit::Edge(_))) => edge = edge.or(Some((id, hit))),
                Some(hit @ Hit::Inside) => inside = inside.or(Some((id, hit))),
                None => {}
            }
        }
        edge.or(inside)
    }

    /// What lies under the pointer for somebody who draws: a line, or a handle that is drawn or
    /// at the end of a line. The inside is free for another ROI. Handles of selected ROIs come
    /// first, then the ROI on top.
    pub fn grip(&self, document: &Document, view: View<'_>, at: Point) -> Option<(RoiId, Hit)> {
        let params = self.params(view)?;
        let reach = [params.scale_x, params.scale_y].map(|s| params.radius / s);
        let mut found = None;
        let mut tested = 0;
        for (id, roi) in document.near(view.image.key, at, reach).rev() {
            let selected = self.selection.contains(&id);
            if !roi.selectable || (!selected && (found.is_some() || tested >= MAX_TESTED)) {
                continue;
            }
            tested += 1;
            match roi.hit_test(at, params) {
                Some(hit @ Hit::Handle(_)) if selected => return Some((id, hit)),
                Some(hit @ Hit::Handle(_)) => {
                    let alone = matches!(roi.shape, Shape::Point(_) | Shape::Text { .. });
                    if alone || roi.is_on_outline(at, params) {
                        found = found.or(Some((id, hit)));
                    }
                }
                Some(hit @ Hit::Edge(_)) => found = found.or(Some((id, hit))),
                _ => {}
            }
        }
        found
    }

    pub fn handle(&mut self, document: &mut Document, view: View<'_>, event: Event) -> Outcome {
        self.selection.retain(|id| document.get(*id).is_some());
        match event {
            Event::Escape => {
                if self.cancel() {
                    Outcome::Cancelled
                } else if self.selection.is_empty() {
                    Outcome::Ignored
                } else {
                    self.select([]);
                    Outcome::Selection
                }
            }
            Event::Finish => match self.gesture {
                Some((_, Gesture::Clicks { .. })) if self.needed().is_none() => {
                    self.finish(document)
                }
                _ => Outcome::Ignored,
            },
            Event::Delete => self.delete(document, view),
            Event::Down(p) | Event::Move(p) | Event::Up(p) | Event::DoubleClick(p) => {
                let near = p.at.x.abs() <= FARTHEST && p.at.y.abs() <= FARTHEST;
                if self.params(view).is_none() || !near {
                    // The button must not stay down for ever.
                    return if matches!(event, Event::Up(_)) {
                        self.release(document, view, None)
                    } else {
                        Outcome::Ignored
                    };
                }
                let other = self
                    .gesture
                    .as_ref()
                    .is_some_and(|(key, _)| *key != view.image.key);
                match event {
                    Event::Up(_) if other => self.release(document, view, None),
                    Event::Move(_) if other => Outcome::Ignored,
                    _ if other => Outcome::Refused(Refusal::OtherImage),
                    Event::Down(_) => self.press(document, view, p),
                    Event::Up(_) => self.release(document, view, Some(p)),
                    Event::DoubleClick(_) => self.double_click(document, view, p),
                    _ => self.drag(document, view, p),
                }
            }
        }
    }

    fn params(&self, view: View<'_>) -> Option<HitParams> {
        let ok = |v: &f64| v.is_finite() && *v > 0.0;
        let [scale_x, scale_y] = view.scale;
        view.scale.iter().all(ok).then_some(HitParams {
            scale_x,
            scale_y,
            radius: self.settings.hit_radius,
        })
    }

    fn cancel(&mut self) -> bool {
        self.draft = None;
        self.gesture.take().is_some()
    }

    fn start(&mut self, view: View<'_>, gesture: Gesture) {
        self.gesture = Some((view.image.key, gesture));
    }

    /// Clicks after which the ROI is complete.
    fn needed(&self) -> Option<usize> {
        match self.tool {
            Tool::Angle => Some(3),
            Tool::Cobb | Tool::Axis => Some(4),
            _ => None,
        }
    }

    // Button down.

    /// The next press draws, whatever lies there. For steps that nobody makes with a hand.
    pub fn draw_anew(&mut self) {
        self.anew = true;
    }

    fn press(&mut self, document: &mut Document, view: View<'_>, p: Pointer) -> Outcome {
        let anew = std::mem::take(&mut self.anew);
        if let Some((_, Gesture::Clicks { .. })) = self.gesture {
            if p.modifiers.alt || p.modifiers.command {
                // The image can be moved between two points.
                return Outcome::Ignored;
            }
            return self.click(document, view, p);
        }
        // The last `Up` was lost.
        self.cancel();
        self.fresh = [None, self.fresh[0]];
        if self.is_for_viewer(document, view, p) {
            return Outcome::Ignored;
        }
        let grip = self.grip_of_tool(document, view, p).filter(|_| !anew);
        if let Some((id, hit)) = grip {
            return self.press_on(document, view, p, id, hit);
        }
        let start = p.at;
        match self.tool {
            Tool::Select => return self.press_select(document, view, p),
            Tool::Brush | Tool::Eraser => return self.press_brush(document, view, p),
            Tool::Repulsor => return self.press_repulsor(document, view, p.at),
            Tool::Length
            | Tool::Arrow
            | Tool::Perpendicular
            | Tool::Rect
            | Tool::Oval
            | Tool::Point
            | Tool::Text => {
                self.start(
                    view,
                    Gesture::Drag {
                        start,
                        moving: false,
                    },
                );
                self.draw(view, p);
            }
            Tool::Pencil => {
                let points = vec![start];
                self.start(view, Gesture::Pencil { points });
                self.draw(view, p);
            }
            Tool::Angle | Tool::Cobb | Tool::Axis | Tool::ClosedPolygon | Tool::OpenPolygon => {
                self.start(
                    view,
                    Gesture::Clicks {
                        points: vec![start],
                        cursor: start,
                        down: true,
                    },
                );
                self.draw(view, p);
            }
        }
        Outcome::Preview
    }

    fn press_select(&mut self, document: &mut Document, view: View<'_>, p: Pointer) -> Outcome {
        self.point = None;
        let start = p.at;
        let Some((id, hit)) = self.hit(document, view, start) else {
            if !p.modifiers.shift {
                self.selection.clear();
            }
            self.start(view, Gesture::Frame { start, end: start });
            return Outcome::Selection;
        };
        self.press_on(document, view, p, id, hit)
    }

    /// Whether a tool draws, so that an ROI under the pointer has to be looked for first. Brush,
    /// eraser and repulsor work on what is there anyway.
    fn draws(&self) -> bool {
        !matches!(
            self.tool,
            Tool::Select | Tool::Brush | Tool::Eraser | Tool::Repulsor
        )
    }

    /// The ROI that a press with this tool changes instead of drawing another one.
    pub fn grip_of_tool(
        &self,
        document: &Document,
        view: View<'_>,
        p: Pointer,
    ) -> Option<(RoiId, Hit)> {
        let looks = self.draws() && !p.modifiers.shift && !self.is_active();
        looks.then(|| self.grip(document, view, p.at)).flatten()
    }

    /// With Ctrl or Alt held, a press beside all ROIs moves the image or changes its window, as
    /// without a tool.
    pub fn is_for_viewer(&self, document: &Document, view: View<'_>, p: Pointer) -> bool {
        if !p.modifiers.alt && !p.modifiers.command {
            return false;
        }
        match self.tool {
            Tool::Brush | Tool::Eraser => {
                p.modifiers.alt || self.touched(document, view, p.at).is_none()
            }
            Tool::Select => self.hit(document, view, p.at).is_none(),
            _ => self.grip(document, view, p.at).is_none(),
        }
    }

    /// The topmost brush with paint at this place, a selected one first.
    fn painted(&self, document: &Document, view: View<'_>, at: Point) -> Option<RoiId> {
        let brushes = document.near(view.image.key, at, [0.0; 2]).rev();
        let mut brushes = brushes.filter(|(_, roi)| {
            matches!(roi.shape, Shape::Brush(_))
                && !roi.locked
                && roi.selectable
                && roi.contains(at)
        });
        let first = brushes.next()?.0;
        if self.selection.contains(&first) {
            return Some(first);
        }
        let selected = brushes.find(|(id, _)| self.selection.contains(id));
        Some(selected.map_or(first, |b| b.0))
    }

    /// The brush that the circle of the tool touches, so that an edge can be cut from outside.
    fn touched(&self, document: &Document, view: View<'_>, at: Point) -> Option<RoiId> {
        let (x, y) = self.settings.brush.in_pixels(view.image.spacing).ok()?;
        let ring = (0..32).map(|i| {
            // Every second one half as far away.
            let (s, c) = (f64::from(i) * std::f64::consts::TAU / 32.0).sin_cos();
            let part = if i % 2 == 0 { 1.0 } else { 0.5 };
            Point::new(at.x + part * x * c, at.y + part * y * s)
        });
        let mut places = std::iter::once(at).chain(ring);
        places.find_map(|at| self.painted(document, view, at))
    }

    fn press_on(
        &mut self,
        document: &mut Document,
        view: View<'_>,
        p: Pointer,
        id: RoiId,
        hit: Hit,
    ) -> Outcome {
        self.point = None;
        let start = p.at;
        let Some(original) = document.get(id).cloned() else {
            return Outcome::Ignored;
        };
        if self.draws() && matches!(hit, Hit::Handle(_)) && !self.selection.contains(&id) {
            // The end of a line can be taken at once.
            self.selection = [id].into();
        }
        let selected = self.selection.contains(&id);
        let polygon = matches!(
            original.shape,
            Shape::ClosedPolygon(_) | Shape::OpenPolygon(_) | Shape::Pencil(_)
        );
        match hit {
            Hit::Handle(index) if selected => {
                if original.locked {
                    return Outcome::Refused(Refusal::Locked);
                }
                if p.modifiers.alt && polygon {
                    return outcome(edit::remove_point(document, id, index));
                }
                let handles = original.shape.handles();
                let Some(&from) = handles.get(index) else {
                    return Outcome::Ignored;
                };
                let item = Box::new(Edited::new(id, &original));
                self.start(
                    view,
                    Gesture::Handle {
                        start,
                        moving: false,
                        item,
                        index,
                        from,
                    },
                );
                return Outcome::Preview;
            }
            Hit::Edge(edge) if p.modifiers.alt && polygon => {
                if original.locked {
                    return Outcome::Refused(Refusal::Locked);
                }
                if let Some(shape) = original.shape.with_point_inserted(edge, start) {
                    let mut item = Box::new(Edited::new(id, &original));
                    item.base.shape = shape;
                    item.now = item.base.clone();
                    self.selection = [id].into();
                    self.start(
                        view,
                        Gesture::Handle {
                            start,
                            moving: true,
                            item,
                            index: edge + 1,
                            from: start,
                        },
                    );
                    return Outcome::Preview;
                }
            }
            _ => {}
        }
        // A group is one thing.
        let group = document.with_groups([id]);
        if p.modifiers.shift && selected {
            self.selection.retain(|id| !group.contains(id));
            return Outcome::Selection;
        }
        if !p.modifiers.shift && !selected {
            self.selection.clear();
        }
        self.selection.extend(group);
        let items = document
            .rois(view.image.key)
            .filter(|(i, roi)| self.selection.contains(i) && !roi.locked)
            .map(|(i, roi)| Edited::new(i, roi))
            .collect();
        self.start(
            view,
            Gesture::Move {
                start,
                moving: false,
                items,
                only: (!p.modifiers.shift).then_some(id),
            },
        );
        Outcome::Selection
    }

    fn press_brush(&mut self, document: &Document, view: View<'_>, p: Pointer) -> Outcome {
        if let Err(e) = self.settings.brush.in_pixels(view.image.spacing) {
            return Outcome::Refused(e);
        }
        let on = (self.tool == Tool::Brush) != p.modifiers.command;
        let brushes = || {
            document.rois(view.image.key).rev().filter(|(_, roi)| {
                matches!(roi.shape, Shape::Brush(_)) && !roi.locked && roi.selectable
            })
        };
        let mut items: Vec<_> = brushes()
            .filter(|(id, _)| self.selection.contains(id))
            .collect();
        if on && items.len() != 1 {
            items.clear();
        }
        let under = match on {
            true => self.painted(document, view, p.at),
            false => self.touched(document, view, p.at),
        };
        if on && p.modifiers.shift {
            // Another one, also on this one.
            items.clear();
        } else if let Some(id) = under {
            // The one under the pointer goes before one that is selected elsewhere.
            if !items.iter().any(|i| i.0 == id) {
                items = brushes().filter(|b| b.0 == id).collect();
                self.selection = [id].into();
            }
        }
        if !on && items.is_empty() {
            return Outcome::Ignored;
        }
        let items: Vec<_> = items
            .into_iter()
            .map(|(id, roi)| Edited::new(id, roi))
            .collect();
        if items.is_empty() {
            self.draft = Some(self.settings.style.roi(Shape::Brush(Mask::empty())));
        }
        self.start(
            view,
            Gesture::Stroke {
                last: p.at,
                on,
                items,
            },
        );
        self.paint(view, p.at);
        Outcome::Preview
    }

    fn press_repulsor(&mut self, document: &Document, view: View<'_>, at: Point) -> Outcome {
        let row = repulsor::row_of(view.image.spacing);
        let all = || {
            (document.placed(view.image.key))
                .filter(|(_, roi, _)| repulsor::takes(roi) && !roi.locked && roi.selectable)
        };
        let selected: BTreeSet<RoiId> = all()
            .map(|(id, ..)| id)
            .filter(|id| self.selection.contains(id))
            .collect();
        let selected = Some(selected).filter(|s| !s.is_empty());
        let mut nearest = f64::INFINITY;
        for (id, roi, b) in all() {
            if selected.as_ref().is_some_and(|s| !s.contains(&id)) {
                continue;
            }
            let x = (b[0] - at.x).max(at.x - b[2]).max(0.0);
            let y = (b[1] - at.y).max(at.y - b[3]).max(0.0) * row;
            // Nothing in this box is nearer than what is known.
            if x.hypot(y) < nearest {
                let found = repulsor::distance(roi, at, row);
                nearest = nearest.min(found.unwrap_or(f64::INFINITY));
            }
        }
        if !nearest.is_finite() {
            return Outcome::Refused(Refusal::NoLine);
        }
        let push = Gesture::Push {
            at,
            radius: repulsor::radius(nearest, view.image.width),
            selected,
            items: Vec::new(),
        };
        self.start(view, push);
        self.push(document, view, at);
        Outcome::Preview
    }

    /// Continues with the repulsor.
    fn push(&mut self, document: &Document, view: View<'_>, to: Point) {
        let Some((
            _,
            Gesture::Push {
                at,
                radius,
                selected,
                items,
            },
        )) = &mut self.gesture
        else {
            return;
        };
        let row = repulsor::row_of(view.image.spacing);
        let from = std::mem::replace(at, to);
        let reach = |a: f64, b: f64, r: f64| (a - b).abs() / 2.0 + r;
        let middle = Point::new((from.x + to.x) / 2.0, (from.y + to.y) / 2.0);
        let reach = [
            reach(from.x, to.x, *radius),
            reach(from.y, to.y, *radius / row),
        ];
        for item in items.iter_mut() {
            repulsor::push(&mut item.now, from, to, *radius, row);
        }
        for (id, roi) in document.near(view.image.key, middle, reach) {
            let wanted = selected
                .as_ref()
                .map_or(roi.selectable, |s| s.contains(&id));
            if !wanted || roi.locked || !repulsor::takes(roi) || items.iter().any(|i| i.id == id) {
                continue;
            }
            let mut item = Edited::new(id, roi);
            if repulsor::push(&mut item.now, from, to, *radius, row) {
                items.push(item);
            }
        }
    }

    /// A click after the first one.
    fn click(&mut self, document: &mut Document, view: View<'_>, p: Pointer) -> Outcome {
        let needed = self.needed();
        let closed = self.tool == Tool::ClosedPolygon;
        let (hit_radius, step) = (self.settings.hit_radius, self.settings.drag_distance);
        let Some((_, Gesture::Clicks { points, .. })) = &self.gesture else {
            return Outcome::Ignored;
        };
        let near = |q: Option<&Point>, by| q.is_some_and(|q| on_screen(view, *q, p.at) <= by);
        let on_last = near(points.last(), step);
        let on_first = closed && points.len() >= 3 && near(points.first(), hit_radius);
        if needed.is_none() && (on_last || on_first) {
            return self.finish(document);
        }
        if let Some((
            _,
            Gesture::Clicks {
                points,
                cursor,
                down,
            },
        )) = &mut self.gesture
        {
            *down = true;
            *cursor = p.at;
            if !on_last && points.len() < MAX_POINTS {
                points.push(p.at);
            }
        }
        self.draw(view, p);
        Outcome::Preview
    }

    // Pointer moved.

    fn drag(&mut self, document: &Document, view: View<'_>, p: Pointer) -> Outcome {
        let far = |from: Point| on_screen(view, from, p.at) >= self.settings.drag_distance;
        let spacing = view.image.spacing;
        let size = pixel_size(spacing);
        let Some((_, gesture)) = &mut self.gesture else {
            return Outcome::Ignored;
        };
        match gesture {
            Gesture::Frame { end, .. } => *end = p.at,
            Gesture::Move {
                start,
                moving,
                items,
                ..
            } => {
                *moving |= far(*start);
                if !*moving {
                    return Outcome::Ignored;
                }
                let (mut dx, mut dy) = (p.at.x - start.x, p.at.y - start.y);
                if p.modifiers.shift {
                    if (dx * size[0]).abs() >= (dy * size[1]).abs() {
                        dy = 0.0;
                    } else {
                        dx = 0.0;
                    }
                }
                for item in items {
                    if let Ok(roi) = moved(&item.base, dx, dy) {
                        item.now = roi;
                    }
                }
            }
            Gesture::Handle {
                start,
                moving,
                item,
                index,
                from,
            } => {
                *moving |= far(*start);
                if !*moving {
                    return Outcome::Ignored;
                }
                // The handle keeps its distance to the pointer.
                let mut to = Point::new(from.x + p.at.x - start.x, from.y + p.at.y - start.y);
                if p.modifiers.shift {
                    to = match &item.base.shape {
                        Shape::Length { .. } | Shape::Arrow { .. } => {
                            let handles = item.base.shape.handles();
                            handles
                                .get(1 - *index)
                                .map_or(to, |a| snapped(*a, to, size))
                        }
                        Shape::Rect { .. } => {
                            let handles = item.base.shape.handles();
                            let opposite = handles.get((*index + 2) % 4);
                            opposite.map_or(to, |a| square(*a, to, size))
                        }
                        Shape::Oval { center, .. } => square(*center, to, size),
                        _ => to,
                    };
                }
                if let Some(shape) = item.base.shape.with_handle_moved(*index, to) {
                    item.now.shape = shape;
                }
            }
            Gesture::Drag { start, moving } => {
                *moving |= far(*start);
                self.draw(view, p);
            }
            Gesture::Clicks {
                points,
                cursor,
                down,
            } => {
                *cursor = p.at;
                if let (true, Some(last)) = (*down, points.last_mut()) {
                    *last = p.at;
                }
                self.draw(view, p);
            }
            Gesture::Pencil { points } => {
                let step = |last: &Point| {
                    on_screen(view, *last, p.at) >= 1.0
                        && (last.x - p.at.x).hypot(last.y - p.at.y) >= PENCIL_STEP
                };
                if points.len() >= MAX_POINTS || !points.last().is_none_or(step) {
                    return Outcome::Ignored;
                }
                points.push(p.at);
                self.draw(view, p);
            }
            Gesture::Stroke { .. } => self.paint(view, p.at),
            Gesture::Push { .. } => self.push(document, view, p.at),
        }
        Outcome::Preview
    }

    /// Makes the draft of a new ROI from the gesture.
    fn draw(&mut self, view: View<'_>, p: Pointer) {
        let size = pixel_size(view.image.spacing);
        let shift = p.modifiers.shift;
        let shape = match &self.gesture {
            Some((_, Gesture::Drag { start, moving })) => {
                let a = *start;
                let line = if shift { snapped(a, p.at, size) } else { p.at };
                let b = if shift { square(a, p.at, size) } else { p.at };
                let (dx, dy) = (b.x - a.x, b.y - a.y);
                match self.tool {
                    Tool::Length => Shape::Length { a, b: line },
                    Tool::Arrow => Shape::Arrow {
                        head: a,
                        tail: line,
                    },
                    Tool::Perpendicular if *moving => perpendiculars([a, line], size),
                    Tool::Perpendicular => perpendiculars_at(a, view),
                    Tool::Rect if p.modifiers.alt => Shape::Rect {
                        a: Point::new(a.x - dx, a.y - dy),
                        b,
                    },
                    Tool::Rect => Shape::Rect { a, b },
                    Tool::Oval if p.modifiers.alt => Shape::Oval {
                        center: Point::new(a.x + dx / 2.0, a.y + dy / 2.0),
                        rx: dx.abs() / 2.0,
                        ry: dy.abs() / 2.0,
                    },
                    Tool::Oval => Shape::Oval {
                        center: a,
                        rx: dx.abs(),
                        ry: dy.abs(),
                    },
                    Tool::Text => Shape::Text {
                        at: p.at,
                        text: self.settings.text.clone(),
                    },
                    _ => Shape::Point(p.at),
                }
            }
            Some((_, Gesture::Clicks { points, cursor, .. })) => {
                let mut points = points.clone();
                if points.last() != Some(cursor) {
                    points.push(*cursor);
                }
                clicked(self.tool, points)
            }
            Some((_, Gesture::Pencil { points })) => Shape::Pencil(points.clone()),
            _ => return,
        };
        self.draft = Some(self.settings.style.roi(shape));
    }

    /// Continues a stroke of the brush or eraser.
    fn paint(&mut self, view: View<'_>, to: Point) {
        let (width, height) = (view.image.width, view.image.height);
        let Ok(mut radii) = self.settings.brush.in_pixels(view.image.spacing) else {
            return;
        };
        let Some((_, Gesture::Stroke { last, on, items })) = &mut self.gesture else {
            return;
        };
        let (mut a, mut b) = (*last, to);
        *last = to;
        // Smaller discs can lie between the pixel centres.
        if radii.0.min(radii.1) < std::f64::consts::FRAC_1_SQRT_2 {
            radii = (radii.0.max(0.5), radii.1.max(0.5));
            (a, b) = (pixel(a), pixel(b));
        }
        let rois = items.iter_mut().map(|i| &mut i.now).chain(&mut self.draft);
        for roi in rois {
            if let Shape::Brush(mask) = &mut roi.shape {
                mask.stroke(a, b, radii, *on, width, height);
            }
        }
    }

    // Button up, and the end of a gesture.

    /// `p` is `None` if the position is of no use.
    fn release(&mut self, document: &mut Document, view: View<'_>, p: Option<Pointer>) -> Outcome {
        if let Some(p) = p {
            self.drag(document, view, p);
        }
        let needed = self.needed();
        match &mut self.gesture {
            None => Outcome::Ignored,
            Some((_, Gesture::Clicks { points, down, .. })) => {
                let pressed = std::mem::take(down);
                if needed.is_some_and(|n| points.len() >= n) {
                    self.finish(document)
                } else if pressed {
                    Outcome::Preview
                } else {
                    Outcome::Ignored
                }
            }
            Some(_) => self.finish(document),
        }
    }

    fn finish(&mut self, document: &mut Document) -> Outcome {
        // An outline without enough points goes on.
        if let Some((_, Gesture::Clicks { points, .. })) = &self.gesture {
            let shape = clicked(self.tool, points.clone());
            let least = if self.tool == Tool::OpenPolygon { 2 } else { 3 };
            if self.needed().is_none() && points.len() < least {
                return Outcome::Refused(Refusal::TooFewPoints);
            }
            self.draft = Some(self.settings.style.roi(shape));
        }
        let Some((image, gesture)) = self.gesture.take() else {
            return Outcome::Ignored;
        };
        let draft = self.draft.take();
        match gesture {
            Gesture::Frame { start, end } => {
                let (left, right) = (start.x.min(end.x), start.x.max(end.x));
                let (top, bottom) = (start.y.min(end.y), start.y.max(end.y));
                let within =
                    |b: [f64; 4]| left <= b[0] && top <= b[1] && b[2] <= right && b[3] <= bottom;
                let found = document
                    .placed(image)
                    .filter(|(_, roi, b)| roi.selectable && within(*b));
                let found = document.with_groups(found.map(|(id, ..)| id));
                self.selection.extend(found);
                Outcome::Selection
            }
            Gesture::Move {
                moving,
                items,
                only,
                ..
            } => {
                if moving && items.is_empty() {
                    return Outcome::Refused(Refusal::Locked);
                }
                if moving {
                    return self.commit(document, items, false);
                }
                if let Some(id) = only {
                    self.selection = document.with_groups([id]);
                }
                Outcome::Selection
            }
            Gesture::Handle {
                moving,
                item,
                index,
                ..
            } => {
                let id = item.id;
                let result = if moving {
                    self.commit(document, vec![*item], true)
                } else {
                    Outcome::Selection
                };
                let roi = document.get(id).cloned();
                self.point = roi
                    .filter(|_| !matches!(result, Outcome::Refused(_)))
                    .map(|roi| (id, roi, index));
                result
            }
            Gesture::Stroke { mut items, .. } if !items.is_empty() => {
                for item in &mut items {
                    // Without a new pixel the brush stays as it is stored.
                    if item.now != item.base
                        && let Shape::Brush(mask) = &mut item.now.shape
                    {
                        *mask = trimmed(mask);
                    }
                }
                self.commit(document, items, false)
            }
            Gesture::Push { items, .. } if items.is_empty() => Outcome::Cancelled,
            Gesture::Push { items, .. } => self.commit(document, items, true),
            Gesture::Drag { moving: false, .. }
                if !matches!(self.tool, Tool::Point | Tool::Text | Tool::Perpendicular) =>
            {
                Outcome::Cancelled
            }
            Gesture::Stroke { .. }
            | Gesture::Drag { .. }
            | Gesture::Clicks { .. }
            | Gesture::Pencil { .. } => {
                let Some(mut roi) = draft else {
                    return Outcome::Cancelled;
                };
                if let Shape::Brush(mask) = &mut roi.shape {
                    *mask = trimmed(mask);
                }
                if let Err(e) = check(&roi.shape) {
                    return Outcome::Refused(e);
                }
                roi.name = self.settings.style.name_in(document, &roi.shape);
                let result = document.apply([Change::Add { image, roi }]);
                if let Ok(applied) = &result {
                    self.selection = applied.added.iter().copied().collect();
                    self.point = None;
                    self.fresh[0] = applied.added.first().copied();
                }
                outcome(result)
            }
        }
    }

    /// Stores edited ROIs. A brush without pixels is removed.
    fn commit(&mut self, document: &mut Document, items: Vec<Edited>, checked: bool) -> Outcome {
        let mut changes = Vec::new();
        for Edited {
            id,
            original,
            mut now,
            ..
        } in items
        {
            if now.shape != original.shape {
                by_hand(&mut now);
            }
            match unlocked(document, id) {
                Ok(roi) if Arc::ptr_eq(roi, &original) => {}
                Ok(_) => return Outcome::Refused(Refusal::Changed),
                Err(e) => return Outcome::Refused(e),
            }
            if checked && let Err(e) = check(&now.shape) {
                return Outcome::Refused(e);
            }
            changes.push(match &now.shape {
                Shape::Brush(mask) if now != *original && mask.count() == 0 => {
                    Change::Remove { id }
                }
                _ => Change::Replace { id, roi: now },
            });
        }
        let before = document.revision();
        let result = document.apply(changes);
        self.selection.retain(|id| document.get(*id).is_some());
        if document.revision() == before && result.is_ok() {
            return Outcome::Selection;
        }
        outcome(result)
    }

    fn double_click(&mut self, document: &mut Document, view: View<'_>, p: Pointer) -> Outcome {
        if self.tool == Tool::Select {
            self.cancel();
            return self
                .hit(document, view, p.at)
                .map_or(Outcome::Ignored, |(id, _)| Outcome::Open(id));
        }
        if self.draws() && !matches!(self.gesture, Some((_, Gesture::Clicks { .. }))) {
            let found = self.grip(document, view, p.at);
            let found = found.filter(|(id, _)| !self.fresh.contains(&Some(*id)));
            let Some((id, _)) = found else {
                return Outcome::Ignored;
            };
            self.cancel();
            return Outcome::Open(id);
        }
        if self.needed().is_some() {
            return Outcome::Ignored;
        }
        let radius = self.settings.hit_radius;
        let Some((_, Gesture::Clicks { points, .. })) = &mut self.gesture else {
            return Outcome::Ignored;
        };
        // The second click may have added a point beside the first one.
        if let [.., a, b] = points[..]
            && on_screen(view, a, b) <= radius
        {
            points.pop();
        }
        self.finish(document)
    }

    fn delete(&mut self, document: &mut Document, view: View<'_>) -> Outcome {
        if let Some((_, gesture)) = &mut self.gesture {
            let Gesture::Clicks {
                points,
                cursor,
                down,
            } = gesture
            else {
                return Outcome::Ignored;
            };
            *down = false;
            points.pop();
            if points.is_empty() {
                self.cancel();
                return Outcome::Cancelled;
            }
            let (at, modifiers) = (*cursor, Modifiers::default());
            self.draw(view, Pointer { at, modifiers });
            return Outcome::Preview;
        }
        if let Some((id, index)) = self.active_point(document) {
            self.point = None;
            return outcome(edit::remove_point(document, id, index));
        }
        // On all images, as they are one selection.
        let selected = document.with_groups(self.selection.iter().copied());
        let selected = selected.iter();
        let there: Vec<_> = selected
            .filter_map(|id| Some((*id, document.get(*id)?.locked)))
            .collect();
        let ids: Vec<_> = (there.iter().filter(|(_, l)| !l))
            .map(|(id, _)| *id)
            .collect();
        if ids.is_empty() {
            return if there.is_empty() {
                Outcome::Ignored
            } else {
                Outcome::Refused(Refusal::Locked)
            };
        }
        let result = edit::remove(document, &ids);
        self.selection.retain(|id| document.get(*id).is_some());
        outcome(result)
    }
}

fn outcome(result: Result<Applied, Refusal>) -> Outcome {
    match result {
        Ok(applied) => Outcome::Applied(applied),
        Err(e) => Outcome::Refused(e),
    }
}

fn on_screen(view: View<'_>, a: Point, b: Point) -> f64 {
    ((a.x - b.x) * view.scale[0]).hypot((a.y - b.y) * view.scale[1])
}

fn pixel(p: Point) -> Point {
    Point::new((p.x + 0.5).floor(), (p.y + 0.5).floor())
}

/// What the points clicked so far look like. Complete ROIs have the kind of the tool.
fn clicked(tool: Tool, p: Vec<Point>) -> Shape {
    match (tool, &p[..]) {
        (Tool::Angle, &[a, vertex, b, ..]) => Shape::Angle { a, vertex, b },
        (Tool::Cobb, &[a, b, c, d, ..]) => Shape::Cobb {
            first: [a, b],
            second: [c, d],
        },
        (Tool::Axis, &[a, b, c, d, ..]) => Shape::Axis([a, b, c, d]),
        (Tool::Angle | Tool::Cobb, &[a, b, ..]) => Shape::Length { a, b },
        (Tool::ClosedPolygon, [_, _, _, ..]) => Shape::ClosedPolygon(p),
        _ => Shape::OpenPolygon(p),
    }
}

/// Two lines that stand on this one, as Horos has them at first: at 0.2 and 0.4 of its length,
/// and 0.4 of it long.
fn perpendiculars(line: [Point; 2], [col, row]: [f64; 2]) -> Shape {
    let [a, b] = line;
    let (dx, dy) = (b.x - a.x, b.y - a.y);
    // Turned by a right angle in the patient, to the right of its direction.
    let across = [-dy * row / col, dx * col / row];
    let end = |along: f64| {
        Point::new(
            a.x + along * dx + 0.4 * across[0],
            a.y + along * dy + 0.4 * across[1],
        )
    };
    Shape::Perpendicular {
        line,
        ends: [end(0.2), end(0.4)],
        aspect: row / col,
    }
}

/// The same for a click: 100 points of the screen to the right.
fn perpendiculars_at(at: Point, view: View<'_>) -> Shape {
    let end = Point::new(at.x + 100.0 / view.scale[0], at.y);
    perpendiculars([at, end], pixel_size(view.image.spacing))
}

/// `to` moved to the nearest line through `from` at a multiple of 45 degrees.
fn snapped(from: Point, to: Point, [col, row]: [f64; 2]) -> Point {
    let (x, y) = ((to.x - from.x) * col, (to.y - from.y) * row);
    let step = std::f64::consts::FRAC_PI_4;
    let (x, y) = match (y.atan2(x) / step).round() as i32 {
        0 | 4 | -4 => (x, 0.0),
        2 | -2 => (0.0, y),
        n => {
            // Along the diagonal: the projection has equal parts.
            let sign = if n == 1 || n == -3 { 1.0 } else { -1.0 };
            let part = (x + sign * y) / 2.0;
            (part, sign * part)
        }
    };
    Point::new(from.x + x / col, from.y + y / row)
}

/// `to` moved so that both sides are as long as the longer one.
fn square(from: Point, to: Point, [col, row]: [f64; 2]) -> Point {
    let (x, y) = ((to.x - from.x) * col, (to.y - from.y) * row);
    let side = x.abs().max(y.abs());
    Point::new(
        from.x + side.copysign(x) / col,
        from.y + side.copysign(y) / row,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use viewer_roi::Spacing;

    /// 5000 smooth polygons in a grid of 100 columns, 10 pixels apart.
    fn many() -> Document {
        let mut document = Document::default();
        let corners = [(0.0, 0.0), (6.0, 1.0), (5.0, 6.0), (1.0, 5.0)];
        let one = |i: u32| {
            let (x, y) = (f64::from(i % 100) * 10.0, f64::from(i / 100) * 10.0);
            let corners = corners.map(|(a, b)| Point::new(x + a, y + b));
            Roi::new(Shape::ClosedPolygon(corners.to_vec()))
        };
        document.load(ImageKey(0), (0..5000).map(one));
        document
    }

    #[test]
    fn a_click_looks_at_few_of_many() {
        let mut document = many();
        let image = ImageInfo {
            key: ImageKey(0),
            width: 1000,
            height: 500,
            spacing: Spacing::PIXELS,
            plane: None,
            frame_of_reference: None,
        };
        let view = View {
            image: &image,
            scale: [10.0; 2],
        };
        let mut editor = Editor::default();
        // Row 20, column 30.
        let at = Point::new(303.0, 203.0);
        TESTED.set(0);
        let (id, hit) = editor.hit(&document, view, at).unwrap();
        assert_eq!(hit, Hit::Inside);
        assert_eq!(document.rois(image.key).nth(2030).unwrap().0, id);
        assert!((1..=4).contains(&TESTED.get()), "{}", TESTED.get());

        // As many on one spot: few of them are looked at, and it is the one on top.
        let mut heap = Document::default();
        let oval = Shape::Oval {
            center: Point::new(50.0, 50.0),
            rx: 20.0,
            ry: 20.0,
        };
        heap.load(image.key, vec![Roi::new(oval); 5000]);
        TESTED.set(0);
        let (id, hit) = editor.hit(&heap, view, Point::new(50.0, 50.0)).unwrap();
        assert_eq!(hit, Hit::Inside);
        assert_eq!(heap.rois(image.key).next_back().unwrap().0, id);
        assert_eq!(TESTED.get(), MAX_TESTED);

        // The rectangle takes all of them, and they move together.
        let mut send = |document: &mut Document, event| editor.handle(document, view, event);
        let pointer = |x, y| Pointer {
            at: Point::new(x, y),
            modifiers: Modifiers::default(),
        };
        send(&mut document, Event::Down(pointer(-20.0, -20.0)));
        send(&mut document, Event::Up(pointer(1100.0, 600.0)));
        assert_eq!(editor.selection().len(), 5000);
        let mut send = |document: &mut Document, event| editor.handle(document, view, event);
        send(&mut document, Event::Down(pointer(303.0, 203.0)));
        send(&mut document, Event::Move(pointer(313.0, 203.0)));
        for (shown, (id, stored)) in editor
            .shown(&document, image.key)
            .zip(document.rois(image.key))
        {
            assert_eq!(shown.id, Some(id));
            assert_eq!(*shown.roi, moved(stored, 10.0, 0.0).unwrap());
        }
    }
}
