//! The path on the planes, the curved view, the cross sections, and the mouse on all of them.

use super::curve::{Curve, FIELD_MM, Grab, Length, Measure, NAMES, Tool, ZOOM, words};
use super::work::{Kind, Made, Part, Sheet};
use crate::length::{self, Unit, short};
use crate::mpr::draw::{self as planes, Drag, Input, Place, image_text};
use crate::mpr::gpu::{Gfx, Paint, Placed};
use crate::mpr::look::reading;
use crate::mpr::scene::Scene;
use crate::theme;
use crate::toolbar::floating::settle;
use crate::viewer::whole_lines;
use eframe::egui::{
    self, Align2, Color32, CursorIcon, Painter, PointerButton, Pos2, Rect, Response, Role, Sense,
    Shape, Stroke, Ui, WidgetInfo, pos2, vec2,
};
use eframe::egui_wgpu;
use std::f64::consts::FRAC_PI_2;
use std::sync::Arc;
use viewer_cpr::{CurvedSlab, Edit};
use viewer_engine::{EdgeLabels, ViewTransform as Turned, edge_labels};
use viewer_mpr::{Command, View, ViewOutput, Warning};
use viewer_render::{Interpolation, ViewTransform};
use viewer_types::slab::Samples;
use viewer_types::{PlaneGeometry, Vec3, cross, dot};

/// How near the pointer has to be, in points.
const NEAR: f32 = 6.0;
const NEAR_POINT: f32 = 8.0;

/// The path and its points on the planes. In the curved view it is green, as in Horos.
const PATH: Color32 = Color32::from_rgb(0xff, 0x30, 0x10);
/// Cross sections and the position.
const SECTION: Color32 = Color32::from_rgb(0xff, 0xff, 0x00);
const MEASURE: Color32 = Color32::from_rgb(0x7f, 0xe0, 0xb0);
/// Where the volume does not reach. No value has this colour, whatever the window.
const OUTSIDE: Color32 = Color32::from_rgb(0x1f, 0x2b, 0x45);

const UNTURNED: Turned = Turned {
    center: [0.0; 2],
    zoom: 1.0,
    rotation: 0.0,
    flip_h: false,
    flip_v: false,
    pixel_aspect: 1.0,
};

fn lined(painter: &Painter, points: Vec<Pos2>, width: f32, color: Color32) {
    let shadow = Stroke::new(width + 1.5, Color32::from_black_alpha(130));
    painter.add(Shape::line(points.clone(), shadow));
    painter.add(Shape::line(points, Stroke::new(width, color)));
}

// The planes

/// How far from a plane something still counts as in it: half a voxel, or half the slab.
fn reach(scene: &Scene, out: &ViewOutput) -> f64 {
    let grid = scene.planes.get().grid();
    let voxel = grid.voxel_size_along(out.plane.normal());
    voxel.max(out.draw.slab.thickness) / 2.0 + 1e-6
}

/// A place on a plane in points of the window, and whether it lies in the plane.
fn projected(out: &ViewOutput, place: Place, reach: f64, p: Vec3) -> (Pos2, bool) {
    let (c, r, off) = out.plane.patient_to_pixel(p);
    (place.point([c, r]), off.abs() <= reach)
}

/// The position along the path under the pointer, where the path lies in the plane.
fn path_at(curve: &Curve, out: &ViewOutput, place: Place, reach: f64, at: Pos2) -> Option<f64> {
    let mut best: Option<(f32, f64)> = None;
    for w in curve.line.windows(2) {
        let [a, b] = [w[0], w[1]].map(|(_, p)| projected(out, place, reach, p));
        if !(a.1 && b.1) {
            continue;
        }
        let away = planes::distance(at, a.0, b.0);
        if away <= NEAR && best.is_none_or(|b| away < b.0) {
            let along = b.0 - a.0;
            let part = (at - a.0).dot(along) / along.length_sq().max(1e-6);
            let part = f64::from(part.clamp(0.0, 1.0));
            best = Some((away, w[0].0 + part * (w[1].0 - w[0].0)));
        }
    }
    best.map(|b| b.1)
}

/// The mouse on a plane: that of the MPR window, and the path. Only points that lie in the
/// plane can be taken, so that a click over an older point sets a new one in this slice.
pub fn plane_mouse(
    ui: &Ui,
    scene: &mut Scene,
    curve: &mut Curve,
    view: View,
    rect: Rect,
) -> Response {
    let enlarged = scene.enlarged;
    let response = planes::mouse(ui, scene, view, rect);
    if matches!(curve.tool, Tool::Path | Tool::Automatic) {
        // Two quick clicks set two points.
        scene.enlarged = enlarged;
    }
    let out = scene.planes.output(view);
    let place = Place {
        rect,
        scale: ui.pixels_per_point(),
    };
    let reach = reach(scene, &out);
    if curve.tool == Tool::Path {
        points_mouse(ui, scene, curve, &out, place, reach);
    }
    let at = response.interact_pointer_pos();
    let (Some(at), true) = (at, response.clicked()) else {
        return response;
    };
    if ui.input(|i| i.modifiers.shift) {
        return response;
    }
    let pixel = place.pixel(at);
    let point = out.plane.pixel_to_patient(pixel[0], pixel[1]);
    match curve.tool {
        Tool::Path => {
            if let Some(arc) = path_at(curve, &out, place, reach, at) {
                if curve.insert(arc) {
                    curve.go(scene, arc, None);
                }
            } else if curve.add(point, &out) {
                scene.apply(Command::MoveInView { view, pixel });
                curve.follow(scene.planes.get().crosshair());
            }
        }
        Tool::Automatic if curve.search.is_none() => {
            scene.apply(Command::MoveInView { view, pixel });
            match (curve.search_from, scene.base.volume.clone()) {
                (Some(from), Some(volume)) => {
                    curve.start_search(&volume, [from, point], ui.ctx());
                }
                _ => {
                    curve.search_from = Some(point);
                    curve.search_error = None;
                }
            }
        }
        Tool::Automatic | Tool::View => {}
        Tool::Position | Tool::Measure => {
            scene.apply(Command::MoveInView { view, pixel });
        }
    }
    response
}

fn points_mouse(
    ui: &Ui,
    scene: &mut Scene,
    curve: &mut Curve,
    out: &ViewOutput,
    place: Place,
    reach: f64,
) {
    let view = out.view;
    for i in 0..curve.points().len() {
        let (center, inside) = projected(out, place, reach, curve.points()[i]);
        let held = matches!(curve.grab, Some(Grab::Point(v, held, _)) if v == view && held == i);
        if !held && !(inside && place.rect.contains(center)) {
            continue;
        }
        let area = Rect::from_center_size(center, vec2(2.0, 2.0) * NEAR_POINT);
        let id = ui.scope_id().with(("point", view as usize, i));
        let response = ui.interact(area, id, Sense::click_and_drag());
        response.widget_info(|| {
            WidgetInfo::labeled(Role::Button, true, format!("Point {} of the path", i + 1))
        });
        if response.hovered() {
            ui.ctx().set_cursor_icon(CursorIcon::Grab);
            planes::wheel(ui, scene, view);
        }
        if response.clicked() {
            curve.select(scene, i);
        }
        if response.drag_started_by(PointerButton::Primary) {
            let from = ui.input(|i| i.pointer.press_origin()).unwrap_or(center);
            let (a, b) = (place.pixel(center), place.pixel(from));
            curve.grab = Some(Grab::Point(view, i, [a[0] - b[0], a[1] - b[1]]));
            curve.selected = Some(i);
            curve.begin_drag();
            scene.planes.begin_drag();
        }
        let Some(Grab::Point(held_in, held, beside)) = curve.grab else {
            continue;
        };
        if held_in != view || held != i {
            continue;
        }
        if let Some(pointer) = response.interact_pointer_pos()
            && response.drag_delta() != egui::Vec2::ZERO
        {
            let p = place.pixel(pointer);
            let pixel = [p[0] + beside[0], p[1] + beside[1]];
            let to = out.plane.pixel_to_patient(pixel[0], pixel[1]);
            if curve.edit(Edit::Move(i, to)) {
                scene.apply(Command::MoveInView { view, pixel });
                curve.follow(scene.planes.get().crosshair());
            }
            ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
        }
        if response.drag_stopped() || !response.is_pointer_button_down_on() {
            curve.end_drag();
            scene.planes.end_drag();
            curve.grab = None;
        }
    }
}

