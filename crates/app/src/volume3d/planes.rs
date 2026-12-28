//! Three planes beside the endoscope. They show where the camera is and where it looks, and
//! the mouse moves it there. A double click enlarges one of them. The slices are made on the
//! processor, and are small as long as something moves.

use super::draw::{scale_bar_at, text_size, wheel};
use super::scene::{Scene, Tool};
use crate::browser::split;
use crate::look::{self, Glyph};
use crate::mpr::draw::write;
use crate::mpr::look::reading;
use crate::mpr::position;
use crate::theme;
use crate::viewer::image_text;
use eframe::egui::{
    self, Align2, Color32, ColorImage, CursorIcon, Painter, Pos2, Rect, Response, Role, Sense,
    Shape, Stroke, TextureHandle, TextureOptions, Ui, WidgetInfo, pos2, vec2,
};
use serde::{Deserialize, Serialize};
use viewer_flight::{Plane, Pose, Side};
use viewer_types::{Vec3, Window, dot};

/// Pixels of the longer side of a slice, at most, while something moves.
const MOST: u32 = 360;
/// The same when nothing has moved for [`STILL`] seconds.
const FINE: u32 = 900;
const STILL: f64 = 0.15;
/// Of the arrow that shows where the camera looks, in points.
const ARROW: f32 = 30.0;
/// How near the pointer has to be to its tip.
const NEAR: f32 = 11.0;
const GAP: f32 = 6.0;
/// Side of the button of a plane.
const BUTTON: f32 = 22.0;
/// Points of a flight that are drawn.
const POINTS: u32 = 240;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Hold {
    Camera,
    Direction,
    /// Brightness and contrast, with the right button.
    Levels,
}

/// Parts of the width of the window for the planes. The user drags the border.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Shares {
    /// For all three below each other.
    three: f32,
    /// While one of them is enlarged.
    large: f32,
}

impl Default for Shares {
    fn default() -> Self {
        Self {
            three: 0.3,
            large: 0.55,
        }
    }
}

impl Shares {
    /// For values of a file, which can be anything.
    pub fn limit(&mut self) {
        for share in [&mut self.three, &mut self.large] {
            *share = share.clamp(0.0, 1.0);
        }
    }
}

/// Of the planes, in points.
const NARROWEST: f32 = 150.0;
/// What the picture keeps, in points, and as a part of the room for both.
const PICTURE: (f32, f32) = (330.0, 0.25);
/// One press of a key moves the border so far.
const KEY: f32 = 16.0;

struct Shown {
    plane: Plane,
    window: Window,
    inverted: bool,
    texture: TextureHandle,
}

#[derive(Default)]
pub struct Planes {
    shown: [Option<Shown>; 3],
    hold: Option<(usize, Hold)>,
    /// The one that is enlarged.
    large: Option<usize>,
    /// When the last click was, which may be the first half of a double click, and the camera
    /// before it. Without a camera when that click has set an end of a path.
    before: Option<(f64, Option<Pose>)>,
    /// The camera that was seen last, and since when.
    seen: Option<(Pose, f64)>,
    /// Where they were drawn.
    pub places: [Option<(Rect, Plane)>; 3],
}

impl Planes {
    pub fn is_held(&self) -> bool {
        self.hold.is_some()
    }

    /// For the tests and `--flow`.
    pub fn is_enlarged(&self) -> bool {
        self.large.is_some()
    }

    /// Makes one of them large, or all as before.
    pub fn enlarge(&mut self, i: usize) {
        self.large = (self.large != Some(i)).then_some(i);
    }

