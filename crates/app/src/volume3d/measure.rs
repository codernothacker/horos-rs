//! Lengths and named points in the volume. An end is where a click has found something visible,
//! and how certain its depth is comes with it. They are those of MPR, with the same study, the
//! same coordinates and the same list, see `mpr/measure.rs`.

use super::draw::{Place, image_text};
use super::gpu::Wanted;
use super::scene::{Marked, Panel, Scene, Tool};
use super::ui::{Frame, heading, small};
use crate::feature::{Command, Kind as Feature, Planes, Request};
use crate::mpr::icons::Icon;
use crate::mpr::look::reading;
use crate::mpr::measure::{
    Change, Kind, Store, depth, free, range, sizes, space_of, unsure, value,
};
use crate::mpr::shapes;
use crate::roi::{Drawing, InVolume};
use crate::theme;
use eframe::egui::{
    self, Align2, Button, Color32, ColorImage, Painter, Pos2, Rect, RichText, Role, ScrollArea,
    Sense, Shape, Stroke, TextEdit, TextureHandle, TextureOptions, Ui, WidgetInfo, pos2, vec2,
};
use std::sync::Arc;
use viewer_library::{Sight as Kept, SpaceMeasure, SpaceShape, StudyId};
use viewer_mpr::OnImage;
use viewer_render::{Ray, RayMode, Seeing, Sight, look_along};
use viewer_types::{Vec3, Window, dot};

/// Steps that can be undone.
const HISTORY: usize = 200;
/// Those that are drawn on the picture. The list has all of them.
pub const DRAWN: usize = 60;
/// Characters of a name.
const NAME: usize = 200;
/// Pixels of the longer side of the image in the panel, at most.
const IMAGE: usize = 512;
const COLOR: Color32 = Color32::from_rgb(120, 230, 120);
const CHOSEN: Color32 = Color32::from_rgb(255, 235, 90);

/// What was known about a pixel when it was clicked.
#[derive(Clone, Copy)]
pub struct Aim {
    tool: Tool,
    ray: Ray,
    sight: Sight,
    projection: bool,
    /// Of a voxel along the ray, mm.
    side: f64,
}

/// A place that a click has found.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct End {
    pub at: Vec3,
    /// The thing that was clicked lies between these.
    pub reach: [Vec3; 2],
    pub projection: bool,
}

#[cfg(test)]
impl End {
    pub fn certain(at: Vec3) -> Self {
        Self {
            at,
            reach: [at; 2],
            projection: false,
        }
    }
}

struct Step {
    before: Vec<SpaceMeasure>,
    after: Vec<SpaceMeasure>,
    /// Letters of the same name are one step.
    naming: bool,
}

/// The image that has an end.
struct Image {
    slice: u32,
    window: Window,
    inverted: bool,
    texture: TextureHandle,
}

#[derive(Default)]
pub struct Measuring {
    /// `None` when the files do not say to which study they belong.
    pub store: Option<(StudyId, Arc<Store>)>,
    /// Of a series in time, from 0.
    pub phase: Option<u32>,
    /// Those with the coordinates of the volume, as the store had them at this revision.
    known: Option<(u64, Arc<Vec<SpaceMeasure>>)>,
    /// The first end of a length.
    pub begun: Option<End>,
    pub chosen: Option<String>,
    /// Which of its places is shown on its image.
    pub end: usize,
    pub hidden: bool,
    undo: Vec<Step>,
    redo: Vec<Step>,
    /// To be written.
    pub changes: Vec<Change>,
    image: Option<Image>,
}

impl Tool {
    pub fn measures(self) -> bool {
        matches!(self, Self::Length | Self::Point)
    }
}

impl Scene {
    fn space(&self) -> Option<String> {
        Some(space_of(&self.volume, self.ids?.1))
    }

    /// The oldest first.
    pub fn measured(&self) -> Arc<Vec<SpaceMeasure>> {
        let known = self.measures.known.as_ref();
        known.map(|k| Arc::clone(&k.1)).unwrap_or_default()
    }

