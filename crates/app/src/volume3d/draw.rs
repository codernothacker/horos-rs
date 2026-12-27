//! The picture, what is written and drawn on it, and the mouse. Everything on the picture
//! follows [`Scene::seen`], the camera of the picture that is on the screen.

use super::Wheel;
use super::appearance::side_at;
use super::crop::{self, Side};
use super::gpu::{Gfx, Picture};
use super::scene::{DRAFT, Grab, Marked, Mode, Outline, Scene, Tool};
use super::stereo::How;
use crate::mpr::draw::who_lines;
use crate::theme;
use crate::theme::font;
use crate::toolbar::floating::settle;
use eframe::egui::{
    self, Align2, Color32, CursorIcon, Painter, PointerButton, Pos2, Rect, Response, Role, Sense,
    Stroke, StrokeKind, Ui, WidgetInfo, pos2, vec2,
};
use eframe::egui_wgpu;
use std::sync::Arc;
use viewer_engine::{ViewTransform, scale_bar};
use viewer_render::Glass;

/// Points of a trackpad that count as one step of a wheel, as in the other views.
const POINTS_PER_STEP: f32 = 12.0;
/// Larger by one step of the wheel.
const STEP: f64 = 1.1;
/// Degrees of a turn by one step of the wheel.
const TURN: f64 = 5.0;
/// How near the pointer has to be to a handle, in points.
const NEAR: f32 = 10.0;

pub struct Input<'a> {
    pub gfx: Option<&'a Arc<Gfx>>,
    /// Text in the corners, and who the patient is.
    pub text: bool,
    pub patient: Option<&'a [String; 3]>,
    /// Places of what floats above the picture.
    pub taken: Vec<Rect>,
}

/// Pixels of the picture and points of the window.
#[derive(Clone, Copy, Debug)]
pub(super) struct Place {
    pub rect: Rect,
    scale: f32,
}

impl Place {
    /// Where the picture is that is shown: all of `rect`, or its middle while one of another
    /// size waits for the next. It is never distorted.
    pub fn of(scene: &Scene, rect: Rect, scale: f32) -> Self {
        let (now, then) = (scene.size(), scene.seen_size());
        if now == then {
            return Self { rect, scale };
        }
        let [now, then] = [now, then].map(|s| vec2(s[0] as f32, s[1] as f32).max(vec2(1.0, 1.0)));
        let grown = (now.x / then.x).min(now.y / then.y);
        // On whole pixels, like every picture.
        let size = (then * grown).round().max(vec2(1.0, 1.0));
        let corner = ((now - size) / 2.0).floor();
        let rect = Rect::from_min_size(rect.min + corner / scale, size / scale);
        Self {
            rect,
            scale: then.x / rect.width(),
        }
    }

    /// Pixel centres are whole numbers.
    pub fn point(&self, pixel: [f64; 2]) -> Pos2 {
        self.rect.min + vec2(pixel[0] as f32 + 0.5, pixel[1] as f32 + 0.5) / self.scale
    }

    pub fn pixel(&self, point: Pos2) -> [f64; 2] {
        let d = (point - self.rect.min) * self.scale;
        [d.x - 0.5, d.y - 0.5].map(f64::from)
    }
}

#[cfg(test)]
pub fn shown_in(scene: &Scene, rect: Rect, scale: f32) -> Rect {
    Place::of(scene, rect, scale).rect
}

/// Where a pixel of the picture is on the screen.
#[cfg(test)]
pub fn spot(scene: &Scene, pixel: [f64; 2]) -> Pos2 {
    scene.drawn_at.expect("it was drawn").point(pixel)
}

/// Text that stays readable on any image.
pub(super) fn image_text(
    painter: &Painter,
    at: Pos2,
    align: Align2,
    text: &str,
    size: f32,
    color: Color32,
) -> Rect {
    let galley = painter.layout_no_wrap(text.to_owned(), font(size), color);
    let rect = align.anchor_size(at, galley.size());
    let px = 1.0 / painter.pixels_per_point();
    let shadow = Color32::from_black_alpha(230);
    for (x, y) in [(1.0, 1.0), (-1.0, 1.0), (1.0, -1.0), (-1.0, -1.0)] {
        painter.galley_with_override_text_color(rect.min + vec2(x, y) * px, galley.clone(), shadow);
    }
    painter.galley(rect.min, galley, color);
    rect
}

