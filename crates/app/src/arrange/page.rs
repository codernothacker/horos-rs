//! Parts that the pages have in common.

use crate::pacs::widgets::part;
use crate::theme;
use eframe::egui::{Ui, vec2};

/// The width that lines stay readable in.
const WIDEST: f32 = 1200.0;

/// All of a page, in the middle of a wide window.
pub fn whole(ui: &mut Ui, content: impl FnOnce(&mut Ui)) {
    eframe::egui::Frame::new().inner_margin(12).show(ui, |ui| {
        ui.set_max_width(ui.available_width().min(WIDEST));
        ui.spacing_mut().item_spacing = vec2(10.0, 8.0);
        content(ui);
    });
}

/// A part of a page, as wide as there is room.
pub fn card<R>(ui: &mut Ui, content: impl FnOnce(&mut Ui) -> R) -> R {
    let width = ui.available_width();
    part()
        .show(ui, |ui| {
            ui.set_width(width - 34.0);
            content(ui)
        })
        .inner
}

/// A small button for what is done to a line.
pub fn small(ui: &mut Ui, words: &str, name: &str, ready: bool) -> bool {
    let button = eframe::egui::Button::new(words).min_size(vec2(28.0, theme::CONTROL));
    let response = ui.add_enabled(ready, button);
    response
        .widget_info(|| eframe::egui::WidgetInfo::labeled(eframe::egui::Role::Button, ready, name));
    response.on_hover_text(name).clicked()
}