    fn share<'a>(&self, shares: &'a mut Shares) -> &'a mut f32 {
        match self.large {
            Some(_) => &mut shares.large,
            None => &mut shares.three,
        }
    }

    /// In points, in a window that is `all` wide with `room` for the planes and the picture.
    pub fn width(&self, shares: &Shares, all: f32, room: f32) -> f32 {
        let share = *self.share(&mut shares.clone());
        let picture = (room * PICTURE.1).max(PICTURE.0);
        let most = (room - picture).max(room * 0.4);
        // Settings can be anything.
        let share = if share.is_finite() { share } else { 0.3 };
        (all * share).max(NARROWEST).min(most).round()
    }

    /// All in one column, or a large one with the others below it.
    fn rects(&self, all: Rect) -> [Rect; 3] {
        let cell =
            |x: f32, y: f32, w: f32, h: f32| Rect::from_min_size(all.min + vec2(x, y), vec2(w, h));
        let Some(large) = self.large else {
            let high = (all.height() - 2.0 * GAP) / 3.0;
            return std::array::from_fn(|i| cell(0.0, (high + GAP) * i as f32, all.width(), high));
        };
        let low = (all.height() * 0.26).min(all.width() * 0.5);
        let high = all.height() - low - GAP;
        let half = (all.width() - GAP) / 2.0;
        std::array::from_fn(|i| {
            if i == large {
                return cell(0.0, 0.0, all.width(), high);
            }
            let nth = (0..i).filter(|k| *k != large).count() as f32;
            cell(nth * (half + GAP), high + GAP, half, low)
        })
    }
}

/// The border between the picture and the `planes`, which begins with a gap. `true` when the
/// user has put it somewhere else, so that it has to be kept.
pub fn border(ui: &mut Ui, scene: &Scene, planes: Rect, all: f32, shares: &mut Shares) -> bool {
    let line = planes.with_max_x(planes.left() + GAP);
    let line = Rect::from_center_size(line.center(), vec2(0.0, line.height()));
    let (mut by, response) = split::divider(ui, line, "Width of the three planes");
    let mut done = response.drag_stopped();
    if response.has_focus() {
        // The arrows are for the border, and not for the next button.
        let filter = egui::EventFilter {
            horizontal_arrows: true,
            ..Default::default()
        };
        ui.memory_mut(|m| m.set_focus_lock_filter(response.id, filter));
        ui.painter()
            .vline(line.left(), line.y_range(), Stroke::new(2.0, theme::ACCENT));
        let pressed = |key| ui.input(|i| i.num_presses(key)) as f32;
        let steps = pressed(egui::Key::ArrowRight) - pressed(egui::Key::ArrowLeft);
        by += steps * KEY;
        done |= steps != 0.0;
    }
    let share = scene.planes.share(shares);
    if by != 0.0 {
        // From where it is, not from where it would be with more room.
        *share = ((planes.width() - by).max(NARROWEST) / all.max(1.0)).min(0.9);
    }
    if response.double_clicked() {
        *share = *scene.planes.share(&mut Shares::default());
        done = true;
    }
    response.on_hover_text("Drag for other widths, double-click for the usual ones");
    done
}

/// Pixels of a plane and points of the window.
#[derive(Clone, Copy)]
pub struct Place {
    pub rect: Rect,
    pub plane: Plane,
}

impl Place {
    /// The whole plane in the middle of `rect`.
    fn within(rect: Rect, plane: Plane) -> Self {
        let size = vec2(plane.size[0] as f32, plane.size[1] as f32);
        let scale = (rect.width() / size.x).min(rect.height() / size.y);
        let rect = Rect::from_center_size(rect.center(), size * scale);
        Self { rect, plane }
    }

    fn mm(&self) -> f64 {
        f64::from(self.plane.size[0]) * self.plane.geometry.col_spacing
            / f64::from(self.rect.width().max(1.0))
    }

    pub fn point(&self, p: Vec3) -> Pos2 {
        let g = &self.plane.geometry;
        let from: Vec3 = std::array::from_fn(|i| p[i] - g.origin[i]);
        // The origin is the middle of the first pixel.
        let at = |axis: Vec3| ((dot(from, axis) + g.col_spacing / 2.0) / self.mm()) as f32;
        self.rect.min + vec2(at(g.row_dir), at(g.col_dir))
    }

    /// In the patient, in this plane.
    pub fn patient(&self, p: Pos2) -> Vec3 {
        let g = &self.plane.geometry;
        let by = p - self.rect.min;
        let [x, y] = [by.x, by.y].map(|v| f64::from(v) * self.mm() - g.col_spacing / 2.0);
        std::array::from_fn(|i| g.origin[i] + x * g.row_dir[i] + y * g.col_dir[i])
    }
}

