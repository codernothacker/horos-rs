//! The editor for opacity and colour: a curve over the values that occur, with its colours below
//! it, a strip to edit these, and the values. It stands below the picture with all of its width,
//! or in the panel at the side.

use super::curve::{Curve, MOST};
use super::scene::Chosen;
use crate::mpr::look::Unit;
use crate::theme;
use eframe::egui::{
    self, Align2, Color32, DragValue, Key, Mesh, Painter, PointerButton, Pos2, Rect, Response,
    Role, Sense, Shape, Stroke, StrokeKind, Ui, WidgetInfo, pos2, vec2,
};

/// Of the curve in the panel at the side.
const HEIGHT: f32 = 190.0;
/// The least of it below the picture.
const LEAST: f32 = 70.0;
const STRIP: f32 = 12.0;
/// Of the strip with the handles of its colours.
const STRIP_ROOM: f32 = STRIP + 8.0;
/// Of the values below it.
const VALUES: f32 = 15.0;
/// How near the pointer has to be to a point, in points of the window.
const NEAR: f32 = 9.0;
/// Of what is beside the curve below the picture.
const BESIDE: f32 = 236.0;
/// The lines across, as parts of the whole opacity.
const LINES: [f32; 4] = [0.01, 0.1, 0.25, 0.5];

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

/// What belongs to the editor for the time of a picture.
pub struct Edited<'a> {
    pub curve: &'a mut Curve,
    pub chosen: &'a mut Option<Chosen>,
    pub values: Values<'a>,
}