/// The point of the path that is under the pointer.
fn point_near(points: &[Pos2], pointer: Pos2) -> Option<usize> {
    let far = points.iter().map(|p| p.distance(pointer)).enumerate();
    let near = far.filter(|(_, d)| *d <= NEAR_POINT);
    near.min_by(|a, b| a.1.total_cmp(&b.1)).map(|n| n.0)
}

/// The direction across the path at one of its points, so that its number is not on the path.
fn beside_path(points: &[Pos2], i: usize) -> egui::Vec2 {
    let before = points[i.saturating_sub(1)];
    let after = points[(i + 1).min(points.len() - 1)];
    let along = (after - before).normalized();
    if along == egui::Vec2::ZERO {
        return vec2(1.0, -1.0).normalized();
    }
    let across = vec2(-along.y, along.x);
    // Above it, where the hand is not.
    if across.y > 0.0 { -across } else { across }
}

/// The path on a plane: a full line where it lies in the plane, a dashed one elsewhere.
pub fn on_plane(ui: &Ui, scene: &Scene, curve: &Curve, out: &ViewOutput, rect: Rect) {
    let place = Place {
        rect,
        scale: ui.pixels_per_point(),
    };
    let painter = ui.painter_at(rect);
    let reach = reach(scene, out);
    let line: Vec<(Pos2, bool)> = curve
        .line
        .iter()
        .map(|(_, p)| projected(out, place, reach, *p))
        .collect();
    let mut from = 0;
    while from + 1 < line.len() {
        let inside = line[from].1 && line[from + 1].1;
        let mut to = from + 1;
        while to + 1 < line.len() && (line[to].1 && line[to + 1].1) == inside {
            to += 1;
        }
        let part: Vec<Pos2> = line[from..=to].iter().map(|p| p.0).collect();
        if inside {
            lined(&painter, part, 1.8, PATH);
        } else {
            let stroke = Stroke::new(1.2, PATH.gamma_multiply(0.7));
            painter.extend(Shape::dashed_line(&part, stroke, 4.0, 4.0));
        }
        from = to;
    }
    if let Some(path) = &curve.path {
        for (name, arc) in NAMES.iter().zip(curve.sections()) {
            let Some(arc) = arc else {
                continue;
            };
            let frame = path.at(arc);
            let (at, inside) = projected(out, place, reach, frame.point);
            // The line in which both planes meet.
            let along = cross(out.plane.normal(), frame.tangent);
            let length = dot(along, along).sqrt();
            if !inside || length < 0.05 {
                continue;
            }
            let half = curve.field_mm / 4.0;
            let end = |side: f64| {
                let p = std::array::from_fn(|i| frame.point[i] + along[i] / length * half * side);
                projected(out, place, reach, p).0
            };
            let ends = [end(-1.0), end(1.0)];
            painter.line_segment(ends, Stroke::new(1.0, SECTION));
            let beside = ends[1] + (ends[1] - at).normalized() * 7.0;
            image_text(&painter, beside, Align2::CENTER_CENTER, name, 11.0, SECTION);
        }
    }
    let held = match curve.grab {
        Some(Grab::Point(view, i, _)) if view == out.view => Some(i),
        _ => None,
    };
    let pointer = ui.input(|i| i.pointer.hover_pos());
    let pointer = pointer.filter(|at| rect.contains(*at) && curve.grab.is_none());
    let all: Vec<Pos2> = curve
        .points()
        .iter()
        .map(|p| projected(out, place, reach, *p).0)
        .collect();
    let named = held.or_else(|| point_near(&all, pointer?));
    for (i, p) in curve.points().iter().enumerate() {
        let (at, inside) = projected(out, place, reach, *p);
        let color = if curve.selected == Some(i) {
            Color32::WHITE
        } else {
            PATH
        };
        if inside {
            painter.circle_filled(at, 5.0, Color32::from_black_alpha(140));
            painter.circle_filled(at, 3.8, color);
        } else {
            painter.circle_stroke(at, 3.0, Stroke::new(1.0, color.gamma_multiply(0.7)));
        }
    }
    // All numbers at once would cover the vessel and the texts.
    if let Some(i) = named {
        let away = beside_path(&all, i) * 16.0;
        let there = Rect::from_center_size(all[i] + away, vec2(18.0, 14.0));
        let there = settle(there, rect, false, &[]);
        let text = (i + 1).to_string();
        let color = if curve.selected == Some(i) {
            Color32::WHITE
        } else {
            PATH
        };
        image_text(
            &painter,
            there.center(),
            Align2::CENTER_CENTER,
            &text,
            12.0,
            color,
        );
    }
    if let Some(p) = curve.search_from {
        let at = projected(out, place, reach, p).0;
        painter.circle_stroke(at, 6.0, Stroke::new(1.5, MEASURE));
        let beside = at + vec2(8.0, -6.0);
        image_text(
            &painter,
            beside,
            Align2::LEFT_BOTTOM,
            "Start",
            11.0,
            MEASURE,
        );
    }
}

// The curved view

/// Places of the sheet, in millimetres, and points of the window.
#[derive(Clone, Copy)]
pub struct Map {
    rect: Rect,
    scale: f32,
    /// Of a screen pixel.
    mm: f64,
    /// In the middle of the view.
    center: [f64; 2],
    /// The path runs from left to right, and what is at the right of it is up.
    pub lies: bool,
}

impl Map {
    /// The whole sheet is in sight at a zoom of 1.
    pub fn new(rect: Rect, scale: f32, extent: [f64; 2], curve: &Curve) -> Self {
        let size = [rect.width(), rect.height()].map(|v| f64::from(v * scale).max(1.0));
        let lies = curve.layout.lies();
        let [across, along] = if lies { [size[1], size[0]] } else { size };
        let fit = (extent[0] / across).max(extent[1] / along);
        Self {
            rect,
            scale,
            mm: fit / curve.zoom,
            center: curve.center.unwrap_or([0.0, extent[1] / 2.0]),
            lies,
        }
    }

    pub fn point(&self, place: [f64; 2]) -> Pos2 {
        let d = [0, 1].map(|i| ((place[i] - self.center[i]) / self.mm) as f32 / self.scale);
        self.rect.center()
            + if self.lies {
                vec2(d[1], -d[0])
            } else {
                vec2(d[0], d[1])
            }
    }

    fn place(&self, point: Pos2) -> [f64; 2] {
        let d = self.sheet_mm(point - self.rect.center());
        [self.center[0] + d[0], self.center[1] + d[1]]
    }

    /// A way on the screen as one across and along the sheet, in millimetres.
    fn sheet_mm(&self, by: egui::Vec2) -> [f64; 2] {
        let [x, y] = [by.x, by.y].map(|v| f64::from(v * self.scale) * self.mm);
        if self.lies { [-y, x] } else { [x, y] }
    }

    /// How far a point is along the picture, in points of the window.
    fn along(&self, p: Pos2) -> f32 {
        if self.lies { p.x } else { p.y }
    }

    pub fn mm(&self) -> f64 {
        self.mm
    }

    /// Moves by less than a pixel, so that pixels of the picture that are as large as those
    /// of the screen fall on them.
    pub fn snapped(mut self, sheet: &Sheet) -> Self {
        if !self.is_exact(sheet) {
            return self;
        }
        let mut size = [self.rect.width(), self.rect.height()].map(|v| f64::from(v * self.scale));
        if self.lies {
            size.reverse();
        }
        let pixel = sheet.pixel_of(self.center);
        self.center = sheet.place(std::array::from_fn(|i| {
            // The middle of the first screen pixel is on a whole pixel of the picture.
            let first = (0.5 - size[i].round() / 2.0).rem_euclid(1.0);
            (pixel[i] + first).round() - first
        }));
        self
    }