/// The sides of the crop box that can be moved: where the handle is, and [`crop::along`].
fn handles(scene: &Scene, place: Place) -> Vec<(Side, Pos2, [f64; 2])> {
    if !scene.crop.on {
        return Vec::new();
    }
    let (camera, size) = (scene.seen(), scene.seen_size());
    let handle = |side: Side| {
        let way = crop::along(&scene.crop, side, &scene.whole, &camera, size)?;
        let middle = scene.crop.middle(side, &scene.whole);
        let pixel = camera.pixel_of(size, middle).ok()??;
        let scale = f64::from(place.scale);
        Some((side, place.point(pixel), way.map(|v| v / scale)))
    };
    Side::ALL.into_iter().filter_map(handle).collect()
}

fn handle_at(scene: &Scene, place: Place, at: Pos2) -> Option<(Side, [f64; 2])> {
    handles(scene, place)
        .into_iter()
        .map(|(side, p, way)| (p.distance(at), side, way))
        .filter(|h| h.0 <= NEAR)
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, side, way)| (side, way))
}

/// The mouse, before the picture is made, so that it answers in this frame. The picture of the
/// right eye can be beside `rect`.
pub fn mouse(
    ui: &Ui,
    scene: &mut Scene,
    rect: Rect,
    right: Option<Rect>,
    gfx: Option<&Arc<Gfx>>,
    way: Wheel,
) -> Response {
    let place = Place {
        rect,
        scale: ui.pixels_per_point(),
    };
    // Where things are in the picture that the user sees.
    let seen = Place::of(scene, rect, place.scale);
    // And where they were when the user aimed: `rect` can be another one since then.
    let before = scene.drawn_at.unwrap_or(seen);
    let id = ui.scope_id().with("view3d");
    let whole = right.map_or(rect, |r| r.union(rect));
    let response = ui.interact(whole, id, Sense::click_and_drag());
    // A point of the right picture is the same one of the left.
    let left = |p: Pos2| match right {
        Some(r) if p.x >= r.left() => p - (r.min - rect.min),
        _ => p,
    };
    if response.drag_started() || response.clicked() {
        // The user goes on with it, so there is no need to say that it was kept.
        scene.as_left = false;
    }
    if response.drag_started() {
        let from = ui.input(|i| i.pointer.press_origin());
        let from = left(from.unwrap_or(rect.center()));
        let keys = ui.input(|i| i.modifiers);
        let zoom = Grab::Zoom(place.pixel(from));
        // As in all windows of the program, which follow Horos.
        scene.grab = Some(if response.drag_started_by(PointerButton::Middle) {
            Grab::Pan
        } else if !response.drag_started_by(PointerButton::Primary) {
            zoom
        } else if let Some((side, way)) = handle_at(scene, seen, from) {
            Grab::Side {
                side,
                from: scene.crop.get(side),
                pointer: [from.x, from.y].map(f64::from),
                way,
            }
        } else if keys.command || keys.ctrl {
            match (keys.alt, keys.shift) {
                (true, _) => Grab::Turn,
                (_, true) => Grab::Roll,
                _ => Grab::Pan,
            }
        } else if keys.shift {
            zoom
        } else if keys.alt {
            Grab::Window
        } else {
            match scene.tool {
                Tool::Turn | Tool::Connected | Tool::Length | Tool::Point => Grab::Turn,
                // An outline belongs to one view, and here are two.
                Tool::Scissor if scene.stereo.is_on() => Grab::Turn,
                Tool::Window => Grab::Window,
                Tool::Pan => Grab::Pan,
                Tool::Zoom => zoom,
                Tool::Roll => Grab::Roll,
                Tool::Scissor => {
                    scene.outline = Some(Outline {
                        seen: scene.view(),
                        points: vec![seen.pixel(from)],
                    });
                    Grab::Outline
                }
            }
        });
    }
    if let Some(grab) = scene.grab {
        let pointer = response.interact_pointer_pos().map(left);
        drag(
            ui,
            scene,
            grab,
            (place, seen),
            (response.drag_delta(), pointer),
        );
        if response.drag_stopped() || !response.is_pointer_button_down_on() {
            scene.grab = None;
        }
    }
    // Another view has another outline, and a click has none.
    let view = scene.view();
    let done = scene.grab != Some(Grab::Outline);
    let useless = |o: &Outline| o.seen != view || done && o.points.len() < 3;
    if scene.outline.as_ref().is_some_and(useless) {
        scene.outline = None;
    }
    if ui.input(|i| i.pointer.primary_pressed()) {
        let at = ui.input(|i| i.pointer.press_origin());
        let at = at.filter(|at| response.contains_pointer() && before.rect.contains(*at));
        let at = at.filter(|at| side_at(scene, *at).is_none());
        scene.press(at.map(|at| before.pixel(at)));
    }
    let clicked = response.interact_pointer_pos();
    let clicked = clicked.filter(|_| response.clicked());
    if let Some(from) = clicked.and_then(|at| side_at(scene, at)) {
        scene.look_from(from);
    } else if response.clicked()
        && !scene.stereo.is_on()
        && let (Some(at), Some(gfx)) = (response.interact_pointer_pos(), gfx)
        && handle_at(scene, before, at).is_none()
    {
        scene.pick(gfx);
    }
    let Some(pointer) = response.hover_pos().map(left) else {
        return response;
    };
    let steps = wheel(ui);
    let pinch = f64::from(ui.input(|i| i.zoom_delta()));
    if scene.endo.is_some() {
        if steps != 0.0 {
            scene.fly_by(steps);
        }
        if let Some(endo) = scene.endo.as_mut().filter(|_| pinch != 1.0) {
            endo.set_angle(endo.pose.size / pinch);
        }
        return response;
    }
    if steps != 0.0 && way == Wheel::Turn {
        // Away from the user the front goes to the left, as in Horos.
        scene.turn_level(-steps * TURN);
    }
    let steps = if way == Wheel::Zoom { steps } else { 0.0 };
    let factor = STEP.powf(steps) * pinch;
    if factor != 1.0 {
        scene.zoom_at(factor, place.pixel(pointer));
    }
    if scene.grab.is_none() && side_at(scene, pointer).is_some() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    } else if scene.grab.is_none() && handle_at(scene, seen, pointer).is_some() {
        ui.ctx().set_cursor_icon(CursorIcon::Grab);
    }
    response
}

