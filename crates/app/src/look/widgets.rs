//! Controls that float above images, and the few others of the design. Every one tells screen
//! readers and tests its name.

use super::*;
use crate::keys;
use eframe::egui::{
    Align2, Galley, Margin, Pos2, Response, Role, Sense, TextureHandle, Ui, Vec2, WidgetInfo, pos2,
    vec2,
};
use std::sync::Arc;

/// What a control does and the key for it, beside the pointer.
pub fn tip(response: Response, words: &str, keys: &str) -> Response {
    response.on_hover_ui(|ui| {
        ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new(words)
                    .font(text(NOTE, Weight::Medium))
                    .color(INK),
            );
            if !keys.is_empty() {
                let keys = egui::RichText::new(keys).font(text(SMALL, Weight::Semi));
                ui.label(keys.color(DIM));
            }
        });
    })
}

/// Up to so many lines of words, that end in "…" when they do not fit.
pub fn lines(
    ui: &Ui,
    words: &str,
    size: f32,
    weight: Weight,
    color: Color32,
    width: f32,
    rows: usize,
) -> Arc<Galley> {
    let mut job = egui::text::LayoutJob::simple(words.to_owned(), text(size, weight), color, width);
    job.wrap.max_rows = rows;
    ui.painter().layout_job(job)
}

pub fn focus(ui: &Ui, response: &Response, rect: Rect, round: f32) {
    if response.has_focus() {
        let line = Stroke::new(2.0, INK);
        ui.painter()
            .rect_stroke(rect.shrink(1.0), radius(round), line, StrokeKind::Inside);
    }
}

fn galley(ui: &Ui, words: &str, size: f32, weight: Weight, color: Color32) -> Arc<Galley> {
    ui.painter()
        .layout_no_wrap(words.to_owned(), text(size, weight), color)
}

/// One line that ends in "…" when it does not fit.
pub fn line(
    ui: &Ui,
    words: &str,
    size: f32,
    weight: Weight,
    color: Color32,
    width: f32,
) -> Arc<Galley> {
    let font = text(size, weight);
    let mut job = egui::text::LayoutJob::simple_singleline(words.to_owned(), font, color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(width.max(0.0));
    ui.painter().layout_job(job)
}

/// The colour of the words on a control, and the light above its ground.
fn state(ui: &Ui, response: &Response, on: bool) -> (Color32, Option<Color32>) {
    match () {
        _ if !ui.is_enabled() => (DIM.gamma_multiply(0.45), None),
        _ if on || response.is_pointer_button_down_on() => (INK, Some(chosen())),
        _ if response.hovered() => (INK, Some(hovered())),
        _ => (INK, None),
    }
}

/// A round control that floats by itself. `name` is spoken and shown as its tip.
pub fn round(ui: &mut Ui, size: Size, glyph: Glyph, on: bool, name: &str, keys: &str) -> Response {
    let name = &*keys::told(name);
    let side = size.control();
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(side), Sense::click());
    let enabled = ui.is_enabled();
    response.widget_info(|| WidgetInfo::selected(Role::Button, enabled, on, name));
    let (color, light) = state(ui, &response, on);
    float(ui.painter(), rect, side / 2.0);
    if let Some(light) = light {
        ui.painter().circle_filled(rect.center(), side / 2.0, light);
    }
    glyph.paint(ui.painter(), rect.center(), side * 0.42, color);
    focus(ui, &response, rect, side / 2.0);
    tip(response, name, keys)
}

/// As [`round`], but without a ground of its own, for places that already float.
pub fn plain(ui: &mut Ui, side: f32, glyph: Glyph, on: bool, name: &str, keys: &str) -> Response {
    let name = &*keys::told(name);
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(side), Sense::click());
    let enabled = ui.is_enabled();
    response.widget_info(|| WidgetInfo::selected(Role::Button, enabled, on, name));
    let (color, light) = state(ui, &response, on);
    if let Some(light) = light {
        ui.painter().circle_filled(rect.center(), side / 2.0, light);
    }
    let picture = (side * 0.45).clamp(15.0, 23.0);
    glyph.paint(ui.painter(), rect.center(), picture, color);
    focus(ui, &response, rect, side / 2.0);
    tip(response, name, keys)
}

/// A pill with a picture and words that floats by itself.
pub fn pill(ui: &mut Ui, size: Size, glyph: Option<Glyph>, words: &str) -> Response {
    words_in_pill(ui, size.control(), glyph, words, words, false)
}

/// The white button for what is done most. One of them at a time.
pub fn main_button(ui: &mut Ui, size: Size, words: &str) -> Response {
    words_in_pill(ui, size.control(), None, words, words, true)
}