    /// Before each frame, and after a change.
    pub fn learn_measures(&mut self) {
        if self.tool != Tool::Length {
            self.measures.begun = None;
        }
        let (Some((_, store)), Some(space)) = (&self.measures.store, self.space()) else {
            self.measures.known = None;
            return;
        };
        let now = store.revision();
        if self.measures.known.as_ref().is_none_or(|k| k.0 != now) {
            self.measures.known = Some((now, Arc::new(store.all(&space))));
        }
    }

    pub fn chosen_measure(&self) -> Option<SpaceMeasure> {
        let chosen = self.measures.chosen.as_ref()?;
        self.measured().iter().find(|m| m.uid == *chosen).cloned()
    }

    /// With the panel, which says what to do.
    pub fn measure_with(&mut self, tool: Tool) {
        (self.tool, self.panel) = (tool, Some(Panel::Measure));
        self.measures.begun = None;
        self.measures.hidden = false;
    }

    /// First what was begun, and then the tool. False when there was nothing to end.
    pub fn stop_measuring(&mut self) -> bool {
        if self.measures.begun.take().is_some() {
            return true;
        }
        let measures = self.tool.measures();
        if measures {
            self.tool = Tool::Turn;
        }
        measures
    }

    // Undo

    fn change_measures(&mut self, before: &[SpaceMeasure], after: &[SpaceMeasure]) {
        let change = Change::new(before, after);
        if let Some((_, store)) = &self.measures.store {
            store.change(&change);
        }
        self.measures.changes.push(change);
        self.learn_measures();
    }

    fn keep_step(&mut self, before: Vec<SpaceMeasure>, after: Vec<SpaceMeasure>, naming: bool) {
        self.change_measures(&before, &after);
        let measures = &mut self.measures;
        measures.redo.clear();
        if naming
            && let Some(last) = measures.undo.last_mut().filter(|l| l.naming)
            && last.after == before
        {
            last.after = after;
            return;
        }
        if measures.undo.len() == HISTORY {
            measures.undo.remove(0);
        }
        measures.undo.push(Step {
            before,
            after,
            naming,
        });
    }

    pub fn undo_measure(&mut self, back: bool) {
        let measures = &mut self.measures;
        measures.begun = None;
        let (from, to) = match back {
            true => (&mut measures.undo, &mut measures.redo),
            false => (&mut measures.redo, &mut measures.undo),
        };
        let Some(mut step) = from.pop() else {
            return;
        };
        step.naming = false;
        let (before, after) = (step.before.clone(), step.after.clone());
        to.push(step);
        match back {
            true => self.change_measures(&after, &before),
            false => self.change_measures(&before, &after),
        }
    }

    pub fn remove_measures(&mut self, which: impl Fn(&SpaceMeasure) -> bool) {
        let gone: Vec<_> = self
            .measured()
            .iter()
            .filter(|m| which(m))
            .cloned()
            .collect();
        if !gone.is_empty() {
            self.keep_step(gone, Vec::new(), false);
        }
    }

    pub fn name_measure(&mut self, m: &SpaceMeasure, name: String) {
        let new = SpaceMeasure { name, ..m.clone() };
        self.keep_step(vec![m.clone()], vec![new], true);
    }

    // The mouse

