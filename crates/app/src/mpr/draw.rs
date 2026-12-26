//! One view: the picture, the lines and text on it, and the mouse. All geometry comes from
//! `viewer-mpr` in pixels of the view.

use super::gpu::Gfx;
use super::look::{CLUTS, opacity_text, reading};
use super::scene::{Grab, Scene, Show, name, position};
use crate::theme;
use crate::theme::font;
use crate::toolbar::floating::settle;
use crate::viewer::whole_lines;
use eframe::egui::{
    self, Align2, Color32, CursorIcon, Modifiers, Painter, PointerButton, Pos2, Rect, Response,
    Role, Sense, Shape, Stroke, StrokeKind, Ui, WidgetInfo, pos2, vec2,
};
use eframe::egui_wgpu;
use std::sync::Arc;
use viewer_engine::person_name;
use viewer_engine::{EdgeLabels, Line, ViewTransform, scale_bar};
use viewer_library::StudyRow;
use viewer_mpr::{Command, SlabMode, View, ViewOutput};
use viewer_types::Vec3;

/// As in the 2D viewer: points of a trackpad that count as one step of a wheel.
pub const POINTS_PER_SLICE: f32 = 12.0;
/// How near the pointer has to be, in points.
const NEAR_CROSSHAIR: f32 = 12.0;
const NEAR_LINE: f32 = 6.0;
/// So far from the crosshair the lines end, so that a small finding there is not covered. A drag
/// that begins inside moves the crosshair.
const OPEN: f32 = NEAR_CROSSHAIR;
/// Of the frame of the active view, as far as it is inside, and of the coloured corner.
const FRAME: f32 = 1.5;
const TAG: f32 = 10.0;
/// With less free height the ruler below would be in the middle of the picture.
const LOW: f32 = 150.0;
/// Between the text in the corners and the edge, so that the frame does not cover it.
pub const MARGIN: f32 = 8.0;
/// Between a ruler and any text or control.
const CLEAR: f32 = 5.0;
/// The scales, as far from the left and from the lower edge as in Horos.
const SCALE_AT: [f32; 2] = [32.0, 24.0];
pub const SCALE: Color32 = Color32::from_rgb(0, 255, 0);

/// Each plane has its colour, for its frame and corner, and for its line in the other views.
/// These are the ones that Horos starts with: orange, purple and blue.
pub fn colour(view: View) -> Color32 {
    let [r, g, b] = match view {
        View::Axial => [255, 171, 0],
        View::Coronal => [153, 0, 255],
        View::Sagittal => [0, 128, 255],
    };
    Color32::from_rgba_unmultiplied(r, g, b, 204)
}

/// What the mouse does on a view, away from the lines. Keys that are held and the other
/// buttons choose the same for one drag.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Drag {
    #[default]
    Levels,
    Move,
    Zoom,
    Next,
    Turn,
}

impl Drag {
    /// As in the 2D viewer: Ctrl moves, Shift zooms, Alt changes the window.
    pub fn held(modifiers: Modifiers) -> Option<Self> {
        match () {
            _ if modifiers.command || modifiers.ctrl => Some(Self::Move),
            _ if modifiers.shift => Some(Self::Zoom),
            _ if modifiers.alt => Some(Self::Levels),
            _ => None,
        }
    }

    /// The other buttons: right zooms, the middle one moves.
    pub fn of_button(response: &Response) -> Option<Self> {
        match () {
            _ if response.drag_started_by(PointerButton::Primary) => None,
            _ if response.drag_started_by(PointerButton::Middle) => Some(Self::Move),
            _ => Some(Self::Zoom),
        }
    }

    fn grab(self, pixel: [f64; 2]) -> Grab {
        match self {
            Self::Levels => Grab::Window,
            Self::Move => Grab::Pan,
            Self::Zoom => Grab::Zoom(pixel),
            Self::Next => Grab::Next,
            Self::Turn => Grab::Turn(None),
        }
    }
}

pub struct Input<'a> {
    pub gfx: Option<&'a Arc<Gfx>>,
    /// Text in the corners, and who the patient is.
    pub text: bool,
    pub patient: Option<&'a [String; 3]>,
    /// Places of what floats above the images.
    pub taken: Vec<Rect>,
    /// The place under the pointer is shown in the other views.
    pub mouse_position: bool,
    /// There are several views, so the active one has a frame.
    pub framed: bool,
}

/// Pixels of a view and points of the window.
#[derive(Clone, Copy)]
pub struct Place {
    pub rect: Rect,
    pub scale: f32,
}

impl Place {
    /// Pixel centres are whole numbers.
    pub fn point(&self, pixel: [f64; 2]) -> Pos2 {
        self.rect.min + vec2(pixel[0] as f32 + 0.5, pixel[1] as f32 + 0.5) / self.scale
    }

    pub fn pixel(&self, point: Pos2) -> [f64; 2] {
        let d = (point - self.rect.min) * self.scale;
        [d.x - 0.5, d.y - 0.5].map(f64::from)
    }
}

/// Text that stays readable on any image.
pub fn image_text(
    painter: &Painter,
    at: Pos2,
    align: Align2,
    text: &str,
    size: f32,
    color: Color32,
) {
    let galley = painter.layout_no_wrap(text.to_owned(), font(size), color);
    let rect = align.anchor_size(at, galley.size());
    let px = 1.0 / painter.pixels_per_point();
    let shadow = Color32::from_black_alpha(230);
    for (x, y) in [(1.0, 1.0), (-1.0, 1.0), (1.0, -1.0), (-1.0, -1.0)] {
        painter.galley_with_override_text_color(rect.min + vec2(x, y) * px, galley.clone(), shadow);
    }
    painter.galley(rect.min, galley, color);
}