fn words_in_pill(
    ui: &mut Ui,
    height: f32,
    glyph: Option<Glyph>,
    words: &str,
    name: &str,
    white: bool,
) -> Response {
    let weight = if white { Weight::Semi } else { Weight::Medium };
    let galley = galley(ui, words, BODY, weight, INK);
    let picture = if glyph.is_some() { 32.0 } else { 0.0 };
    let size = vec2(galley.size().x + picture + height * 0.8, height);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let enabled = ui.is_enabled();
    response.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, name));
    let (mut color, light) = state(ui, &response, false);
    if white {
        let fill = match (enabled, light) {
            (false, _) => Color32::from_gray(90),
            (_, Some(_)) => Color32::from_gray(225),
            _ => Color32::WHITE,
        };
        ui.painter().rect_filled(rect, radius(height / 2.0), fill);
        color = ON_LIGHT;
    } else {
        float(ui.painter(), rect, height / 2.0);
        if let Some(light) = light {
            ui.painter().rect_filled(rect, radius(height / 2.0), light);
        }
    }
    let left = rect.left() + height * 0.4;
    if let Some(glyph) = glyph {
        let at = pos2(left + 10.0, rect.center().y);
        glyph.paint(ui.painter(), at, 20.0, color);
    }
    let at = pos2(left + picture, rect.center().y - galley.size().y / 2.0);
    ui.painter()
        .galley_with_override_text_color(at, galley, color);
    focus(ui, &response, rect, height / 2.0);
    response
}

/// The pill that opens the command search.
pub fn search_pill(ui: &mut Ui, size: Size, width: f32, words: &str) -> Response {
    let height = size.control();
    let (rect, response) = ui.allocate_exact_size(vec2(width, height), Sense::click());
    let enabled = ui.is_enabled();
    response.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, words));
    float(ui.painter(), rect, height / 2.0);
    if response.hovered() {
        ui.painter()
            .rect_filled(rect, radius(height / 2.0), hovered());
    }
    let left = rect.left() + height * 0.4;
    let y = rect.center().y;
    Glyph::Find.paint(ui.painter(), pos2(left + 10.0, y), 20.0, DIM);
    let keys = galley(ui, &crate::keys::for_search(), SMALL, Weight::Medium, DIM);
    let right = rect.right() - height * 0.4 - keys.size().x;
    let room = right - left - 40.0;
    let words = line(ui, words, BODY, Weight::Medium, DIM, room);
    ui.painter()
        .galley(pos2(left + 32.0, y - words.size().y / 2.0), words, DIM);
    ui.painter()
        .galley(pos2(right, y - keys.size().y / 2.0), keys, DIM);
    focus(ui, &response, rect, height / 2.0);
    response
}

/// Several names in a floating pill, one of them chosen. Returns the one that was clicked.
/// `after` can add to the end of the pill.
pub fn segments<T: Copy + PartialEq>(
    ui: &mut Ui,
    size: Size,
    options: &[(T, &str)],
    now: Option<T>,
    after: impl FnOnce(&mut Ui),
) -> Option<T> {
    let height = size.segments();
    let mut clicked = None;
    floating(ui, height / 2.0, Margin::same(4), |ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        for (value, name) in options {
            if segment(ui, height - 8.0, name, now == Some(*value)).clicked() {
                clicked = Some(*value);
            }
        }
        after(ui);
    });
    clicked
}

/// One name of [`segments`].
pub fn segment(ui: &mut Ui, height: f32, name: &str, on: bool) -> Response {
    let weight = if on { Weight::Semi } else { Weight::Medium };
    // As wide as when it is chosen, so that the others stay where they are.
    let widest = galley(ui, name, BODY, Weight::Semi, INK).size().x;
    let galley = galley(ui, name, BODY, weight, INK);
    let size = vec2(widest + height * 0.9, height);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let enabled = ui.is_enabled();
    response.widget_info(|| WidgetInfo::selected(Role::RadioButton, enabled, on, name));
    let (color, light) = state(ui, &response, on);
    if let Some(light) = light {
        ui.painter().rect_filled(rect, radius(height / 2.0), light);
    }
    center(ui, rect, galley, color);
    focus(ui, &response, rect, height / 2.0);
    response
}

fn center(ui: &Ui, rect: Rect, galley: Arc<Galley>, color: Color32) {
    let at = rect.center() - galley.size() / 2.0;
    ui.painter()
        .galley_with_override_text_color(at, galley, color);
}