    /// What the ray of a pixel meets, or why nothing can be measured there.
    pub(super) fn aim(&self, shown: &Wanted, pixel: [f64; 2]) -> Result<Aim, String> {
        if self.measures.store.is_none() {
            let text = "Nothing can be kept: these images do not say to which study they belong.";
            return Err(text.into());
        }
        if self.cuts.is_busy() || !self.cuts_are_shown() {
            return Err("Parts are being hidden or shown. Click again afterwards.".into());
        }
        let ray = shown.camera.ray(shown.size, pixel);
        let ray = ray.map_err(|e| format!("{e}."))?;
        let edit = self.cuts.edit();
        let within = shown.within.as_ref();
        let solids = within.map(|w| w.solids());
        let depth = |at| within.map_or([-0.5; viewer_render::MOST_BODIES], |w| w.depth(at));
        let seeing = Seeing {
            begins: shown.camera.projection.eye().is_some(),
            crop: shown.crop.as_ref(),
            mode: &shown.mode,
            window: self.look.window,
            solids: solids.as_ref().map(|s| (s, &depth as _)),
        };
        let is_shown = |v| edit.is_none_or(|e| e.is_shown(v));
        let sight = look_along(self.volume.volume(), &ray, is_shown, &seeing);
        let sight = sight.map_err(|e| format!("{e}."))?;
        Ok(Aim {
            tool: self.tool,
            ray,
            sight: sight.ok_or("Nothing is shown there.")?,
            projection: !matches!(shown.mode, RayMode::Volume(_)),
            side: self.volume.grid().voxel_size_along(ray.direction),
        })
    }

    /// A click has found something at `at`, as the graphics device sees it.
    pub(super) fn found_end(&mut self, aim: Aim, at: Vec3) {
        let end = aim.end(at);
        self.marked = None;
        match (aim.tool, self.measures.begun.take()) {
            (Tool::Point, _) => {
                let name = self.next_name();
                self.keep_ends(&[end], name);
            }
            (_, None) => self.measures.begun = Some(end),
            (_, Some(first)) if value(&[first.at, end.at]) < Some(1e-3) => {
                let text = "Both ends are the same place.";
                self.marked = Some(Marked::Nothing(text.into()));
                self.measures.begun = Some(first);
            }
            (_, Some(first)) => self.keep_ends(&[first, end], String::new()),
        }
    }

    /// `Point 3`
    fn next_name(&self) -> String {
        let all = self.measured();
        let number = |m: &SpaceMeasure| m.name.strip_prefix("Point ")?.parse::<u32>().ok();
        let last = all.iter().filter_map(number).max();
        format!("Point {}", last.unwrap_or(0).saturating_add(1))
    }

    pub fn keep_ends(&mut self, ends: &[End], name: String) {
        let (Some(space), Ok(uid)) = (self.space(), super::save::new_uid()) else {
            return;
        };
        let certain = ends.iter().all(|e| e.reach[0] == e.reach[1]);
        let made = SpaceMeasure {
            uid,
            space,
            points: ends.iter().map(|e| e.at).collect(),
            slab: 0.0,
            phase: self.measures.phase,
            name,
            sight: (!certain).then(|| Kept {
                projection: ends.iter().any(|e| e.projection),
                reach: ends.iter().map(|e| e.reach).collect(),
            }),
            shape: None,
        };
        self.measures.chosen = Some(made.uid.clone());
        self.measures.end = ends.len() - 1;
        self.keep_step(Vec::new(), vec![made], false);
    }

    // Texts

    /// A length, an angle, a size, or the value at a point.
    fn value_of(&self, m: &SpaceMeasure) -> String {
        if let Some(shape) = m.shape {
            return sizes(shape, &m.points).concat();
        }
        match (value(&m.points), m.points.len()) {
            (Some(mm), 2) => crate::length::short(mm),
            (Some(degrees), _) => format!("{degrees:.1}°"),
            (None, _) => match self.volume.sample(m.points[0]) {
                Some(sample) => reading(&sample),
                None => "Outside the images".into(),
            },
        }
    }

    /// `Point 1   340.0 HU`
    fn title_of(&self, m: &SpaceMeasure) -> String {
        let kind = Kind::of(m).name();
        let name = if m.name.is_empty() { kind } else { &m.name };
        let title = format!("{name}   {}", self.value_of(m));
        title.trim_end().to_owned()
    }

    fn is_of_now(&self, m: &SpaceMeasure) -> bool {
        m.phase.is_none() || m.phase == self.measures.phase
    }

    /// `Image 43 of 70`
    pub fn image_name(&self, on: Option<OnImage>) -> String {
        match on {
            Some(OnImage { frame: Some(f), .. }) => {
                format!("Image {} of {}", f + 1, self.volume.source_order().len())
            }
            Some(_) => "Between two images".into(),
            None => "Outside the images".into(),
        }
    }

