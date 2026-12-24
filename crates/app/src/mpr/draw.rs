//! One view: the picture, the lines and text on it, and the mouse. All geometry comes from
//! `viewer-mpr` in pixels of the view.

use super::gpu::Gfx;
use super::look::reading;
use super::scene::{Grab, Scene, Show, name, position};
use crate::theme;
use crate::theme::font;
use eframe::egui::{
    self, Align2, Color32, CursorIcon, Painter, PointerButton, Pos2, Rect, Response, Role, Sense,
    Shape, Stroke, Ui, WidgetInfo, pos2, vec2,
};
use eframe::egui_wgpu;
use std::sync::Arc;
use viewer_engine::{Line, ViewTransform, scale_bar};
use viewer_mpr::{Command, SlabMode, View, ViewOutput};

/// As in the 2D viewer: points of a trackpad that count as one step of a wheel.
const POINTS_PER_SLICE: f32 = 12.0;
/// How near the pointer has to be, in points.
const NEAR_CROSSHAIR: f32 = 12.0;
const NEAR_LINE: f32 = 6.0;
/// The lines leave the crosshair free, so that they hide nothing there. Points.
const FREE: f32 = 14.0;

/// Each plane has its colour, for its title and for its line in the other views.
pub fn colour(view: View) -> Color32 {
    match view {
        View::Axial => Color32::from_rgb(0x6f, 0xb4, 0xff),
        View::Coronal => Color32::from_rgb(0x86, 0xd6, 0x86),
        View::Sagittal => Color32::from_rgb(0xe8, 0x92, 0xd2),
    }
}

pub struct Input<'a> {
    pub gfx: Option<&'a Arc<Gfx>>,
    /// Text in the corners, and who the patient is.
    pub text: bool,
    pub patient: Option<&'a str>,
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
        let grab = if response.drag_started_by(PointerButton::Primary) {
            let at = from.unwrap_or(rect.center());
            let anywhere = ui.input(|i| i.modifiers.shift);
            grab_at(&scene.planes.output(view), place, at, anywhere)
        } else {
            Grab::Pan
        };
        scene.planes.begin_drag();
        scene.grab = Some((view, grab));
    }
    if let Some((grabbed, grab)) = scene.grab
        && grabbed == view
    {
        drag(ui, scene, view, grab, place, &response);
        if response.drag_stopped() || !response.is_pointer_button_down_on() {
            scene.planes.end_drag();
            scene.grab = None;
        }
    }
    if response.double_clicked() {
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
    }
    let Some(pointer) = response.hover_pos() else {
        return response;
    };
    let zoom = ui.input(|i| i.zoom_delta());
    if zoom != 1.0 {
        scene.apply(Command::Zoom {
            view,
            factor: zoom.into(),
            anchor: place.pixel(pointer),
        });
    }
    wheel(ui, scene, view);
    if scene.grab.is_none() {
        let icon = match grab_at(&scene.planes.output(view), place, pointer, false) {
            Grab::Crosshair => CursorIcon::Move,
            Grab::Line(..) => CursorIcon::Grab,
            _ => return response,
        };
        ui.ctx().set_cursor_icon(icon);
    }
    response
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
    let whole = scene.wheel.trunc();
    if whole != 0.0 {
        scene.wheel -= whole;
        let steps = whole.into();
        scene.apply(Command::Scroll { view, steps });
    }
}

/// What a drag from here does.
fn grab_at(out: &ViewOutput, place: Place, at: Pos2, anywhere: bool) -> Grab {
    let cross = place.point(out.crosshair);
    if anywhere || cross.distance(at) <= NEAR_CROSSHAIR {
        return Grab::Crosshair;
    }
    let near = out.lines.iter().filter_map(|l| {
        let line = l.center?;
        let d = distance(at, place.point(line.from), place.point(line.to));
        (d <= NEAR_LINE).then_some((d, l.view))
    });
    match near.min_by(|a, b| a.0.total_cmp(&b.0)) {
        Some((_, other)) => Grab::Line(other, angle(cross, at)),
        None => Grab::Window,
    }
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
    }
}

