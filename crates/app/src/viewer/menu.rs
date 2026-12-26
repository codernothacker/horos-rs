//! The menus "2D Viewer" and "ROI" of the menu bar, in the order and with the words of Horos.
//! They do the same as the toolbar and the keys.

use super::controls::Panel;
use super::key_images::Many;
use super::own::own_names;
use super::settings::Annotations;
use super::text::Choice;
use super::toolbar::VIEWS;
use super::true_size::PIXEL_BY_PIXEL;
use super::{Content, KeyImages, Settings, StudyView, SyncBy, ViewContext, ViewRequest};
use crate::feature::{self, Kind};
use crate::keys;
use crate::look::search;
use crate::theme;
use eframe::egui::{
    Button, CursorIcon, Id, Popup, PopupAnchor, PopupKind, Response, ScrollArea, Stroke,
    TextWrapMode, Ui,
};
use std::f64::consts::{FRAC_PI_2, PI};
use viewer_engine::{Clut, Command, WindowChoice, Zoom, color_table_names};
use viewer_types::VoiFunction;

/// The usual key of a function, or for one without any its name in [`keys::actions`].
pub(super) fn entry(ui: &mut Ui, text: &str, key: &str) -> bool {
    let key = match keys::action(key) {
        Some(_) => search::own_key(&keys::of(key)),
        None => search::key(key),
    };
    ui.add(Button::new(text).shortcut_text(key)).clicked()
}

/// Tiles below each other and side by side.
const TILES: u32 = 4;

impl StudyView {
    pub fn image_menu(&mut self, ui: &mut Ui, cx: &mut ViewContext) {
        ui.set_min_width(240.0);
        let before = cx.settings.clone();
        for (text, key, forward) in [
            ("Next Series", "Ctrl+Right", true),
            ("Previous Series", "Ctrl+Left", false),
        ] {
            let next = self.series_beside(forward);
            let button = Button::new(text).shortcut_text(search::key(key));
            if ui.add_enabled(next.is_some(), button).clicked()
                && let Some(next) = next
            {
                self.show_series(self.active, next, cx.services);
            }
        }
        for (text, id, forward) in [
            ("Next Series in All Tiles", "series.next.all", true),
            ("Previous Series in All Tiles", "series.before.all", false),
        ] {
            if self.tiles.len() > 1 && entry(ui, text, id) {
                self.show_next_series(forward, cx.services);
            }
        }
        for (text, forward) in [("Next Patient", true), ("Previous Patient", false)] {
            let id = if forward {
                "menu.patient.next"
            } else {
                "menu.patient.before"
            };
            if entry(ui, text, id) {
                cx.requests.push(ViewRequest::OtherPatient(forward));
            }
        }
        ui.separator();
        let active = self.active().is_some();
        ui.add_enabled_ui(active, |ui| {
            if entry(ui, "Reset Image View", "R") {
                self.apply(Command::Reset);
            }
            search::sub(ui, "Scale", |ui| {
                if entry(ui, PIXEL_BY_PIXEL, "actual") {
                    self.apply(Command::SetZoom(Zoom::Scale(1.0)));
                }
                if entry(ui, "True Size (mm)", "true_size") {
                    self.ask_true_size();
                }
                if entry(ui, "Calibrate Monitor\u{2026}", "monitor.calibrate") {
                    self.measure_monitor(ui.ctx());
                }
                if entry(ui, "Scale To Fit", "F") {
                    self.apply(Command::SetZoom(Zoom::Fit));
                }
            });
            search::sub(ui, "Orientation", |ui| self.orientation_entries(ui, cx));
        });
        ui.checkbox(&mut cx.settings.overlays, "Display DICOM Overlays");
        ui.add_enabled_ui(active, |ui| self.shutter_entries(ui, cx.settings));
        ui.add_enabled_ui(self.meta_data().is_some(), |ui| {
            if entry(ui, "DICOM Meta-Data", "Ctrl+Shift+I") {
                self.ask_meta_data(cx);
            }
        });
        let mut smooth = self.active().map_or(self.smooth, Content::is_smooth);
        if ui.checkbox(&mut smooth, "Smooth Pixels").clicked() {
            self.toggle_smooth(cx);
        }
        let mut over = None;
        ui.add_enabled_ui(active, |ui| {
            search::sub(ui, "Fusion", |ui| over = self.series_on_top(ui));
        });
        if let Some(series) = over {
            self.lay_over(series, cx);
        }
        ui.separator();
        search::sub(ui, "Sync Series (Same Study)", |ui| {
            ui.checkbox(&mut cx.settings.sync_position, "Position");
            self.sync_entries(ui, cx.settings);
            ui.checkbox(&mut cx.settings.sync_window, "Window Width & Level");
            ui.checkbox(&mut cx.settings.sync_zoom, "Zoom and Pan");
        });
        ui.separator();
        search::sub(ui, "Wheel and Zoom", |ui| {
            let s = &mut cx.settings.scrolling;
            ui.checkbox(&mut s.reversed, "Wheel the Other Way Round");
            ui.checkbox(&mut s.faster, "More Images at a Time when Turned Fast");
            ui.checkbox(&mut s.round, "First Image after the Last One");
            ui.checkbox(&mut s.next_series, "Next Series after the Last Image");
            let one = "Next Radiograph or Mammogram after the Last Image";
            ui.checkbox(&mut s.next_projection, one);
            ui.checkbox(&mut s.at_pointer, "Zoom about the Pointer");
        });
        ui.separator();
        self.key_entries(ui, active, cx);
        self.note_entries(ui, cx);
        self.arrange_entries(ui, cx);
        ui.separator();
        self.annotation_menu(ui, cx);
        ui.add_enabled_ui(active, |ui| {
            search::sub(ui, "Window Width & Level", |ui| self.window_entries(ui));
            search::sub(ui, "Color Look Up Table", |ui| self.colour_entries(ui));
            self.opacity_entries(ui);
            self.magnifier_entries(ui, &mut cx.settings.magnifier);
            let several = self.active().is_some_and(Content::can_be_thick);
            ui.add_enabled_ui(several, |ui| {
                search::sub(ui, "Thick Slab", |ui| {
                    let slab = self.kinds_of_slab(ui);
                    self.set_slab(slab);
                });
            });
        });
        ui.separator();
        self.change_entries(ui, cx);
        ui.separator();
        self.tiling_menus(ui, active, cx);
        self.protocol_menu(ui, cx);
        ui.separator();
        ui.add_enabled_ui(active, |ui| {
            let playing = self.active().is_some_and(Content::playing);
            let text = if playing { "Stop" } else { "Play" };
            if entry(ui, text, "Space") {
                self.toggle_cine(ui.ctx(), cx.settings.cine_rate);
            }
        });
        search::sub(ui, "4D Player", |ui| self.phase_entries(ui, cx));
        if entry(ui, "Hide Controls", "J") {
            cx.settings.controls_hidden = !cx.settings.controls_hidden;
        }
        if entry(ui, "Keys and Mouse…", "F1") {
            self.help = true;
        }
        if *cx.settings != before {
            cx.requests.push(ViewRequest::SaveSettings);
        }
    }