    /// Those that the picture shows: the newest, and the one that is chosen.
    fn drawn_measures(&self) -> Vec<SpaceMeasure> {
        if self.measures.hidden {
            return Vec::new();
        }
        let all = self.measured();
        let old = all.len().saturating_sub(DRAWN);
        let chosen = |m: &&SpaceMeasure| self.measures.chosen.as_ref() == Some(&m.uid);
        let kept = all[..old].iter().filter(chosen);
        kept.chain(&all[old..]).cloned().collect()
    }

    /// What stands beside one, without its name.
    fn texts_of(&self, m: &SpaceMeasure) -> Vec<(String, Option<Color32>)> {
        let mut text = vec![(self.value_of(m), None)];
        text.retain(|t| !t.0.is_empty());
        if m.slab > 0.0 {
            let made = format!("Made in a {:.1} mm slab", m.slab);
            text.push((made, Some(theme::WARN)));
        }
        text.extend(unsure(m).map(|t| (t, Some(theme::WARN))));
        if let (false, Some(phase)) = (self.is_of_now(m), m.phase) {
            text.push((format!("Of phase {}", phase + 1), Some(theme::DIM)));
        }
        text
    }

    fn is_dashed(&self, m: &SpaceMeasure) -> bool {
        unsure(m).is_some() || !self.is_of_now(m)
    }

    /// The measurements for a page that writes the text itself, in pixels of the picture.
    /// Without those that are not wholly in front of the eye.
    pub(super) fn drawn_on_picture(&self) -> Vec<Drawing> {
        let (camera, size) = (self.seen(), self.seen_size());
        let drawing = |m: SpaceMeasure| {
            let line = shapes::line(&m);
            let line = line.iter().map(|p| camera.pixel_of(size, *p).ok()?);
            Some(Drawing::in_volume(InVolume {
                shape: m.shape,
                line: line.collect::<Option<_>>()?,
                dashed: self.is_dashed(&m),
                name: m.name.clone(),
                values: self.texts_of(&m).into_iter().map(|t| t.0).collect(),
                color: [COLOR.r(), COLOR.g(), COLOR.b()],
            }))
        };
        self.drawn_measures()
            .into_iter()
            .filter_map(drawing)
            .collect()
    }

    /// For the description of a file: what is measured in the picture, without what somebody
    /// has typed.
    pub(super) fn measures_text(&self) -> Option<String> {
        const NAMED: usize = 8;
        let all = self.drawn_measures();
        let one = |m: &SpaceMeasure| {
            let texts = self.texts_of(m).into_iter().map(|t| t.0);
            let texts = [Kind::of(m).name().to_owned()].into_iter().chain(texts);
            texts.collect::<Vec<_>>().join(", ")
        };
        let mut words: Vec<String> = all.iter().take(NAMED).map(one).collect();
        if all.len() > NAMED {
            words.push(format!("and {} more", all.len() - NAMED));
        }
        (!words.is_empty()).then(|| format!("Measured in the picture: {}", words.join("; ")))
    }

    /// The picture has something whose ends depend on what the rendering shows.
    pub fn shows_measures(&self) -> bool {
        !self.measures.hidden && !self.measured().is_empty()
    }