/// The mouse of all views, before the pictures are made, so that they answer in this frame.
pub fn mouse(ui: &Ui, scene: &mut Scene, view: View, rect: Rect) -> Response {
    let place = Place {
        rect,
        scale: ui.pixels_per_point(),
    };
    let response = ui.interact(
        rect,
        ui.scope_id().with(("view", view as usize)),
        Sense::click_and_drag(),
    );
    if response.is_pointer_button_down_on() || response.clicked() {
        scene.active = view;
    }
    if response.drag_started() {
        let from = ui.input(|i| i.pointer.press_origin());
        let at = from.unwrap_or(rect.center());
        let pixel = place.pixel(at);
        let grab = if let Some(drag) = Drag::of_button(&response) {
            drag.grab(pixel)
        } else if ui.input(|i| i.modifiers.is_none())
            && scene.measures.begun.is_none()
            && scene.take_end(view, place, at)
        {
            Grab::End
        } else if ui.input(|i| i.modifiers.is_none()) && scene.measures.tool().is_some() {
            scene.begin_measure(view, place, at);
            Grab::Measure
        } else {
            let keys = ui.input(|i| i.modifiers);
            let anywhere = keys.command && keys.shift;
            let held = Drag::held(keys);
            let near = grab_at(
                &scene.planes.output(view),
                place,
                at,
                scene.axis[view as usize],
            );
            match near {
                _ if anywhere => Grab::Crosshair,
                // With Alt only one line turns.
                Some(grab) if held.is_none() || keys.alt => grab,
                _ => held.unwrap_or(scene.tool).grab(pixel),
            }
        };
        scene.planes.begin_drag();
        scene.grab = Some((view, grab));
    }
    if let Some((grabbed, grab)) = scene.grab
        && grabbed == view
    {
        drag(ui, scene, view, grab, place, &response);
        let pointer = response.interact_pointer_pos();
        let stopped = response.drag_stopped() || !response.is_pointer_button_down_on();
        match grab {
            Grab::End => scene.drag_end(view, place, pointer, stopped),
            Grab::Measure if stopped => scene.go_on_measure(view, place),
            _ => {}
        }
        if stopped {
            scene.planes.end_drag();
            scene.grab = None;
        }
    }
    let measuring = scene.measures.tool().is_some();
    if response.double_clicked() && !measuring {
        scene.enlarged = match scene.enlarged {
            Some(_) => None,
            None => Some(view),
        };
    } else if response.clicked()
        && ui.input(|i| i.modifiers.shift)
        && let Some(at) = response.interact_pointer_pos()
    {
        let pixel = place.pixel(at);
        scene.apply(Command::MoveInView { view, pixel });
    } else if response.clicked()
        && let Some(at) = response.interact_pointer_pos()
    {
        if measuring {
            scene.begin_measure(view, place, at);
            scene.go_on_measure(view, place);
        } else {
            scene.choose_measure(view, place, at);
        }
    }
    let Some(pointer) = response.hover_pos() else {
        return response;
    };
    let pixel = place.pixel(pointer);
    let plane = scene.planes.output(view).plane;
    scene.pointer = Some((view, plane.pixel_to_patient(pixel[0], pixel[1])));
    if scene.grab.is_none() {
        scene.aim(view, place, pointer, false);
    }
    let zoom = ui.input(|i| i.zoom_delta());
    if zoom != 1.0 {
        scene.apply(Command::Zoom {
            view,
            factor: zoom.into(),
            anchor: pixel,
        });
    }
    wheel(ui, scene, view);
    if scene.grab.is_none() {
        let shown = scene.axis[view as usize];
        if scene.is_on_end(view, place, pointer) {
            ui.ctx().set_cursor_icon(CursorIcon::Move);
            return response;
        }
        if measuring {
            ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
            return response;
        }
        let icon = match grab_at(&scene.planes.output(view), place, pointer, shown) {
            Some(Grab::Crosshair) => CursorIcon::Move,
            Some(Grab::Line(..)) => CursorIcon::Grab,
            _ => return response,
        };
        ui.ctx().set_cursor_icon(icon);
    }
    response
}

/// How much larger a drag makes things: up is larger, as in the 3D window.
pub fn zoomed_by(by: egui::Vec2) -> f64 {
    (-f64::from(by.y) * 0.01).exp()
}

pub fn wheel(ui: &Ui, scene: &mut Scene, view: View) {
    // Raw events, because one notch of a mouse wheel must move exactly one slice.
    ui.input(|i| {
        for event in &i.events {
            if let egui::Event::MouseWheel {
                unit,
                delta,
                modifiers,
                ..
            } = event
                && !modifiers.command
                && !modifiers.ctrl
            {
                scene.wheel -= match unit {
                    egui::MouseWheelUnit::Point => delta.y / POINTS_PER_SLICE,
                    egui::MouseWheelUnit::Line => delta.y,
                    egui::MouseWheelUnit::Page => delta.y * 10.0,
                };
            }
        }
    });
    scroll(scene, view);
}

/// The whole steps of what was turned or dragged.
fn scroll(scene: &mut Scene, view: View) {
    let whole = scene.wheel.trunc();
    if whole != 0.0 {
        scene.wheel -= whole;
        let steps = whole.into();
        scene.apply(Command::Scroll { view, steps });
    }
}

/// The line or the crosshair that a drag from here takes, if they are `shown`.
fn grab_at(out: &ViewOutput, place: Place, at: Pos2, shown: bool) -> Option<Grab> {
    let cross = place.point(out.crosshair);
    if !shown {
        return None;
    }
    if cross.distance(at) <= NEAR_CROSSHAIR {
        return Some(Grab::Crosshair);
    }
    let near = out.lines.iter().filter_map(|l| {
        let line = l.center?;
        let d = distance(at, place.point(line.from), place.point(line.to));
        (d <= NEAR_LINE).then_some((d, l.view))
    });
    let nearest = near.min_by(|a, b| a.0.total_cmp(&b.0));
    nearest.map(|(_, other)| Grab::Line(other, angle(cross, at)))
}

/// From a point to a piece of a line.
pub fn distance(at: Pos2, a: Pos2, b: Pos2) -> f32 {
    let line = b - a;
    let part = (at - a).dot(line) / line.length_sq().max(1e-6);
    at.distance(a + line * part.clamp(0.0, 1.0))
}

fn angle(center: Pos2, at: Pos2) -> f64 {
    f64::from((at - center).angle())
}