impl Edited<'_> {
    /// The chosen point can be of a curve that was replaced.
    fn check(&mut self) {
        let there = match *self.chosen {
            Some(Chosen::Opacity(i)) => i < self.curve.opacity().len(),
            Some(Chosen::Color(i)) => i < self.curve.colors().len(),
            None => true,
        };
        if !there {
            *self.chosen = None;
        }
    }

    /// In the panel at the side, one below the other.
    pub fn narrow(&mut self, ui: &mut Ui) {
        self.check();
        self.drawing(ui, HEIGHT);
        self.points(ui);
        self.details(ui);
        self.hints(ui);
    }

    /// Below the picture, with all of its width.
    pub fn wide(&mut self, ui: &mut Ui, head: impl FnOnce(&mut Ui)) {
        self.check();
        let area = ui.available_rect_before_wrap();
        let (left, right) = area.split_left_right_at_x(area.right() - BESIDE);
        let mut of = |rect: Rect, name, content: &mut dyn FnMut(&mut Ui)| {
            let builder = egui::UiBuilder::new().id_salt(name).max_rect(rect);
            ui.scope_builder(builder, |ui| content(ui));
        };
        of(left.with_max_x(left.right() - 14.0), "drawing", &mut |ui| {
            let high = ui.available_height() - STRIP_ROOM - VALUES;
            ui.spacing_mut().item_spacing.y = 0.0;
            self.drawing(ui, high.max(LEAST));
        });
        let mut head = Some(head);
        of(right, "points", &mut |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| {
                if let Some(head) = head.take() {
                    head(ui);
                }
                self.points(ui);
                self.details(ui);
                self.hints(ui);
            });
        });
    }

    /// The curve, its colours, and the values below them.
    fn drawing(&mut self, ui: &mut Ui, height: f32) {
        let (all, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
        // Points at the ends are not cut off.
        let field = Field(all.shrink2(vec2(5.0, 5.0)));
        let (curve, chosen, values) = (&mut *self.curve, &mut *self.chosen, &self.values);
        let pointer = opacity_mouse(ui, all, field, (&mut *curve, &mut *chosen), values.unit);
        let marks = marks(curve, values.unit, field.0.width());
        let painter = ui.painter_at(all);
        painter.rect_filled(all, theme::RADIUS, theme::IMAGE);
        histogram(&painter, field, curve, values);
        below(&painter, field, curve);
        grid(&painter, field, &marks);
        line(ui, field, curve, *chosen);
        if let Some(at) = pointer {
            read_out(&painter, field, curve, at, values.unit);
        }

        let room = vec2(all.width(), STRIP_ROOM);
        let (strip, _) = ui.allocate_exact_size(room, Sense::hover());
        let bar = Field(Rect::from_min_size(
            strip.min + vec2(5.0, 0.0),
            vec2(strip.width() - 10.0, STRIP),
        ));
        color_mouse(ui, strip, bar, curve, chosen);
        colors(ui, bar, curve, *chosen);
        let room = vec2(all.width(), VALUES);
        let (rect, _) = ui.allocate_exact_size(room, Sense::hover());
        written(ui, rect, bar, &marks, values.unit);
    }

    /// The way from point to point, also without a mouse.
    fn points(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            let (now, count) = match *self.chosen {
                Some(Chosen::Color(i)) => (Some(i), self.curve.colors().len()),
                Some(Chosen::Opacity(i)) => (Some(i), self.curve.opacity().len()),
                None => (None, self.curve.opacity().len()),
            };
            let of_colors = matches!(*self.chosen, Some(Chosen::Color(_)));
            let to = |i| match of_colors {
                true => Chosen::Color(i),
                false => Chosen::Opacity(i),
            };
            let before = now.map_or(Some(0), |i| i.checked_sub(1));
            let next = Some(now.map_or(0, |i| i + 1)).filter(|i| *i < count);
            for (text, name, there) in [
                ("\u{2039}", "Previous point", before),
                ("\u{203a}", "Next point", next),
            ] {
                let button = egui::Button::new(text).min_size(vec2(24.0, 0.0));
                let button = ui.add_enabled(there.is_some(), button);
                let enabled = there.is_some();
                button.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, name));
                if button.on_hover_text(name).clicked() {
                    *self.chosen = there.map(to);
                }
            }
            let kind = if of_colors { "Colour" } else { "Point" };
            let text = match now {
                Some(i) => format!("{kind} {} of {count}", i + 1),
                None => format!("{count} points"),
            };
            ui.label(text);
            // In the middle to the next one, or to the one before the last.
            let place = |i: usize| match of_colors {
                true => self.curve.colors()[i].at,
                false => self.curve.opacity()[i].at,
            };
            let from = now.unwrap_or(0).min(count.saturating_sub(2));
            let middle = (count > 1).then(|| (place(from) + place(from + 1)) / 2.0);
            let hint = "Adds a point halfway to the next one";
            let add = ui.add_enabled(count < MOST && middle.is_some(), egui::Button::new("Add"));
            if let (true, Some(at)) = (add.on_hover_text(hint).clicked(), middle) {
                let new = match of_colors {
                    true => self.curve.add_color(at).map(Chosen::Color),
                    false => self.curve.add_opacity(at).map(Chosen::Opacity),
                };
                *self.chosen = new.or(*self.chosen);
            }
        });
    }

    fn details(&mut self, ui: &mut Ui) {
        details(ui, self.curve, self.chosen, self.values.unit);
    }

    fn hints(&self, ui: &mut Ui) {
        for text in [
            "Click for a new point, drag to move it, right-click to remove it. The strip below \
             has the colours, edited in the same way.",
            "Opacity is that of one millimetre. What is seen depends on these settings and is no \
             measurement.",
        ] {
            let text = egui::RichText::new(text).size(theme::SMALL);
            ui.add(egui::Label::new(text.color(theme::DIM)).wrap());
        }
    }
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

/// Says where the pointer is over the values, while it is there.
fn opacity_mouse(
    ui: &Ui,
    all: Rect,
    field: Field,
    (curve, chosen): (&mut Curve, &mut Option<Chosen>),
    unit: &Unit,
) -> Option<f64> {
    let response = ui.interact(all, ui.scope_id().with("curve"), Sense::click_and_drag());
    if response.has_focus() {
        arrows(ui, &response, curve, chosen, unit);
    }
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
    response.widget_info(|| {
        let mut info = WidgetInfo::labeled(Role::Image, true, "Opacity curve");
        if let Some(Chosen::Opacity(i)) = *chosen
            && let Some(knot) = curve.opacity().get(i)
        {
            let of = curve.opacity().len();
            let is = told(curve, knot.at, knot.opacity, unit);
            info.current_text_value = Some(format!("Point {} of {of}, {is}", i + 1));
        }
        info
    });
    if response.has_focus() {
        let line = Stroke::new(1.5, theme::ACCENT);
        let edge = all.expand(1.0);
        ui.painter()
            .rect_stroke(edge, theme::RADIUS, line, StrokeKind::Inside);
    }
    let dragged = response.dragged_by(PointerButton::Primary);
    let pointer = match dragged {
        true => response.interact_pointer_pos(),
        false => response.hover_pos(),
    };
    pointer.map(|p| match *chosen {
        // It can have stopped at its neighbour.
        Some(Chosen::Opacity(i)) if dragged => curve.opacity().get(i).map_or(0.0, |k| k.at),
        _ => field.at(p),
    })
}