    pub(super) fn orientation_entries(&mut self, ui: &mut Ui, cx: &mut ViewContext) {
        for (text, key, command) in [
            ("Flip Image Horizontal", "H", Command::FlipHorizontal),
            ("Flip Image Vertical", "V", Command::FlipVertical),
            ("Rotation 0 Degrees", "", Command::SetRotation(0.0)),
            ("Rotation 90 Degrees", "", Command::SetRotation(FRAC_PI_2)),
            ("Rotation 180 Degrees", "", Command::SetRotation(PI)),
        ] {
            if entry(ui, text, key) {
                self.apply(command);
            }
        }
        // Only in the toolbar of Horos.
        ui.separator();
        let content = self.active().filter(|c| c.row.frame_count > 1);
        let now = content.and_then(Content::seen_from);
        ui.add_enabled_ui(content.is_some(), |ui| {
            for (view, text) in VIEWS {
                if ui.radio(now == Some(view), text).clicked() {
                    self.show_planes(view, cx);
                }
            }
        });
    }

    pub fn roi_menu(&mut self, ui: &mut Ui, cx: &mut ViewContext) {
        ui.set_min_width(220.0);
        if self.rois.menu_entries(ui, &mut cx.settings.rois) {
            cx.requests.push(ViewRequest::SaveSettings);
        }
    }

    /// For the menu "Edit". Of ROIs while a tool is active, else of the view.
    pub fn undo_entries(&mut self, ui: &mut Ui) {
        for (text, key, back) in [("Undo", "Ctrl+Z", true), ("Redo", "Ctrl+Shift+Z", false)] {
            if entry(ui, text, key) {
                self.undo(back);
            }
        }
    }

    pub fn ask_movie(&mut self, cx: &ViewContext) {
        if let Some(command) = self.movie(cx.settings.cine_rate) {
            cx.services.ask(feature::Request::To(Kind::Movie, command));
        }
    }