    /// On the picture. A name can be that of a person, so a picture without the name of the
    /// patient has none of them.
    pub(super) fn paint_measures(
        &self,
        painter: &Painter,
        place: Place,
        names: bool,
        pointer: Option<Pos2>,
        taken: &mut Vec<Rect>,
    ) {
        let (camera, size) = (self.seen(), self.seen_size());
        let on_screen = |p: &Vec3| {
            let pixel = camera.pixel_of(size, *p).ok().flatten()?;
            Some(place.point(pixel))
        };
        for m in self.drawn_measures() {
            let points = shapes::line(&m);
            let points: Option<Vec<Pos2>> = points.iter().map(on_screen).collect();
            let Some(points) = points else {
                continue;
            };
            let mut text = self.texts_of(&m);
            if names && !m.name.is_empty() {
                text.insert(0, (m.name.clone(), None));
            } else if self.value_of(&m).is_empty() {
                text.insert(0, (Kind::of(&m).name().into(), None));
            }
            let now = self.is_of_now(&m);
            let chosen = self.measures.chosen.as_ref() == Some(&m.uid);
            let color = if chosen { CHOSEN } else { COLOR };
            let color = if now {
                color
            } else {
                color.gamma_multiply(0.5)
            };
            let ends = m.shape.is_none_or(|s| s == SpaceShape::Text);
            line(painter, &points, ends, color, self.is_dashed(&m));
            label(painter, place.rect, &points, color, &text, taken);
        }
        if let Some(begun) = &self.measures.begun
            && let Some(from) = on_screen(&begun.at)
        {
            let to = pointer.filter(|p| place.rect.contains(*p));
            let points: Vec<Pos2> = [from].into_iter().chain(to).collect();
            line(painter, &points[..1], true, CHOSEN, false);
            painter.extend(Shape::dashed_line(
                &points,
                Stroke::new(1.2, CHOSEN),
                4.0,
                4.0,
            ));
        }
    }
}

impl Aim {
    /// The place that the graphics device has found is part of what can be meant.
    fn end(&self, at: Vec3) -> End {
        let from_origin: Vec3 = std::array::from_fn(|i| at[i] - self.ray.origin[i]);
        let found = dot(from_origin, self.ray.direction);
        let sight = Sight {
            at: found,
            from: self.sight.from.min(found),
            to: self.sight.to.max(found),
        };
        let on_ray = |t: f64| -> Vec3 {
            std::array::from_fn(|i| self.ray.origin[i] + t * self.ray.direction[i])
        };
        let certain = !self.projection && sight.is_short(self.side);
        End {
            at,
            reach: match certain {
                true => [at; 2],
                false => [on_ray(sight.from), on_ray(sight.to)],
            },
            projection: self.projection,
        }
    }
}

fn line(painter: &Painter, points: &[Pos2], ends: bool, color: Color32, dashed: bool) {
    let stroke = Stroke::new(1.6, color);
    let shadow = Color32::from_black_alpha(170);
    if dashed {
        painter.extend(Shape::dashed_line(points, stroke, 5.0, 4.0));
    } else if points.len() > 1 {
        painter.line(points.to_vec(), Stroke::new(3.4, shadow));
        painter.line(points.to_vec(), stroke);
    }
    for p in points.iter().filter(|_| ends) {
        painter.circle_filled(*p, 4.2, shadow);
        match dashed {
            true => painter.circle_stroke(*p, 3.0, stroke),
            false => painter.circle_filled(*p, 3.0, color),
        };
    }
}

/// Beside the lowest point, where nothing else is written.
fn label(
    painter: &Painter,
    rect: Rect,
    points: &[Pos2],
    color: Color32,
    text: &[(String, Option<Color32>)],
    taken: &mut Vec<Rect>,
) {
    let inner = rect.shrink(4.0);
    let lowest = points.iter().max_by(|a, b| a.y.total_cmp(&b.y));
    let Some(lowest) = lowest.filter(|_| points.iter().any(|p| inner.contains(*p))) else {
        return;
    };
    const SIZE: f32 = 12.0;
    let row = SIZE + 3.0;
    let widths = text.iter().map(|(t, _)| {
        let galley = painter.layout_no_wrap(t.clone(), theme::font(SIZE), color);
        galley.size().x
    });
    let all = vec2(widths.fold(0.0, f32::max), text.len() as f32 * row);
    let x = (lowest.x + 9.0)
        .min(inner.right() - all.x)
        .max(inner.left());
    let y = (lowest.y + 6.0)
        .min(inner.bottom() - all.y)
        .max(inner.top());
    let behind = Rect::from_min_size(pos2(x, y), all).expand(2.0);
    let there = free(behind, rect, taken);
    painter.rect_filled(there, theme::RADIUS, Color32::from_black_alpha(170));
    for (i, (text, own)) in text.iter().enumerate() {
        let at = there.min + vec2(2.0, 2.0 + i as f32 * row);
        let color = own.unwrap_or(color);
        image_text(painter, at, Align2::LEFT_TOP, text, SIZE, color);
    }
    taken.push(there);
}