/// The arrow keys move the chosen point, a tenth as far with Shift.
fn arrows(
    ui: &Ui,
    response: &Response,
    curve: &mut Curve,
    chosen: &mut Option<Chosen>,
    unit: &Unit,
) {
    let filter = egui::EventFilter {
        horizontal_arrows: true,
        vertical_arrows: true,
        ..Default::default()
    };
    ui.memory_mut(|m| m.set_focus_lock_filter(response.id, filter));
    let (way, fine) = ui.input(|i| {
        let pressed = |key| i.num_presses(key) as f64;
        let x = pressed(Key::ArrowRight) - pressed(Key::ArrowLeft);
        let y = pressed(Key::ArrowUp) - pressed(Key::ArrowDown);
        ([x, y], i.modifiers.shift)
    });
    if way == [0.0, 0.0] {
        return;
    }
    let Some(Chosen::Opacity(i)) = *chosen else {
        *chosen = Some(Chosen::Opacity(0));
        return;
    };
    let Some(&knot) = curve.opacity().get(i) else {
        return;
    };
    let part = if fine { 0.1 } else { 1.0 };
    // A whole value at least, where there are whole ones.
    let shown = curve.window().width * unit.factor;
    let step = shown / 100.0 * part;
    let step = if shown > 100.0 { step.max(1.0) } else { step };
    // As the curve is drawn, so that a step looks the same everywhere.
    let high = (f64::from(knot.opacity).sqrt() + way[1] * 0.02 * part).clamp(0.0, 1.0);
    let opacity = match way[1] == 0.0 {
        true => knot.opacity,
        false => (high * high) as f32,
    };
    curve.move_opacity(i, knot.at + way[0] * step / shown, opacity);
}

/// A place in words, as "312 HU, 14 %".
fn told(curve: &Curve, at: f64, opacity: f32, unit: &Unit) -> String {
    let value = number(
        curve.value(at) * unit.factor,
        curve.window().width * unit.factor,
    );
    let percent = opacity * 100.0;
    let digits = if percent < 10.0 { 1 } else { 0 };
    let name = if unit.name.is_empty() { "" } else { " " };
    format!("{value}{name}{}, {percent:.digits$} %", unit.name)
}

/// With as many digits as can be told apart in a range of this width.
fn number(value: f64, width: f64) -> String {
    let digits = (2.0 - width.abs().max(1e-6).log10().floor()).clamp(0.0, 6.0) as usize;
    let text = format!("{value:.digits$}");
    // Not "-0".
    match text
        .trim_start_matches('-')
        .chars()
        .all(|c| "0.".contains(c))
    {
        true => text.trim_start_matches('-').into(),
        false => text,
    }
}

/// Round values with their places, about one for every 80 points.
fn marks(curve: &Curve, unit: &Unit, wide: f32) -> Vec<(f64, f64)> {
    let ends = [0.0, 1.0].map(|at| curve.value(at) * unit.factor);
    let least = (ends[1] - ends[0]).abs() / f64::from((wide / 80.0).max(1.0));
    if !least.is_finite() || least <= 0.0 {
        return Vec::new();
    }
    let ten = 10f64.powf(least.log10().floor());
    let step = [1.0, 2.0, 5.0, 10.0].map(|n| n * ten);
    let step = step.into_iter().find(|s| *s >= least).unwrap_or(least);
    let first = (ends[0].min(ends[1]) / step).ceil() as i64;
    let last = (ends[0].max(ends[1]) / step).floor() as i64;
    let values = (first..=last.min(first + 100)).map(|n| n as f64 * step);
    values.map(|v| (v, curve.place(v / unit.factor))).collect()
}

