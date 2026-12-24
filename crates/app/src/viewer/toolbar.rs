//! The bar above the images.

use super::icons::Icon;
use super::{LAYOUTS, StudyView, Tile, ViewContext, ViewRequest};
use crate::theme;
use eframe::egui::containers::menu::{MenuButton, MenuConfig};
use eframe::egui::{Align, Layout, PopupCloseBehavior, Ui};
use std::f64::consts::FRAC_PI_2;
use viewer_engine::{Command, Grid, WindowChoice, WindowPreset, Zoom};

impl StudyView {
    /// Why a tile does not follow, for when the images have no text.
    fn refused(&self) -> Option<&str> {
        let contents = self.tiles.iter().filter_map(Tile::content);
        contents.filter_map(|c| c.marks.refused.as_deref()).next()
    }

    pub(super) fn tools(&mut self, ui: &mut Ui, cx: &mut ViewContext) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            for (rows, columns) in LAYOUTS {
                let on = self.grid == Grid::new(rows, columns);
                let hint = format!("Layout {rows} x {columns}");
                if theme::tool(ui, Icon::Grid(rows, columns), on, &hint).clicked() {
                    self.set_layout(rows, columns, cx.services);
                }
            }
            theme::gap(ui);
            let inverted = self.active().is_some_and(|c| c.viewport.state().invert);
            ui.add_enabled_ui(self.active().is_some(), |ui| {
                self.window_menu(ui);
                for (icon, on, hint, command) in [
                    (Icon::Invert, inverted, "Invert (I)", Command::ToggleInvert),
                    (
                        Icon::FlipHorizontal,
                        false,
                        "Flip left to right (H)",
                        Command::FlipHorizontal,
                    ),
                    (
                        Icon::FlipVertical,
                        false,
                        "Flip top to bottom (V)",
                        Command::FlipVertical,
                    ),
                    (
                        Icon::Rotate,
                        false,
                        "Rotate clockwise",
                        Command::Rotate(FRAC_PI_2),
                    ),
                    (Icon::Fit, false, "Fit (F)", Command::SetZoom(Zoom::Fit)),
                    (
                        Icon::Actual,
                        false,
                        "One screen pixel per image pixel",
                        Command::SetZoom(Zoom::Scale(1.0)),
                    ),
                    (Icon::Reset, false, "Reset (R)", Command::Reset),
                ] {
                    if theme::tool(ui, icon, on, hint).clicked() {
                        self.apply(command);
                    }
                }
            });
            theme::gap(ui);
            let hint = "Text on images";
            if theme::tool(ui, Icon::Text, cx.settings.annotations, hint).clicked() {
                cx.settings.annotations = !cx.settings.annotations;
                cx.requests.push(ViewRequest::SaveSettings);
            }
            link_menu(ui, cx);
            if let Some(refused) = self.refused().filter(|_| !cx.settings.annotations) {
                theme::chip(ui, "Not linked", theme::WARN).on_hover_text(refused);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                if theme::tool(ui, theme::Close, false, "Close study").clicked() {
                    cx.requests.push(ViewRequest::Close);
                }
                let (icon, hint, wish) = if cx.own_window {
                    (Icon::Dock, "Back to the main window", ViewRequest::Dock)
                } else {
                    (Icon::OwnWindow, "Own window", ViewRequest::TearOff)
                };
                if theme::tool(ui, icon, false, hint).clicked() {
                    cx.requests.push(wish);
                }
            });
        });
    }

    fn window_menu(&mut self, ui: &mut Ui) {
        let mut chosen = None;
        ui.menu_button("Window", |ui| {
            for (name, choice) in [
                ("As in the file", WindowChoice::Default),
                ("Full range of each image", WindowChoice::AutoRange),
            ] {
                if ui.button(name).clicked() {
                    chosen = Some(Command::SetWindow(choice));
                }
            }
            let Some(content) = self.active() else {
                return;
            };
            let from_file = content.shown().map(|(_, f)| f.header.presets.clone());
            for list in [
                WindowPreset::for_modality(&content.row.modality),
                from_file.unwrap_or_default(),
            ] {
                if list.is_empty() {
                    continue;
                }
                ui.separator();
                for p in list {
                    let text = format!("{}   {} / {}", p.name, p.center, p.width);
                    if ui.button(text).clicked() {
                        chosen = Some(Command::SetWindowValues(p.window()));
                    }
                }
            }
        });
        if let Some(command) = chosen {
            self.apply(command);
            ui.close();
        }
    }
}

/// A menu that stays open while several things are set.
fn settings_menu(ui: &mut Ui, title: &str, content: impl FnOnce(&mut Ui)) {
    let config = MenuConfig::new().close_behavior(PopupCloseBehavior::CloseOnClickOutside);
    MenuButton::new(title).config(config).ui(ui, content);
}

fn link_menu(ui: &mut Ui, cx: &mut ViewContext) {
    let before = cx.settings.clone();
    settings_menu(ui, "Link", |ui| {
        let s = &mut *cx.settings;
        ui.checkbox(&mut s.sync_position, "Position");
        ui.checkbox(&mut s.sync_window, "Window");
        ui.checkbox(&mut s.sync_zoom, "Zoom and pan");
        ui.separator();
        ui.checkbox(&mut s.reference_lines, "Reference lines");
        ui.add_enabled_ui(s.reference_lines, |ui| {
            ui.checkbox(&mut s.reference_ends, "First and last slice");
        });
    });
    if *cx.settings != before {
        cx.requests.push(ViewRequest::SaveSettings);
    }
}
