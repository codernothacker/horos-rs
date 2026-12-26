//! The menu "ROI" of the menu bar: what is there works here as well as in the bar with the
//! tools.

use super::bar::usual_key;
use super::{Rois, Settings, TOOLS};
use crate::look::search;
use eframe::egui::{Button, Ui};
use viewer_roi_tools::{Placement, Tool, edit};

impl Rois {
    /// True when the settings changed.
    pub fn menu_entries(&mut self, ui: &mut Ui, settings: &mut Settings) -> bool {
        let before = settings.clone();
        let edits = self.can_edit();
        let some = !self.editor.selection().is_empty();
        let import = Button::new("Import ROI(s)…");
        if ui.add_enabled(edits, import).clicked() {
            self.pick_files();
        }
        search::sub(ui, "Save ROIs for Horos", |ui| self.save_entries(ui));
        if ui.button("Save Values as a Table (CSV)…").clicked() {
            self.start_table();
        }
        ui.separator();
        search::sub(ui, "Tools", |ui| {
            if ui.radio(self.tool.is_none(), "None").clicked() {
                self.set_tool(None);
            }
            for (tool, name, key) in TOOLS {
                let on = self.tool == Some(tool);
                let button =
                    Button::selectable(on, name).shortcut_text(search::key(usual_key(key)));
                if ui.add(button).clicked() {
                    self.set_tool(Some(tool));
                }
            }
        });
        if ui.add_enabled(some, Button::new("Copy ROIs")).clicked() {
            self.copy(ui);
        }
        let paste = edits && self.clipboard.is_some();
        for (text, placement) in [
            ("Paste ROIs", Placement::PatientPosition),
            ("Paste at the Same Pixels", Placement::SamePixels),
        ] {
            if ui.add_enabled(paste, Button::new(text)).clicked() {
                self.paste(ui, placement);
            }
        }
        let delete = Button::new("Delete Selected ROI(s)").shortcut_text(search::key("Del"));
        if ui.add_enabled(some && edits, delete).clicked() {
            self.edit(ui, |r, ids, _| edit::remove(&mut r.document, ids));
        }
        self.all_entries(ui);
        let none = Button::new("Deselect All ROIs in this Series");
        if ui.add_enabled(some, none).clicked() {
            self.editor.select([]);
        }
        ui.separator();
        self.state_menu(ui);
        ui.separator();
        ui.checkbox(&mut settings.list, "ROI Manager…");
        if ui.add_enabled(some, Button::new("ROI Info…")).clicked() {
            // Its fields are in the bar of the tools.
            settings.list = true;
            self.set_tool(Some(Tool::Select));
        }
        ui.checkbox(&mut settings.shown, "Display ROIs");
        ui.checkbox(&mut settings.values, "Display Info");
        self.structures_entry(ui);
        search::sub(ui, "Texts Beside ROIs", |ui| Self::text_menu(ui, settings));
        ui.separator();
        self.graph_entries(ui);
        search::sub(ui, "ROI Volume", |ui| self.volume_menu(ui));
        let propagate = Button::new("Propagate Selected ROI…");
        if ui.add_enabled(some && edits, propagate).clicked() {
            self.ask_range(ui);
        }
        ui.separator();
        ui.add_enabled_ui(edits, |ui| {
            if ui.button("Grow Region (2D/3D Segmentation)…").clicked() {
                self.start_growing();
            }
            search::sub(ui, "Brush ROIs", |ui| self.brush_menu(ui, settings));
        });
        self.image_entries(ui);
        *settings != before
    }
}