/// Steps of the wheel, away from the user.
pub fn wheel(ui: &Ui) -> f64 {
    let mut steps = 0.0;
    // Raw events: egui spreads a notch over several frames, and each would need a picture.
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
                steps += match unit {
                    egui::MouseWheelUnit::Point => delta.y / POINTS_PER_STEP,
                    egui::MouseWheelUnit::Line => delta.y,
                    egui::MouseWheelUnit::Page => delta.y * 5.0,
                };
            }
        }
    });
    f64::from(steps.clamp(-20.0, 20.0))
}

fn drag(
    ui: &Ui,
    scene: &mut Scene,
    grab: Grab,
    (place, seen): (Place, Place),
    (by, pointer): (egui::Vec2, Option<Pos2>),
) {
    if by == egui::Vec2::ZERO {
        return;
    }
    let Some(pointer) = pointer else {
        return;
    };
    let pixels = [by.x, by.y].map(|v| f64::from(v * place.scale));
    match grab {
        Grab::Turn => scene.turn(pixels),
        Grab::Roll => {
            let center = place.rect.center();
            let angle = |p: Pos2| f64::from((p - center).angle());
            let turn = angle(pointer) - angle(pointer - by);
            // The short way round.
            let half = std::f64::consts::PI;
            scene.roll((turn + half).rem_euclid(2.0 * half) - half);
        }
        Grab::Window => scene.drag_window(by.x.into(), by.y.into()),
        Grab::Pan => scene.pan(pixels),
        Grab::Outline => {
            if let Some(outline) = &mut scene.outline {
                outline.add(seen.pixel(pointer));
            }
            return;
        }
        // Up is ahead, and a step is as long as one of the wheel.
        Grab::Zoom(_) if scene.endo.is_some() => scene.fly_by(-f64::from(by.y) * 0.1),
        Grab::Zoom(at) => scene.zoom_at((-f64::from(by.y) * 0.01).exp(), at),
        Grab::Side {
            side,
            from,
            pointer: start,
            way,
        } => {
            let now = [pointer.x, pointer.y].map(f64::from);
            let by = [now[0] - start[0], now[1] - start[1]];
            scene.set_side(side, from + crop::moved(way, by));
        }
    }
    if !matches!(grab, Grab::Window) {
        ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
    }
}

