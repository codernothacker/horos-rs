//! The editor for opacity and colour: a curve over the values that occur, and a strip of
//! colours below it.

use super::curve::{Curve, MOST};
use super::gpu::BARS;
use super::scene::Chosen;
use crate::mpr::look::{CLUTS, Unit};
use crate::theme;
use eframe::egui::{
    self, Color32, DragValue, Key, Mesh, PointerButton, Pos2, Rect, Response, Role, Sense, Shape,
    Stroke, StrokeKind, Ui, WidgetInfo, pos2, vec2,
};

const HEIGHT: f32 = 110.0;
const STRIP: f32 = 12.0;
/// How near the pointer has to be to a point, in points of the window.
const NEAR: f32 = 9.0;

/// Where a point of the curve is, and what a place means. The height is the square root,
/// because the opacity of a millimetre is often a few percent.
#[derive(Clone, Copy)]
struct Field(Rect);

impl Field {
    fn point(&self, at: f64, opacity: f32) -> Pos2 {
        let height = opacity.max(0.0).sqrt() * self.0.height();
        pos2(self.x(at), self.0.bottom() - height)
    }

    fn x(&self, at: f64) -> f32 {
        self.0.left() + at as f32 * self.0.width()
    }

    fn at(&self, p: Pos2) -> f64 {
        f64::from(((p.x - self.0.left()) / self.0.width()).clamp(0.0, 1.0))
    }

    fn opacity(&self, p: Pos2) -> f32 {
        let part = ((self.0.bottom() - p.y) / self.0.height()).clamp(0.0, 1.0);
        part * part
    }
}

fn color32(c: [f32; 3]) -> Color32 {
    let [r, g, b] = c.map(|v| (v * 255.0).round() as u8);
    Color32::from_rgb(r, g, b)
}

pub struct Values<'a> {
    pub histogram: Option<&'a [f32]>,
    /// The smallest and the largest.
    pub range: [f32; 2],
    pub unit: &'a Unit,
}

pub fn editor(ui: &mut Ui, curve: &mut Curve, chosen: &mut Option<Chosen>, values: &Values) {
    // It can be of a curve that was replaced.
    let there = match *chosen {
        Some(Chosen::Opacity(i)) => i < curve.opacity().len(),
        Some(Chosen::Color(i)) => i < curve.colors().len(),
        None => true,
    };
    if !there {
        *chosen = None;
    }
    let (all, _) = ui.allocate_exact_size(vec2(ui.available_width(), HEIGHT), Sense::hover());
    // Points at the ends are not cut off.
    let field = Field(all.shrink2(vec2(5.0, 5.0)));
    opacity_mouse(ui, all, field, curve, chosen);
    histogram(ui, all, field, curve, values);
    line(ui, field, curve, *chosen);

    let (strip, _) = ui.allocate_exact_size(vec2(all.width(), STRIP + 8.0), Sense::hover());
    let bar = Field(Rect::from_min_size(
        strip.min + vec2(5.0, 0.0),
        vec2(strip.width() - 10.0, STRIP),
    ));
    color_mouse(ui, strip, bar, curve, chosen);
    colors(ui, bar, curve, *chosen);
    details(ui, curve, chosen, values.unit);
}

/// The point under the pointer.
fn nearest(points: impl Iterator<Item = Pos2>, to: Pos2) -> Option<usize> {
    points
        .map(|p| p.distance(to))
        .enumerate()
        .filter(|(_, d)| *d <= NEAR)
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(i, _)| i)
}

/// Where the main button went down for a drag, or clicked, in this frame.
fn pressed_at(ui: &Ui, response: &Response) -> Option<Pos2> {
    if response.drag_started_by(PointerButton::Primary) {
        ui.input(|i| i.pointer.press_origin())
    } else if response.clicked() {
        response.interact_pointer_pos()
    } else {
        None
    }
}