/// Fine lines at the round values and at some opacities, and what these are.
fn grid(painter: &Painter, field: Field, marks: &[(f64, f64)]) {
    let line = Stroke::new(1.0, Color32::from_white_alpha(0x1c));
    for (_, at) in marks {
        painter.vline(field.x(*at), field.0.y_range(), line);
    }
    let mut last = field.0.bottom();
    for opacity in LINES {
        let y = field.point(0.0, opacity).y;
        if last - y < 13.0 {
            continue;
        }
        last = y;
        painter.hline(field.0.x_range(), y, line);
        let text = format!("{:.0} %", opacity * 100.0);
        let at = pos2(field.0.left() + 2.0, y);
        let font = theme::font(theme::SMALL);
        painter.text(at, Align2::LEFT_BOTTOM, text, font, theme::DIM);
    }
}

/// The round values below the colours. Those that would meet the one before are left out.
fn written(ui: &Ui, rect: Rect, bar: Field, marks: &[(f64, f64)], unit: &Unit) {
    let painter = ui.painter_at(rect.expand2(vec2(6.0, 0.0)));
    let font = theme::font(theme::SMALL);
    let name = painter.layout_no_wrap(unit.name.clone(), font.clone(), theme::DIM);
    let end = rect.right() - name.size().x;
    let step = marks.windows(2).next().map_or(1.0, |m| m[1].0 - m[0].0);
    let mut last = f32::NEG_INFINITY;
    for (value, at) in marks {
        let text = number(*value, step * 100.0);
        let words = painter.layout_no_wrap(text, font.clone(), theme::TEXT);
        let half = words.size().x / 2.0;
        let x = bar.x(*at).max(rect.left() + half);
        if x - half < last + 6.0 || x + half > end - 6.0 {
            continue;
        }
        last = x + half;
        painter.galley(pos2(x - half, rect.top()), words, theme::TEXT);
    }
    painter.galley(pos2(end, rect.top()), name, theme::DIM);
}

