//! The menu of the right button on an image, as in Horos: what is used most, and the rest in
//! menus inside of it. A drag with that button does what is chosen for it.

use super::menu::entry;
use super::mouse::MouseTool;
use super::true_size::PIXEL_BY_PIXEL;
use super::{Content, StudyView, Tile, ViewContext, ViewRequest, is_shown};
use crate::browser::series_title;
use crate::feature::{Command as C, Kind, Request};
use crate::look::search;
use crate::movie::Format;
use crate::roi::{TOOLS, usual_key};
use eframe::egui::{Button, Response, ScrollArea, Ui};
use viewer_engine::{Command, Zoom};

const MOUSE: [(MouseTool, &str, &str); 5] = [
    (MouseTool::Window, "Window", "mouse.window"),
    (MouseTool::Move, "Move", "mouse.move"),
    (MouseTool::Zoom, "Zoom", "mouse.zoom"),
    (MouseTool::Rotate, "Rotate", "mouse.rotate"),
    (MouseTool::Scroll, "Scroll", "mouse.scroll"),
];

impl StudyView {
    pub(super) fn right_button(
        &mut self,
        ui: &Ui,
        tiles: Vec<(usize, Response)>,
        cx: &mut ViewContext,
    ) {
        for (tile, response) in tiles {
            if response.secondary_clicked() {
                self.active = tile;
                if let Some(content) = self.tiles[tile].content_mut() {
                    // A click that moved a little has done nothing worth a step.
                    content.viewport.end_gesture();
                }
            }
            let ctx = ui.ctx().clone();
            response.context_menu(|ui| {
                ui.set_min_width(200.0);
                let before = cx.settings.clone();
                self.context_menu(ui, cx);
                if *cx.settings != before {
                    cx.requests.push(ViewRequest::SaveSettings);
                    ctx.request_repaint();
                }
            });
        }
    }

    fn context_menu(&mut self, ui: &mut Ui, cx: &mut ViewContext) {
        let on_roi = self.rois.pointed_entries(ui, &mut cx.settings.rois);
        if on_roi {
            ui.separator();
            search::sub(ui, "All ROIs", |ui| self.rois.context_entries(ui));
            search::sub(ui, "Image", |ui| self.image_entries(ui, cx, on_roi));
        } else if self.rois.tool().is_some() {
            self.rois.context_entries(ui);
            search::sub(ui, "Image", |ui| self.image_entries(ui, cx, on_roi));
        } else {
            self.image_entries(ui, cx, on_roi);
        }
    }

    fn image_entries(&mut self, ui: &mut Ui, cx: &mut ViewContext, on_roi: bool) {
        let failed = self.active().is_some_and(|c| c.failed);
        if failed && ui.button("Try again").clicked() {
            self.active_mut().into_iter().for_each(Content::retry);
        }
        let active = self.active().is_some();
        ui.add_enabled_ui(active, |ui| {
            search::sub(ui, "Tools", |ui| self.tool_entries(ui, cx));
            search::sub(ui, "Window Width & Level", |ui| self.window_entries(ui));
            search::sub(ui, "Orientation", |ui| self.orientation_entries(ui, cx));
            ui.separator();
            if entry(ui, "Scale To Fit", "fit") {
                self.apply(Command::SetZoom(Zoom::Fit));
            }
            if entry(ui, PIXEL_BY_PIXEL, "actual") {
                self.apply(Command::SetZoom(Zoom::Scale(1.0)));
            }
            if entry(ui, "True Size (mm)", "true_size") {
                self.ask_true_size();
            }
            ui.separator();
            let key = self.active().is_some_and(Content::is_key);
            let mark = Button::selectable(key, "Key Image").shortcut_text(search::key("K"));
            if ui.add(mark).clicked() {
                self.toggle_key(cx.services);
            }
        });
        ui.separator();
        search::sub(ui, "Series", |ui| self.series_of_study(ui, cx));
        search::sub(ui, "Tiling", |ui| self.tiling_menus(ui, active, cx));
        ui.separator();
        // Otherwise they are beside this menu.
        if self.rois.tool().is_none() && !on_roi {
            search::sub(ui, "ROIs", |ui| self.rois.context_entries(ui));
        }
        ui.add_enabled_ui(active, |ui| {
            search::sub(ui, "Export", |ui| self.export_entries(ui, cx));
        });
    }

    /// The left button, and what draws.
    fn tool_entries(&mut self, ui: &mut Ui, cx: &mut ViewContext) {
        for (tool, name, id) in MOUSE {
            let on = self.rois.tool().is_none() && cx.settings.mouse.left == tool;
            let key = search::own_key(&crate::keys::of(id));
            let button = Button::selectable(on, name).shortcut_text(key);
            if ui.add(button).clicked() {
                self.rois.set_tool(None);
                cx.settings.mouse.left = tool;
            }
        }
        ui.separator();
        for (tool, name, key) in TOOLS {
            let on = self.rois.tool() == Some(tool);
            let button = Button::selectable(on, name);
            if ui
                .add(button.shortcut_text(search::key(usual_key(key))))
                .clicked()
            {
                self.rois.set_tool(Some(tool));
            }
        }
    }

    fn series_of_study(&mut self, ui: &mut Ui, cx: &mut ViewContext) {
        let now = self.tiles.get(self.active).and_then(Tile::series);
        let mut chosen = None;
        ScrollArea::vertical().max_height(480.0).show(ui, |ui| {
            for s in self.series.iter().filter(|s| is_shown(s)) {
                let images = crate::browser::count(s.frame_count.into(), "image", "images");
                let button = Button::selectable(now == Some(s.id), series_title(s));
                if ui.add(button.shortcut_text(images)).clicked() {
                    chosen = Some(s.id);
                }
            }
        });
        if let Some(series) = chosen.filter(|s| now != Some(*s)) {
            self.show_series(self.active, series, cx.services);
        }
    }

    /// Of the image in front. Each opens the page of the program that asks for the rest.
    fn export_entries(&mut self, ui: &mut Ui, cx: &mut ViewContext) {
        if entry(ui, "Copy Image", "copy") {
            cx.requests.push(ViewRequest::Copy);
        }
        for (text, id, format) in [
            ("JPEG\u{2026}", "jpeg", Format::Jpeg),
            ("PNG\u{2026}", "", Format::Png),
            ("TIFF\u{2026}", "", Format::Tiff),
        ] {
            if entry(ui, text, id)
                && let Some(command) = self.images(format)
            {
                cx.services.ask(Request::To(Kind::Movie, command));
            }
        }
        if entry(ui, "Movie\u{2026}", "movie") {
            self.ask_movie(cx);
        }
        if ui.button("Image with ROIs as DICOM\u{2026}").clicked()
            && let Some(command) = self.capture(false)
        {
            cx.services.ask(Request::To(Kind::Movie, command));
        }
        ui.separator();
        if ui.button("Files of the Study\u{2026}").clicked() {
            let command = C::Export(vec![self.study]);
            cx.services.ask(Request::To(Kind::Media, command));
        }
        if entry(ui, "Print\u{2026}", "print") {
            self.print(cx);
        }
    }
}
