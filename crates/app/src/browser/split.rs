//! The parts of the study list and the dividers between them. Their places are remembered.

use crate::theme;
use eframe::egui::{
    self, CursorIcon, Rect, Response, Role, Sense, Stroke, Ui, UiBuilder, WidgetInfo, pos2, vec2,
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
            side: 192.0,
            sources: 190.0,
            activity: 108.0,
            history: 192.0,
            show_history: true,
            lower: 330.0,
            matrix: 430.0,
        }
    }
}

/// Room on each side of the line in which it can be taken.
const GRAB: f32 = 4.0;

/// A line between two parts. Returns how far it was moved in this frame.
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
        theme::ACCENT
    } else {
        theme::LINE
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

/// The title of a part, as wide as it is. Returns what is below.
pub fn title(ui: &mut Ui, rect: Rect, text: &str, spoken: &str) -> Rect {
    let (head, body) = rect.split_top_bottom_at_y(rect.top() + HEADER);
    let response = ui.interact(head, ui.scope_id().with(("title", spoken)), Sense::hover());
    response.widget_info(|| WidgetInfo::labeled(Role::Label, true, spoken));
    let painter = ui.painter_at(head);
    painter.rect_filled(head, 0.0, theme::PANEL);
    let line = Stroke::new(1.0, theme::LINE);
    painter.hline(head.x_range(), head.bottom() - 0.5, line);
    let galley = theme::line(
        ui,
        text,
        theme::SMALL,
        theme::TEXT,
        head.width() - 2.0 * PADDING,
    );
    let at = pos2(
        head.left() + PADDING,
        head.center().y - galley.size().y / 2.0,
    );
    painter.galley(at, galley, theme::TEXT);
    body
}

pub const PADDING: f32 = 6.0;
/// Of a line in a list.
pub const ROW: f32 = 20.0;
pub const HEADER: f32 = 22.0;

/// Every second line of a list is a little lighter.
pub fn stripe(line: u32) -> Option<egui::Color32> {
    (line % 2 == 1).then_some(theme::STRIPE)
}