// The panel

pub fn panel(ui: &mut Ui, scene: &mut Scene, f: &Frame) {
    heading(ui, "Measure");
    if scene.measures.store.is_none() {
        small(
            ui,
            "Nothing can be kept: these images do not say to which study they belong.",
        );
        return;
    }
    ui.horizontal(|ui| {
        for (tool, name, hint) in [
            (Tool::Length, "Length", "Click both ends (L)"),
            (Tool::Point, "Point", "Click a place to give it a name (X)"),
        ] {
            let on = scene.tool == tool;
            let button = ui.add(Button::selectable(on, name));
            if button.on_hover_text(crate::keys::told(hint)).clicked() {
                match on {
                    true => scene.tool = Tool::Turn,
                    false => scene.measure_with(tool),
                }
            }
        }
        for (back, icon, hint) in [
            (true, Icon::Undo, "Undo the last measurement (Ctrl+Z)"),
            (false, Icon::Redo, "Redo the measurement (Ctrl+Y)"),
        ] {
            let steps = match back {
                true => &scene.measures.undo,
                false => &scene.measures.redo,
            };
            let button =
                ui.add_enabled_ui(!steps.is_empty(), |ui| theme::tool(ui, icon, false, hint));
            if button.inner.clicked() {
                scene.undo_measure(back);
            }
        }
    });
    let to_do = match (scene.tool, &scene.measures.begun) {
        (Tool::Length | Tool::Point, _) if scene.stereo.is_on() => "Switch stereo off to measure.",
        (Tool::Length, None) => "Click the first end. A drag still turns the volume.",
        (Tool::Length, Some(_)) => "Click the second end. The volume can be turned before that.",
        (Tool::Point, _) => "Click a place.",
        _ => "",
    };
    if !to_do.is_empty() {
        small(ui, to_do);
    }
    if let Some(over) = &scene.over {
        let text = format!("Ends lie on {}, never on {} on top.", scene.name, over.name);
        warn(ui, &text);
    }
    if scene.volume.sides_unknown() {
        warn(ui, "The sides of the patient are not known.");
    }
    let all = scene.measured();
    if all.is_empty() {
        small(ui, "No measurements yet.");
    } else {
        list(ui, scene, &all, f);
    }
    if let Some(m) = scene.chosen_measure() {
        ui.separator();
        about(ui, scene, &m, f);
    }
    ui.add_space(6.0);
    small(
        ui,
        "The length in the patient, not on the screen, straight from end to end. An end is where \
         the picture shows something: with another curve or window a click finds another one.",
    );
}

fn warn(ui: &mut Ui, text: &str) {
    let text = RichText::new(text).size(theme::SMALL).color(theme::WARN);
    ui.add(egui::Label::new(text).wrap());
}

/// The places of a measurement that have a button: its ends, or the middle of an outline.
fn places(m: &SpaceMeasure) -> Vec<Vec3> {
    if m.shape.is_none() {
        return m.points.clone();
    }
    let n = m.points.len() as f64;
    vec![std::array::from_fn(|i| {
        m.points.iter().map(|p| p[i]).sum::<f64>() / n
    })]
}

/// To the image of an end, also in the planes of MPR that are open.
fn go(scene: &Scene, m: &SpaceMeasure, end: usize, f: &Frame) {
    if let (Some((_, series)), Some(at)) = (scene.ids, places(m).get(end)) {
        let show = Command::ShowPosition(series, *at);
        f.env.services.ask(Request::To(Feature::Mpr, show));
        f.env.services.ask(Request::ShowPoint(series, *at));
    }
}