fn drag(ui: &Ui, scene: &mut Scene, view: View, grab: Grab, place: Place, response: &Response) {
    let by = response.drag_delta();
    if by == egui::Vec2::ZERO {
        return;
    }
    let Some(pointer) = response.interact_pointer_pos() else {
        return;
    };
    match grab {
        Grab::Crosshair => {
            let pixel = place.pixel(pointer);
            scene.apply(Command::MoveInView { view, pixel });
        }
        Grab::Line(other, last) => {
            let out = scene.planes.output(view);
            let now = angle(place.point(out.crosshair), pointer);
            // The short way round.
            let turn = (now - last + std::f64::consts::PI).rem_euclid(std::f64::consts::TAU)
                - std::f64::consts::PI;
            let one = scene.turn_one || ui.input(|i| i.modifiers.alt);
            scene.apply(Command::RotateLines {
                view,
                radians: turn,
                only: one.then_some(other),
            });
            scene.grab = Some((view, Grab::Line(other, now)));
            ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
        }
        Grab::Window => {
            let layer = scene.windowed();
            layer.look.drag(by.x.into(), by.y.into());
        }
        Grab::Pan => {
            let by = [by.x, by.y].map(|v| f64::from(v * place.scale));
            scene.apply(Command::Pan { view, by });
            ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
        }
        Grab::Zoom(anchor) => {
            let factor = zoomed_by(by);
            scene.apply(Command::Zoom {
                view,
                factor,
                anchor,
            });
        }
        Grab::Turn(last) => {
            let middle = place.point(scene.planes.get().middle(view));
            let now = angle(middle, pointer);
            let last = last.unwrap_or_else(|| angle(middle, pointer - by));
            // The short way round.
            let radians = (now - last + std::f64::consts::PI).rem_euclid(std::f64::consts::TAU)
                - std::f64::consts::PI;
            scene.apply(Command::Turn { view, radians });
            scene.grab = Some((view, Grab::Turn(Some(now))));
            ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
        }
        Grab::Next => {
            scene.wheel += by.y / POINTS_PER_SLICE;
            scroll(scene, view);
        }
        Grab::Measure => scene.aim(view, place, pointer, true),
        // Also when the pointer stands still, see there.
        Grab::End => {}
    }
}

/// The name of a patient, the ID, and the birth date with the sex, for every image.
pub fn who(row: &StudyRow) -> [String; 3] {
    let name = person_name(&row.patient_name);
    let name = if name.is_empty() {
        "No name".into()
    } else {
        name
    };
    let born = [
        crate::look::day(&row.patient_birth_date),
        row.patient_sex.trim().to_owned(),
    ];
    let born: Vec<String> = born.into_iter().filter(|p| !p.is_empty()).collect();
    [name, row.patient_id.trim().to_owned(), born.join(", ")]
}

/// This in lines as wide as half of `room`. Nothing of it is cut.
pub fn who_lines(painter: &Painter, who: &[String; 3], size: f32, room: Rect) -> Vec<String> {
    let [name, id, born] = who;
    let whole = |text: &str| whole_lines(painter, text, size, half(room));
    let mut lines = whole(name);
    let both = [id.as_str(), born].map(|t| (!t.is_empty()).then_some(t));
    let both: Vec<&str> = both.into_iter().flatten().collect();
    let one = both.join(", ");
    let line = whole(&one);
    if line.len() < 2 {
        lines.extend(line);
    } else {
        lines.extend(both.into_iter().flat_map(whole));
    }
    lines
}

/// Lines of text in a corner, which go out of the way of what is there already, together.
pub fn write(
    painter: &Painter,
    rect: Rect,
    lines: &[(String, Color32)],
    align: Align2,
    size: f32,
    taken: &mut Vec<Rect>,
) -> Rect {
    write_on(painter, rect, lines, (align, size), taken, false)
}

/// As [`write`], on a dark `ground` where lines would go through the text.
pub fn write_on(
    painter: &Painter,
    rect: Rect,
    lines: &[(String, Color32)],
    (align, size): (Align2, f32),
    taken: &mut Vec<Rect>,
    ground: bool,
) -> Rect {
    if lines.is_empty() {
        return Rect::NOTHING;
    }
    let step = size + 3.0;
    let widths = lines.iter().map(|(line, _)| {
        let galley = painter.layout_no_wrap(line.clone(), font(size), theme::ANNOTATION);
        galley.size().x
    });
    let whole = vec2(widths.fold(0.0, f32::max), step * lines.len() as f32);
    let corner = align.pos_in_rect(&rect.shrink(MARGIN));
    let place = align.anchor_size(corner, whole);
    let place = settle(place, rect, align.y() == egui::Align::Max, taken);
    if ground {
        let dark = Color32::from_black_alpha(170);
        painter.rect_filled(place.expand2(vec2(3.0, 1.0)), theme::RADIUS, dark);
    }
    let align = Align2([align.x(), egui::Align::Min]);
    let mut at = align.pos_in_rect(&place);
    for (line, color) in lines {
        image_text(painter, at, align, line, size, *color);
        at.y += step;
    }
    taken.push(place);
    place
}

/// Draws the picture and everything on it. Gives the place of the name of the plane.
pub fn view(
    ui: &Ui,
    scene: &Scene,
    out: &ViewOutput,
    rect: Rect,
    response: &Response,
    input: &Input,
) -> Rect {
    let place = Place {
        rect,
        scale: ui.pixels_per_point(),
    };
    let title = name(out.view, scene.planes.get().normal(out.view));
    let marks = scene.marks(out.view);
    response.widget_info(|| {
        let mut text = format!("{title}. {}", slab_text(scene, out.view));
        for mark in &marks {
            text += &format!(". {mark}");
        }
        text += &scene.spoken(out.view);
        WidgetInfo::labeled(Role::Image, true, text)
    });
    let picture = &scene.pictures[out.view as usize];
    let painter = ui.painter_at(rect);
    let paint = input.gfx.zip(scene.looks());
    let paint = paint.and_then(|(gfx, looks)| picture.paint(gfx, rect, looks));
    let error = picture.error();
    if paint.is_none() || error.is_some() {
        painter.rect_filled(rect, 0.0, theme::IMAGE);
    }
    let has_picture = paint.is_some() && error.is_none();
    if let Some(paint) = paint {
        painter.add(egui_wgpu::Callback::new_paint_callback(rect, paint));
    }
    if let Some(error) = error {
        let title = "This plane cannot be shown";
        theme::notice(ui, rect, title, &error.to_string(), theme::ERROR);
    }
    if scene.bare {
        return Rect::NOTHING;
    }
    // Lines without a picture would point to nothing. Without a GPU, in tests, they stay.
    let behind = painter.add(Shape::Noop);
    let with_lines = (has_picture || input.gfx.is_none()) && scene.axis[out.view as usize];
    if with_lines && input.mouse_position && scene.grab.is_none() {
        pointer(&painter, scene, out, place);
    }
    if input.framed && scene.active == out.view {
        let line = Stroke::new(FRAME, colour(out.view));
        painter.rect_stroke(rect, 0.0, line, StrokeKind::Inside);
    }
    let mut taken = input.taken.clone();
    taken.retain(|t| t.intersects(rect));
    let who = input.patient.filter(|_| input.text);
    // What the lines leave free.
    let mut texts = Vec::new();
    if let Some(who) = who {
        texts.push(right_corner(&painter, scene, who, rect, &mut taken));
    }
    let labels = out.labels.clone().doubted(scene.sides_unknown());
    letters(&painter, &labels, rect, &mut taken);
    let tag = left_corner(
        &painter, scene, out, place, response, &title, input, &mut taken,
    );
    // It is written last.
    texts.extend(taken.last());
    if input.text {
        if who.is_none() {
            texts.push(write(
                &painter,
                rect,
                &series(&painter, scene, text_size(rect), rect),
                Align2::RIGHT_TOP,
                text_size(rect),
                &mut taken,
            ));
        }
        texts.push(low_corner(&painter, scene, out, rect, &mut taken));
        scales(&painter, out, place, &mut taken);
    }
    banner(&painter, rect, &marks, &mut taken);
    if has_picture || input.gfx.is_none() {
        // Names that somebody has typed can be those of persons.
        let names = input.patient.is_some();
        scene.paint_measures(&painter, out, place, names, &mut taken);
    }
    if with_lines {
        painter.set(behind, lines(out, place, &texts));
    }
    tag
}