/// Draws the picture and everything on it.
pub fn view(ui: &Ui, scene: &Scene, rect: Rect, response: &Response, input: &Input) {
    let place = Place::of(scene, rect, ui.pixels_per_point());
    let title = scene.title();
    let marks = marks_now(scene);
    response.widget_info(|| {
        let mut text = title.clone();
        for mark in &marks {
            text += &format!(". {mark}");
        }
        WidgetInfo::labeled(Role::Image, true, text)
    });
    let painter = ui.painter_at(rect);
    let picture = &scene.picture;
    let paint = |picture: &Picture| {
        let gfx = input.gfx?;
        picture.paint(gfx, place.rect, scene.looks(picture))
    };
    // One over the other, each only in the colours of its eye. They begin on black.
    let coloured = scene.stereo.how == How::RedCyan;
    let mut other = None;
    let mut paint_left = paint(picture);
    if coloured {
        paint_left = paint_left.map(|p| p.behind(Glass::Red));
        other = paint(&scene.right.picture).map(|p| p.behind(Glass::Cyan));
    }
    let paint = paint_left;
    let error = scene.picture_error();
    if coloured || paint.is_none() || error.is_some() || place.rect != rect {
        painter.rect_filled(rect, 0.0, theme::IMAGE);
    }
    let has_picture = paint.is_some() && error.is_none();
    if let Some(paint) = paint {
        for paint in std::iter::once(paint).chain(other) {
            painter.add(egui_wgpu::Callback::new_paint_callback(place.rect, paint));
        }
    }
    if let Some(error) = error {
        let title = "The volume cannot be shown like this";
        theme::notice(ui, rect, title, &error.to_string(), theme::ERROR);
    }
    if scene.bare {
        scene.cube_at.set(None);
        return;
    }
    // Without a GPU, in tests, there is never a picture.
    if has_picture || input.gfx.is_none() {
        crop_box(&painter, scene, place);
        marker(&painter, scene, place);
        outline(&painter, scene, place);
    }
    let mut taken = input.taken.clone();
    taken.retain(|t| t.intersects(rect));
    let (below, first) = (painter.add(egui::Shape::Noop), taken.len());
    if input.text {
        let zoom = match &scene.endo {
            Some(endo) => format!("Angle of view: {:.0}°", endo.pose.size),
            None => format!("Zoom: {:.0}%", scene.zoom() * 100.0),
        };
        let who = input
            .patient
            .map(|w| who_lines(&painter, w, text_size(rect), rect));
        let mut right = who.unwrap_or_default();
        right.extend(names(scene, input.gfx.is_some()));
        let marked = scene.marked_text().into_iter().collect();
        let preset = &scene.curve.name;
        let named = scene.seen_mode() == Mode::Volume && !preset.is_empty();
        let left = match named {
            true => vec![format!("{title}. {preset}"), zoom],
            false => vec![title.clone(), zoom],
        };
        corners(&painter, scene, rect, left, right, marked, &mut taken);
    }
    letters(&painter, scene, rect, &mut taken);
    scale(&painter, scene, place, rect, &mut taken);
    banner(&painter, rect, &marks, &mut taken);
    scene.paint_legend(&painter, rect, input.patient.is_some(), &mut taken);
    super::appearance::plates(&painter, scene, below, &taken[first..]);
    let cube = super::appearance::cube(&painter, scene, rect, &mut taken);
    // Two of them would have to be told apart.
    scene.cube_at.set(cube.filter(|_| !scene.stereo.is_on()));
    if has_picture || input.gfx.is_none() {
        let pointer = response.hover_pos();
        scene.paint_measures(
            &painter,
            place,
            input.patient.is_some(),
            pointer,
            &mut taken,
        );
    }
    if let Some(part) = picture.progress() {
        // The picture gets better: a thin line that is in nobody's way.
        let end = rect.left() + rect.width() * part;
        let line = Rect::from_min_max(
            pos2(rect.left(), rect.bottom() - 2.0),
            pos2(end, rect.bottom()),
        );
        painter.rect_filled(line, 0.0, theme::ACCENT);
    }
}