/// What is under the pointer: a line through the field, and the numbers beside it.
fn read_out(painter: &Painter, field: Field, curve: &Curve, at: f64, unit: &Unit) {
    let x = field.x(at);
    let line = Stroke::new(1.0, Color32::from_white_alpha(0x70));
    painter.vline(x, field.0.y_range(), line);
    let text = told(curve, at, curve.opacity_at(at), unit);
    let words = painter.layout_no_wrap(text, theme::font(theme::BODY), theme::TEXT);
    let room = words.size() + vec2(10.0, 4.0);
    let left = match x + 8.0 + room.x > field.0.right() {
        true => x - 8.0 - room.x,
        false => x + 8.0,
    };
    let left = left.max(field.0.left());
    let place = Rect::from_min_size(pos2(left, field.0.top()), room);
    painter.rect_filled(place, 4.0, Color32::from_black_alpha(200));
    painter.galley(place.min + vec2(5.0, 2.0), words, theme::TEXT);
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

/// How often the values occur, for those that the curve covers, as the logarithm.
fn histogram(painter: &Painter, field: Field, curve: &Curve, values: &Values) {
    let Some(bars) = values.histogram else {
        return;
    };
    let heights = heights(bars, values.range, curve, (field.0.width() / 2.0) as usize);
    let wide = field.0.width() / heights.len().max(1) as f32;
    let mut mesh = Mesh::default();
    for (i, height) in heights.iter().enumerate().filter(|(_, h)| **h > 0.0) {
        let left = field.0.left() + i as f32 * wide;
        let top = field.0.bottom() - height * field.0.height();
        let bar = Rect::from_min_max(pos2(left, top), pos2(left + wide, field.0.bottom()));
        mesh.add_colored_rect(bar, theme::PRESSED);
    }
    painter.add(Shape::mesh(mesh));
}

/// The highest bar in each of so many columns over the curve, 0 where there are no values.
fn heights(bars: &[f32], range: [f32; 2], curve: &Curve, columns: usize) -> Vec<f32> {
    let [min, max] = range.map(f64::from);
    let each = (max - min) / bars.len().max(1) as f64;
    let bar = |at: f64| (curve.value(at) - min) / each;
    let column = |i: usize| {
        let [from, to] = [i, i + 1].map(|n| bar(n as f64 / columns as f64));
        if to <= 0.0 || from >= bars.len() as f64 || !from.is_finite() || !to.is_finite() {
            return 0.0;
        }
        let first = from.max(0.0) as usize;
        let last = (to.ceil() as usize).clamp(first + 1, bars.len());
        bars[first..last].iter().copied().fold(0.0, f32::max)
    };
    (0..columns).map(column).collect()
}

/// Where the curve bends, and enough places between, so that peaks keep their height.
fn places(curve: &Curve) -> Vec<f64> {
    const STEPS: usize = 160;
    let mut places: Vec<f64> = (0..=STEPS).map(|i| i as f64 / STEPS as f64).collect();
    places.extend(curve.opacity().iter().map(|k| k.at));
    places.extend(curve.colors().iter().map(|s| s.at));
    places.sort_by(f64::total_cmp);
    places
}

/// The colours between the curve and its ground. The bars behind them are still seen.
fn below(painter: &Painter, field: Field, curve: &Curve) {
    let mut mesh = Mesh::default();
    for (i, at) in places(curve).into_iter().enumerate() {
        let color = color32(curve.color_at(at)).gamma_multiply(0.62);
        mesh.colored_vertex(field.point(at, curve.opacity_at(at)), color);
        mesh.colored_vertex(pos2(field.x(at), field.0.bottom()), color);
        if i > 0 {
            let n = 2 * i as u32;
            mesh.add_triangle(n - 2, n - 1, n);
            mesh.add_triangle(n - 1, n + 1, n);
        }
    }
    painter.add(Shape::mesh(mesh));
}

fn line(ui: &Ui, field: Field, curve: &Curve, chosen: Option<Chosen>) {
    let painter = ui.painter();
    let points = places(curve).into_iter();
    let points = points.map(|at| field.point(at, curve.opacity_at(at)));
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

#[cfg(test)]
mod tests {
    use super::*;
    use viewer_render::Preset;
    use viewer_types::Window;

    fn hounsfield() -> Unit {
        Unit {
            name: "HU".into(),
            factor: 1.0,
        }
    }

    fn curve(center: f64, width: f64) -> Curve {
        let window = Window {
            center: 40.0,
            width: 400.0,
        };
        let mut curve = Curve::of(Preset::CtBone, window).unwrap();
        curve.set_window(Window { center, width });
        curve
    }

    #[test]
    fn the_values_below_the_curve_are_round_and_in_their_places() {
        let curve = curve(300.0, 250.0);
        let marks = marks(&curve, &hounsfield(), 640.0);
        let values: Vec<f64> = marks.iter().map(|m| m.0).collect();
        assert_eq!(values, [200.0, 250.0, 300.0, 350.0, 400.0]);
        for (value, at) in marks {
            assert!((curve.value(at) - value).abs() < 1e-9);
        }
        // Of a narrow panel fewer, and never none that could be read.
        assert!((1..=3).contains(&super::marks(&curve, &hounsfield(), 180.0).len()));
        assert_eq!(number(312.4, 250.0), "312");
        assert_eq!(number(0.1234, 0.5), "0.123");
        assert_eq!(number(-0.2, 400.0), "0");
        assert_eq!(told(&curve, 0.5, 0.05, &hounsfield()), "300 HU, 5.0 %");
    }

    /// Vessel and bone 100 HU apart are two hills, and not one bar.
    #[test]
    fn the_histogram_is_fine_enough_between_vessel_and_bone() {
        let range = [-1000.0, 3095.0];
        let mut bars = vec![0.0; super::super::gpu::BARS];
        let each = 4095.0 / bars.len() as f32;
        for value in [300.0, 400.0] {
            bars[((value + 1000.0) / each) as usize] = 1.0;
        }
        let heights = heights(&bars, range, &curve(350.0, 250.0), 300);
        assert_eq!(heights.len(), 300);
        let hills = heights.windows(2).filter(|h| h[0] == 0.0 && h[1] > 0.0);
        assert_eq!(hills.count(), 2);
        let at = |value: f32| ((value - 225.0) / 250.0 * 300.0) as usize;
        assert!(heights[at(300.0)] == 1.0 && heights[at(350.0)] == 0.0);
        // Beyond the values there is nothing.
        assert!(
            super::heights(&bars, range, &curve(9000.0, 100.0), 50)
                .iter()
                .all(|h| *h == 0.0)
        );
    }
}
