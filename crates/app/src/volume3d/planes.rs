//! Three planes beside the endoscope. They show where the camera is and where it looks, and
//! the mouse moves it there. The slices are made on the processor and are small.

use super::draw::wheel;
use super::scene::Scene;
use crate::look;
use crate::theme;
use crate::viewer::image_text;
use eframe::egui::{
    self, Align2, Color32, ColorImage, CursorIcon, Painter, Pos2, Rect, Response, Role, Sense,
    Shape, Stroke, TextureHandle, TextureOptions, Ui, WidgetInfo, pos2, vec2,
};
use viewer_flight::{Plane, Side};
use viewer_types::{Vec3, Window, dot};

/// Pixels of the longer side of a slice, at most.
const MOST: u32 = 360;
/// Of the arrow that shows where the camera looks, in points.
const ARROW: f32 = 30.0;
/// How near the pointer has to be to its tip.
const NEAR: f32 = 11.0;
const GAP: f32 = 6.0;
/// Points of a flight that are drawn.
const POINTS: u32 = 240;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Hold {
    Camera,
    Direction,
    /// Brightness and contrast, with the right button.
    Levels,
}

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
    /// Where they were drawn.
    pub places: [Option<(Rect, Plane)>; 3],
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

pub fn show(ui: &mut Ui, scene: &mut Scene) {
    let all = ui
        .max_rect()
        .shrink2(vec2(GAP, 0.0))
        .with_max_x(ui.max_rect().right());
    let high = (all.height() - 2.0 * GAP) / 3.0;
    if high < 40.0 {
        return;
    }
    for i in 0..3 {
        let corner = all.min + vec2(0.0, (high + GAP) * i as f32);
        one(
            ui,
            scene,
            i,
            Rect::from_min_size(corner, vec2(all.width(), high)),
        );
    }
}

fn one(ui: &mut Ui, scene: &mut Scene, i: usize, rect: Rect) {
    let side = Side::ALL[i];
    let id = ui.scope_id().with(("plane", i));
    let response = ui.interact(rect, id, Sense::click_and_drag());
    let name = format!("{}: where the camera is", side.name());
    response.widget_info(|| WidgetInfo::labeled(Role::Image, true, &name));
    let Some(endo) = scene.endo else {
        return;
    };
    let pixels = rect.width().max(rect.height()) * ui.pixels_per_point();
    let most = (pixels as u32).clamp(32, MOST);
    let plane = Plane::through(scene.volume.grid(), side, endo.pose.at, most);
    mouse(ui, scene, i, Place::within(rect, plane), &response);
    // Where it is after that.
    let Some(endo) = scene.endo else {
        return;
    };
    let plane = Plane::through(scene.volume.grid(), side, endo.pose.at, most);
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
    let text = |at: Pos2, align, text: &str| {
        image_text(&painter, at, align, text, 11.5, theme::ANNOTATION);
    };
    let inner = rect.shrink(5.0);
    text(inner.left_top(), Align2::LEFT_TOP, side.name());
    let doubt = scene.volume.sides_unknown();
    let letters = side.letters().map(|l| match doubt {
        true => format!("{l}?"),
        false => l.to_owned(),
    });
    let [left, right, top, bottom] = &letters;
    text(inner.left_center(), Align2::LEFT_CENTER, left);
    text(inner.right_center(), Align2::RIGHT_CENTER, right);
    text(inner.center_top(), Align2::CENTER_TOP, top);
    text(inner.center_bottom(), Align2::CENTER_BOTTOM, bottom);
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
        let hold = if !response.drag_started_by(egui::PointerButton::Primary) {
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

/// Where the way through an organ begins and ends.
fn ends(painter: &Painter, scene: &Scene, place: Place) {
    for (end, name) in scene.fly.ends.iter().zip(["A", "B"]) {
        let Some(end) = end else {
            continue;
        };
        let at = place.point(*end);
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