/// Draws the picture and everything on it.
pub fn view(
    ui: &Ui,
    scene: &Scene,
    out: &ViewOutput,
    rect: Rect,
    response: &Response,
    input: &Input,
) {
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
        return;
    }
    // Lines without a picture would point to nothing. Without a GPU, in tests, they stay.
    if has_picture || input.gfx.is_none() {
        lines(&painter, out, place);
    }
    letters(&painter, out, rect);
    if input.text {
        corners(&painter, scene, out, place, response, &title, input);
    }
    banner(&painter, rect, &marks);
}

fn lines(painter: &Painter, out: &ViewOutput, place: Place) {
    let cross = place.point(out.crosshair);
    for line in &out.lines {
        let color = colour(line.view);
        let ends = |l: &Line| [place.point(l.from), place.point(l.to)];
        for edge in line.slab_edges.iter().flatten() {
            let stroke = Stroke::new(1.0, color.gamma_multiply(0.6));
            painter.extend(Shape::dashed_line(&ends(edge), stroke, 5.0, 4.0));
        }
        let Some(center) = &line.center else {
            continue;
        };
        let [a, b] = ends(center);
        let along = (b - a).normalized();
        let middle = (cross - a).dot(along);
        let length = (b - a).length();
        for (from, to) in [(0.0, middle - FREE), (middle + FREE, length)] {
            let (from, to) = (from.clamp(0.0, length), to.clamp(0.0, length));
            if to > from {
                let part = [a + along * from, a + along * to];
                painter.line_segment(part, Stroke::new(2.5, Color32::from_black_alpha(110)));
                painter.line_segment(part, Stroke::new(1.0, color));
            }
        }
    }
    let ring = [(2.5, Color32::from_black_alpha(140)), (1.0, theme::TEXT)];
    for (width, color) in ring {
        painter.circle_stroke(cross, 3.5, Stroke::new(width, color));
    }
}

/// Patient directions at the edges, which every view always has.
pub fn letters(painter: &Painter, out: &ViewOutput, rect: Rect) {
    let inner = rect.shrink(6.0);
    let size = if rect.width() < 260.0 { 13.0 } else { 15.0 };
    for (text, align) in [
        (&out.labels.left, Align2::LEFT_CENTER),
        (&out.labels.right, Align2::RIGHT_CENTER),
        (&out.labels.top, Align2::CENTER_TOP),
        (&out.labels.bottom, Align2::CENTER_BOTTOM),
    ] {
        let at = align.pos_in_rect(&inner);
        // The lines end there when the crosshair is in the middle, and must not cross them.
        let galley = painter.layout_no_wrap(text.clone(), font(size), theme::ANNOTATION);
        let behind = align.anchor_size(at, galley.size()).expand2(vec2(3.0, 0.0));
        painter.rect_filled(behind, theme::RADIUS, Color32::from_black_alpha(200));
        image_text(painter, at, align, text, size, theme::ANNOTATION);
    }
}

pub fn mode_name(mode: SlabMode) -> &'static str {
    match mode {
        SlabMode::Mean => "Mean",
        SlabMode::Max => "MIP",
        SlabMode::Min => "MinIP",
    }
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