    fn is_exact(&self, sheet: &Sheet) -> bool {
        (sheet.pixel / self.mm - 1.0).abs() < 1e-6
    }

    /// How the renderer has to place the picture.
    pub fn placed(&self, sheet: &Sheet) -> (ViewTransform, Interpolation) {
        let exact = self.is_exact(sheet);
        let view = ViewTransform {
            center: sheet.pixel_of(self.center),
            zoom: if exact { 1.0 } else { sheet.pixel / self.mm },
            // Clockwise.
            rotation: if self.lies { -FRAC_PI_2 } else { 0.0 },
            flip_h: false,
            flip_v: false,
            pixel_aspect: 1.0,
        };
        let interpolation = if exact {
            Interpolation::Nearest
        } else {
            Interpolation::Linear
        };
        (view, interpolation)
    }
}

fn drawn_path(made: &Made) -> Vec<(f64, [f64; 2])> {
    let view = made.geometry.view();
    let length = made.geometry.path().length().mm();
    // Without its bends one line is enough.
    let steps = match made.order.shape.kind {
        Kind::Straightened => 1,
        Kind::Stretched => (length.ceil() as u32).clamp(1, 400),
    };
    (0..=steps)
        .map(|i| length * f64::from(i) / f64::from(steps))
        .map(|arc| (arc, made.sheet.place(view.pixel_at(arc))))
        .collect()
}

/// The ends of a line, moved to where it can measure something when they are near: both on the
/// centreline, or both on one row.
fn snap(made: &Made, map: &Map, from: [f64; 2], to: [f64; 2]) -> [[f64; 2]; 2] {
    let near = f64::from(NEAR * map.scale) * map.mm;
    let view = made.geometry.view();
    let on_path = |p: [f64; 2]| {
        let (arc, away) = view.arc_at(made.sheet.pixel_of(p))?;
        (away * made.sheet.pixel <= near).then(|| made.sheet.place(view.pixel_at(arc)))
    };
    let [dx, dy] = [(to[0] - from[0]).abs(), (to[1] - from[1]).abs()];
    let row = dy <= near && dx > dy;
    let straight = made.order.shape.kind == Kind::Straightened;
    if let (Some(a), Some(b)) = (on_path(from), on_path(to))
        && !(straight && row)
    {
        return [a, b];
    }
    if row {
        return [from, [to[0], from[1]]];
    }
    [from, to]
}

/// The mouse on the curved view, by the picture that was on screen when the hand moved.
pub fn curved_mouse(
    ui: &Ui,
    scene: &mut Scene,
    curve: &mut Curve,
    rect: Rect,
    extent: [f64; 2],
) -> Response {
    let id = ui.scope_id().with("curved");
    let response = ui.interact(rect, id, Sense::click_and_drag());
    let map = Map::new(rect, ui.pixels_per_point(), extent, curve);
    if let Some(pointer) = response.hover_pos() {
        zoom(ui, curve, &map, pointer);
        let step = scene.planes.get().grid().smallest_voxel_side();
        let steps = wheel_steps(ui, curve);
        if steps != 0.0 {
            curve.go(scene, curve.arc + steps * step, None);
        }
    }
    // By the picture on the screen, but without holding it.
    let Some(made) = curve.curved.made.take() else {
        curve.grab = None;
        return response;
    };
    picture_mouse(ui, scene, curve, &made, &map, &response);
    curve.curved.made = Some(made);
    if curve.grab == Some(Grab::Measure) && !response.is_pointer_button_down_on() {
        curve.end_measure();
    }
    if !response.is_pointer_button_down_on() && !matches!(curve.grab, Some(Grab::Point(..))) {
        curve.grab = None;
    }
    if response.double_clicked() && curve.tool != Tool::Measure {
        let other = match curve.layout {
            super::Layout::Curved => super::Layout::All,
            _ => super::Layout::Curved,
        };
        if curve.layout.lies() != other.lies() {
            (curve.zoom, curve.center) = (1.0, None);
        }
        curve.layout = other;
    }
    response
}

fn picture_mouse(
    ui: &Ui,
    scene: &mut Scene,
    curve: &mut Curve,
    made: &Made,
    map: &Map,
    response: &Response,
) {
    let view = made.geometry.view();
    let position = map.point(made.sheet.place(view.pixel_at(curve.arc)));
    let near_position = |at: Pos2| match made.order.shape.kind {
        Kind::Straightened => (map.along(at) - map.along(position)).abs() <= NEAR,
        Kind::Stretched => at.distance(position) <= 2.0 * NEAR,
    };
    let go = |scene: &mut Scene, curve: &mut Curve, at: Pos2| {
        let pixel = made.sheet.nearest(map.place(at));
        if let (Some((arc, _)), Some(point)) = (view.arc_at(pixel), view.to_patient(pixel)) {
            curve.go(scene, arc, Some(point));
        }
    };
    if response.drag_started() {
        let from = ui.input(|i| i.pointer.press_origin());
        let from = from.unwrap_or(response.rect.center());
        let keys = ui.input(|i| i.modifiers);
        let drag = |d: Drag| match d {
            Drag::Levels => Grab::Window,
            Drag::Move => Grab::Pan,
            Drag::Zoom => Grab::Zoom(from),
            Drag::Next | Drag::Turn => Grab::Next,
        };
        curve.grab = Some(if let Some(other) = Drag::of_button(response) {
            drag(other)
        } else if let Some(held) = Drag::held(keys) {
            drag(held)
        } else if curve.tool == Tool::Measure {
            let place = made.sheet.place(made.sheet.nearest(map.place(from)));
            curve.begin_measure(None, place);
            Grab::Measure
        } else if curve.axis && near_position(from) {
            Grab::Position
        } else {
            drag(scene.tool)
        });
    }
    if response.clicked()
        && !matches!(curve.tool, Tool::Measure | Tool::View)
        && let Some(at) = response.interact_pointer_pos()
    {
        go(scene, curve, at);
    }
    let by = response.drag_delta();
    if let (Some(grab), Some(at), true) = (
        curve.grab,
        response.interact_pointer_pos(),
        by != egui::Vec2::ZERO,
    ) {
        match grab {
            Grab::Position => {
                if let Some((arc, _)) = view.arc_at(made.sheet.nearest(map.place(at))) {
                    curve.go(scene, arc, None);
                }
            }
            Grab::Window => scene.windowed().look.drag(by.x.into(), by.y.into()),
            Grab::Pan => {
                let mm = map.sheet_mm(by);
                let [width, height] = made.sheet.size.map(|n| f64::from(n) * made.sheet.pixel);
                curve.center = Some([
                    (map.center[0] - mm[0]).clamp(-width / 2.0, width / 2.0),
                    (map.center[1] - mm[1]).clamp(0.0, height),
                ]);
                ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
            }
            Grab::Zoom(about) => zoom_by(curve, map, about, planes::zoomed_by(by)),
            Grab::Next => {
                curve.wheel += by.y / planes::POINTS_PER_SLICE;
                let steps = whole_steps(curve);
                let step = scene.planes.get().grid().smallest_voxel_side();
                curve.go(scene, curve.arc + steps * step, None);
            }
            Grab::Measure => {
                if let Some(m) = &mut curve.measuring {
                    m.to = made.sheet.place(made.sheet.nearest(map.place(at)));
                }
            }
            Grab::Point(..) => {}
        }
    }
    // Only when the line is done, because on the way both ends are free.
    if response.drag_stopped()
        && let Some(m) = &mut curve.measuring
    {
        [m.from, m.to] = snap(made, map, m.from, m.to);
    }
    if response.hover_pos().is_some_and(near_position)
        && curve.grab.is_none()
        && curve.tool != Tool::Measure
        && curve.axis
    {
        ui.ctx().set_cursor_icon(CursorIcon::Grab);
    }
}

fn zoom(ui: &Ui, curve: &mut Curve, map: &Map, pointer: Pos2) {
    let factor = f64::from(ui.input(|i| i.zoom_delta()));
    if factor != 1.0 {
        zoom_by(curve, map, pointer, factor);
    }
}

