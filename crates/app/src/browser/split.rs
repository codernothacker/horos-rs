//! The parts of the study list and the dividers between them. Their places are remembered.

use crate::look::{self, INK, Weight, widgets};
use eframe::egui::{
    Color32, CursorIcon, Rect, Response, Role, Sense, Stroke, StrokeKind, Ui, UiBuilder,
    WidgetInfo, pos2, vec2,
};
use serde::{Deserialize, Serialize};

/// Sizes in points. What does not fit is made smaller only on the screen.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Panes {
    /// Width of albums, sources and activity.
    pub side: f32,
    pub sources: f32,
    pub activity: f32,
    /// Width of the other studies of the patient.
    pub history: f32,
    pub show_history: bool,
    /// Height of the small pictures and the large one.
    pub lower: f32,
    /// Width of the small pictures.
    pub matrix: f32,
}

impl Default for Panes {
    fn default() -> Self {
        Self {
            side: 184.0,
            sources: 190.0,
            activity: 108.0,
            history: 184.0,
            show_history: true,
            lower: 330.0,
            matrix: 430.0,
        }
    }
}

/// Room on each side of the line in which it can be taken.
const GRAB: f32 = 4.0;

/// A line between two parts, which is seen while the mouse is there. Returns how far it was moved in this frame.
pub fn divider(ui: &mut Ui, line: Rect, name: &str) -> (f32, Response) {
    let upright = line.height() > line.width();
    let grab = if upright {
        line.expand2(vec2(GRAB, 0.0))
    } else {
        line.expand2(vec2(0.0, GRAB))
    };
    let response = ui.interact(grab, ui.scope_id().with(name), Sense::click_and_drag());
    response.widget_info(|| WidgetInfo::labeled(Role::Splitter, true, name));
    let color = if response.hovered() || response.dragged() {
        Color32::from_white_alpha(0x60)
    } else {
        Color32::TRANSPARENT
    };
    let cursor = if upright {
        CursorIcon::ResizeHorizontal
    } else {
        CursorIcon::ResizeVertical
    };
    let stroke = Stroke::new(1.0, color);
    let painter = ui.painter();
    let by = if upright {
        painter.vline(line.center().x, line.y_range(), stroke);
        response.drag_delta().x
    } else {
        painter.hline(line.x_range(), line.center().y, stroke);
        response.drag_delta().y
    };
    (by, response.on_hover_and_drag_cursor(cursor))
}

/// Draws a part in its place and nowhere else.
pub fn part(ui: &mut Ui, rect: Rect, name: &str, content: impl FnOnce(&mut Ui)) {
    if rect.width() < 1.0 || rect.height() < 1.0 {
        return;
    }
    let builder = UiBuilder::new().id_salt(name).max_rect(rect);
    ui.scope_builder(builder, |ui| {
        ui.set_clip_rect(rect.intersect(ui.clip_rect()));
        content(ui);
    });
}

/// As [`part`], for controls that float: their shadows go beyond the place.
pub fn free(ui: &mut Ui, rect: Rect, name: &str, content: impl FnOnce(&mut Ui)) {
    if rect.width() >= 1.0 && rect.height() >= 1.0 {
        let builder = UiBuilder::new().id_salt(name).max_rect(rect);
        ui.scope_builder(builder, content);
    }
}

/// As [`part`], on a ground that floats.
pub fn card(ui: &mut Ui, rect: Rect, name: &str, content: impl FnOnce(&mut Ui)) {
    if rect.width() > 2.0 * PAD && rect.height() > 2.0 * PAD {
        look::float(ui.painter(), rect, ROUND);
        part(ui, rect.shrink(PAD), name, content);
    }
}

/// What such a ground, or a picture with the same corners, covers for certain. Whole points,
/// so that no line stays free between it and what is around.
pub fn inside(rect: Rect) -> Rect {
    rect.shrink((ROUND * 0.4).ceil()).round()
}

/// The title of a part, as wide as it is. Returns what is below.
pub fn title(ui: &mut Ui, rect: Rect, text: &str, spoken: &str) -> Rect {
    let (head, body) = rect.split_top_bottom_at_y(rect.top() + HEADER);
    let response = ui.interact(head, ui.scope_id().with(("title", spoken)), Sense::hover());
    response.widget_info(|| WidgetInfo::labeled(Role::Label, true, spoken));
    let room = head.width() - 2.0 * PADDING;
    let galley = widgets::line(ui, text, look::SMALL, Weight::Semi, INK, room);
    let at = pos2(
        head.left() + PADDING,
        head.center().y - galley.size().y / 2.0,
    );
    ui.painter_at(head).galley(at, galley, INK);
    body
}

/// Behind a line of a list: the chosen ones, and the one below the mouse.
pub fn ground(ui: &Ui, rect: Rect, on: bool, hovered: bool) {
    let light = match () {
        _ if on => look::chosen(),
        _ if hovered => look::hovered(),
        _ => return,
    };
    let seen = rect.intersect(ui.clip_rect()).shrink2(vec2(0.0, 1.0));
    ui.painter().rect_filled(seen, look::radius(7.0), light);
}

/// Around the line that has the keyboard.
pub fn frame(ui: &Ui, rect: Rect) {
    let line = Stroke::new(1.0, INK.gamma_multiply(0.7));
    let seen = rect.intersect(ui.clip_rect()).shrink2(vec2(0.0, 1.0));
    ui.painter()
        .rect_stroke(seen, look::radius(7.0), line, StrokeKind::Inside);
}

pub const PADDING: f32 = 6.0;
/// Of the corners.
pub const ROUND: f32 = 16.0;
/// Between a floating ground and what is on it.
pub const PAD: f32 = 6.0;
/// Between the parts, and around all of them.
pub const GAP: f32 = 8.0;
/// Of a line in a list.
pub const ROW: f32 = 21.0;
pub const HEADER: f32 = 24.0;