/// Where the other planes are: one line for each, and thinner ones for the faces of a slab.
/// They are interrupted at the texts, and open round the crosshair.
fn lines(out: &ViewOutput, place: Place, texts: &[Rect]) -> Shape {
    let mut all = Vec::new();
    let cross = place.point(out.crosshair);
    let mut add = |line: &Line, stroke: Stroke| {
        let ends = [place.point(line.from), place.point(line.to)];
        let parts = outside(ends, cross, OPEN).into_iter();
        let parts = parts.flat_map(|ends| beside(ends, texts));
        all.extend(parts.map(|ends| Shape::line_segment(ends, stroke)));
    };
    for line in &out.lines {
        let color = colour(line.view);
        for edge in line.slab_edges.iter().flatten() {
            add(edge, Stroke::new(1.0, color));
        }
        if let Some(center) = &line.center {
            add(center, Stroke::new(2.0, color));
        }
    }
    Shape::Vec(all)
}

/// The parts of a line that are farther than `open` from a place.
fn outside([from, to]: [Pos2; 2], place: Pos2, open: f32) -> Vec<[Pos2; 2]> {
    let way = to - from;
    let length = way.length();
    if length < 1e-3 {
        return Vec::new();
    }
    let along = way / length;
    let nearest = (place - from).dot(along);
    let away = place.distance(from + along * nearest);
    if away >= open {
        return vec![[from, to]];
    }
    let half = (open * open - away * away).sqrt();
    let (enters, leaves) = (nearest - half, nearest + half);
    if leaves <= 0.0 || enters >= length {
        return vec![[from, to]];
    }
    let mut parts = Vec::new();
    if enters > 0.0 {
        parts.push([from, from + along * enters]);
    }
    if leaves < length {
        parts.push([from + along * leaves, to]);
    }
    parts
}

/// The parts of a line that are in none of these places.
fn beside([from, to]: [Pos2; 2], places: &[Rect]) -> Vec<[Pos2; 2]> {
    let way = to - from;
    // From where to where it is inside, as parts of its length.
    let inside = |r: &Rect| {
        let r = r.expand(2.0);
        let (mut enters, mut leaves) = (0.0_f32, 1.0_f32);
        for (start, step, low, high) in [
            (from.x, way.x, r.left(), r.right()),
            (from.y, way.y, r.top(), r.bottom()),
        ] {
            if step.abs() < 1e-6 {
                if start < low || start > high {
                    return None;
                }
                continue;
            }
            let (a, b) = ((low - start) / step, (high - start) / step);
            enters = enters.max(a.min(b));
            leaves = leaves.min(a.max(b));
        }
        (enters < leaves).then_some((enters, leaves))
    };
    let mut gaps: Vec<_> = places.iter().filter_map(inside).collect();
    gaps.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut parts = Vec::new();
    let mut start = 0.0;
    for (enters, leaves) in gaps {
        if enters > start {
            parts.push([from + way * start, from + way * enters]);
        }
        start = leaves.max(start);
    }
    if start < 1.0 {
        parts.push([from + way * start, to]);
    }
    parts
}

/// The place under the pointer: a dot in the other views, and in its own one what the other
/// planes see of it, on their lines.
fn pointer(painter: &Painter, scene: &Scene, out: &ViewOutput, place: Place) {
    let Some((view, at)) = scene.pointer else {
        return;
    };
    let dot = |point: Vec3, of: View| {
        let (c, r, _) = out.plane.patient_to_pixel(point);
        painter.circle_filled(place.point([c, r]), 5.0, colour(of));
    };
    if view != out.view {
        dot(at, out.view);
        return;
    }
    for line in &out.lines {
        let plane = scene.planes.output(line.view).plane;
        let (c, r, _) = plane.patient_to_pixel(at);
        dot(plane.pixel_to_patient(c, r), line.view);
    }
}

/// The rulers at the left and below, as in the 2D viewer of Horos.
fn scales(painter: &Painter, out: &ViewOutput, place: Place, taken: &mut Vec<Rect>) {
    // Points for a millimetre.
    let [across, down] =
        [out.plane.col_spacing, out.plane.row_spacing].map(|mm| 1.0 / mm / f64::from(place.scale));
    rulers(painter, place.rect, [Some(across), Some(down)], "", taken);
}

/// A ruler, and the length of all of it.
#[derive(Clone, Debug, PartialEq)]
pub struct Ruler {
    pub ends: [Pos2; 2],
    pub label: String,
}