fn zoom_by(curve: &mut Curve, map: &Map, pointer: Pos2, factor: f64) {
    let zoom = (curve.zoom * factor).clamp(ZOOM[0], ZOOM[1]);
    // What is under the pointer stays there.
    let keep = curve.zoom / zoom;
    let at = map.place(pointer);
    curve.center = Some(std::array::from_fn(|i| {
        at[i] + (map.center[i] - at[i]) * keep
    }));
    curve.zoom = zoom;
}

/// Whole steps of the wheel, as in the planes. Down goes on along the path.
fn wheel_steps(ui: &Ui, curve: &mut Curve) -> f64 {
    const POINTS_PER_STEP: f32 = 12.0;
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
                curve.wheel -= match unit {
                    egui::MouseWheelUnit::Point => delta.y / POINTS_PER_STEP,
                    egui::MouseWheelUnit::Line => delta.y,
                    egui::MouseWheelUnit::Page => delta.y * 10.0,
                };
            }
        }
    });
    whole_steps(curve)
}

fn whole_steps(curve: &mut Curve) -> f64 {
    let whole = curve.wheel.trunc();
    curve.wheel -= whole;
    whole.into()
}

/// What limits the curved picture, in a few words each.
pub fn marks(scene: &Scene, curve: &Curve) -> Vec<String> {
    let mut marks: Vec<String> = Vec::new();
    let Some(made) = &curve.curved.made else {
        return marks;
    };
    if curve.is_proposed() {
        marks.push("Automatic path: check that it stays in the vessel".into());
    }
    if made.order.shape.kind == Kind::Stretched {
        marks.push(
            "Stretched: lengths are true only along the path and along the green scale".into(),
        );
    }
    if !made.folded.is_empty() {
        marks.push("Bend too tight for this width: the striped part repeats tissue".into());
    }
    if made.share_outside >= 1.0 {
        marks.push("The path is not in the volume".into());
    } else if made.share_outside > 0.0 {
        marks.push("Blue: outside the volume".into());
    }
    marks.extend(volume_marks(scene));
    if curve.curved.is_behind() {
        marks.push("Draft".into());
    }
    marks
}

/// Why values can be wrong, wherever they are shown.
fn volume_marks(scene: &Scene) -> impl Iterator<Item = String> {
    let warnings = scene.base.volume.iter().flat_map(|v| v.warnings());
    let words = warnings.filter_map(|w| match w {
        Warning::Resampled { .. } => Some("Uneven slices, partly interpolated"),
        Warning::GapsBetweenSlices { .. } => Some("Gaps between slices"),
        Warning::UnknownThickness { .. } => Some("Slice thickness unknown"),
        Warning::Replaced(_) => Some("Missing values replaced"),
        Warning::ChangedValues { .. } => Some("Pixel values changed by hand"),
        Warning::UnknownSides => Some("Sides of the patient unknown"),
        _ => None,
    });
    let words: Vec<String> = words.map(str::to_owned).collect();
    words.into_iter()
}

/// How the curved picture is coloured and placed, for the painter and for the check.
pub fn placed(map: &Map, made: &Made) -> Placed {
    Some(map.placed(&made.sheet))
}

pub fn curved(
    ui: &Ui,
    scene: &Scene,
    curve: &Curve,
    rect: Rect,
    extent: [f64; 2],
    response: &Response,
    input: &Input,
) {
    let painter = ui.painter_at(rect);
    let marks = marks(scene, curve);
    let title = match curve.shape.kind {
        Kind::Straightened => "Straightened along the path",
        Kind::Stretched => "Stretched",
    };
    let made = curve.curved.made.as_ref();
    let at = format!("At {} of {}", short(curve.arc), short(curve.length_mm()));
    let at = if rect.width() < 500.0 {
        at
    } else {
        format!("{at} along the centreline")
    };
    let slab = curve.shape.slab;
    let slab = if slab.thickness > 0.0 {
        let mode = planes::mode_name(slab.mode);
        format!("{mode} slab {:.1} mm", slab.thickness)
    } else {
        "Thin surface".into()
    };
    response.widget_info(|| {
        let mut text = format!("{title}. {slab}. {at}");
        for mark in &marks {
            text += &format!(". {mark}");
        }
        WidgetInfo::labeled(Role::Image, true, text)
    });
    let paint = made.zip(input.gfx).zip(scene.looks());
    let map = Map::new(rect, ui.pixels_per_point(), extent, curve);
    let map = made.map_or(map, |m| map.snapped(&m.sheet));
    let paint = paint.and_then(|((made, gfx), looks)| {
        Some(Paint {
            gfx: Arc::clone(gfx),
            gpu: Arc::clone(&curve.curved.gpu),
            rect,
            images: vec![made.image.clone()?],
            number: made.number,
            looks,
            view: placed(&map, made),
        })
    });
    match paint {
        Some(paint) => {
            painter.add(egui_wgpu::Callback::new_paint_callback(rect, paint));
        }
        None => {
            painter.rect_filled(rect, 0.0, theme::IMAGE);
        }
    }
    let Some(made) = made else {
        missing(ui, curve, rect);
        return;
    };
    if scene.bare {
        return;
    }
    parts(&painter, made, &map);
    if curve.axis {
        along(&painter, curve, made, &map);
    }
    let mut taken = input.taken.clone();
    taken.retain(|t| t.intersects(rect));
    // It goes with the position, so it is the first and the texts go out of its way.
    let doubt = scene.sides_unknown();
    letters(&painter, curve, made, &map, doubt, &mut taken);
    if input.text {
        curved_corners(
            &painter,
            scene,
            curve,
            (made, &map),
            response,
            [title, &slab, &at],
            input,
            &mut taken,
        );
    }
    warnings(&painter, rect, &marks, &mut taken);
    // Last, so that their texts go out of the way of the letters and the names.
    for m in curve.measures.iter().chain(&curve.measuring) {
        if curve.is_on(m, None) {
            let mut m = m.clone();
            if curve.grab == Some(Grab::Measure) && curve.measuring.as_ref() == Some(&m) {
                [m.from, m.to] = snap(made, &map, m.from, m.to);
            }
            measure(&painter, curve, &m, |p| map.point(p), &mut taken);
        }
    }
}

/// At the right below the name, because the vessel is in the middle, and the ruler, whose label
/// has to be seen, at the left.
fn warnings(painter: &Painter, rect: Rect, marks: &[String], taken: &mut Vec<Rect>) {
    let width = (rect.width() * 0.34).max(110.0);
    for mark in marks {
        let font = theme::font(11.5);
        let galley = painter.layout(mark.clone(), font, theme::WARN, width);
        let at = pos2(rect.right() - 10.0 - galley.size().x, rect.top() + 8.0);
        let behind = Rect::from_min_size(at, galley.size()).expand2(vec2(4.0, 1.5));
        let there = settle(behind, rect, false, taken);
        painter.rect_filled(there, theme::RADIUS, Color32::from_black_alpha(185));
        painter.galley(at + (there.min - behind.min), galley, theme::WARN);
        taken.push(there);
    }
}

/// Why there is no curved picture.
fn missing(ui: &Ui, curve: &Curve, rect: Rect) {
    let (title, detail, color) = if let Some(e) = curve.curved.failure() {
        let title = "This picture cannot be computed";
        (title, super::curve::sentence(&e.to_string()), theme::ERROR)
    } else if curve.path.is_some() {
        match curve.extent() {
            Err(e) => {
                let title = "This view cannot be shown";
                (title, super::curve::sentence(&e.to_string()), theme::ERROR)
            }
            Ok(_) => ("Computing the picture", String::new(), theme::DIM),
        }
    } else if let (Some(e), 2..) = (curve.path_error, curve.points().len()) {
        let detail = format!("{} Move or remove one of them.", words(e));
        ("No path through these points", detail, theme::ERROR)
    } else {
        let detail = "Click along a vessel or a jaw in the planes, from one end to the other. \
                      Scroll between the clicks.";
        ("No path yet", detail.into(), theme::DIM)
    };
    theme::notice(ui, rect, title, &detail, color);
}