/// `text` is what stands in the corners, which the user can switch off.
pub fn show(ui: &mut Ui, scene: &mut Scene, text: bool) {
    let all = ui
        .max_rect()
        .shrink2(vec2(GAP, 0.0))
        .with_max_x(ui.max_rect().right());
    if all.height() < 3.0 * 40.0 + 2.0 * GAP || all.width() < 40.0 {
        return;
    }
    let now = ui.input(|i| i.time);
    if let Some(endo) = scene.endo
        && scene.planes.seen.is_none_or(|s| s.0 != endo.pose)
    {
        scene.planes.seen = Some((endo.pose, now));
    }
    let since = scene.planes.seen.map_or(0.0, |s| s.1);
    let moves = scene.planes.is_held() || now - since < STILL;
    if moves {
        let left = std::time::Duration::from_secs_f64(STILL);
        ui.ctx().request_repaint_after(left);
    }
    let rects = scene.planes.rects(all);
    for (i, rect) in rects.into_iter().enumerate() {
        one(ui, scene, i, rect, (text, moves));
    }
}

fn one(ui: &mut Ui, scene: &mut Scene, i: usize, rect: Rect, (text, moves): (bool, bool)) {
    let side = Side::ALL[i];
    let id = ui.scope_id().with(("plane", i));
    let response = ui.interact(rect, id, Sense::click_and_drag());
    let name = format!("{}: where the camera is", side.name());
    response.widget_info(|| WidgetInfo::labeled(Role::Image, true, &name));
    let Some(endo) = scene.endo else {
        return;
    };
    let grid = *scene.volume.grid();
    // More than the voxels give would be work for nothing.
    let long = Plane::through(&grid, side, endo.pose.at, 1);
    let voxels = long.geometry.col_spacing / grid.smallest_voxel_side();
    let most = match moves {
        true => MOST,
        false => FINE.min(voxels.ceil() as u32).max(MOST),
    };
    let pixels = rect.width().max(rect.height()) * ui.pixels_per_point();
    let most = (pixels as u32).clamp(32, most);
    let plane = Plane::through(&grid, side, endo.pose.at, most);
    mouse(ui, scene, i, Place::within(rect, plane), &response);
    // Where it is after that.
    let Some(endo) = scene.endo else {
        return;
    };
    let plane = Plane::through(&grid, side, endo.pose.at, most);
    let place = Place::within(rect, plane);
    scene.planes.places[i] = Some((place.rect, plane));
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 0.0, theme::IMAGE);
    let texture = texture(ui, scene, i, plane);
    let whole = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
    painter.image(texture, place.rect, whole, Color32::WHITE);
    route(&painter, scene, place);
    ends(&painter, scene, place);
    camera(&painter, scene, place, i);
    let mut taken = vec![enlarge_button(ui, scene, i, rect, &response)];
    letters(&painter, scene, side, rect, &mut taken);
    scale_bar_at(&painter, place.mm(), place.rect.width(), rect, &mut taken);
    let size = text_size(rect);
    let mut lines = vec![(side.name().to_owned(), theme::ANNOTATION)];
    // All have the same window. In the small ones beside a large one it would cover too much.
    if text && scene.planes.large.is_none_or(|large| large == i) {
        let window = scene.unit().window(scene.look.window);
        lines.push((window, theme::ANNOTATION));
    }
    write(&painter, rect, &lines, Align2::LEFT_TOP, size, &mut taken);
    let pointer = response.hover_pos().filter(|p| place.rect.contains(*p));
    if let Some(pointer) = pointer.filter(|_| text) {
        let at = place.patient(pointer);
        let value = scene.volume.sample(at).map(|s| reading(&s));
        let lines: Vec<_> = [Some(position(at)), value]
            .into_iter()
            .flatten()
            .map(|line| (line, theme::ANNOTATION))
            .collect();
        write(
            &painter,
            rect,
            &lines,
            Align2::LEFT_BOTTOM,
            size,
            &mut taken,
        );
    }
}