/// Of the series that are to be seen.
fn names(scene: &Scene, drawn: bool) -> Vec<String> {
    let mut names = vec![scene.name.clone()];
    if let Some(over) = &scene.over {
        names.push(match drawn && scene.over_is_missing() {
            true => format!("{}: not in the picture yet", over.name),
            false => format!("{} on top", over.name),
        });
    }
    names
}

/// What limits the picture. A draft says how much of the full picture is there.
/// `part` of 1 is done.
fn draft(part: f32) -> String {
    let share = (part.clamp(0.0, 1.0) * 100.0).floor();
    format!("Draft, getting sharper: {share} %. Small structures can be missing")
}

fn marks_now(scene: &Scene) -> Vec<String> {
    let words = |mark: &str| match scene.picture.progress() {
        Some(part) if mark == DRAFT => draft(part),
        _ => mark.to_owned(),
    };
    // Where the camera is stands beside the button that brings it back. Saved pictures have
    // no button, so they keep the words.
    let marks = scene.marks().into_iter();
    let marks = marks.filter(|m| !m.starts_with("The camera is"));
    marks.map(|m| words(&m)).collect()
}

/// What is written on a picture that is saved. The lines of the crop box and marks of the
/// mouse are only for the window. `patient` also stands for the name of the series, which
/// somebody typed and which can say anything.
pub fn saved(
    painter: &Painter,
    scene: &Scene,
    rect: Rect,
    pixels_per_point: f32,
    patient: Option<&str>,
    marks: &[String],
) {
    // The picture for the other eye can be beside it.
    let painter = &painter.with_clip_rect(rect);
    let place = Place {
        rect,
        scale: pixels_per_point,
    };
    let title = scene.title();
    let mut right: Vec<String> = patient.map(str::to_owned).into_iter().collect();
    // Two series are always told apart, without a name by what nobody has typed.
    match &scene.over {
        _ if patient.is_some() => right.extend(names(scene, true)),
        Some(over) => right.extend([scene.short.clone(), format!("{} on top", over.short)]),
        None => {}
    }
    let mut taken = Vec::new();
    let below = painter.add(egui::Shape::Noop);
    let marked = Vec::new();
    corners(painter, scene, rect, vec![title], right, marked, &mut taken);
    letters(painter, scene, rect, &mut taken);
    scale(painter, scene, place, rect, &mut taken);
    banner(painter, rect, marks, &mut taken);
    scene.paint_legend(painter, rect, patient.is_some(), &mut taken);
    super::appearance::plates(painter, scene, below, &taken);
    super::appearance::cube(painter, scene, rect, &mut taken);
    scene.paint_measures(painter, place, patient.is_some(), None, &mut taken);
}

fn crop_box(painter: &Painter, scene: &Scene, place: Place) {
    if !scene.crop.on {
        return;
    }
    let (camera, size) = (scene.seen(), scene.seen_size());
    let corners = crop::corners(&scene.crop.of(&scene.whole))
        .map(|c| camera.pixel_of(size, c).ok().flatten());
    let facing: Vec<Side> = Side::ALL
        .into_iter()
        .filter(|s| crop::faces(&scene.crop, *s, &scene.whole, &camera))
        .collect();
    for (a, b) in crop::edges() {
        let (Some(from), Some(to)) = (corners[a], corners[b]) else {
            continue;
        };
        // An edge is in front when a side next to it faces the viewer.
        let on = |corner: usize, s: &Side| (corner >> s.axis & 1 == 1) == s.high;
        let front = facing.iter().any(|s| on(a, s) && on(b, s));
        let color = theme::ACCENT.gamma_multiply(if front { 1.0 } else { 0.35 });
        let line = [from, to].map(|p| place.point(p));
        painter.line_segment(line, Stroke::new(2.5, Color32::from_black_alpha(90)));
        painter.line_segment(line, Stroke::new(1.0, color));
    }
    for (side, at, _) in handles(scene, place) {
        let held = matches!(scene.grab, Some(Grab::Side { side: s, .. }) if s == side);
        let handle = Rect::from_center_size(at, egui::Vec2::splat(if held { 11.0 } else { 9.0 }));
        let front = facing.contains(&side) || held;
        let color = theme::ACCENT.gamma_multiply(if front { 1.0 } else { 0.5 });
        painter.rect_filled(handle, 1.0, color);
        let edge = Stroke::new(1.0, theme::IMAGE);
        painter.rect_stroke(handle, 1.0, edge, StrokeKind::Outside);
    }
}