fn parts(painter: &Painter, made: &Made, map: &Map) {
    let visible = painter.clip_rect();
    let area = |p: &Part| {
        let corner = |i: usize| map.point(made.sheet.place([p.columns[i], p.rows[i]]));
        // On whole pixels of the screen, else there are seams between two parts.
        let whole = |p: Pos2| (p * map.scale).round() / map.scale;
        let rect = Rect::from_two_pos(whole(corner(0)), whole(corner(1)));
        rect.intersect(visible)
    };
    for part in made.outside.iter().map(area).filter(Rect::is_positive) {
        painter.rect_filled(part, 0.0, OUTSIDE);
    }
    // Stripes, so that nobody takes it for a colour of the tissue.
    let stroke = Stroke::new(1.0, theme::WARN.gamma_multiply(0.7));
    let mut last = f32::NEG_INFINITY;
    for part in made.folded.iter().map(area).filter(Rect::is_positive) {
        painter.rect_filled(part, 0.0, theme::WARN.gamma_multiply(0.22));
        let at = map.along(part.min);
        if at >= last + 6.0 {
            last = at;
            if map.lies {
                painter.vline(last, part.y_range(), stroke);
            } else {
                painter.hline(part.x_range(), last, stroke);
            }
        }
    }
}

/// The centreline with a scale that follows it, the points, and the positions on it.
fn along(painter: &Painter, curve: &Curve, made: &Made, map: &Map) {
    let view = made.geometry.view();
    let line = drawn_path(made);
    let at = |arc: f64| map.point(made.sheet.place(view.pixel_at(arc)));
    let points: Vec<Pos2> = line.iter().map(|l| map.point(l.1)).collect();
    painter.add(Shape::line(
        points,
        Stroke::new(2.0, planes::SCALE.gamma_multiply(0.35)),
    ));
    let length = made.geometry.path().length().mm();
    // Ticks at least 7 points apart, in steps that are easy to count.
    let points_per_mm = 1.0 / (map.mm * f64::from(map.scale));
    let steps = [1.0, 5.0, 10.0, 50.0, 100.0, 500.0];
    let step = steps.into_iter().find(|s| s * points_per_mm >= 7.0);
    let step = step.unwrap_or(1000.0);
    let count = (length / step).floor() as u32;
    // Fives have a number at each ten of them, so that it is a round one in cm, too.
    let numbered = if [5.0, 50.0, 500.0].contains(&step) {
        10
    } else {
        5
    };
    for i in 0..=count.min(2000) {
        let arc = f64::from(i) * step;
        let p = at(arc);
        if !painter.clip_rect().expand(20.0).contains(p) {
            continue;
        }
        let ahead = at((arc + 0.5).min(length)) - at((arc - 0.5).max(0.0));
        let side = vec2(-ahead.y, ahead.x).normalized();
        let large = i % 5 == 0;
        let half = if large { 5.0 } else { 2.5 };
        let ends = [p - side * half, p + side * half];
        painter.line_segment(ends, Stroke::new(1.0, planes::SCALE.gamma_multiply(0.8)));
        if i % numbered == 0 && step * points_per_mm >= 7.0 {
            // With the unit, as the lengths beside it can have another one than before.
            let text = match length::unit() {
                _ if i == 0 => "0".into(),
                Unit::Cm => format!("{} cm", arc / 10.0),
                Unit::Mm => format!("{arc:.0} mm"),
            };
            let beside = p - side * 8.0;
            let align = match side {
                s if s.y.abs() > s.x.abs() && s.y > 0.0 => Align2::CENTER_BOTTOM,
                s if s.y.abs() > s.x.abs() => Align2::CENTER_TOP,
                s if s.x >= 0.0 => Align2::RIGHT_CENTER,
                _ => Align2::LEFT_CENTER,
            };
            image_text(painter, beside, align, &text, 10.0, planes::SCALE);
        }
    }
    for (i, _) in made.geometry.path().points().iter().enumerate() {
        if let Some(arc) = made.geometry.path().arc_of_point(i) {
            let color = if curve.selected == Some(i) {
                Color32::WHITE
            } else {
                PATH
            };
            painter.circle_filled(at(arc), 2.6, color);
        }
    }
    let rect = map.rect;
    for (name, arc) in NAMES.iter().zip(curve.sections()) {
        let Some(arc) = arc else {
            continue;
        };
        let p = at(arc);
        let main = *name == NAMES[1];
        let color = SECTION;
        let stroke = Stroke::new(if main { 2.0 } else { 1.0 }, color);
        match made.order.shape.kind {
            // A row is the cut through the cross section.
            Kind::Straightened => {
                if map.lies {
                    let third = rect.height() / 3.0;
                    painter.vline(painter.round_to_pixel_center(p.x), rect.y_range(), stroke);
                    let beside = pos2(p.x - 2.0, rect.top() + third);
                    image_text(painter, beside, Align2::RIGHT_CENTER, name, 13.0, color);
                } else {
                    painter.hline(rect.x_range(), painter.round_to_pixel_center(p.y), stroke);
                    // Beside the letters for the direction.
                    let beside = pos2(rect.left() + 56.0, p.y - 1.0);
                    image_text(painter, beside, Align2::LEFT_BOTTOM, name, 13.0, color);
                }
            }
            Kind::Stretched => {
                painter.circle_stroke(p, 5.0, stroke);
                let beside = p + vec2(8.0, 0.0);
                image_text(painter, beside, Align2::LEFT_CENTER, name, 11.0, color);
            }
        }
    }
}

/// The crosshair of the planes in the curved view.
fn crosshair(painter: &Painter, scene: &Scene, made: &Made, map: &Map) {
    let view = made.geometry.view();
    let Some(there) = view.locate(scene.planes.get().crosshair()) else {
        return;
    };
    let voxel = scene.planes.get().grid().smallest_voxel_side();
    let shown = there.depth_mm.abs() <= (view.slab().thickness / 2.0).max(voxel / 2.0);
    let at = map.point(made.sheet.place(there.pixel));
    if !map.rect.contains(at) {
        return;
    }
    if shown {
        for (width, color) in [(2.5, Color32::from_black_alpha(140)), (1.0, theme::TEXT)] {
            painter.circle_stroke(at, 3.5, Stroke::new(width, color));
        }
    } else {
        // Behind or in front of what is shown.
        let color = theme::TEXT.gamma_multiply(0.6);
        for d in [vec2(3.0, 3.0), vec2(3.0, -3.0)] {
            painter.line_segment([at - d, at + d], Stroke::new(1.0, color));
        }
        let text = format!("{} off this surface", short(there.depth_mm.abs()));
        let beside = at + vec2(7.0, 0.0);
        image_text(painter, beside, Align2::LEFT_CENTER, &text, 10.0, color);
    }
}

/// The patient directions of a line to the right.
fn sides(right: Vec3) -> EdgeLabels {
    // Any direction across it will do for the rest of the plane, which is not used.
    let axis = if right[2].abs() < 0.9 {
        [0.0, 0.0, 1.0]
    } else {
        [1.0, 0.0, 0.0]
    };
    let col = cross(axis, right);
    let length = dot(col, col).sqrt().max(1e-9);
    let plane = PlaneGeometry {
        origin: [0.0; 3],
        row_dir: right,
        col_dir: col.map(|v| v / length),
        col_spacing: 1.0,
        row_spacing: 1.0,
    };
    edge_labels(&plane, &UNTURNED)
}