fn list(ui: &mut Ui, scene: &mut Scene, all: &[SpaceMeasure], f: &Frame) {
    let mut shown = !scene.measures.hidden;
    if ui.checkbox(&mut shown, "Show in the picture").changed() {
        scene.measures.hidden = !shown;
    }
    if all.len() > DRAWN {
        small(ui, &format!("The picture has the {DRAWN} newest."));
    }
    let mut gone = None;
    let height = theme::ROW;
    ScrollArea::vertical()
        .id_salt("measures3d")
        .max_height(170.0)
        .auto_shrink([false, true])
        .show_rows(ui, height, all.len(), |ui, rows| {
            // The same for all rows, with room for the cross.
            let wide = vec2(ui.available_width() - height - 24.0, height);
            for i in rows {
                let m = &all[i];
                ui.horizontal(|ui| {
                    let on = scene.measures.chosen.as_ref() == Some(&m.uid);
                    let doubt = unsure(m);
                    let color = match (&doubt, scene.is_of_now(m)) {
                        (Some(_), _) => theme::WARN,
                        (None, false) => theme::DIM,
                        _ => theme::TEXT,
                    };
                    let title = RichText::new(scene.title_of(m)).color(color);
                    let row = Button::selectable(on, (title, egui::Atom::grow()));
                    let row = ui.add_sized(wide, row.truncate());
                    let row = row.on_hover_text(doubt.unwrap_or("Shows its images".into()));
                    if row.clicked() {
                        (scene.measures.chosen, scene.measures.end) = (Some(m.uid.clone()), 0);
                        go(scene, m, 0, f);
                    }
                    let hint = format!("Remove measurement {}", i + 1);
                    if theme::tool(ui, theme::Close, false, &hint).clicked() {
                        gone = Some(m.uid.clone());
                    }
                });
            }
        });
    if ui.button("Remove all of them").clicked() {
        scene.remove_measures(|_| true);
    }
    if let Some(uid) = gone {
        scene.remove_measures(|m| m.uid == uid);
    }
}

/// The one that is chosen: its name, what is not certain, and the images it is on.
fn about(ui: &mut Ui, scene: &mut Scene, m: &SpaceMeasure, f: &Frame) {
    ui.horizontal(|ui| {
        ui.label("Name");
        let mut name = m.name.clone();
        let wide = ui.available_width() - 14.0;
        let field = TextEdit::singleline(&mut name).char_limit(NAME);
        let field = ui.add(field.desired_width(wide));
        let label = || WidgetInfo::labeled(Role::TextInput, true, "Name of the measurement");
        field.widget_info(label);
        if field.changed() {
            scene.name_measure(m, name);
        }
    });
    if let (false, Some(phase)) = (scene.is_of_now(m), m.phase) {
        warn(
            ui,
            &format!("Made in phase {}, not in this one.", phase + 1),
        );
    }
    if m.slab > 0.0 {
        warn(ui, &format!("Made in a {:.1} mm slab of MPR.", m.slab));
    }
    let places = places(m);
    let last = places.len() - 1;
    let end = scene.measures.end.min(last);
    if last > 0 {
        ui.horizontal(|ui| {
            for i in 0..=last {
                let button = Button::selectable(i == end, format!("End {}", i + 1));
                if ui.add(button).clicked() {
                    scene.measures.end = i;
                    go(scene, m, i, f);
                }
            }
        });
    }
    let end = scene.measures.end.min(last);
    let at = places[end];
    let on = scene.volume.image_at(at);
    let value = scene.volume.sample(at).map(|s| reading(&s));
    ui.label(scene.image_name(on));
    if let Some(value) = value.filter(|_| last > 0 && m.shape.is_none()) {
        small(ui, &value);
    }
    small(ui, &crate::mpr::position(at));
    if let Some(sight) = &m.sight {
        let far = depth(&sight.reach[end]);
        if far > 0.0 {
            let near = sight.reach[end].map(|p| scene.image_name(scene.volume.image_at(p)));
            let far = crate::length::short(far);
            let mut text = match sight.projection {
                true => format!(
                    "A projection does not show depth: what looks the same lies up to {far} apart in \
                     the line of sight"
                ),
                false => format!(
                    "What is seen here is transparent, and reaches over {far} in the line of \
                     sight"
                ),
            };
            if near[0] != near[1] {
                text += &format!(", from {} to {}", near[0], near[1]);
            }
            warn(ui, &format!("{text}."));
        }
    }
    if let Some([low, high]) = range(m) {
        warn(
            ui,
            &format!(
                "The length is between {} and {}.",
                crate::length::short(low),
                crate::length::short(high)
            ),
        );
    }
    if let Some(on) = on {
        image(ui, scene, on);
    }
    if let Some((_, series)) = scene.ids
        && ui.button("Open MPR there").clicked()
    {
        let planes = Planes {
            at: Some(at),
            ..Planes::of(series)
        };
        let open = Command::OpenPlanes(planes);
        f.env.services.ask(Request::To(Feature::Mpr, open));
    }
}

