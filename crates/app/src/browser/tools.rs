//! The bar above the list: import, search and filters.

use super::filter::{conditions, modality_box, removable};
use super::{Browser, BrowserContext, Request, icons, words};
use crate::theme;
use eframe::egui::{self, Align, Key, Layout, Popup, Ui};
use std::sync::Arc;

/// Below this width the words on the import button go.
const NARROW: f32 = 560.0;

impl Browser {
    pub(super) fn tool_bar(&mut self, ui: &mut Ui, cx: &mut BrowserContext) {
        egui::Panel::top("list-tools")
            .frame(theme::bar(false))
            .show_separator_line(true)
            .show(ui, |ui| {
                self.tools(ui, cx);
                if self.show_filters {
                    ui.add_space(4.0);
                    let overview = Arc::clone(&self.overview);
                    if self.form.ui(ui, &overview.modalities, false) {
                        self.apply_filter();
                    }
                }
                self.active_filters(ui);
            });
    }

    fn tools(&mut self, ui: &mut Ui, cx: &mut BrowserContext) {
        let busy = cx.importing.is_some();
        let narrow = ui.available_width() < NARROW;
        ui.horizontal(|ui| {
            let import = ui
                .add_enabled_ui(!busy, |ui| {
                    if narrow {
                        theme::tool(ui, icons::Folder, false, "Import folder")
                    } else {
                        theme::action(ui, icons::Folder, "Import folder")
                    }
                })
                .inner
                .on_hover_text("Copy the images of a folder into the library. Dropping files or folders on this window does the same.");
            if import.clicked() {
                cx.requests.push(Request::PickFolder);
            }
            ui.add_space(6.0);
            self.search_field(ui);
            let mut modalities = self.form.plain.modalities.clone();
            modality_box(ui, "modality", &mut modalities, &self.overview.modalities);
            if modalities != self.form.plain.modalities {
                self.form.plain.modalities = modalities;
                self.apply_filter();
            }
            let hint = "More filters";
            if theme::tool(ui, icons::Funnel, self.show_filters, hint).clicked() {
                self.show_filters ^= true;
            }
            let more = theme::tool(ui, icons::More, false, "More");
            Popup::menu(&more).show(|ui| self.list_menu(ui, cx));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| self.number(ui));
        });
    }

    fn search_field(&mut self, ui: &mut Ui) {
        // The controls after the field need this much.
        let rest = 116.0 + 4.0 * 30.0 + 6.0 * ui.spacing().item_spacing.x;
        let width = (ui.available_width() - rest).clamp(80.0, 230.0);
        let mut text = self.form.plain.text.clone();
        let field = egui::TextEdit::singleline(&mut text)
            .hint_text("Name, ID or description")
            .desired_width(width)
            .align(egui::Align2::LEFT_CENTER)
            .min_size(egui::vec2(0.0, theme::CONTROL));
        let field = ui.add(field);
        if ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, Key::F)) {
            field.request_focus();
        }
        if field.changed() {
            self.search(&text);
        }
        if !text.is_empty() && theme::tool(ui, theme::Close, false, "Clear search").clicked() {
            self.search("");
        }
    }

    /// The number of studies, when there is room for it.
    fn number(&self, ui: &mut Ui) {
        let text = self
            .total
            .map_or_else(String::new, |n| words::studies(n as usize));
        let width = ui.available_width();
        let galley = theme::line(ui, text, theme::BODY, theme::DIM, f32::INFINITY);
        if galley.size().x <= width {
            ui.label(galley);
        }
    }

    /// Every condition that keeps studies out of the list.
    fn active_filters(&mut self, ui: &mut Ui) {
        let active = conditions(&self.query.filter);
        let album = self.query.album.map(|id| {
            let album = self.overview.album(id);
            album.map_or_else(String::new, |a| a.name.clone())
        });
        if active.is_empty() && album.is_none() {
            return;
        }
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            ui.colored_label(theme::DIM, "Only shown:");
            if let Some(name) = album
                && removable(ui, &format!("Album: {name}"))
            {
                self.show_album(None);
            }
            if active.is_empty() {
                return;
            }
            for (field, text) in &active {
                if removable(ui, text) {
                    self.form.clear(*field);
                    self.apply_filter();
                }
            }
            if active.len() > 1 && ui.small_button("Clear all").clicked() {
                self.clear_filters();
            }
            if ui.small_button("Save as smart album…").clicked() {
                self.save_filter_as_album();
            }
        });
    }
}