/// Patient directions, only where they are right. In a stretched view left and right are the
/// same everywhere. In a straightened one every row has its own, so they stand at the row of
/// the position. The other two sides follow the path and have none. When the path lies, right
/// is up.
fn letters(
    painter: &Painter,
    curve: &Curve,
    made: &Made,
    map: &Map,
    doubt: bool,
    taken: &mut Vec<Rect>,
) {
    let view = made.geometry.view();
    let row = view.pixel_at(curve.arc)[1];
    let last = f64::from(made.sheet.size[0]) - 1.0;
    let ends = [0.0, last].map(|c| view.to_patient(made.sheet.held([c, row])));
    let [Some(a), Some(b)] = ends else {
        return;
    };
    let to: Vec3 = std::array::from_fn(|i| b[i] - a[i]);
    let length = dot(to, to).sqrt();
    if length < 1e-6 {
        return;
    }
    let labels = sides(to.map(|v| v / length)).doubted(doubt);
    let at = match made.order.shape.kind {
        Kind::Straightened => map.point(made.sheet.place([0.0, row])),
        Kind::Stretched => map.rect.center(),
    };
    let inner = map.rect.shrink(6.0);
    let range = if map.lies {
        map.rect.x_range()
    } else {
        map.rect.y_range()
    };
    if !range.contains(map.along(at)) {
        return;
    }
    let places = if map.lies {
        [
            (
                &labels.left,
                pos2(at.x, inner.bottom()),
                Align2::CENTER_BOTTOM,
            ),
            (&labels.right, pos2(at.x, inner.top()), Align2::CENTER_TOP),
        ]
    } else {
        [
            (&labels.left, pos2(inner.left(), at.y), Align2::LEFT_CENTER),
            (
                &labels.right,
                pos2(inner.right(), at.y),
                Align2::RIGHT_CENTER,
            ),
        ]
    };
    for (text, at, align) in places {
        let galley = painter.layout_no_wrap(text.clone(), theme::font(14.0), theme::ANNOTATION);
        let behind = align.anchor_size(at, galley.size()).expand2(vec2(3.0, 0.0));
        // Sideways they would point to another place of the path.
        let there = settle(behind, map.rect, align != Align2::CENTER_TOP, taken);
        let at = at + (there.min - behind.min);
        painter.rect_filled(there, theme::RADIUS, Color32::from_black_alpha(200));
        image_text(painter, at, align, text, 14.0, theme::ANNOTATION);
        taken.push(there);
    }
}

fn measure(
    painter: &Painter,
    curve: &Curve,
    m: &Measure,
    at: impl Fn([f64; 2]) -> Pos2,
    taken: &mut Vec<Rect>,
) {
    let Some(length) = curve.length_of(m) else {
        return;
    };
    let [a, b] = [m.from, m.to].map(at);
    let is_true = matches!(length, Length::True { .. });
    let color = if is_true { MEASURE } else { theme::WARN };
    if is_true {
        lined(painter, vec![a, b], 1.4, color);
    } else {
        let stroke = Stroke::new(1.2, color);
        painter.extend(Shape::dashed_line(&[a, b], stroke, 3.0, 4.0));
    }
    for p in [a, b] {
        painter.circle_filled(p, 2.5, color);
    }
    let text = if is_true {
        length.text()
    } else {
        "Not true here".to_owned()
    };
    // Beside the lower end, inside the picture, and on no letter and no other text.
    let rect = painter.clip_rect().shrink(4.0);
    let end = if a.y > b.y { a } else { b };
    let size = painter
        .layout_no_wrap(text.clone(), theme::font(12.0), color)
        .size();
    let x = (end.x + 8.0).min(rect.right() - size.x).max(rect.left());
    let y = (end.y + 5.0).min(rect.bottom() - size.y).max(rect.top());
    let behind = Rect::from_min_size(pos2(x, y), size).expand(2.0);
    let behind = clear_of(behind, painter.clip_rect(), taken);
    painter.rect_filled(behind, theme::RADIUS, Color32::from_black_alpha(170));
    let at = behind.shrink(2.0).min;
    image_text(painter, at, Align2::LEFT_TOP, &text, 12.0, color);
    taken.push(behind);
}

/// The nearest place for a text, below or above, that meets nothing.
fn clear_of(text: Rect, image: Rect, taken: &[Rect]) -> Rect {
    let free =
        |r: &Rect| image.contains_rect(*r) && !taken.iter().any(|t| t.shrink(0.5).intersects(*r));
    let tries = [false, true].map(|up| settle(text, image, up, taken));
    let far = |r: &Rect| r.min.distance(text.min);
    let found = tries.into_iter().filter(free);
    let found = found.min_by(|a, b| far(a).total_cmp(&far(b)));
    found.unwrap_or(text)
}

fn values(scene: &Scene, point: Option<Vec3>) -> Vec<(String, Color32)> {
    let volume = scene.base.volume.as_ref();
    let sample = point.and_then(|p| volume?.sample(p));
    let sample = sample.map(|s| (reading(&s), theme::ANNOTATION));
    sample.into_iter().collect()
}

/// The value of a slab, as the picture at rest shows it.
fn slab_value(
    scene: &Scene,
    made: &Made,
    slab: CurvedSlab,
    pixel: [f64; 2],
) -> Vec<(String, Color32)> {
    let point = made.geometry.view().to_patient(pixel);
    let sample = point.and_then(|p| scene.base.volume.as_ref()?.sample(p));
    let [column, row] = pixel.map(f64::round);
    let [width, height] = made.sheet.size.map(f64::from);
    let within = column >= 0.0 && row >= 0.0 && column < width && row < height;
    let Some(sample) = sample.filter(|_| within && !made.draft) else {
        return Vec::new();
    };
    let value = f64::from(made.values[(row * width + column) as usize]);
    let factor = scene.base.volume.as_ref().and_then(|v| v.suv_factor());
    let suv = factor.map(|f| value * f);
    let name = format!("{} of the slab:", planes::mode_name(slab.mode));
    let shown = reading(&viewer_mpr::Sample {
        value,
        suv,
        ..sample
    });
    vec![(name, theme::DIM), (shown, theme::ANNOTATION)]
}

#[allow(clippy::too_many_arguments)]
fn curved_corners(
    painter: &Painter,
    scene: &Scene,
    curve: &Curve,
    (made, map): (&Made, &Map),
    response: &Response,
    [title, slab, at]: [&str; 3],
    input: &Input,
    taken: &mut Vec<Rect>,
) {
    let rect = map.rect;
    crosshair(painter, scene, made, map);
    let plain = |text: &str| (text.to_owned(), theme::ANNOTATION);
    let [width, height] = [rect.width(), rect.height()].map(|v| (v * map.scale).round());
    let size = if rect.width() < 340.0 { 10.5 } else { 12.0 };
    let mut lines = Vec::new();
    if let Some(who) = input.patient {
        let who = planes::who_lines(painter, who, size, rect);
        lines.extend(who.iter().map(|w| plain(w)));
    }
    lines.push(plain(&scene.base.name));
    planes::write_on(
        painter,
        rect,
        &lines,
        (Align2::RIGHT_TOP, size),
        taken,
        true,
    );
    let mut lines = vec![
        plain(title),
        plain(&format!("View size: {width} x {height}")),
    ];
    if let Some(unit) = scene.base.unit() {
        lines.push(plain(&unit.window(scene.base.look.window)));
    }
    if let [Some(a), Some(b), Some(c)] = curve.sections() {
        for (name, mm) in [("A-B", b - a), ("B-C", c - b), ("A-C", c - a)] {
            lines.push(plain(&format!("{name}: {:.2} cm", mm / 10.0)));
        }
    }
    planes::write_on(painter, rect, &lines, (Align2::LEFT_TOP, size), taken, true);
    let view = made.geometry.view();
    let pointer = response.hover_pos().map(|p| map.place(p));
    let pixel = pointer.map(|p| made.sheet.pixel_of(p));
    let mut lines = match (pixel, view.slab()) {
        (Some(pixel), of) if of.thickness > 0.0 => slab_value(scene, made, of, pixel),
        _ => values(scene, pixel.and_then(|p| view.to_patient(p))),
    };
    lines.extend([plain(slab), plain(at)]);
    planes::write_on(
        painter,
        rect,
        &lines,
        (Align2::LEFT_BOTTOM, size),
        taken,
        true,
    );

    // Along the picture there is no common scale: that is on the centreline.
    let what = match made.order.shape.kind {
        Kind::Straightened => "across",
        Kind::Stretched => "along this scale",
    };
    let across = Some(1.0 / map.mm / f64::from(map.scale));
    let per_mm = if map.lies {
        [None, across]
    } else {
        [across, None]
    };
    planes::rulers(painter, rect, per_mm, what, taken);
}