/// Of the scissor, closed as it will be used.
fn outline(painter: &Painter, scene: &Scene, place: Place) {
    let Some(outline) = scene.outline.as_ref().filter(|o| o.seen == scene.view()) else {
        return;
    };
    let points: Vec<Pos2> = outline.points.iter().map(|p| place.point(*p)).collect();
    for (width, color) in [(3.5, Color32::from_black_alpha(200)), (1.4, theme::ACCENT)] {
        painter.add(egui::Shape::closed_line(
            points.clone(),
            Stroke::new(width, color),
        ));
    }
}

/// What was clicked, also when something is in front of it now: a ring, as the point itself
/// should be seen.
fn marker(painter: &Painter, scene: &Scene, place: Place) {
    let Some(Marked::Point(at, _)) = &scene.marked else {
        return;
    };
    let pixel = scene.seen().pixel_of(scene.seen_size(), *at);
    let Some(pixel) = pixel.ok().flatten() else {
        return;
    };
    let middle = place.point(pixel);
    for (width, color) in [(3.5, Color32::from_black_alpha(200)), (1.4, theme::ACCENT)] {
        let line = Stroke::new(width, color);
        painter.circle_stroke(middle, 7.0, line);
        for out in [
            vec2(1.0, 0.0),
            vec2(-1.0, 0.0),
            vec2(0.0, 1.0),
            vec2(0.0, -1.0),
        ] {
            painter.line_segment([middle + out * 7.0, middle + out * 13.0], line);
        }
    }
}

/// Patient directions at the edges, always, also in drafts. They go out of the way of the other
/// texts and of what floats, or nobody could read them.
fn letters(painter: &Painter, scene: &Scene, rect: Rect, taken: &mut Vec<Rect>) {
    let labels = scene.letters();
    let inner = rect.shrink(6.0);
    let size = if rect.width() < 260.0 { 13.0 } else { 15.0 };
    for (text, align) in [
        (&labels.left, Align2::LEFT_CENTER),
        (&labels.right, Align2::RIGHT_CENTER),
        (&labels.top, Align2::CENTER_TOP),
        (&labels.bottom, Align2::CENTER_BOTTOM),
    ] {
        let at = align.pos_in_rect(&inner);
        let galley = painter.layout_no_wrap(text.clone(), font(size), theme::ANNOTATION);
        let behind = align.anchor_size(at, galley.size()).expand2(vec2(3.0, 0.0));
        let there = settle(behind, rect, align != Align2::CENTER_TOP, taken);
        let at = at + (there.min - behind.min);
        painter.rect_filled(there, theme::RADIUS, Color32::from_black_alpha(200));
        image_text(painter, at, align, text, size, theme::ANNOTATION);
        taken.push(there);
    }
}

pub(super) fn text_size(rect: Rect) -> f32 {
    let small = rect.width() < 340.0 || rect.height() < 240.0;
    if small { 10.5 } else { 12.0 }
}