/// A floating ground for a row of controls, as high as they are.
pub fn floating<R>(
    ui: &mut Ui,
    round: f32,
    margin: Margin,
    content: impl FnOnce(&mut Ui) -> R,
) -> egui::InnerResponse<R> {
    let ground = ui.painter().add(Shape::Noop);
    let frame = egui::Frame::new().inner_margin(margin);
    let shown = frame.show(ui, |ui| ui.horizontal(content).inner);
    let shape = shape(ui.ctx(), shown.response.rect, round);
    ui.painter().set(ground, shape);
    shown
}

/// A floating card with any content below each other.
pub fn card<R>(ui: &mut Ui, content: impl FnOnce(&mut Ui) -> R) -> egui::InnerResponse<R> {
    let ground = ui.painter().add(Shape::Noop);
    let frame = egui::Frame::new().inner_margin(Margin::symmetric(18, 12));
    let shown = frame.show(ui, content);
    let shape = shape(ui.ctx(), shown.response.rect, CARD);
    ui.painter().set(ground, shape);
    shown
}

/// The dock for the tools, at the bottom of a window.
pub fn dock<R>(
    ui: &mut Ui,
    size: Size,
    tools: impl FnOnce(&mut Ui) -> R,
) -> egui::InnerResponse<R> {
    floating(ui, size.dock() / 2.0, Margin::same(10), |ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        tools(ui)
    })
}

/// A tool of the dock. The one that is in use is white and says its name.
pub fn dock_tool(
    ui: &mut Ui,
    size: Size,
    glyph: Glyph,
    on: bool,
    name: &str,
    hint: &str,
    keys: &str,
) -> Response {
    if !on {
        return plain(ui, size.control(), glyph, false, hint, keys);
    }
    let hint = &*keys::told(hint);
    let height = size.control();
    let words = galley(ui, name, BODY, Weight::Semi, ON_LIGHT);
    let wide = vec2(words.size().x + 32.0 + height * 0.8, height);
    let (rect, response) = ui.allocate_exact_size(wide, Sense::click());
    let enabled = ui.is_enabled();
    response.widget_info(|| WidgetInfo::selected(Role::Button, enabled, true, hint));
    ui.painter()
        .rect_filled(rect, radius(height / 2.0), Color32::WHITE);
    let left = rect.left() + height * 0.4;
    let y = rect.center().y;
    glyph.paint(ui.painter(), pos2(left + 10.0, y), 21.0, ON_LIGHT);
    ui.painter()
        .galley(pos2(left + 32.0, y - words.size().y / 2.0), words, ON_LIGHT);
    focus(ui, &response, rect, height / 2.0);
    tip(response, hint, keys)
}

/// A picture with round corners. `frame` is the colour of its study when it is shown now;
/// `instead` are words for when there is no picture.
pub fn thumbnail(
    ui: &mut Ui,
    side: f32,
    texture: Option<&TextureHandle>,
    frame: Option<Color32>,
    instead: &str,
    name: &str,
) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(side), Sense::click_and_drag());
    let enabled = ui.is_enabled();
    let on = frame.is_some();
    response.widget_info(|| WidgetInfo::selected(Role::Button, enabled, on, name));
    framed(ui, &response, rect, texture, frame, instead);
    response
}

/// The same as a part of something larger that is clicked.
pub fn framed(
    ui: &Ui,
    response: &Response,
    rect: Rect,
    texture: Option<&TextureHandle>,
    frame: Option<Color32>,
    instead: &str,
) {
    let side = rect.width();
    picture(ui, rect, texture, instead);
    let round = radius(side * ROUND);
    let (width, color) = match frame {
        Some(color) => (2.5, color),
        None if response.hovered() => (1.5, Color32::from_white_alpha(0x80)),
        None => (1.0, Color32::from_white_alpha(0x29)),
    };
    ui.painter()
        .rect_stroke(rect, round, Stroke::new(width, color), StrokeKind::Outside);
    focus(ui, response, rect, side * ROUND);
}

/// A small picture that fills a square with round corners.
pub fn picture(ui: &Ui, rect: Rect, texture: Option<&TextureHandle>, instead: &str) {
    let round = radius(rect.width() * ROUND);
    ui.painter().rect_filled(rect, round, Color32::BLACK);
    match texture {
        Some(texture) => {
            // All of the picture, in the middle.
            let size = texture.resolution_vec2();
            let size = size * (rect.width() / size.max_elem().max(1.0));
            let place = Rect::from_center_size(rect.center(), size);
            let image = egui::Image::new((texture.id(), size)).corner_radius(round);
            image.paint_at(ui, place);
        }
        None => {
            let words = line(ui, instead, 11.0, Weight::Medium, DIM, rect.width() - 8.0);
            center(ui, rect, words, DIM);
        }
    }
}