// Cross sections

/// What the planes of the MPR window need to draw a cross section.
pub fn section_output(
    scene: &Scene,
    curve: &Curve,
    which: usize,
    size: [u32; 2],
) -> Option<ViewOutput> {
    let section = curve.section(which, size)?;
    let mut out = scene.planes.output(View::Axial);
    (out.plane, out.size) = (section.plane, section.size);
    (out.draw.geometry, out.draw.size) = (section.plane, section.size);
    out.draw.slab.thickness = 0.0;
    out.draw.slab.samples = Samples::ONE;
    out.labels = edge_labels(&section.plane, &UNTURNED);
    Some(out)
}

/// Pixels of a cross section and millimetres from its middle.
fn section_mm(out: &ViewOutput, pixel: [f64; 2]) -> [f64; 2] {
    std::array::from_fn(|i| {
        (pixel[i] - (f64::from(out.size[i]) - 1.0) / 2.0) * out.plane.col_spacing
    })
}

fn section_pixel(out: &ViewOutput, mm: [f64; 2]) -> [f64; 2] {
    std::array::from_fn(|i| mm[i] / out.plane.col_spacing + (f64::from(out.size[i]) - 1.0) / 2.0)
}

pub fn section_mouse(
    ui: &Ui,
    scene: &mut Scene,
    curve: &mut Curve,
    which: usize,
    out: Option<&ViewOutput>,
    rect: Rect,
) -> Response {
    let id = ui.scope_id().with(("section", which));
    let response = ui.interact(rect, id, Sense::click_and_drag());
    let Some(out) = out else {
        return response;
    };
    let place = Place {
        rect,
        scale: ui.pixels_per_point(),
    };
    if response.hovered() {
        let factor = f64::from(ui.input(|i| i.zoom_delta()));
        if factor != 1.0 {
            field_by(curve, factor);
        }
        let steps = wheel_steps(ui, curve);
        if steps != 0.0 {
            let step = scene.planes.get().grid().smallest_voxel_side();
            curve.go(scene, curve.arc + steps * step, None);
        }
    }
    let by = response.drag_delta();
    if response.drag_started() {
        let keys = ui.input(|i| i.modifiers);
        let other = Drag::of_button(&response).or(Drag::held(keys));
        curve.section_drag = other;
    }
    let other = curve.section_drag;
    if curve.tool == Tool::Measure && other.is_none() {
        if response.drag_started_by(PointerButton::Primary) {
            let from = ui.input(|i| i.pointer.press_origin());
            let from = place.pixel(from.unwrap_or(rect.center()));
            curve.begin_measure(Some(which), section_mm(out, from));
        }
        if let (Some(at), Some(m)) = (response.interact_pointer_pos(), &mut curve.measuring)
            && response.dragged()
        {
            m.to = section_mm(out, place.pixel(at.clamp(rect.min, rect.max)));
        }
        if response.drag_stopped() {
            curve.end_measure();
        }
    } else if response.dragged() && by != egui::Vec2::ZERO {
        match other.unwrap_or(scene.tool) {
            Drag::Levels => scene.windowed().look.drag(by.x.into(), by.y.into()),
            Drag::Zoom => field_by(curve, planes::zoomed_by(by)),
            Drag::Next => {
                curve.wheel += by.y / planes::POINTS_PER_SLICE;
                let steps = whole_steps(curve);
                let step = scene.planes.get().grid().smallest_voxel_side();
                curve.go(scene, curve.arc + steps * step, None);
            }
            // The path stays in the middle.
            Drag::Move | Drag::Turn => {}
        }
    } else if response.clicked()
        && curve.tool != Tool::View
        && let (Some(at), Some(arc)) = (response.interact_pointer_pos(), curve.sections()[which])
    {
        let [c, r] = place.pixel(at);
        let point = out.plane.pixel_to_patient(c, r);
        curve.go(scene, arc, Some(point));
    }
    response
}

/// Zooms the cross sections, about the path.
fn field_by(curve: &mut Curve, factor: f64) {
    let field = curve.field_mm / factor;
    curve.field_mm = field.clamp(*FIELD_MM.start(), *FIELD_MM.end());
}

/// One cross section. `out` is None beyond an end of the path.
pub fn section(
    ui: &Ui,
    scene: &Scene,
    curve: &Curve,
    which: usize,
    out: Option<&ViewOutput>,
    response: &Response,
    input: &Input,
) {
    let rect = response.rect;
    let painter = ui.painter_at(rect);
    let name = NAMES[which];
    let arc = curve.sections()[which];
    let title = arc.map_or(name.into(), |arc| format!("{name}  {}", short(arc)));
    response.widget_info(|| {
        let text = format!("Cross section {title}");
        WidgetInfo::labeled(Role::Image, true, text)
    });
    let picture = &curve.cross[which];
    let paint = input.gfx.zip(scene.looks()).filter(|_| out.is_some());
    let paint = paint.and_then(|(gfx, looks)| picture.paint(gfx, rect, looks));
    let error = picture.error();
    match paint.filter(|_| error.is_none()) {
        Some(paint) => {
            painter.add(egui_wgpu::Callback::new_paint_callback(rect, paint));
        }
        None => {
            painter.rect_filled(rect, 0.0, theme::IMAGE);
        }
    }
    if let Some(e) = error {
        let title = "This cross section cannot be shown";
        theme::notice(ui, rect, title, &e.to_string(), theme::ERROR);
        return;
    }
    let Some(out) = out else {
        if curve.path.is_some() {
            theme::notice(ui, rect, name, "Beyond the end of the path", theme::DIM);
        }
        return;
    };
    if scene.bare {
        return;
    }
    let place = Place {
        rect,
        scale: ui.pixels_per_point(),
    };
    let at = |mm: [f64; 2]| place.point(section_pixel(out, mm));
    let middle = at([0.0; 2]);
    let mut taken = input.taken.clone();
    taken.retain(|t| t.intersects(rect));
    let labels = out.labels.clone().doubted(scene.sides_unknown());
    let sides = section_letters(&painter, &labels, rect, &mut taken);
    // The cut of the straightened view.
    if which == 1 && curve.shape.kind == Kind::Straightened {
        let stroke = Stroke::new(1.0, SECTION.gamma_multiply(0.7));
        let length = (rect.width() * 0.12).min(24.0);
        let (left, right) = (sides[0].right() + 3.0, sides[1].left() - 3.0);
        // Not into the vessel in a narrow one.
        let length = length.min((right - left) / 4.0).max(0.0);
        painter.hline(left..=left + length, middle.y, stroke);
        painter.hline(right - length..=right, middle.y, stroke);
    }
    for d in [vec2(3.5, 0.0), vec2(0.0, 3.5)] {
        painter.line_segment([middle - d, middle + d], Stroke::new(1.0, PATH));
    }
    if input.text {
        // The letters for the directions need the room of a small view.
        let title = if rect.width() < 130.0 {
            name.to_owned()
        } else {
            title
        };
        let title = [(title, SECTION)];
        let corner = (Align2::LEFT_TOP, 10.5);
        let title = planes::write(&painter, rect, &title, corner.0, corner.1, &mut taken);
        if let Some(who) = input.patient {
            let free = free_for_who(&sides, title);
            let lines = section_who(&painter, who, rect.width() - 2.0 * planes::MARGIN, free);
            let lines: Vec<_> = lines.into_iter().map(|w| (w, theme::ANNOTATION)).collect();
            planes::write(&painter, rect, &lines, corner.0, corner.1, &mut taken);
        }
        let pointer = response.hover_pos().map(|p| place.pixel(p));
        let point = pointer.map(|[c, r]| out.plane.pixel_to_patient(c, r));
        let lines = values(scene, point);
        planes::write(
            &painter,
            rect,
            &lines,
            Align2::LEFT_BOTTOM,
            10.5,
            &mut taken,
        );
        let bar = planes::bar(&painter, out, rect.shrink(6.0), place, 10.5);
        taken.extend(bar);
    }
    for m in curve.measures.iter().chain(&curve.measuring) {
        if curve.is_on(m, Some(which)) {
            measure(&painter, curve, m, at, &mut taken);
        }
    }
}