/// Ten centimetres, or less when that does not fit. One length for both directions, across and
/// down, each with its points for a millimetre. `None` is a direction without a scale.
/// `share` makes them shorter, where texts leave less room.
fn rulers_of(rect: Rect, per_mm: [Option<f64>; 2], share: f64) -> [Option<Ruler>; 2] {
    // Beside the lower one is its label, above and below the left one are the corners.
    let room = [rect.width() - 90.0, rect.height() - 116.0].map(f64::from);
    // In a very low view only the lower one has a place.
    let per_mm = [per_mm[0], per_mm[1].filter(|_| room[1] >= 30.0)];
    let fits = |i: usize| per_mm[i].map(|points| (room[i] * share).max(20.0) / points);
    let most = [fits(0), fits(1)]
        .into_iter()
        .flatten()
        .fold(100.0, f64::min);
    let view = ViewTransform {
        center: [0.0; 2],
        zoom: 1.0,
        rotation: 0.0,
        flip_h: false,
        flip_v: false,
        pixel_aspect: 1.0,
    };
    // With a pixel for each millimetre.
    let Some(bar) = scale_bar([1.0; 2], &view, most) else {
        return [None, None];
    };
    let at = [
        pos2(rect.center().x, rect.bottom() - SCALE_AT[1]),
        pos2(rect.left() + SCALE_AT[0], rect.center().y),
    ];
    std::array::from_fn(|i| {
        let half = (bar.mm * per_mm[i]? / 2.0) as f32;
        let half = if i == 0 {
            vec2(half, 0.0)
        } else {
            vec2(0.0, half)
        };
        Some(Ruler {
            ends: [at[i] - half, at[i] + half],
            label: crate::length::bar(&bar),
        })
    })
}

/// Draws them with eleven marks each, `what` after the length.
pub fn rulers(
    painter: &Painter,
    rect: Rect,
    per_mm: [Option<f64>; 2],
    what: &str,
    taken: &mut Vec<Rect>,
) {
    let line = Stroke::new(1.0, SCALE);
    // What is free between the letters above and below.
    let middle = rect.center();
    let over = taken.iter().filter(|t| t.x_range().contains(middle.x));
    let (mut top, mut bottom) = (rect.top(), rect.bottom());
    for t in over {
        if t.center().y < middle.y {
            top = top.max(t.bottom());
        } else {
            bottom = bottom.min(t.top());
        }
    }
    // Shorter ones rather than one through a text, or one far away from the edge.
    let tries = [1.0, 0.6, 0.35].map(|share| {
        let mut found = rulers_of(rect, per_mm, share);
        if bottom - top < LOW && found[1].is_some() {
            // One of them says it, and both would be in the middle of the picture.
            found[0] = None;
        }
        place_rulers(painter, rect, found, what, taken)
    });
    let away = |placed: &Vec<Placed>| {
        let covered = placed.iter().filter(|r| !r.free).count();
        let moved = placed.iter().map(|r| r.moved).fold(0.0, f32::max);
        (covered, (moved / 12.0) as u32)
    };
    // The first one of equals, which is the longest.
    let mut placed = tries.into_iter().min_by_key(away).unwrap_or_default();
    if placed.iter().any(|r| r.free) {
        placed.retain(|r| r.free);
    }
    for Placed {
        ends,
        text,
        beside,
        marks,
        there,
        ..
    } in placed
    {
        taken.push(there);
        painter.line_segment(ends, line);
        for mark in 0..=10_u8 {
            let at = ends[0] + (ends[1] - ends[0]) * (f32::from(mark) / 10.0);
            let length = if mark % 5 == 0 { 1.0 } else { 0.5 };
            painter.line_segment([at, at + marks * length], line);
        }
        let at = ends[1] + beside;
        image_text(painter, at, Align2::LEFT_BOTTOM, &text, 10.5, SCALE);
    }
}

/// A ruler with its place.
struct Placed {
    ends: [Pos2; 2],
    text: String,
    /// Where the text is, from the second end.
    beside: egui::Vec2,
    marks: egui::Vec2,
    /// All of it, with the text.
    there: Rect,
    /// It meets no text and no control.
    free: bool,
    /// How far it is from its usual place.
    moved: f32,
}

fn place_rulers(
    painter: &Painter,
    rect: Rect,
    found: [Option<Ruler>; 2],
    what: &str,
    taken: &[Rect],
) -> Vec<Placed> {
    // Not as close to a text as if it belonged to it.
    let mut taken: Vec<Rect> = taken.iter().map(|t| t.expand(CLEAR)).collect();
    let mut placed = Vec::new();
    for (i, ruler) in found.into_iter().enumerate() {
        let Some(Ruler { ends, label }) = ruler else {
            continue;
        };
        let text = format!("{label} {what}");
        let text = text.trim();
        let beside = if i == 0 {
            vec2(3.0, -1.0)
        } else {
            vec2(13.0, 0.0)
        };
        let words = painter.layout_no_wrap(text.to_owned(), font(10.5), SCALE);
        let words = Align2::LEFT_BOTTOM.anchor_size(ends[1] + beside, words.size());
        let marks = if i == 0 {
            vec2(0.0, -10.0)
        } else {
            vec2(10.0, 0.0)
        };
        let whole = Rect::from_two_pos(ends[0], ends[1] + marks).union(words);
        let mut there = settle(whole, rect, true, &taken);
        if i == 1 && there.left() != whole.left() {
            // Not in the middle either, but at the other edge.
            let other = whole.translate(vec2(rect.right() - MARGIN - whole.right(), 0.0));
            let other = settle(other, rect, true, &taken);
            if other.right() == rect.right() - MARGIN {
                there = other;
            }
        }
        let meets = |t: &Rect| t.shrink(0.5).intersects(there);
        let free = rect.contains_rect(there) && !taken.iter().any(meets);
        taken.push(there);
        let by = there.min - whole.min;
        placed.push(Placed {
            ends: ends.map(|end| end + by),
            text: text.to_owned(),
            beside,
            marks,
            there,
            free,
            moved: by.length(),
        });
    }
    placed
}

/// How wide a text in a corner is at most, so that the other corner has room.
fn half(rect: Rect) -> f32 {
    (rect.width() / 2.0 - 20.0).max(40.0)
}

/// A description that leaves room for the other corner.
fn shortened(painter: &Painter, name: &str, size: f32, rect: Rect) -> String {
    cut(painter, name, size, half(rect))
}