fn letters(painter: &Painter, scene: &Scene, side: Side, rect: Rect, taken: &mut Vec<Rect>) {
    let doubt = scene.volume.sides_unknown();
    let inner = rect.shrink(5.0);
    let places = [
        Align2::LEFT_CENTER,
        Align2::RIGHT_CENTER,
        Align2::CENTER_TOP,
        Align2::CENTER_BOTTOM,
    ];
    for (letter, align) in side.letters().into_iter().zip(places) {
        let letter = match doubt {
            true => format!("{letter}?"),
            false => letter.to_owned(),
        };
        let at = align.pos_in_rect(&inner);
        let there = image_text(painter, at, align, letter, 11.5, theme::ANNOTATION);
        taken.push(there);
    }
}

/// What a double click does, for the keyboard and for those who do not know of it. It is seen
/// while the pointer is in the plane. Returns its place.
fn enlarge_button(ui: &mut Ui, scene: &mut Scene, i: usize, rect: Rect, plane: &Response) -> Rect {
    let corner = pos2(rect.right() - 3.0 - BUTTON, rect.top() + 3.0);
    let place = Rect::from_min_size(corner, egui::Vec2::splat(BUTTON));
    let id = ui.scope_id().with(("enlarge", i));
    let button = ui.interact(place, id, Sense::click());
    let large = scene.planes.large == Some(i);
    let name = match large {
        true => "Show the three planes alike".to_owned(),
        false => format!("Enlarge the {} plane", Side::ALL[i].name().to_lowercase()),
    };
    button.widget_info(|| WidgetInfo::selected(Role::Button, true, large, &name));
    let near = button.hovered() || button.has_focus();
    if near || large || plane.hovered() {
        let ground = Color32::from_black_alpha(if near { 230 } else { 150 });
        ui.painter().rect_filled(place, theme::RADIUS, ground);
        let color = if near || large {
            theme::TEXT
        } else {
            theme::DIM
        };
        Glyph::Full.paint(ui.painter(), place.center(), 14.0, color);
        if button.has_focus() {
            let line = Stroke::new(1.0, theme::ACCENT);
            let inside = egui::StrokeKind::Inside;
            ui.painter().rect_stroke(place, theme::RADIUS, line, inside);
        }
    }
    if button.clicked() {
        scene.planes.enlarge(i);
    }
    button.on_hover_text(format!("{name} (double-click in it)"));
    place
}

fn texture(ui: &Ui, scene: &mut Scene, i: usize, plane: Plane) -> egui::TextureId {
    let window = scene.look.window;
    let inverted = scene.look.invert ^ scene.volume.inverted();
    if let Some(shown) = &scene.planes.shown[i]
        && (shown.plane, shown.window, shown.inverted) == (plane, window, inverted)
    {
        return shown.texture.id();
    }
    let low = window.center - window.width / 2.0;
    let grey = |v: Option<f32>| {
        let Some(v) = v else {
            return Color32::BLACK;
        };
        let part = ((f64::from(v) - low) / window.width.max(1e-6)).clamp(0.0, 1.0);
        let part = if inverted { 1.0 - part } else { part };
        Color32::from_gray((part * 255.0).round() as u8)
    };
    let values = plane.values(scene.volume.volume());
    let image = ColorImage::new(
        plane.size.map(|n| n as usize),
        values.into_iter().map(grey).collect(),
    );
    let texture = match scene.planes.shown[i].take() {
        Some(mut old) => {
            old.texture.set(image, TextureOptions::LINEAR);
            old.texture
        }
        None => {
            let name = format!("endoscopy {}", Side::ALL[i].name());
            ui.ctx().load_texture(name, image, TextureOptions::LINEAR)
        }
    };
    let id = texture.id();
    scene.planes.shown[i] = Some(Shown {
        plane,
        window,
        inverted,
        texture,
    });
    id
}

/// Where the camera is, and the end of its arrow. When it looks through the plane there is no
/// arrow.
fn arrow(scene: &Scene, place: Place) -> Option<(Pos2, Option<Pos2>)> {
    let pose = scene.endo?.pose;
    let [_, _, forward] = pose.axes()?;
    let g = &place.plane.geometry;
    let way = vec2(
        dot(forward, g.row_dir) as f32,
        dot(forward, g.col_dir) as f32,
    );
    let at = place.point(pose.at);
    // Shorter the more it looks through the plane.
    let end = (way.length() > 0.2).then(|| at + way * ARROW);
    Some((at, end))
}