/// A study on the [`timeline`].
pub struct Moment {
    /// Such as "Nov 2025".
    pub when: String,
    /// Such as "CT".
    pub what: String,
    /// 0 to 1, from the oldest to the newest.
    pub place: f32,
    /// [`REST`] for those that are not in sight.
    pub color: Color32,
    /// The page is about it: it has a ring.
    pub chosen: bool,
    /// It is on another computer: a ring instead of the dot.
    pub away: bool,
}

/// The studies of a patient on a line. Returns the one that was clicked. Those that would lie
/// over each other are moved apart, the newest stays.
pub fn timeline(ui: &mut Ui, moments: &[Moment], width: f32) -> Option<usize> {
    const DOT: f32 = 5.5;
    let laid: Vec<_> = moments
        .iter()
        .map(|m| {
            let when = galley(ui, &m.when, BODY, Weight::Semi, INK);
            let what = galley(ui, &m.what, NOTE, Weight::Medium, DIM);
            (when, what)
        })
        .collect();
    let widths: Vec<f32> = laid
        .iter()
        .map(|(a, b)| a.size().x.max(b.size().x) + 18.0)
        .collect();
    let lefts = places(moments, &widths, width);
    let (rect, _) = ui.allocate_exact_size(vec2(width, 72.0), Sense::hover());
    let y = rect.top() + 12.0;
    let dot = |i: usize| pos2(rect.left() + lefts[i] + DOT + 4.0, y);
    for i in 1..moments.len() {
        let line = [dot(i - 1) + vec2(10.0, 0.0), dot(i) - vec2(10.0, 0.0)];
        if line[1].x > line[0].x {
            let color = if moments[i - 1].color == REST || moments[i - 1].away {
                Color32::from_white_alpha(0x33)
            } else {
                moments[i - 1].color
            };
            ui.painter().line_segment(line, Stroke::new(3.0, color));
        }
    }
    let id = ui.scope_id().with("timeline");
    let mut clicked = None;
    for (i, (when, what)) in laid.into_iter().enumerate() {
        let left = rect.left() + lefts[i];
        let place = Rect::from_min_size(pos2(left, rect.top()), vec2(widths[i], rect.height()));
        let response = ui.interact(place, id.with(i), Sense::click());
        let away = if moments[i].away { ", not here" } else { "" };
        let name = format!("{} {}{away}", moments[i].when, moments[i].what);
        let enabled = ui.is_enabled();
        let chosen = moments[i].chosen;
        response.widget_info(|| WidgetInfo::selected(Role::Button, enabled, chosen, &name));
        if response.hovered() || response.has_focus() {
            ui.painter().rect_filled(place, radius(10.0), hovered());
        }
        if moments[i].away {
            let line = Stroke::new(2.0, moments[i].color);
            ui.painter().circle_stroke(dot(i), DOT - 1.0, line);
        } else {
            ui.painter().circle_filled(dot(i), DOT, moments[i].color);
        }
        if chosen {
            let ring = Stroke::new(2.0, INK);
            ui.painter().circle_stroke(dot(i), DOT + 3.5, ring);
        }
        ui.painter().galley(pos2(left + 4.0, y + 17.0), when, INK);
        ui.painter().galley(pos2(left + 4.0, y + 37.0), what, DIM);
        if response.clicked() {
            clicked = Some(i);
        }
    }
    clicked
}

/// Left ends that keep the words apart, as near to their time as possible.
pub(super) fn places(moments: &[Moment], widths: &[f32], width: f32) -> Vec<f32> {
    let mut lefts: Vec<f32> = moments
        .iter()
        .zip(widths)
        .map(|(m, w)| m.place.clamp(0.0, 1.0) * (width - w).max(0.0))
        .collect();
    let mut limit = width;
    for i in (0..lefts.len()).rev() {
        lefts[i] = lefts[i].min(limit - widths[i]);
        limit = lefts[i];
    }
    // Without enough room the oldest begin at the left edge.
    let mut least = 0.0;
    for (left, w) in lefts.iter_mut().zip(widths) {
        if *left < least {
            *left = least;
            least = *left + w;
        } else {
            break;
        }
    }
    lefts
}

/// "Not for diagnostic use" and other warnings, readable on any ground.
pub fn warning(ui: &Ui, at: Pos2, align: Align2, words: &str) -> Rect {
    crate::viewer::image_text(ui.painter(), at, align, words, SMALL, WARN)
}