/// All of it when it is not wider than `room`, else its beginning with a sign that it is cut.
pub fn cut(painter: &Painter, name: &str, size: f32, room: f32) -> String {
    let fits = |text: &str| {
        let galley = painter.layout_no_wrap(text.to_owned(), font(size), theme::ANNOTATION);
        galley.size().x <= room
    };
    if fits(name) {
        return name.to_owned();
    }
    let mut short = name.to_owned();
    while short.pop().is_some() {
        let text = format!("{}…", short.trim_end());
        if fits(&text) {
            return text;
        }
    }
    "…".to_owned()
}

/// Patient directions at the edges, which every view always has.
pub fn letters(painter: &Painter, labels: &EdgeLabels, rect: Rect, taken: &mut Vec<Rect>) {
    let inner = rect.shrink(6.0);
    let size = if rect.width() < 260.0 { 13.0 } else { 15.0 };
    for (text, align) in [
        (&labels.left, Align2::LEFT_CENTER),
        (&labels.right, Align2::RIGHT_CENTER),
        (&labels.top, Align2::CENTER_TOP),
        (&labels.bottom, Align2::CENTER_BOTTOM),
    ] {
        let at = align.pos_in_rect(&inner);
        // The lines end there when the crosshair is in the middle, and must not cross them.
        let galley = painter.layout_no_wrap(text.clone(), font(size), theme::ANNOTATION);
        let behind = align.anchor_size(at, galley.size()).expand2(vec2(3.0, 0.0));
        let there = settle(behind, rect, align != Align2::CENTER_TOP, taken);
        let at = at + (there.min - behind.min);
        painter.rect_filled(there, theme::RADIUS, Color32::from_black_alpha(200));
        image_text(painter, at, align, text, size, theme::ANNOTATION);
        taken.push(there);
    }
}

pub fn mode_name(mode: SlabMode) -> &'static str {
    match mode {
        SlabMode::Mean => "Mean",
        SlabMode::Max => "MIP",
        SlabMode::Min => "minIP",
    }
}

/// Texts on a view that a click changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Said {
    Levels,
    Slab,
}

impl Said {
    fn id(self, view: View) -> egui::Id {
        egui::Id::unique(("text on a view", self, view))
    }

    fn put(self, painter: &Painter, view: View, place: Rect) {
        let id = self.id(view);
        painter.ctx().data_mut(|d| d.insert_temp(id, Some(place)));
    }

    /// Where it was written just now.
    fn take(self, ui: &Ui, view: View) -> Option<Rect> {
        ui.data_mut(|d| d.remove_temp::<Option<Rect>>(self.id(view)))
            .flatten()
    }
}

/// The choice whose text on this view was clicked.
pub fn clicked_text(ui: &Ui, view: View) -> Option<Said> {
    let mut clicked = None;
    for said in [Said::Levels, Said::Slab] {
        let Some(place) = said.take(ui, view) else {
            continue;
        };
        let sense = egui::Sense::click();
        let text = ui.interact(place, ui.scope_id().with((said, view)), sense);
        let what = match said {
            Said::Levels => "Window and colours of the",
            Said::Slab => "Thickness of the",
        };
        let hint = format!("{what} {} view", format!("{view:?}").to_lowercase());
        let enabled = ui.is_enabled();
        text.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, &hint));
        if text.hovered() {
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
            let line = Stroke::new(1.0, theme::DIM);
            let outside = StrokeKind::Outside;
            ui.painter()
                .rect_stroke(place.expand(2.0), 4.0, line, outside);
        }
        if text.on_hover_text(hint).clicked() {
            clicked = Some(said);
        }
    }
    clicked
}

/// The part of a text that has these of its lines.
fn lines_of(text: Rect, step: f32, from: usize, count: usize) -> Rect {
    let top = text.top() + step * from as f32;
    Rect::from_x_y_ranges(text.x_range(), top..=top + step * count as f32)
}

/// The kind and thickness of what is shown.
pub fn slab_text(scene: &Scene, view: View) -> String {
    let (thickness, mode) = scene.planes.get().slab(view);
    if thickness > 0.0 {
        format!("{} slab {thickness:.1} mm", mode_name(mode))
    } else {
        "Thin plane".into()
    }
}

fn text_size(rect: Rect) -> f32 {
    let small = rect.width() < 340.0 || rect.height() < 240.0;
    if small { 10.5 } else { 12.0 }
}

fn plain(text: String) -> (String, Color32) {
    (text, theme::ANNOTATION)
}

/// The series that are shown. In a narrow view how strong the other one is has its own line, so
/// that no line reaches the other corner.
fn series(painter: &Painter, scene: &Scene, size: f32, rect: Rect) -> Vec<(String, Color32)> {
    let lines = what(scene, ", ");
    let wide = |(line, _): &(String, Color32)| shortened(painter, line, size, rect) != *line;
    if !lines.iter().any(wide) {
        return lines;
    }
    let lines = what(scene, "\n").into_iter();
    let lines = lines.flat_map(|(line, color)| {
        let parts = line
            .lines()
            .map(|l| (shortened(painter, l, size, rect), color));
        parts.collect::<Vec<_>>()
    });
    lines.collect()
}

fn what(scene: &Scene, between: &str) -> Vec<(String, Color32)> {
    let mut lines = Vec::new();
    let over = scene.over.as_ref();
    if scene.show != Show::Over || over.is_none() {
        lines.push(plain(scene.base.name.clone()));
    }
    if let Some(o) = over.filter(|_| scene.show != Show::Base) {
        let share = if scene.show == Show::Both {
            format!("{between}{}", opacity_text(o.opacity, &o.layer.look))
        } else {
            String::new()
        };
        lines.push(plain(format!("{}{share}", o.layer.name)));
    }
    if let Some(time) = &scene.time {
        lines.push(plain(time.label(time.store.current())));
    }
    lines
}

/// Who it is and which series. The first of all texts, because it matters most.
fn right_corner(
    painter: &Painter,
    scene: &Scene,
    who: &[String; 3],
    rect: Rect,
    taken: &mut Vec<Rect>,
) -> Rect {
    let size = text_size(rect);
    let who = who_lines(painter, who, size, rect);
    let mut lines: Vec<_> = who.into_iter().map(plain).collect();
    lines.extend(series(painter, scene, size, rect));
    write(painter, rect, &lines, Align2::RIGHT_TOP, size, taken)
}