fn opacity_mouse(ui: &Ui, all: Rect, field: Field, curve: &mut Curve, chosen: &mut Option<Chosen>) {
    let response = ui.interact(all, ui.scope_id().with("curve"), Sense::click_and_drag());
    let hit = |curve: &Curve, at: Pos2| {
        let knots = curve.opacity().iter();
        nearest(knots.map(|k| field.point(k.at, k.opacity)), at)
    };
    if let Some(at) = pressed_at(ui, &response) {
        let found = hit(curve, at).or_else(|| {
            let new = curve.add_opacity(field.at(at))?;
            curve.move_opacity(new, field.at(at), field.opacity(at));
            Some(new)
        });
        *chosen = found.map(Chosen::Opacity);
    }
    if response.dragged_by(PointerButton::Primary)
        && let (Some(Chosen::Opacity(i)), Some(p)) = (*chosen, response.interact_pointer_pos())
    {
        curve.move_opacity(i, field.at(p), field.opacity(p));
    }
    if response.secondary_clicked()
        && let Some(i) = response.interact_pointer_pos().and_then(|p| hit(curve, p))
    {
        curve.remove_opacity(i);
        *chosen = None;
    }
    response.widget_info(|| WidgetInfo::labeled(Role::Image, true, "Opacity curve"));
    response.on_hover_text_at_pointer(
        "Opacity over the values. Click for a new point, drag to move it, right-click to remove \
         it.",
    );
}

fn color_mouse(ui: &Ui, all: Rect, bar: Field, curve: &mut Curve, chosen: &mut Option<Chosen>) {
    let response = ui.interact(all, ui.scope_id().with("colors"), Sense::click_and_drag());
    // Only the place along the strip counts.
    let hit = |curve: &Curve, at: Pos2| {
        let stops = curve.colors().iter().map(|s| pos2(bar.x(s.at), at.y));
        nearest(stops, at)
    };
    if let Some(at) = pressed_at(ui, &response) {
        let found = hit(curve, at).or_else(|| curve.add_color(bar.at(at)));
        *chosen = found.map(Chosen::Color);
    }
    if response.dragged_by(PointerButton::Primary)
        && let (Some(Chosen::Color(i)), Some(p)) = (*chosen, response.interact_pointer_pos())
    {
        curve.move_color(i, bar.at(p));
    }
    if response.secondary_clicked()
        && let Some(i) = response.interact_pointer_pos().and_then(|p| hit(curve, p))
    {
        curve.remove_color(i);
        *chosen = None;
    }
    response.widget_info(|| WidgetInfo::labeled(Role::Image, true, "Colours of the curve"));
    response.on_hover_text_at_pointer("Colours over the values, edited in the same way.");
}

/// How often the values occur, for those that the curve covers.
fn histogram(ui: &Ui, all: Rect, field: Field, curve: &Curve, values: &Values) {
    let painter = ui.painter_at(all);
    painter.rect_filled(all, theme::RADIUS, theme::IMAGE);
    let Some(bars) = values.histogram else {
        return;
    };
    let [min, max] = values.range.map(f64::from);
    let each = (max - min) / BARS as f64;
    for (i, bar) in bars.iter().enumerate() {
        let ends = [i, i + 1].map(|n| curve.place(min + each * n as f64));
        if ends[1] <= 0.0 || ends[0] >= 1.0 || ends[0] == ends[1] {
            continue;
        }
        let [left, right] = ends.map(|e| field.x(e.clamp(0.0, 1.0)));
        let top = field.0.bottom() - bar * field.0.height();
        let rect = Rect::from_min_max(pos2(left, top), pos2(right, field.0.bottom()));
        painter.rect_filled(rect, 0.0, theme::HOVER);
    }
}

fn line(ui: &Ui, field: Field, curve: &Curve, chosen: Option<Chosen>) {
    const STEPS: usize = 80;
    let painter = ui.painter();
    // The points themselves too, so that peaks keep their height.
    let mut places: Vec<f64> = (0..=STEPS).map(|i| i as f64 / STEPS as f64).collect();
    places.extend(curve.opacity().iter().map(|k| k.at));
    places.sort_by(f64::total_cmp);
    let points = places
        .iter()
        .map(|&at| field.point(at, curve.opacity_at(at)));
    let stroke = Stroke::new(1.5, theme::ACCENT);
    painter.add(Shape::line(points.collect(), stroke));
    for (i, knot) in curve.opacity().iter().enumerate() {
        let p = field.point(knot.at, knot.opacity);
        let on = chosen == Some(Chosen::Opacity(i));
        let radius = if on { 5.0 } else { 3.5 };
        painter.circle_filled(p, radius, color32(curve.color_at(knot.at)));
        painter.circle_stroke(p, radius, Stroke::new(1.2, theme::TEXT));
    }
}