fn mouse(ui: &Ui, scene: &mut Scene, i: usize, place: Place, response: &Response) {
    let inside = |p: Pos2| place.patient(p.clamp(place.rect.min, place.rect.max));
    let near_tip = |scene: &Scene, p: Pos2| {
        let tip = arrow(scene, place).and_then(|a| a.1);
        tip.is_some_and(|t| t.distance(p) <= NEAR)
    };
    let now = ui.input(|input| input.time);
    let first = scene.planes.before.filter(|b| now - b.0 < 1.0);
    let clicks = response.double_clicked() || response.triple_clicked();
    // On a slow computer both clicks can come in one frame.
    let pose = scene.endo.map(|e| e.pose);
    if clicks && (first.is_some() || scene.fly.placing.is_none()) {
        // Its first click has moved the camera already, or has set an end.
        let before = first.map_or(pose, |f| f.1);
        if let Some(pose) = before.filter(|_| response.double_clicked()) {
            if let Some(endo) = &mut scene.endo {
                endo.pose = pose;
            }
            scene.planes.enlarge(i);
        }
        return;
    }
    if response.clicked() {
        let pose = pose.filter(|_| scene.fly.placing.is_none());
        scene.planes.before = Some((now, pose));
    }
    if let Some(end) = scene.fly.placing
        && let Some(p) = response.interact_pointer_pos()
    {
        if response.clicked() {
            scene.fly.ends[end] = Some(inside(p));
            // The end usually comes after the start.
            let missing = scene.fly.ends.iter().position(Option::is_none);
            scene.fly.placing = missing;
        }
        return;
    }
    if response.drag_started() {
        let from = ui.input(|input| input.pointer.press_origin());
        // As in the picture: with the tool for it, or with Alt. The other buttons always do it.
        let levels = ui.input(|i| i.modifiers.alt) || scene.tool == Tool::Window;
        let hold = if levels || !response.drag_started_by(egui::PointerButton::Primary) {
            Hold::Levels
        } else if from.is_some_and(|p| near_tip(scene, p)) {
            Hold::Direction
        } else {
            Hold::Camera
        };
        scene.planes.hold = Some((i, hold));
    }
    let held = scene.planes.hold.filter(|h| h.0 == i).map(|h| h.1);
    let clicked = response.clicked().then_some(Hold::Camera);
    if let (Some(hold), Some(p)) = (held.or(clicked), response.interact_pointer_pos()) {
        let to = inside(p);
        match hold {
            Hold::Levels => {
                let by = response.drag_delta();
                scene.look.drag(by.x.into(), by.y.into());
            }
            Hold::Camera => {
                scene.move_camera(to);
            }
            Hold::Direction => {
                scene.fly.stop();
                if let Some(endo) = &mut scene.endo {
                    endo.pose = endo.pose.toward(to);
                }
            }
        }
    }
    if held.is_some() && (response.drag_stopped() || !response.is_pointer_button_down_on()) {
        scene.planes.hold = None;
    }
    let Some(p) = response.hover_pos() else {
        return;
    };
    ui.ctx().set_cursor_icon(if near_tip(scene, p) {
        CursorIcon::Grab
    } else {
        CursorIcon::Crosshair
    });
    // Through the planes: away from the user is to the head, the front or the right.
    let steps = wheel(ui);
    if steps != 0.0 {
        let away: Vec3 = [[0.0, 0.0, 1.0], [0.0, -1.0, 0.0], [-1.0, 0.0, 0.0]][i];
        let mm = steps * scene.volume.grid().smallest_voxel_side();
        if let Some(at) = scene.endo.map(|e| e.pose.at) {
            scene.move_camera(std::array::from_fn(|k| at[k] + mm * away[k]));
        }
    }
}

fn line(painter: &Painter, points: Vec<Pos2>, width: f32, color: Color32) {
    let dark = Stroke::new(width + 2.0, Color32::from_black_alpha(150));
    painter.add(Shape::line(points.clone(), dark));
    painter.add(Shape::line(points, Stroke::new(width, color)));
}