    pub fn ask_meta_data(&self, cx: &ViewContext) {
        if let Some(command) = self.meta_data() {
            let request = feature::Request::To(Kind::MetaData, command);
            cx.services.ask(request);
        }
    }

    pub fn print(&self, cx: &ViewContext) {
        let shown = Some(Box::new(self.save()));
        let study = self.study;
        let command = feature::Command::Print { study, shown };
        cx.services.ask(feature::Request::To(Kind::Print, command));
    }

    fn key_entries(&mut self, ui: &mut Ui, active: bool, cx: &mut ViewContext) {
        ui.add_enabled_ui(active, |ui| {
            let on = self.active().is_some_and(Content::is_key);
            let mark = Button::selectable(on, "Key Image").shortcut_text(search::key("K"));
            if ui.add(mark).clicked() {
                self.toggle_key(cx.services);
            }
            for (text, id, which) in [
                (
                    "Set All Images as Key Images\u{2026}",
                    "key_image.all",
                    Many::All,
                ),
                (
                    "Set No Image as Key Image\u{2026}",
                    "key_image.none",
                    Many::None,
                ),
                (
                    "Set Images with ROIs as Key Images",
                    "key_image.rois",
                    Many::WithRois,
                ),
            ] {
                if entry(ui, text, id) {
                    self.mark_many(which, cx.services);
                }
            }
            let images = self.active().map(|c| &c.key_images);
            let any = images.is_some_and(KeyImages::any);
            let mut only = images.is_some_and(KeyImages::only);
            ui.add_enabled_ui(any || only, |ui| {
                if entry(ui, "Find Next Key Image", "N") {
                    self.step_to_key(true);
                }
                if entry(ui, "Find Previous Key Image", "P") {
                    self.step_to_key(false);
                }
                if ui.checkbox(&mut only, "Key Images Only").clicked() {
                    self.show_only_keys(only, cx.services);
                }
            });
        });
    }

    /// By what the images are linked.
    pub(super) fn sync_entries(&mut self, ui: &mut Ui, settings: &mut Settings) {
        ui.add_enabled_ui(settings.sync_position, |ui| {
            for by in SyncBy::ALL {
                if ui.radio(settings.sync_by == by, by.name()).clicked() {
                    self.sync_by(by, settings);
                }
            }
        });
        ui.separator();
    }

    fn annotation_menu(&mut self, ui: &mut Ui, cx: &mut ViewContext) {
        let s = &mut *cx.settings;
        search::sub(ui, "Annotations", |ui| {
            let now = s.level();
            for (text, level) in [
                ("None", Annotations::None),
                ("Graphics Only", Annotations::Graphic),
                ("Basic (No Name)", Annotations::Basic),
                ("Simple (Patient, Date, Image)", Annotations::Simple),
                ("Full (Patient Name)", Annotations::Full),
            ] {
                if ui.radio(now == level, text).clicked() {
                    s.set_level(level);
                }
            }
            ui.separator();
            if entry(ui, "Choose Texts and Places\u{2026}", "") {
                self.edit_texts();
                ui.close();
            }
            ui.separator();
            ui.checkbox(&mut s.reference_lines, "Display Cross Reference Lines");
            ui.add_enabled_ui(s.reference_lines, |ui| {
                ui.checkbox(&mut s.reference_ends, "First and Last Slice");
            });
        });
    }

    pub(super) fn window_entries(&mut self, ui: &mut Ui) {
        let mut chosen = None;
        if entry(ui, "Default WL & WW", "0") {
            chosen = Some(Command::SetWindow(WindowChoice::Default));
        }
        if entry(ui, "Full Dynamic", "window.full") {
            chosen = Some(Command::SetWindow(WindowChoice::AutoRange));
        }
        if entry(ui, "Add Current WL/WW\u{2026}", "") {
            self.add_window();
            ui.close();
        }
        chosen = self.function_entries(ui).or(chosen);
        let (usual, file) = self.presets();
        let mut number = 0;
        for list in [usual, file] {
            if !list.is_empty() {
                ui.separator();
            }
            for p in list {
                number += 1;
                let key = keys::PRESETS.get(number - 1).copied().unwrap_or_default();
                let text = self.preset_text(&p);
                if entry(ui, &text, key) {
                    chosen = Some(Command::SetWindowValues(p.window()));
                }
            }
        }
        if let Some(command) = chosen {
            self.apply(command);
        }
    }