/// The slice as it was acquired, with a ring around the place.
fn image(ui: &mut Ui, scene: &mut Scene, on: OnImage) {
    let first = scene.volume.grid().first_slice();
    let [columns, rows, _] = scene.dims();
    let mm = [
        f64::from(columns) * first.col_spacing,
        f64::from(rows) * first.row_spacing,
    ]
    .map(|v| v as f32);
    let wide = ui.available_width();
    let scale = (wide / mm[0]).min(wide / mm[1]);
    let size = vec2(mm[0], mm[1]) * scale;
    let (area, response) = ui.allocate_exact_size(vec2(wide, size.y), Sense::hover());
    let name = scene.image_name(Some(on));
    response.widget_info(|| {
        let text = format!("{name}, with a ring around the end");
        WidgetInfo::labeled(Role::Image, true, text)
    });
    let rect = Rect::from_center_size(area.center(), size);
    let texture = texture(ui, scene, on.slice);
    let whole = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
    let painter = ui.painter_at(area);
    painter.image(texture, rect, whole, Color32::WHITE);
    let part = vec2(
        (on.pixel[0] as f32 + 0.5) / columns as f32,
        (on.pixel[1] as f32 + 0.5) / rows as f32,
    );
    let middle = rect.min + part * size;
    for (width, color) in [(3.5, Color32::from_black_alpha(200)), (1.4, CHOSEN)] {
        painter.circle_stroke(middle, 7.0, Stroke::new(width, color));
    }
}

fn texture(ui: &Ui, scene: &mut Scene, slice: u32) -> egui::TextureId {
    let window = scene.look.window;
    let inverted = scene.look.invert ^ scene.volume.inverted();
    if let Some(image) = &scene.measures.image
        && (image.slice, image.window, image.inverted) == (slice, window, inverted)
    {
        return image.texture.id();
    }
    let volume = scene.volume.volume();
    let [columns, rows, _] = volume.dims.map(|n| n as usize);
    let step = columns.max(rows).div_ceil(IMAGE);
    let start = slice as usize * columns * rows;
    let low = window.center - window.width / 2.0;
    let grey = |v: f32| {
        let part = ((f64::from(v) - low) / window.width.max(1e-6)).clamp(0.0, 1.0);
        let part = if inverted { 1.0 - part } else { part };
        Color32::from_gray((part * 255.0).round() as u8)
    };
    let size = [columns.div_ceil(step), rows.div_ceil(step)];
    let voxels = &volume.voxels;
    let pixel = |i: usize| {
        let (c, r) = (i % size[0] * step, i / size[0] * step);
        grey(voxels[start + r * columns + c])
    };
    let pixels = (0..size[0] * size[1]).map(pixel).collect();
    let image = ColorImage::new(size, pixels);
    let texture = match scene.measures.image.take() {
        Some(mut old) => {
            old.texture.set(image, TextureOptions::LINEAR);
            old.texture
        }
        None => ui
            .ctx()
            .load_texture("measured image", image, TextureOptions::LINEAR),
    };
    let id = texture.id();
    scene.measures.image = Some(Image {
        slice,
        window,
        inverted,
        texture,
    });
    id
}