fn corners(
    painter: &Painter,
    scene: &Scene,
    out: &ViewOutput,
    place: Place,
    response: &Response,
    title: &str,
    input: &Input,
) {
    let rect = place.rect;
    let small = rect.width() < 340.0 || rect.height() < 240.0;
    let size = if small { 10.5 } else { 12.0 };
    let step = size + 3.0;
    let inner = rect.shrink(6.0);
    let write = |lines: &[(String, Color32)], align: Align2| {
        let corner = align.pos_in_rect(&inner);
        for (i, (line, color)) in lines.iter().enumerate() {
            let dy = if align.y() == egui::Align::Min {
                i as f32 * step
            } else {
                (i + 1) as f32 * step - lines.len() as f32 * step
            };
            // Else it would hide the letter in the middle of a small view.
            let below = if small && align == Align2::RIGHT_TOP {
                3.0 * step
            } else {
                0.0
            };
            let at = corner + vec2(0.0, dy + below);
            image_text(painter, at, align, line, size, *color);
        }
    };
    let plain = |text: String| (text, theme::ANNOTATION);

    let mut lines = vec![(title.to_owned(), colour(out.view))];
    lines.push(plain(slab_text(scene, out.view)));
    lines.push(plain(position(scene.planes.get().crosshair())));
    write(&lines, Align2::LEFT_TOP);

    let mut lines = Vec::new();
    if let Some(patient) = input.patient.filter(|_| !small) {
        lines.push(plain(patient.to_owned()));
    }
    let over = scene.over.as_ref();
    if scene.show != Show::Over || over.is_none() {
        lines.push(plain(scene.base.name.clone()));
    }
    if let Some(o) = over.filter(|_| scene.show != Show::Base) {
        let share = if scene.show == Show::Both {
            format!(" at {:.0} %", o.opacity * 100.0)
        } else {
            String::new()
        };
        lines.push(plain(format!("{}{share}", o.layer.name)));
    }
    if let Some(time) = &scene.time {
        lines.push(plain(time.label(time.store.current())));
    }
    write(&lines, Align2::RIGHT_TOP);

    let mut lines = values(scene, out, place, response);
    for layer in scene.layers() {
        if let Some(unit) = layer.unit() {
            lines.push(plain(unit.window(layer.look.window)));
        }
    }
    write(&lines, Align2::LEFT_BOTTOM);
    bar(painter, out, inner, place, size);
}

/// What the volumes hold under the pointer. For a slab it is the value in the plane itself.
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
    let point = out.plane.pixel_to_patient(c, r);
    let mut lines = Vec::new();
    let mut add = |name: &str, sample: Option<viewer_mpr::Sample>| {
        if let Some(sample) = sample {
            let color = theme::ANNOTATION;
            lines.push((format!("{name}{}", reading(&sample)), color));
        }
    };
    match (&scene.over, &scene.base.volume) {
        (Some(over), Some(base)) => {
            let read = over.fusion.read(point);
            let named = |v: &viewer_mpr::SeriesVolume| {
                v.modality().map(|m| format!("{m}: ")).unwrap_or_default()
            };
            add(&named(base), read.base);
            add(&named(over.fusion.overlay()), read.overlay);
        }
        (None, Some(base)) => add("", base.sample(point)),
        _ => {}
    }
    let in_slab = scene.planes.get().slab(out.view).0 > 0.0;
    if in_slab && !lines.is_empty() {
        lines.insert(0, ("In the middle of the slab:".into(), theme::DIM));
    }
    lines
}

pub fn bar(painter: &Painter, out: &ViewOutput, inner: Rect, place: Place, size: f32) {
    let view = ViewTransform {
        center: [0.0; 2],
        zoom: 1.0,
        rotation: 0.0,
        flip_h: false,
        flip_v: false,
        pixel_aspect: 1.0,
    };
    let spacing = [out.plane.col_spacing, out.plane.row_spacing];
    let Some(bar) = scale_bar(spacing, &view, f64::from(out.size[0]) / 4.0) else {
        return;
    };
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
    image_text(painter, at, align, &bar.label, size, theme::ANNOTATION);
}

/// What limits the picture, in the middle where nobody overlooks it.
pub fn banner(painter: &Painter, rect: Rect, marks: &[String]) {
    let width = (rect.width() * 0.62).max(120.0);
    // Below the text in the corners.
    let mut top = rect.top() + 60.0;
    for mark in marks {
        let mut job = egui::text::LayoutJob::simple(mark.clone(), font(11.5), theme::WARN, width);
        job.halign = egui::Align::Center;
        let galley = painter.layout_job(job);
        let at = pos2(rect.center().x, top);
        let behind = galley.rect.translate(at.to_vec2()).expand2(vec2(5.0, 1.5));
        painter.rect_filled(behind, theme::RADIUS, Color32::from_black_alpha(185));
        painter.galley(at, galley, theme::WARN);
        top = behind.bottom() + 3.0;
    }
}