/// The directions round a small picture, without a ground, which would cover the vessel. Gives
/// the places of those at the left, the right and above.
fn section_letters(
    painter: &Painter,
    labels: &EdgeLabels,
    rect: Rect,
    taken: &mut Vec<Rect>,
) -> [Rect; 3] {
    let size = if rect.width() < 260.0 { 12.0 } else { 14.0 };
    let inner = rect.shrink(5.0);
    let letters = [
        (&labels.left, Align2::LEFT_CENTER),
        (&labels.right, Align2::RIGHT_CENTER),
        (&labels.top, Align2::CENTER_TOP),
        (&labels.bottom, Align2::CENTER_BOTTOM),
    ];
    let places = letters.map(|(text, align)| {
        let at = align.pos_in_rect(&inner);
        let galley = painter.layout_no_wrap(text.clone(), theme::font(size), theme::ANNOTATION);
        let there = align.anchor_size(at, galley.size());
        let there = settle(there, rect, align != Align2::CENTER_TOP, taken);
        let at = align.pos_in_rect(&there);
        image_text(painter, at, align, text, size, theme::ANNOTATION);
        taken.push(there);
        there
    });
    [places[0], places[1], places[2]]
}

/// The height that is free for a text at the left, from below the letter above and the title to
/// the letter at the side, with the gaps that a text keeps to others.
fn free_for_who(sides: &[Rect; 3], title: Rect) -> f32 {
    sides[0].top() - sides[2].bottom().max(title.bottom()) - 6.0
}

/// Whose cross section it is, in the lines that are free. The whole name goes before all else.
/// Where it has no room it is cut with a sign: half a name could be that of somebody else.
fn section_who(painter: &Painter, who: &[String; 3], width: f32, height: f32) -> Vec<String> {
    const SIZE: f32 = 10.5;
    let most = (height / (SIZE + 3.0)).max(0.0) as usize;
    let whole = |text: &str| whole_lines(painter, text, SIZE, width);
    let mut lines = whole(&who[0]);
    if lines.len() > most {
        let cut = planes::cut(painter, &who[0], SIZE, width);
        return (most > 0).then_some(cut).into_iter().collect();
    }
    for more in &who[1..] {
        let more = whole(more);
        if lines.len() + more.len() > most {
            break;
        }
        lines.extend(more);
    }
    lines
}

/// Makes the pictures of the cross sections for this frame.
pub fn update_sections(
    scene: &Scene,
    curve: &mut Curve,
    outs: &[Option<ViewOutput>],
    gfx: &Arc<Gfx>,
    ctx: &egui::Context,
) {
    for (picture, out) in curve.cross.iter_mut().zip(outs) {
        match out.as_ref().and_then(|out| scene.wanted(gfx, out)) {
            Some(wanted) => picture.update(gfx, wanted, 3, false, ctx),
            None => picture.clear(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_whole_or_says_that_it_is_cut() {
        egui::__run_test_ui(|ui| {
            let painter = ui.painter();
            let who = |name: &str| [name, "EX-5000", "6 Jun 1960, O"].map(str::to_owned);
            for name in [
                "Example, Curved",
                "Example-Longer, Curved Middle Names",
                "Ng, A",
            ] {
                for width in [60.0, 86.0, 140.0, 400.0] {
                    for height in [5.0, 15.0, 29.0, 45.0, 120.0] {
                        let lines = section_who(painter, &who(name), width, height);
                        assert!(lines.len() as f32 * 13.5 <= height, "{lines:?}");
                        let all = lines.join(" ");
                        let bare = |s: &str| s.replace(' ', "");
                        let whole = bare(&all).starts_with(&bare(name));
                        let marked = lines.len() == 1 && all.ends_with('…');
                        assert!(lines.is_empty() || whole || marked, "{name}: {lines:?}");
                    }
                }
            }
            // One line is enough for the usual one.
            let lines = section_who(painter, &who("Example, Curved"), 140.0, 15.0);
            assert_eq!(lines, ["Example, Curved"]);
        });
    }

    #[test]
    fn names_in_small_cross_sections_lie_on_no_letter() {
        egui::__run_test_ui(|ui| {
            for height in [70.0, 90.0, 108.0, 118.0, 150.0, 220.0] {
                let rect = Rect::from_min_size(pos2(600.0, 300.0), vec2(110.0, height));
                let painter = ui.painter_at(rect);
                let [left, right, top, bottom] = ["HAL", "FPR", "HRP", "FLA"].map(str::to_owned);
                let labels = EdgeLabels {
                    left,
                    right,
                    top,
                    bottom,
                };
                let mut taken = Vec::new();
                let sides = section_letters(&painter, &labels, rect, &mut taken);
                let title = [("B".to_owned(), SECTION)];
                let (at, size) = (Align2::LEFT_TOP, 10.5);
                let title = planes::write(&painter, rect, &title, at, size, &mut taken);
                let who = ["Example, Curved", "EX-5000", "6 Jun 1960, O"].map(str::to_owned);
                let free = free_for_who(&sides, title);
                let lines = section_who(&painter, &who, 110.0 - 2.0 * planes::MARGIN, free);
                assert_eq!(lines.is_empty(), height < 95.0, "{height}: {lines:?}");
                let lines: Vec<_> = lines.into_iter().map(|w| (w, SECTION)).collect();
                planes::write(&painter, rect, &lines, at, size, &mut taken);
                for (i, a) in taken.iter().enumerate() {
                    for b in &taken[i + 1..] {
                        assert!(!a.shrink(0.6).intersects(*b), "{height}: {a:?} {b:?}");
                    }
                }
            }
        });
    }

    #[test]
    fn lengths_do_not_cover_the_letters() {
        egui::__run_test_ui(|ui| {
            for side in [102.0, 150.0, 260.0] {
                let rect = Rect::from_min_size(pos2(600.0, 300.0), vec2(side, side));
                let painter = ui.painter_at(rect);
                let labels = EdgeLabels {
                    left: "PRF".into(),
                    right: "ALH".into(),
                    top: "FL".into(),
                    bottom: "HR".into(),
                };
                let mut taken = Vec::new();
                section_letters(&painter, &labels, rect, &mut taken);
                assert_eq!(taken.len(), 4);
                // As the length of a line across the middle.
                let text = Rect::from_min_size(rect.center() + vec2(-8.0, 5.0), vec2(80.0, 16.0));
                let there = clear_of(text, rect, &taken);
                assert!(rect.contains_rect(there), "{side}: {there:?}");
                let free = taken.iter().all(|t| !t.shrink(0.5).intersects(there));
                assert!(free, "{side}: {there:?} covers a letter");
            }
        });
    }

    #[test]
    fn only_the_point_under_the_pointer_has_its_number_beside_the_path() {
        let points = [pos2(0.0, 0.0), pos2(30.0, 0.0), pos2(60.0, 30.0)];
        assert_eq!(point_near(&points, pos2(33.0, 2.0)), Some(1));
        assert_eq!(point_near(&points, pos2(45.0, 14.0)), None);
        for i in 0..points.len() {
            let away = points[i] + beside_path(&points, i) * 16.0;
            for w in points.windows(2) {
                assert!(planes::distance(away, w[0], w[1]) > 12.0, "point {i}");
            }
        }
        assert!(beside_path(&points[..1], 0).length() > 0.9);
    }

    #[test]
    fn letters_of_a_row() {
        assert_eq!(sides([1.0, 0.0, 0.0]).right, "L");
        assert_eq!(sides([1.0, 0.0, 0.0]).left, "R");
        assert_eq!(sides([0.0, 0.0, 1.0]).right, "H");
        assert_eq!(sides([0.0, -1.0, 0.0]).right, "A");
    }
}