/// The flight, seen through the volume, with its keys.
fn route(painter: &Painter, scene: &Scene, place: Place) {
    let flight = &scene.fly.flight;
    let count = flight.count();
    if count > 0 {
        let points = (0..=POINTS).filter_map(|n| {
            let frame = u64::from(n) * u64::from(count - 1) / u64::from(POINTS);
            flight.pose(frame as u32).map(|p| place.point(p.at))
        });
        line(painter, points.collect(), 1.3, theme::ACCENT);
    }
    // Many keys would hide the way that they are on.
    for (i, key) in flight.keys.iter().enumerate() {
        let chosen = scene.fly.chosen == Some(i);
        if chosen || flight.keys.len() <= 24 {
            let size = if chosen { 3.6 } else { 2.4 };
            painter.circle_filled(place.point(key.pose.at), size, theme::ACCENT);
        }
    }
}

/// Where the way through an organ begins and ends. One behind the other they have one name.
fn ends(painter: &Painter, scene: &Scene, place: Place) {
    let at = scene.fly.ends.map(|end| end.map(|p| place.point(p)));
    let names = match at {
        [Some(a), Some(b)] if a.distance(b) < 12.0 => ["A, B", ""],
        _ => ["A", "B"],
    };
    for (at, name) in at.into_iter().zip(names) {
        let Some(at) = at else {
            continue;
        };
        painter.circle_stroke(at, 4.5, Stroke::new(3.5, Color32::from_black_alpha(200)));
        painter.circle_stroke(at, 4.5, Stroke::new(1.5, theme::WARN));
        let beside = at + vec2(8.0, 0.0);
        image_text(
            painter,
            beside,
            Align2::LEFT_CENTER,
            name,
            11.5,
            theme::WARN,
        );
    }
}

fn camera(painter: &Painter, scene: &Scene, place: Place, i: usize) {
    let Some((at, end)) = arrow(scene, place) else {
        return;
    };
    let held = scene
        .planes
        .hold
        .is_some_and(|h| h.0 == i && h.1 != Hold::Levels);
    let color = if held { Color32::WHITE } else { look::NOW };
    if let Some(end) = end {
        line(painter, vec![at, end], 1.6, color);
        let way = (end - at).normalized();
        let side = vec2(-way.y, way.x);
        let head = |a: f32, b: f32| end + way * a + side * b;
        let head = vec![head(5.0, 0.0), head(-3.0, 4.0), head(-3.0, -4.0)];
        painter.add(Shape::convex_polygon(head, color, Stroke::NONE));
    } else {
        painter.circle_stroke(at, 7.5, Stroke::new(1.3, color));
    }
    painter.circle_filled(at, 5.0, Color32::from_black_alpha(200));
    painter.circle_filled(at, 3.6, color);
}

#[cfg(test)]
mod tests {
    use super::*;
    use viewer_types::PlaneGeometry;

    /// By hand: 100 x 50 pixels of 2 mm in 300 x 300 points are 3 points each, from y 75.
    #[test]
    fn points_and_places_are_the_same() {
        let plane = Plane {
            geometry: PlaneGeometry {
                origin: [10.0, 20.0, 30.0],
                row_dir: [1.0, 0.0, 0.0],
                col_dir: [0.0, 0.0, -1.0],
                col_spacing: 2.0,
                row_spacing: 2.0,
            },
            size: [100, 50],
        };
        let rect = Rect::from_min_size(Pos2::ZERO, vec2(300.0, 300.0));
        let place = Place::within(rect, plane);
        let near = |a: Pos2, b: Pos2| assert!(a.distance(b) < 1e-3, "{a:?} {b:?}");
        near(place.point([10.0, 0.0, 30.0]), pos2(1.5, 76.5));
        near(place.point([12.0, 0.0, 20.0]), pos2(4.5, 91.5));
        let back = place.patient(pos2(4.5, 91.5));
        let far = |i: usize, v: f64| assert!((back[i] - v).abs() < 1e-3, "{back:?}");
        far(0, 12.0);
        far(1, 20.0);
        far(2, 20.0);
    }
}