fn colors(ui: &Ui, bar: Field, curve: &Curve, chosen: Option<Chosen>) {
    const STEPS: u32 = 64;
    let rect = bar.0;
    let mut mesh = Mesh::default();
    for i in 0..=STEPS {
        let at = f64::from(i) / f64::from(STEPS);
        let color = color32(curve.color_at(at));
        mesh.colored_vertex(pos2(bar.x(at), rect.top()), color);
        mesh.colored_vertex(pos2(bar.x(at), rect.bottom()), color);
        if i > 0 {
            let n = 2 * i;
            mesh.add_triangle(n - 2, n - 1, n);
            mesh.add_triangle(n - 1, n + 1, n);
        }
    }
    let painter = ui.painter();
    painter.add(Shape::mesh(mesh));
    let edge = Stroke::new(1.0, theme::LINE);
    painter.rect_stroke(rect, 0.0, edge, StrokeKind::Outside);
    for (i, stop) in curve.colors().iter().enumerate() {
        let top = pos2(bar.x(stop.at), rect.bottom() - 2.0);
        let points = vec![top, top + vec2(4.0, 7.0), top + vec2(-4.0, 7.0)];
        let on = chosen == Some(Chosen::Color(i));
        let color = if on { theme::ACCENT } else { theme::TEXT };
        let edge = Stroke::new(1.0, theme::IMAGE);
        painter.add(Shape::convex_polygon(points, color, edge));
    }
}

/// Exact numbers for the chosen point.
fn details(ui: &mut Ui, curve: &mut Curve, chosen: &mut Option<Chosen>, unit: &Unit) {
    let speed = curve.window().width * unit.factor / 400.0;
    let digits = if speed > 0.5 { 0 } else { 3 };
    ui.horizontal(|ui| {
        let Some(point) = *chosen else {
            let text = egui::RichText::new("Click the curve or the colours to edit");
            ui.label(text.size(theme::SMALL).color(theme::DIM));
            return;
        };
        let at = match point {
            Chosen::Opacity(i) => curve.opacity()[i].at,
            Chosen::Color(i) => curve.colors()[i].at,
        };
        let mut value = curve.value(at) * unit.factor;
        let field = DragValue::new(&mut value).speed(speed).max_decimals(digits);
        let field = ui.add(field).on_hover_text("Value");
        let to = curve.place(value / unit.factor);
        if !unit.name.is_empty() {
            ui.label(egui::RichText::new(&unit.name).color(theme::DIM));
        }
        let last = match point {
            Chosen::Opacity(i) => {
                let mut percent = curve.opacity()[i].opacity * 100.0;
                let opacity = DragValue::new(&mut percent)
                    .range(0.0..=100.0)
                    .speed(0.2)
                    .max_decimals(2)
                    .suffix(" %");
                let hint = "Opacity of one millimetre";
                if ui.add(opacity).on_hover_text(hint).changed() || field.changed() {
                    curve.move_opacity(i, to, percent / 100.0);
                }
                curve.opacity().len() <= 2
            }
            Chosen::Color(i) => {
                let mut color = curve.colors()[i].color.map(|c| (c * 255.0).round() as u8);
                if ui.color_edit_button_srgb(&mut color).changed() {
                    curve.set_color(i, color.map(|c| f32::from(c) / 255.0));
                }
                if field.changed() {
                    curve.move_color(i, to);
                }
                curve.colors().len() <= 1
            }
        };
        let gone = !last && {
            let tool = theme::tool(ui, theme::Close, false, "Remove this point (Delete)");
            let typing = ui.ctx().egui_wants_keyboard_input();
            tool.clicked() || !typing && ui.input(|i| i.key_pressed(Key::Delete))
        };
        if gone {
            match point {
                Chosen::Opacity(i) => curve.remove_opacity(i),
                Chosen::Color(i) => curve.remove_color(i),
            }
            *chosen = None;
        }
    });
    if curve.opacity().len() >= MOST || curve.colors().len() >= MOST {
        ui.label(egui::RichText::new("No more points are possible").color(theme::DIM));
    }
}

/// The colours of a table from low to high, for menus.
pub fn sample(ui: &mut Ui, clut: usize) {
    const STEPS: usize = 16;
    let (rect, _) = ui.allocate_exact_size(vec2(48.0, 10.0), Sense::hover());
    let width = rect.width() / STEPS as f32;
    for i in 0..STEPS {
        let [r, g, b] = CLUTS[clut].colour(i * 255 / (STEPS - 1));
        let left = pos2(rect.left() + width * i as f32, rect.top());
        let part = Rect::from_min_size(left, vec2(width + 0.5, rect.height()));
        ui.painter()
            .rect_filled(part, 0.0, Color32::from_rgb(r, g, b));
    }
}