/// The plane with its colour, and what is under the pointer.
#[allow(clippy::too_many_arguments)]
fn left_corner(
    painter: &Painter,
    scene: &Scene,
    out: &ViewOutput,
    place: Place,
    response: &Response,
    title: &str,
    input: &Input,
    taken: &mut Vec<Rect>,
) -> Rect {
    let rect = place.rect;
    let size = text_size(rect);
    // The colour stands before the name.
    let mut lines = vec![plain(format!("     {title}"))];
    let mut levels = (0, 0);
    if input.text {
        let [width, height] = out.size;
        if rect.height() >= 300.0 {
            lines.push(plain(format!("View size: {width} x {height}")));
        }
        levels.0 = lines.len();
        for layer in scene.layers() {
            if let Some(unit) = layer.unit() {
                let mut text = unit.window(layer.look.window);
                // Greys are what one expects.
                if layer.look.clut != 0 {
                    text += &format!("  {}", CLUTS[layer.look.clut].name);
                }
                lines.push(plain(text));
            }
        }
        levels.1 = lines.len();
        lines.extend(values(scene, out, place, response));
    }
    let there = write(painter, rect, &lines, Align2::LEFT_TOP, size, taken);
    if levels.1 > levels.0 {
        let place = lines_of(there, size + 3.0, levels.0, levels.1 - levels.0);
        Said::Levels.put(painter, out.view, place);
    }
    let tag = Rect::from_min_size(
        there.min + vec2(0.0, (size + 3.0 - TAG) / 2.0),
        vec2(TAG, TAG),
    );
    painter.rect(
        tag,
        2.0,
        colour(out.view),
        Stroke::new(1.0, Color32::BLACK),
        StrokeKind::Outside,
    );
    Rect::from_min_size(there.min, vec2(there.width(), size + 3.0))
}

fn low_corner(
    painter: &Painter,
    scene: &Scene,
    out: &ViewOutput,
    rect: Rect,
    taken: &mut Vec<Rect>,
) -> Rect {
    // What a pixel of the volume is on the screen.
    let grid = scene.planes.get().grid();
    let zoom = grid.first_slice().col_spacing / out.plane.col_spacing * 100.0;
    let lines = [
        position(scene.planes.get().crosshair()),
        slab_text(scene, out.view),
        format!("Zoom: {zoom:.0}%"),
    ];
    let lines = lines.map(plain);
    let size = text_size(rect);
    let there = write(painter, rect, &lines, Align2::LEFT_BOTTOM, size, taken);
    let place = lines_of(there, size + 3.0, 1, 1);
    Said::Slab.put(painter, out.view, place);
    there
}

/// What the volumes hold under the pointer. For a slab it is the value of the picture at rest,
/// also while a draft is on the screen.
fn values(
    scene: &Scene,
    out: &ViewOutput,
    place: Place,
    response: &Response,
) -> Vec<(String, Color32)> {
    let Some(pointer) = response.hover_pos() else {
        return Vec::new();
    };
    let [c, r] = place.pixel(pointer);
    let mut lines = vec![(
        position(out.plane.pixel_to_patient(c, r)),
        theme::ANNOTATION,
    )];
    let (thickness, mode) = scene.planes.get().slab(out.view);
    let in_slab = thickness > 0.0;
    // A slab is computed for whole pixels.
    let [c, r] = if in_slab {
        [c.round(), r.round()]
    } else {
        [c, r]
    };
    let mut add = |name: &str, sample: Option<viewer_mpr::Sample>| {
        if let Some(sample) = sample {
            let color = theme::ANNOTATION;
            lines.push((format!("{name}{}", reading(&sample)), color));
        }
    };
    match (&scene.over, &scene.base.volume) {
        (Some(over), Some(base)) => {
            let read = over.fusion.read_slab(&out.plane, [c, r], thickness, mode);
            let named = |v: &viewer_mpr::SeriesVolume| {
                v.modality().map(|m| format!("{m}: ")).unwrap_or_default()
            };
            add(&named(base), read.base);
            add(&named(over.fusion.overlay()), read.overlay);
        }
        (None, Some(base)) => {
            let at = out.plane.pixel_to_patient(c, r);
            add(
                "",
                base.sample_slab(at, out.plane.normal(), thickness, mode),
            );
        }
        _ => {}
    }
    if in_slab && lines.len() > 1 {
        let text = format!("{} of the slab:", mode_name(mode));
        lines.insert(1, (text, theme::DIM));
    }
    lines
}

/// Draws a scale and gives its place.
pub fn bar(
    painter: &Painter,
    out: &ViewOutput,
    inner: Rect,
    place: Place,
    size: f32,
) -> Option<Rect> {
    let view = ViewTransform {
        center: [0.0; 2],
        zoom: 1.0,
        rotation: 0.0,
        flip_h: false,
        flip_v: false,
        pixel_aspect: 1.0,
    };
    let spacing = [out.plane.col_spacing, out.plane.row_spacing];
    let bar = scale_bar(spacing, &view, f64::from(out.size[0]) / 4.0)?;
    let length = bar.pixels as f32 / place.scale;
    let end = pos2(inner.right(), inner.bottom() - 2.0);
    let start = end - vec2(length, 0.0);
    for (width, color) in [(3.5, Color32::BLACK), (1.2, theme::ANNOTATION)] {
        let line = Stroke::new(width, color);
        painter.line_segment([start, end], line);
        for x in [start, end] {
            painter.line_segment([x, x - vec2(0.0, 5.0)], line);
        }
    }
    let at = end - vec2(0.0, 7.0);
    let align = Align2::RIGHT_BOTTOM;
    let label = crate::length::bar(&bar);
    image_text(painter, at, align, &label, size, theme::ANNOTATION);
    let words = painter.layout_no_wrap(label, font(size), theme::ANNOTATION);
    let words = align.anchor_size(at, words.size());
    Some(words.union(Rect::from_two_pos(start, end)))
}