    /// A click on the window, the colours or the slab that an image tells has the choice there.
    pub(super) fn choice_on_image(&mut self, ui: &Ui, tile: usize, response: &Response) {
        if let Some((of, choice, place)) = self.choosing.filter(|c| c.0 == tile) {
            let mut open = true;
            let id = Id::unique(("choice on an image", self.id));
            Popup::new(
                id,
                ui.ctx().clone(),
                PopupAnchor::ParentRect(place),
                ui.layer_id(),
            )
            .kind(PopupKind::Menu)
            .open_bool(&mut open)
            .show(|ui| {
                ui.style_mut().wrap_mode = Some(TextWrapMode::Extend);
                let height = ui.ctx().content_rect().height() * 0.7;
                let list = ScrollArea::vertical().max_height(height);
                list.show(ui, |ui| match choice {
                    Choice::Window => self.window_entries(ui),
                    Choice::Clut => self.colour_entries(ui),
                    Choice::Slab | Choice::OnTop => {}
                });
            });
            self.choosing = open.then_some((of, choice, place));
        }
        // ROIs come first, and a tool draws on every place.
        let Some(at) = response.hover_pos().filter(|_| self.rois.tool().is_none()) else {
            return;
        };
        let cells = self.tiles[tile].content().map_or(&[][..], Content::cells);
        let mut all = cells.iter().flat_map(|c| &c.choices);
        let Some((choice, place)) = all.find(|c| c.1.contains(at)).copied() else {
            return;
        };
        if self.rois.is_any_under_pointer(ui, tile) {
            return;
        }
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        let line = Stroke::new(1.0, theme::ANNOTATION);
        ui.painter().hline(place.x_range(), place.bottom(), line);
        if !response.clicked() {
            return;
        }
        match choice {
            Choice::Slab => self.extra = Some(Panel::Slab),
            Choice::OnTop => self.extra = Some(Panel::Fusion),
            // The click that opens it would close it at once.
            _ => self.choosing = Some((tile, choice, place)),
        }
        ui.ctx().request_repaint();
    }

    /// For images whose file asks for another function than a linear one.
    pub(super) fn function_entries(&self, ui: &mut Ui) -> Option<Command> {
        let viewport = &self.active()?.viewport;
        let now = viewport.windowing()?.function == VoiFunction::Sigmoid;
        let mut chosen = None;
        for (on, name) in [
            (true, "SIGMOID, as in the file"),
            (false, "Linear, as in Horos"),
        ] {
            let Some(command) = viewport.with_sigmoid(on) else {
                break;
            };
            if on {
                ui.separator();
            }
            if ui.radio(now == on, name).clicked() {
                chosen = Some(command);
            }
        }
        chosen
    }

    pub(super) fn colour_entries(&mut self, ui: &mut Ui) {
        if entry(ui, "Invert", "I") {
            self.apply(Command::ToggleInvert);
        }
        ui.separator();
        let now = self.active().map(|c| c.viewport.state().clut.clone());
        let mut chosen = None;
        if ui.radio(now == Some(Clut::Gray), "No CLUT").clicked() {
            chosen = Some(Clut::Gray);
        }
        ScrollArea::vertical().max_height(420.0).show(ui, |ui| {
            for name in color_table_names().chain(own_names()) {
                let on = matches!(&now, Some(Clut::Named(n)) if n == name);
                if ui.radio(on, name).clicked() {
                    chosen = Some(Clut::Named(name.into()));
                }
            }
        });
        if let Some(clut) = chosen {
            self.apply(Command::SetClut(clut));
        }
        self.own_colour_entries(ui);
    }

    pub(super) fn tiling_menus(&mut self, ui: &mut Ui, active: bool, cx: &mut ViewContext) {
        ui.add_enabled_ui(active, |ui| {
            search::sub(ui, "Image Tiling", |ui| {
                let now = self.active().map(Content::grid).unwrap_or_default();
                for rows in 1..=TILES {
                    if rows > 1 {
                        ui.separator();
                    }
                    for columns in 1..=TILES {
                        let on = (now.rows(), now.columns()) == (rows, columns);
                        if ui.radio(on, format!("{rows} X {columns}")).clicked() {
                            self.set_images(rows, columns);
                        }
                    }
                }
            });
        });
        let (rows, columns) = (self.grid.rows(), self.grid.columns());
        search::sub(ui, "Windows Tiling - Rows", |ui| {
            for n in 1..=TILES {
                if ui.radio(rows == n, n.to_string()).clicked() {
                    self.set_layout(n, columns, cx.services);
                }
            }
        });
        search::sub(ui, "Windows Tiling - Columns", |ui| {
            for n in 1..=TILES {
                if ui.radio(columns == n, n.to_string()).clicked() {
                    self.set_layout(rows, n, cx.services);
                }
            }
        });
    }
}