fn corners(
    painter: &Painter,
    scene: &Scene,
    rect: Rect,
    mut left: Vec<String>,
    right: Vec<String>,
    marked: Vec<String>,
    taken: &mut Vec<Rect>,
) {
    let size = text_size(rect);
    let mut write = |lines: &[String], align: Align2| {
        let lines: Vec<_> = lines
            .iter()
            .map(|l| (l.clone(), theme::ANNOTATION))
            .collect();
        crate::mpr::draw::write(painter, rect, &lines, align, size, taken);
    };
    let window = if scene.seen_mode() == Mode::Volume {
        scene.curve.window()
    } else {
        scene.look.window
    };
    left.insert(1, scene.unit().window(window));
    if let Some(over) = &scene.over {
        left.insert(2, over.text(scene.seen_mode()));
    }
    // Who it is matters most.
    write(&right, Align2::RIGHT_TOP);
    write(&left, Align2::LEFT_TOP);
    let mut lines = Vec::new();
    if scene.seen_mode() == Mode::Volume {
        lines.push(match scene.shows_measures() {
            true => "Rendering: ends of lengths depend on what is shown".to_owned(),
            false => "Rendering: not for measurements".to_owned(),
        });
    }
    lines.extend(marked);
    write(&lines, Align2::LEFT_BOTTOM);
}

/// The bar is there only when a length is the same everywhere in the picture.
fn scale(painter: &Painter, scene: &Scene, place: Place, rect: Rect, taken: &mut Vec<Rect>) {
    let size = text_size(rect);
    let align = Align2::RIGHT_BOTTOM;
    let Some(mm) = scene.pixel_mm() else {
        let line = ("Perspective: no scale".to_owned(), theme::ANNOTATION);
        crate::mpr::draw::write(painter, rect, &[line], align, size, taken);
        return;
    };
    let wide = scene.seen_size()[0] as f32 / place.scale;
    scale_bar_at(painter, mm * f64::from(place.scale), wide, rect, taken);
}

/// A line of a round length with its name, in the corner at the lower right. A quarter of
/// `wide` at most, where `mm` are those of a point of the window.
pub(super) fn scale_bar_at(
    painter: &Painter,
    mm: f64,
    wide: f32,
    rect: Rect,
    taken: &mut Vec<Rect>,
) {
    let (inner, size) = (rect.shrink(6.0), text_size(rect));
    let align = Align2::RIGHT_BOTTOM;
    let view = ViewTransform {
        center: [0.0; 2],
        zoom: 1.0,
        rotation: 0.0,
        flip_h: false,
        flip_v: false,
        pixel_aspect: 1.0,
    };
    let Some(bar) = scale_bar([mm, mm], &view, f64::from(wide) / 4.0) else {
        return;
    };
    let length = bar.pixels as f32;
    let end = pos2(inner.right(), inner.bottom() - 2.0);
    let whole = Rect::from_min_max(end - vec2(length, size + 12.0), end);
    let there = settle(whole, rect, true, taken);
    taken.push(there);
    let end = there.max;
    let start = end - vec2(length, 0.0);
    for (width, color) in [(3.5, Color32::BLACK), (1.2, theme::ANNOTATION)] {
        let line = Stroke::new(width, color);
        painter.line_segment([start, end], line);
        for x in [start, end] {
            painter.line_segment([x, x - vec2(0.0, 5.0)], line);
        }
    }
    let at = end - vec2(0.0, 7.0);
    let label = crate::length::bar(&bar);
    image_text(painter, at, align, &label, size, theme::ANNOTATION);
}

/// What limits the picture, where nobody overlooks it.
fn banner(painter: &Painter, rect: Rect, marks: &[impl AsRef<str>], taken: &mut Vec<Rect>) {
    for mark in marks {
        let galley = painter.layout_no_wrap(mark.as_ref().to_owned(), font(11.5), theme::WARN);
        let at = pos2(rect.center().x - galley.size().x / 2.0, rect.top() + 8.0);
        let behind = Rect::from_min_size(at, galley.size()).expand2(vec2(5.0, 1.5));
        let there = settle(behind, rect, false, taken);
        painter.rect_filled(there, theme::RADIUS, Color32::from_black_alpha(185));
        painter.galley(at + (there.min - behind.min), galley, theme::WARN);
        taken.push(there);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_draft_says_how_much_is_done() {
        let all = [0.0, 0.456, 0.999, 1.2].map(super::draft);
        let share = |text: &String| text.split(' ').nth(3).unwrap().to_owned();
        assert_eq!(all.each_ref().map(share), ["0", "45", "99", "100"]);
        assert!(all[1].contains("45 %. Small structures can be missing"));
    }
}