/// What limits the picture, in the middle where nobody overlooks it.
fn banner(painter: &Painter, rect: Rect, marks: &[String], taken: &mut Vec<Rect>) {
    let width = (rect.width() * 0.62).max(120.0);
    for mark in marks {
        let mut job = egui::text::LayoutJob::simple(mark.clone(), font(11.5), theme::WARN, width);
        job.halign = egui::Align::Center;
        let galley = painter.layout_job(job);
        let at = pos2(rect.center().x, rect.top() + 8.0);
        let behind = galley.rect.translate(at.to_vec2()).expand2(vec2(5.0, 1.5));
        let there = settle(behind, rect, false, taken);
        painter.rect_filled(there, theme::RADIUS, Color32::from_black_alpha(185));
        painter.galley(at + (there.min - behind.min), galley, theme::WARN);
        taken.push(there);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_are_interrupted_at_texts() {
        let text = |x: f32, y: f32| Rect::from_min_size(pos2(x, y), vec2(96.0, 26.0));
        let line = [pos2(0.0, 50.0), pos2(400.0, 50.0)];
        let texts = [text(302.0, 40.0), text(12.0, 40.0), text(100.0, 200.0)];
        let parts = beside(line, &texts);
        let ends: Vec<_> = parts.iter().map(|p| p.map(|p| p.x.round())).collect();
        assert_eq!(ends, [[0.0, 10.0], [110.0, 300.0]]);
        // Upright, over all of it, and beside all.
        let up = beside([pos2(50.0, 0.0), pos2(50.0, 100.0)], &texts);
        assert_eq!(up.len(), 2);
        assert!(beside([pos2(20.0, 45.0), pos2(90.0, 60.0)], &texts).is_empty());
        let free = [pos2(0.0, 5.0), pos2(400.0, 9.0)];
        assert_eq!(beside(free, &texts), [free]);
    }

    #[test]
    fn lines_are_open_round_the_crosshair() {
        let first = viewer_types::PlaneGeometry {
            origin: [-60.0, -40.0, 0.0],
            row_dir: [1.0, 0.0, 0.0],
            col_dir: [0.0, 1.0, 0.0],
            col_spacing: 1.0,
            row_spacing: 1.0,
        };
        let grid = viewer_mpr::Grid::new([120, 90, 40], first, [0.0, 0.0, 2.0]).unwrap();
        let mut planes = super::super::turns::Planes::new(grid, viewer_mpr::Start::Patient);
        planes.resize(View::Axial, [300, 200]);
        let turn = Command::RotateLines {
            view: View::Axial,
            radians: 0.4,
            only: None,
        };
        planes.apply(turn);
        for (thickness, scale) in [(0.0, 1.0), (3.0, 1.0), (3.0, 2.0)] {
            planes.apply(Command::SetSlab {
                view: None,
                thickness,
                mode: SlabMode::Max,
            });
            let out = planes.output(View::Axial);
            let size = vec2(300.0, 200.0) / scale;
            let rect = Rect::from_min_size(pos2(40.0, 30.0), size);
            let place = Place { rect, scale };
            let cross = place.point(out.crosshair);
            let Shape::Vec(all) = lines(&out, place, &[]) else {
                panic!("lines");
            };
            // Both sides of each line, and of the faces of the slabs.
            assert!(all.len() >= if thickness > 0.0 { 12 } else { 4 }, "{all:?}");
            let mut nearest = f32::INFINITY;
            for shape in &all {
                let Shape::LineSegment { points, .. } = shape else {
                    panic!("a line");
                };
                nearest = nearest.min(distance(cross, points[0], points[1]));
            }
            assert!((nearest - OPEN).abs() < 0.1, "{nearest} points");
            // There the crosshair is taken, and beyond it a line.
            let of_line = out.lines[0].center.unwrap();
            let along = (place.point(of_line.to) - place.point(of_line.from)).normalized();
            let taken = |away: f32| grab_at(&out, place, cross + along * away, true);
            assert!(matches!(taken(0.0), Some(Grab::Crosshair)));
            assert!(matches!(taken(OPEN - 1.0), Some(Grab::Crosshair)));
            assert!(matches!(taken(OPEN + 1.0), Some(Grab::Line(..))));
        }
    }

    /// As in the small planes of a narrow window, with four lines above and three below.
    #[test]
    fn rulers_leave_the_texts_free_in_low_planes() {
        eframe::egui::__run_test_ui(|ui| {
            for height in [190.0, 240.0, 300.0, 420.0] {
                let rect = Rect::from_min_size(pos2(600.0, 300.0), vec2(400.0, height));
                let painter = ui.painter_at(rect);
                let inner = rect.shrink(MARGIN);
                let high = Rect::from_min_size(inner.min, vec2(120.0, 54.0));
                let low = vec2(170.0, 40.0);
                let low = Rect::from_min_size(inner.left_bottom() - vec2(0.0, low.y), low);
                let texts = vec![high, low];
                let mut taken = texts.clone();
                rulers(&painter, rect, [Some(1.6), Some(1.6)], "", &mut taken);
                let rulers = &taken[texts.len()..];
                assert!(!rulers.is_empty(), "{height}");
                for r in rulers {
                    assert!(rect.contains_rect(*r), "{height}: {r:?}");
                    let free = texts.iter().all(|t| !t.shrink(0.5).intersects(*r));
                    assert!(free, "{height}: {r:?} meets a text");
                }
            }
        });
    }

    #[test]
    fn rulers_have_the_length_of_their_labels() {
        for size in [
            [250.0, 274.0],
            [490.0, 274.0],
            [950.0, 464.0],
            [120.0, 60.0],
        ] {
            let rect = Rect::from_min_size(pos2(30.0, 50.0), size.into());
            for across in [0.3, 1.0, 2.74, 9.5, 180.0, 40_000.0] {
                // The same, and unequal spacing in both ways.
                for down in [across, across * 0.4, across * 3.1] {
                    let found = rulers_of(rect, [Some(across), Some(down)], 1.0);
                    assert_eq!(found[1].is_some(), size[1] >= 146.0);
                    for (ruler, per_mm) in found.iter().zip([across, down]) {
                        let Some(Ruler { ends, label }) = ruler else {
                            continue;
                        };
                        let (number, unit) = label.split_once(' ').unwrap();
                        let unit = match unit {
                            "cm" => 10.0,
                            "mm" => 1.0,
                            "µm" => 0.001,
                            _ => panic!("{label}"),
                        };
                        let mm = number.parse::<f64>().unwrap() * unit;
                        assert!(mm <= 100.0);
                        let drawn = f64::from(ends[0].distance(ends[1]));
                        assert!((drawn - mm * per_mm).abs() < 0.01, "{label}: {drawn}");
                        assert!(ends.iter().all(|e| rect.contains(*e)), "{label}: {ends:?}");
                    }
                    let labels = found.iter().flatten().map(|r| &r.label);
                    assert!(labels.clone().min() == labels.max());
                }
            }
        }
    }
}
