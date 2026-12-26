//! Commands on ROIs that need no pointer on the image: copies, brushes, volumes and files.
//! What needs other images than those on the screen waits until their files are described.

use super::floating::told;
use super::images::{Known, Place};
use super::store::count;
use super::worker::Job;
use super::{Answer, Canvas, Growing, Rois, Settings, graphs, horos_file, values};
use crate::feature::{Command, Request};
use crate::look::search;
use crate::tasks::{Bus, Message};
use crate::theme;
use crate::viewer;
use eframe::egui::{self, Button, DragValue, Ui};
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;
use viewer_library::SeriesId;
use viewer_roi::{Flip, LengthUnit, Roi, SeriesVolume};
use viewer_roi_store::CsvOptions;
use viewer_roi_tools::morphology::Operation;
use viewer_roi_tools::{
    Applied, Clipboard, Document, ImageInfo, ImageKey, Pasted, Placement, Radius, Refusal, RoiId,
    Tool, edit, propagate,
};

/// Where "Calibrate Resolution" was last in a menu, for the flow that clicks there.
pub fn in_menu() -> egui::Id {
    egui::Id::unique("calibrate-in-the-menu")
}

/// Which ROIs a table has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    Image,
    Series,
    Study,
}

/// The open question about copies on a range of images.
pub struct Range {
    source: Place,
    ids: Vec<RoiId>,
    /// From 1, both included.
    pub from: usize,
    pub to: usize,
    all: usize,
    /// The files of the targets are being read.
    waits: Option<Vec<ImageKey>>,
}

/// The window with the volume of all ROIs of one name in a series.
pub struct Volume {
    series: SeriesId,
    name: String,
    /// The state of the document that was asked about last.
    asked: Option<u64>,
    /// Said beside the value: how it depends on what was made or set by hand.
    generated: usize,
    by_hand: bool,
    /// And the one that the answer is of.
    result: Option<(u64, Result<SeriesVolume, String>)>,
}

/// With the number of its image in the series.
type Placed = (usize, Arc<Roi>);

pub struct Table {
    pub scope: Scope,
    pub patient: bool,
    /// A name for the file is being chosen, or it is being written.
    pub busy: bool,
}

impl Table {
    pub fn new() -> Self {
        Self {
            scope: Scope::Study,
            patient: false,
            busy: false,
        }
    }
}

/// Which ROIs go into an XML file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Exported {
    Selected,
    /// Those of the series that are named like the selected one.
    Named,
    Series,
}

impl Rois {
    // Where

    /// The first image of the active tile.
    pub(super) fn active_canvas(&self) -> Option<&Canvas> {
        let mut on = self.on_screen.iter();
        Some(&on.find(|c| c.0 == self.active)?.1)
    }

    pub(super) fn active_facts(&self) -> Option<Arc<super::images::Facts>> {
        self.images.facts(self.active_canvas()?.key).cloned()
    }

    fn selected(&self) -> Vec<RoiId> {
        self.editor.selection().iter().copied().collect()
    }

    /// Of those on the active image.
    pub fn first_selected(&self) -> Option<Arc<Roi>> {
        let key = self.active_canvas()?.key;
        let here = |id: &&RoiId| self.document.image_of(**id) == Some(key);
        let id = self.editor.selection().iter().find(here)?;
        self.document.get(*id).cloned()
    }

    /// The image that all selected ROIs are on, with its description.
    fn selected_on(&self) -> Option<(Vec<RoiId>, ImageInfo)> {
        let ids = self.selected();
        let key = self.document.image_of(*ids.first()?)?;
        Some((ids, self.images.facts(key)?.info.clone()))
    }

    /// Asks for the descriptions of images. True when all have an answer.
    pub(super) fn know(&mut self, keys: &[ImageKey]) -> bool {
        let mut all = true;
        for key in keys {
            match self.images.known(*key) {
                Some(Known::Asked) => all = false,
                Some(_) => {}
                None => {
                    all = false;
                    if let Some(place) = self.images.place(*key).cloned() {
                        self.images.learn(*key, Known::Asked);
                        self.ask(Job::Facts(self.images.epoch, *key, place));
                    }
                }
            }
        }
        all
    }

    pub(super) fn on_thread(&mut self, name: &str, work: impl FnOnce(&Bus) + Send + 'static) {
        let bus = self.bus.clone();
        let thread = std::thread::Builder::new().name(name.into());
        if let Err(e) = thread.spawn(move || work(&bus)) {
            let text = format!("No thread could be started: {}", e.kind());
            self.notes.push(text);
        }
    }

    // Menu

    pub(super) fn commands(&mut self, ui: &mut Ui, settings: &mut Settings) {
        let edits = self.can_edit();
        let some = !self.editor.selection().is_empty();
        let command = if cfg!(target_os = "macos") {
            "Cmd+"
        } else {
            "Ctrl+"
        };
        let keyed = |text: &str, key: &str| {
            let button = Button::new(text.to_owned());
            if key.is_empty() {
                button
            } else {
                button.shortcut_text(search::key(format!("{command}{key}")))
            }
        };
        if ui.add_enabled(some, keyed("Copy ROIs", "C")).clicked() {
            self.copy(ui);
        }
        let paste = edits && self.clipboard.is_some();
        if ui.add_enabled(paste, keyed("Paste ROIs", "V")).clicked() {
            self.paste(ui, Placement::PatientPosition);
        }
        let pixels = keyed("Paste at the same pixels", "");
        let pixels = ui.add_enabled(paste, pixels);
        if pixels
            .on_hover_text("For images without a position. It says nothing about the patient.")
            .clicked()
        {
            self.paste(ui, Placement::SamePixels);
        }
        let several = keyed("Copy to other images\u{2026}", "");
        if ui.add_enabled(some && edits, several).clicked() {
            self.ask_range(ui);
        }
        ui.separator();
        ui.add_enabled_ui(edits, |ui| {
            if ui.button("Region growing\u{2026}").clicked() {
                self.start_growing();
            }
            search::sub(ui, "Brush", |ui| self.brush_menu(ui, settings));
        });
        ui.separator();
        self.all_entries(ui);
        search::sub(ui, "ROI Volume", |ui| self.volume_menu(ui));
        search::sub(ui, "Selected ROIs", |ui| self.state_menu(ui));
        self.structures_entry(ui);
        self.image_entries(ui);
        ui.separator();
        ui.checkbox(&mut settings.list, "List and statistics");
        if ui.button("Save values as a table (CSV)\u{2026}").clicked() {
            self.start_table();
        }
        self.graph_entries(ui);
        ui.separator();
        let open = Button::new("Import ROI(s)\u{2026}");
        if ui.add_enabled(edits, open).clicked() {
            self.pick_files();
        }
        self.save_entries(ui);
    }

    /// What is made of the pixels under the selected ROI.
    pub(super) fn graph_entries(&mut self, ui: &mut Ui) {
        let one = self.selected_alone();
        for (text, kind) in [
            ("Histogram of Selected ROI\u{2026}", graphs::Kind::Histogram),
            ("Plot of Selected ROI\u{2026}", graphs::Kind::Profile),
        ] {
            if ui.add_enabled(one.is_some(), Button::new(text)).clicked() {
                self.start_graph(kind);
            }
        }
        let layer = Button::new("Create Layer from Selected ROI");
        let edits = self.can_edit();
        if ui.add_enabled(one.is_some() && edits, layer).clicked() {
            self.start_layer(ui);
        }
    }

    /// Files that Horos can load.
    pub(super) fn save_entries(&mut self, ui: &mut Ui) {
        let some = !self.editor.selection().is_empty();
        let selected = Button::new("Save Selected ROI(s)\u{2026}");
        if ui.add_enabled(some, selected).clicked() {
            self.start_for_horos(ui, false);
        }
        if ui.button("Save All ROIs of this Series\u{2026}").clicked() {
            self.start_for_horos(ui, true);
        }
        ui.separator();
        let named = "Of the whole series, with names and comments";
        for (which, enabled, text, hint) in [
            (
                Exported::Selected,
                some,
                "Export Selected ROI(s) to XML\u{2026}",
                "Points, values, names and comments",
            ),
            (
                Exported::Named,
                some,
                "Export ROIs of this Name to XML\u{2026}",
                named,
            ),
            (
                Exported::Series,
                true,
                "Export All ROIs of this Series to XML\u{2026}",
                "Points, values, names, comments and the numbers of the images",
            ),
        ] {
            let button = ui.add_enabled(enabled, Button::new(text));
            if button.on_hover_text(hint).clicked() {
                self.start_xml(ui, which);
            }
        }
    }

    /// What belongs to the volume of all ROIs of one name, as in Horos.
    pub(super) fn volume_menu(&mut self, ui: &mut Ui) {
        let some = !self.editor.selection().is_empty();
        let edits = self.can_edit();
        if ui.button("Compute Volume\u{2026}").clicked() {
            self.start_volume(ui);
        }
        ui.separator();
        let missing = Button::new("Generate Missing ROIs");
        if ui
            .add_enabled(some && edits, missing)
            .on_hover_text("On the images between those with an ROI of this name")
            .clicked()
        {
            self.start_missing(ui);
        }
        let delete = Button::new("Delete Generated ROIs");
        if ui.add_enabled(edits, delete).clicked() {
            let ids = self.generated_rois();
            if ids.is_empty() {
                self.tell(ui, "There are no generated ROIs in this series.");
            } else if let Err(why) = edit::remove(&mut self.document, &ids) {
                self.tell(ui, why.to_string());
            }
        }
        ui.separator();
        for (text, hint, restore) in [
            (
                "Erase Content",
                "The smallest value of the series in all ROIs of this name. The files stay as \
                 they are.",
                false,
            ),
            ("Restore Content", "The values of the file in them", true),
        ] {
            let button = ui.add_enabled(some && edits, Button::new(text));
            if button.on_hover_text(hint).clicked() {
                self.start_content(ui, restore);
            }
        }
    }

    /// Groups, and what can be selected and changed.
    pub(super) fn state_menu(&mut self, ui: &mut Ui) {
        let some = !self.editor.selection().is_empty() && self.can_edit();
        type Change = fn(&mut Document, &[RoiId]) -> Result<Applied, Refusal>;
        let entries: [(&str, Change); 7] = [
            ("Group Selected ROIs", edit::group),
            ("Ungroup Selected ROIs", edit::ungroup),
            ("Lock Selected ROI(s)", |d, ids| {
                edit::set_locked(d, ids, true)
            }),
            ("Unlock Selected ROI(s)", |d, ids| {
                edit::set_locked(d, ids, false)
            }),
            ("Make Selected ROI(s) Unselectable", |d, ids| {
                edit::set_selectable(d, ids, false)
            }),
            ("Flip Selected ROI(s) Horizontally", |d, ids| {
                edit::flip(d, ids, Flip::Horizontal)
            }),
            ("Flip Selected ROI(s) Vertically", |d, ids| {
                edit::flip(d, ids, Flip::Vertical)
            }),
        ];
        for (i, (text, change)) in entries.into_iter().enumerate() {
            if matches!(i, 2 | 4 | 5) {
                ui.separator();
            }
            if ui.add_enabled(some, Button::new(text)).clicked() {
                self.edit(ui, |r, ids, _| change(&mut r.document, ids));
                if i == 4 {
                    self.editor.select([]);
                }
            }
        }
        let edits = self.can_edit();
        let all = Button::new("Make All ROIs Selectable");
        if ui.add_enabled(edits, all).clicked() {
            let images = self.document.images();
            let rois = images.flat_map(|key| self.document.rois(key));
            let ids = rois.filter(|r| !r.1.selectable).map(|r| r.0);
            let ids: Vec<RoiId> = ids.collect();
            if ids.is_empty() {
                self.tell(ui, "All ROIs can be selected.");
            } else if let Err(why) = edit::set_selectable(&mut self.document, &ids, true) {
                self.tell(ui, why.to_string());
            }
        }
    }

    /// What is about all ROIs of the series, as in Horos.
    pub(super) fn all_entries(&mut self, ui: &mut Ui) {
        let edits = self.can_edit();
        let some = !self.editor.selection().is_empty();
        if ui.button("Select All ROIs in this Series").clicked() {
            self.select_series(ui);
        }
        let named = Button::new("Delete All ROIs with the Same Name");
        if ui.add_enabled(some && edits, named).clicked() {
            self.remove_named(ui);
        }
        let all = Button::new("Delete All ROIs in this Series");
        if ui.add_enabled(edits, all).clicked() {
            self.remove_series(ui);
        }
    }

    /// Of all images of the active series.
    fn of_series(&mut self) -> Vec<(RoiId, Arc<Roi>)> {
        let images = self.active_series().map(|s| s.1).unwrap_or_default();
        let rois = images.into_iter().flat_map(|key| self.document.rois(key));
        rois.map(|(id, roi)| (id, Arc::clone(roi))).collect()
    }

    /// "Select All ROIs in this Series".
    pub fn select_series(&mut self, ui: &Ui) {
        self.finish_form();
        let rois = self.of_series();
        let ids: Vec<RoiId> = rois
            .iter()
            .filter(|r| r.1.selectable)
            .map(|r| r.0)
            .collect();
        if ids.is_empty() {
            return self.tell(ui, "There are no ROIs in this series.");
        }
        if self.tool.is_none() {
            self.set_tool(Some(Tool::Select));
        }
        let images = ids.iter().filter_map(|id| self.document.image_of(*id));
        let images = images.collect::<BTreeSet<_>>().len();
        let rois = crate::browser::words::count(ids.len() as u64, "ROI", "ROIs");
        let images = crate::browser::words::count(images as u64, "image", "images");
        self.tell(ui, format!("{rois} on {images} selected."));
        self.editor.select(ids);
    }

    /// "Delete All ROIs in this Series".
    pub fn remove_series(&mut self, ui: &Ui) {
        let rois = self.of_series();
        self.remove_unlocked(ui, rois, "");
    }

    /// "Delete All ROIs with the Same Name", for the names of all that are selected.
    pub fn remove_named(&mut self, ui: &Ui) {
        let selected = self.editor.selection().iter();
        let selected = selected.filter_map(|id| self.document.get(*id));
        let names: BTreeSet<String> = selected.map(|roi| roi.name.clone()).collect();
        if names.is_empty() {
            return self.tell(ui, "Select an ROI with this name first.");
        }
        let mut rois = self.of_series();
        rois.retain(|(_, roi)| names.contains(&roi.name));
        let said = names.iter().map(|name| match name.as_str() {
            "" => "without a name".to_owned(),
            name => format!("\u{201c}{name}\u{201d}"),
        });
        let said = format!(" ({})", said.collect::<Vec<_>>().join(", "));
        self.remove_unlocked(ui, rois, &said);
    }

    /// Those that are locked stay. `which` is said behind the number.
    fn remove_unlocked(&mut self, ui: &Ui, rois: Vec<(RoiId, Arc<Roi>)>, which: &str) {
        if let Some(why) = self.refusal() {
            return self.tell(ui, why);
        }
        let ids: Vec<RoiId> = rois.iter().filter(|r| !r.1.locked).map(|r| r.0).collect();
        let kept = rois.len() - ids.len();
        if ids.is_empty() {
            let why = match kept {
                0 if which.is_empty() => "There are no ROIs in this series.",
                0 => "There are no ROIs with this name in this series.",
                _ => "All of these ROIs are locked.",
            };
            return self.tell(ui, why);
        }
        if !self.document.keeps(&ids) {
            let why = "These ROIs are too large to be brought back. Delete some of them first.";
            return self.tell(ui, why);
        }
        let mut done = crate::browser::words::count(ids.len() as u64, "ROI", "ROIs") + which;
        done += if ids.len() == 1 { " is" } else { " are" };
        done += " deleted.";
        if kept > 0 {
            done += &format!(" {kept} locked stay.");
        }
        self.remove_and_tell(ui, &ids, &done);
    }

    /// What is set about the images themselves.
    pub(super) fn image_entries(&mut self, ui: &mut Ui) {
        if ui.button("Set Pixel Values to\u{2026}").clicked() {
            self.start_pixels();
        }
        let calibrate = ui.button("Calibrate Resolution\u{2026}");
        if calibrate.clicked() {
            self.start_calibration();
        }
        let id = in_menu();
        ui.data_mut(|d| d.insert_temp(id, calibrate.rect.center()));
    }

    /// With the right button on an ROI: what it is, its properties and its end. False when the
    /// button was pressed beside all of them.
    pub fn pointed_entries(&mut self, ui: &mut Ui, settings: &mut Settings) -> bool {
        let pointed = self.pointed;
        let Some((id, roi)) = pointed.and_then(|id| Some((id, self.document.get(id)?.clone())))
        else {
            return false;
        };
        let name = match roi.name.as_str() {
            "" => "without a name",
            name => name,
        };
        ui.add(egui::Label::new(egui::RichText::new(format!("ROI: {name}")).strong()).truncate());
        for line in self.texts.get(&id).iter().flat_map(|t| &t.1).take(6) {
            ui.weak(line);
        }
        if ui.button("ROI Info\u{2026}").clicked() {
            self.set_tool(Some(Tool::Select));
            self.editor.select([id]);
            settings.list = true;
        }
        let write = self.can_edit() && !roi.locked;
        let entry = Button::new("Name\u{2026}");
        if ui.add_enabled(write, entry).clicked() {
            self.set_tool(Some(Tool::Select));
            self.editor.select([id]);
            self.form.write();
        }
        let entry = Button::new("Delete");
        let why = "It is locked, or the ROIs of this study cannot be changed now.";
        let delete = ui.add_enabled(write, entry).on_disabled_hover_text(why);
        if delete.clicked() {
            self.remove_and_tell(ui, &[id], "The ROI is deleted.");
        }
        true
    }

    /// Without a tool nobody sees another way back, so it is said.
    pub(super) fn remove_and_tell(&mut self, ui: &Ui, ids: &[RoiId], done: &str) {
        self.finish_form();
        match edit::remove(&mut self.document, ids) {
            Ok(applied) if !applied.undoable => {
                self.tell(ui, format!("{done} This step is too large to be undone."));
            }
            Ok(_) => {
                self.loose = Some(self.document.revision());
                let key = search::key("Ctrl+Z");
                self.tell(ui, format!("{done} {key} brings it back."));
            }
            Err(why) => self.tell(ui, why.to_string()),
        }
    }

    /// Whether "Undo" takes back a step on ROIs, also while the mouse belongs to the viewer.
    pub fn undoes(&self) -> bool {
        self.tool.is_some() || self.loose == Some(self.document.revision())
    }

    /// With the right button on an image while a tool for ROIs is used.
    pub fn context_entries(&mut self, ui: &mut Ui) {
        let edits = self.can_edit();
        let some = !self.editor.selection().is_empty();
        if ui.add_enabled(some, Button::new("Copy ROIs")).clicked() {
            self.copy(ui);
        }
        let paste = edits && self.clipboard.is_some();
        if ui.add_enabled(paste, Button::new("Paste ROIs")).clicked() {
            self.paste(ui, Placement::PatientPosition);
        }
        let delete = Button::new("Delete Selected ROI(s)");
        if ui.add_enabled(some && edits, delete).clicked() {
            self.edit(ui, |r, ids, _| edit::remove(&mut r.document, ids));
        }
        self.all_entries(ui);
        ui.separator();
        self.state_menu(ui);
        ui.separator();
        self.graph_entries(ui);
        ui.menu_button("ROI Volume", |ui| self.volume_menu(ui));
        self.image_entries(ui);
    }

    pub(super) fn brush_menu(&mut self, ui: &mut Ui, settings: &mut Settings) {
        let some = !self.editor.selection().is_empty();
        ui.add_enabled_ui(some, |ui| {
            if ui.button("Make brushes of outlines").clicked() {
                self.edit(ui, |r, ids, image| {
                    edit::to_brush(&mut r.document, image, ids)
                });
            }
            if ui
                .button("Make polygons of brushes")
                .on_hover_text("One for each part, around the same pixels")
                .clicked()
            {
                self.make_polygons(ui);
            }
            if ui.button("Merge Selected Brush ROIs").clicked() {
                self.merge_brushes(ui);
            }
            if ui.button("Fill holes").clicked() {
                self.edit(ui, |r, ids, _| edit::fill_holes(&mut r.document, ids));
            }
        });
        ui.separator();
        let facts = self.active_facts();
        let has_mm = facts.is_some_and(|f| f.source.spacing.unit() == LengthUnit::Millimetre);
        ui.horizontal(|ui| {
            let suffix = if settings.radius_in_mm { " mm" } else { " px" };
            let radius = DragValue::new(&mut settings.radius).range(0.0..=100.0);
            ui.add(
                radius
                    .speed(0.05)
                    .max_decimals(1)
                    .prefix("Radius ")
                    .suffix(suffix),
            );
            ui.selectable_value(&mut settings.radius_in_mm, false, "px");
            ui.add_enabled_ui(has_mm, |ui| {
                ui.selectable_value(&mut settings.radius_in_mm, true, "mm");
            });
        });
        let radius = if settings.radius_in_mm {
            Radius::Millimetres(settings.radius)
        } else {
            Radius::Pixels(settings.radius)
        };
        ui.add_enabled_ui(some, |ui| {
            for (operation, text, hint) in [
                (Operation::Erode, "Shrink", "Takes the radius off all edges"),
                (Operation::Dilate, "Widen", "Adds the radius to all edges"),
                (Operation::Open, "Remove thin parts", "Shrinks, then widens"),
                (Operation::Close, "Close gaps", "Widens, then shrinks"),
            ] {
                if ui.button(text).on_hover_text(hint).clicked() {
                    self.edit(ui, |r, ids, image| {
                        edit::morphology(&mut r.document, image, ids, operation, radius)
                    });
                }
            }
        });
    }

    /// Their parts are selected then.
    pub fn make_polygons(&mut self, ui: &Ui) {
        self.edit(ui, |r, ids, _| {
            let made = edit::to_polygon(&mut r.document, ids)?;
            let all = ids.iter().chain(&made.added).copied();
            r.editor.select(all);
            Ok(made)
        });
    }

    /// The selected ones, each in its place.
    pub fn flip(&mut self, ui: &Ui, flip: Flip) {
        self.edit(ui, |r, ids, _| edit::flip(&mut r.document, ids, flip));
    }

    pub(super) fn structures_entry(&mut self, ui: &mut Ui) {
        let button = ui.button("Contours of Structure Sets\u{2026}");
        let hint = "Of the RT Structure Sets of this study: names, areas, and copies as ROIs";
        if button.on_hover_text(hint).clicked() {
            self.contours.panel = true;
        }
    }

    /// What is written beside ROIs.
    pub(super) fn text_menu(ui: &mut Ui, settings: &mut Settings) {
        ui.checkbox(&mut settings.values, "Values")
            .on_hover_text("Without them only the names");
        ui.checkbox(&mut settings.only_selected, "Only of Selected ROIs")
            .on_hover_text("And of the one under the pointer");
        let size = DragValue::new(&mut settings.letters).range(8.0..=32.0);
        ui.add(size.speed(0.1).max_decimals(0).prefix("Letters "));
    }

    /// "Merge Selected Brush ROIs".
    pub fn merge_brushes(&mut self, ui: &Ui) {
        self.edit(ui, |r, ids, _| edit::merge_brushes(&mut r.document, ids));
    }

    pub fn tell(&mut self, ui: &Ui, text: impl Into<String>) {
        let (at, now) = ui.input(|i| (i.pointer.latest_pos(), i.time));
        self.say(text, at.unwrap_or(ui.max_rect().center()), now);
    }

    /// One command on the selected ROIs. What is refused is said at the pointer.
    pub(super) fn edit(
        &mut self,
        ui: &Ui,
        change: impl FnOnce(&mut Self, &[RoiId], &ImageInfo) -> Result<Applied, Refusal>,
    ) {
        if let Some(why) = self.refusal() {
            self.tell(ui, why);
            return;
        }
        self.finish_form();
        let Some((ids, image)) = self.selected_on() else {
            self.tell(ui, "Select an ROI first.");
            return;
        };
        match change(self, &ids, &image) {
            Ok(applied) if !applied.undoable => {
                self.tell(ui, "This step is too large to be undone.");
            }
            Ok(_) => {}
            Err(why) => self.tell(ui, why.to_string()),
        }
    }

    // Copies

    /// Copy and paste arrive as events and not as keys. Call it when nothing else wants them.
    /// True when something was to be copied and no ROI is selected: as in Horos it is the image.
    pub fn clipboard_keys(&mut self, ui: &Ui) -> bool {
        let (uses, mut image) = (self.tool().is_some(), false);
        for event in ui.input(|i| i.events.clone()) {
            match event {
                egui::Event::Copy if uses && !self.editor.selection().is_empty() => self.copy(ui),
                egui::Event::Copy => image = true,
                // Whatever the text is: ROIs are copied with one.
                egui::Event::Paste(_) if uses => self.paste(ui, Placement::PatientPosition),
                _ => {}
            }
        }
        image
    }

    /// Their values also go to the clipboard of the system, as text.
    pub fn copy(&mut self, ui: &Ui) {
        self.finish_form();
        let Some((ids, image)) = self.selected_on() else {
            return;
        };
        match Clipboard::copy(&self.document, &image, &ids) {
            Ok(clipboard) => {
                let text = self.values_as_text(&ids);
                ui.ctx().copy_text(text);
                self.clipboard = Some(clipboard);
            }
            Err(why) => self.tell(ui, why.to_string()),
        }
    }

    fn values_as_text(&self, ids: &[RoiId]) -> String {
        let of = |id: &RoiId| {
            let roi = self.document.get(*id)?;
            let key = self.document.image_of(*id)?;
            let facts = self.images.facts(key)?;
            let name = Some(roi.name.clone()).filter(|n| !n.is_empty());
            let mut lines = vec![name.unwrap_or_else(|| super::list::kind(&roi.shape).into())];
            lines.extend(values::geometry(roi, facts));
            if let Some(frame) = self.slab_on(key) {
                // As beside the ROI on the screen.
                let lines_of = super::slab::Texts::default().lines(*id, roi, facts, frame);
                lines.truncate(1);
                lines.extend(lines_of.unwrap_or_default());
            } else if let Some(result) = self.stats_of(*id, roi) {
                let known = values::Pixels::Known(result);
                lines.extend(values::statistics(roi, facts, known));
                let shown = self.on_screen.iter().map(|c| &c.1);
                let over = shown
                    .filter(|c| c.key == key)
                    .find_map(|c| c.fused.as_ref());
                lines.extend(over.into_iter().flat_map(|o| o.lines(roi)));
            }
            Some(lines.join("\n"))
        };
        ids.iter().filter_map(of).collect::<Vec<_>>().join("\n\n")
    }

    /// On the first image of the active tile.
    pub fn paste(&mut self, ui: &Ui, placement: Placement) {
        if let Some(why) = self.refusal() {
            self.tell(ui, why);
            return;
        }
        self.finish_form();
        let Some(clipboard) = self.clipboard.clone() else {
            return;
        };
        let Some(facts) = self.active_facts() else {
            self.tell(ui, "The description of the image is not known yet.");
            return;
        };
        let targets = [facts.info.clone()];
        let pasted = clipboard.paste(&mut self.document, &targets, placement);
        if let Some((_, _, why)) = pasted.refused.first() {
            let mut text = why.to_string();
            if placement == Placement::PatientPosition {
                text += " The ROI menu can paste at the same pixels.";
            }
            self.tell(ui, text);
        }
        self.editor.select(pasted.placed.iter().map(|p| p.id));
        if pasted.placed.iter().any(|p| p.converted) {
            self.tell(ui, "Turned outlines became polygons.");
        }
    }

    pub(super) fn ask_range(&mut self, ui: &Ui) {
        let place = self
            .selected_on()
            .and_then(|(ids, info)| Some((ids, self.images.place(info.key)?.clone())));
        let Some((ids, source)) = place else {
            return;
        };
        let series = self.order.as_ref().and_then(|o| o.series_of(&source));
        match series.map(|s| s.places.len()) {
            Some(all) if all > 1 => {
                self.range = Some(Range {
                    source,
                    ids,
                    from: 1,
                    to: all,
                    all,
                    waits: None,
                });
            }
            _ => self.tell(ui, "The series has no other images."),
        }
    }

    pub(super) fn range_window(&mut self, ui: &Ui) {
        let Some(range) = &self.range else {
            return;
        };
        let (mut from, mut to) = (range.from, range.to);
        let (mut go, mut cancel) = (false, false);
        let open = self.floating(ui, "range", "Copy to other images", |ui| {
            let n = count(range.ids.len(), "ROI", "ROIs");
            let text =
                format!("{n} at the same place in the patient, on the images of the series:");
            told(ui, text, theme::TEXT);
            let waits = range.waits.is_some();
            ui.add_enabled_ui(!waits, |ui| {
                ui.horizontal(|ui| {
                    ui.label("From image");
                    ui.add(DragValue::new(&mut from).range(1..=range.all));
                    ui.label("to");
                    ui.add(DragValue::new(&mut to).range(1..=range.all));
                    ui.label(format!("of {}", range.all));
                });
            });
            ui.horizontal(|ui| {
                go = ui.add_enabled(!waits, Button::new("Copy")).clicked();
                cancel = ui.button("Cancel").clicked();
                if waits {
                    ui.weak("Reading the images\u{2026}");
                }
            });
        });
        if let Some(range) = &mut self.range {
            (range.from, range.to) = (from, to);
        }
        if !open || cancel {
            self.range = None;
        } else if go {
            self.begin_range();
        }
    }

    pub(super) fn begin_range(&mut self) {
        let (Some(range), Some(order)) = (&mut self.range, &self.order) else {
            return;
        };
        let Some(series) = order.series_of(&range.source) else {
            self.range = None;
            return;
        };
        let (from, to) = (range.from.min(range.to), range.from.max(range.to));
        let places = series.places.iter().skip(from - 1).take(to + 1 - from);
        range.waits = Some(places.map(|p| self.images.key(p)).collect());
    }

    /// As soon as all targets are described.
    fn end_range(&mut self) {
        let Some(keys) = self.range.as_ref().and_then(|r| r.waits.clone()) else {
            return;
        };
        if !self.know(&keys) || self.editor.is_active() || !self.can_edit() {
            return;
        }
        let Some(range) = self.range.take() else {
            return;
        };
        self.finish_form();
        let source = self.images.key(&range.source);
        let Some(source) = self.images.facts(source).map(|f| f.info.clone()) else {
            self.notes
                .push("Nothing was copied: the image cannot be read any more.".into());
            return;
        };
        let info = |key: &ImageKey| Some(self.images.facts(*key)?.info.clone());
        let targets: Vec<ImageInfo> = keys.iter().filter_map(info).collect();
        let unknown = keys.len() - targets.len();
        match propagate(&mut self.document, &source, &range.ids, &targets) {
            Ok(pasted) => self.report_copies(&pasted, unknown),
            Err(why) => self.notes.push(format!("Nothing was copied: {why}")),
        }
    }

    fn report_copies(&mut self, pasted: &Pasted, unknown: usize) {
        let made = count(pasted.placed.len(), "ROI was", "ROIs were");
        let mut text = format!("{made} copied to other images of the series.");
        if pasted.placed.iter().any(|p| p.converted) {
            text += " Turned outlines became polygons.";
        }
        if !pasted.undoable {
            text += " The step is too large to be undone.";
        }
        let mut reasons: Vec<(Refusal, usize)> = Vec::new();
        for (_, _, why) in &pasted.refused {
            match reasons.iter_mut().find(|r| r.0 == *why) {
                Some(r) => r.1 += 1,
                None => reasons.push((*why, 1)),
            }
        }
        for (why, n) in reasons {
            text += &format!(" {} left out: {why}", count(n, "copy was", "copies were"));
        }
        if unknown > 0 {
            let images = count(unknown, "image", "images");
            text += &format!(" {images} could not be read.");
        }
        self.notes.push(text);
    }

    // Region growing

    pub(super) fn start_growing(&mut self) {
        self.set_tool(Some(viewer_roi_tools::Tool::Select));
        self.saving_series.said = None;
        self.growing = Some(Growing::default());
    }

    // Volume

    /// Of all ROIs in the series that are called like the selected one.
    pub fn start_volume(&mut self, ui: &Ui) {
        let id = self.selected().first().copied();
        let of = id.and_then(|id| {
            let place = self.images.place(self.document.image_of(id)?)?;
            let series = self.order.as_ref()?.series_of(place)?.id;
            Some((series, self.document.get(id)?.name.clone()))
        });
        match of {
            Some((series, name)) => {
                self.volume = Some(Volume {
                    series,
                    name,
                    asked: None,
                    generated: 0,
                    by_hand: false,
                    result: None,
                });
            }
            None => self.tell(ui, "Select one of the ROIs first."),
        }
    }

    /// Its ROIs, with the number of their image in the series.
    fn volume_rois(&self, volume: &Volume) -> Option<(Vec<Place>, Vec<Placed>)> {
        let order = self.order.as_ref()?;
        let series = order.series.iter().find(|s| s.id == volume.series)?;
        let mut rois = Vec::new();
        for key in self.document.images() {
            let at = self.images.place(key).and_then(|p| order.find(p));
            let Some((s, i)) = at else { continue };
            if order.series[s].id == volume.series {
                let its = self.document.rois(key).map(|r| r.1);
                let its = its.filter(|r| r.name == volume.name && super::list::has_area(&r.shape));
                rois.extend(its.map(|r| (i, Arc::clone(r))));
            }
        }
        Some((series.places.clone(), rois))
    }

    fn compute_volume(&mut self) {
        let revision = self.document.revision();
        let Some(volume) = self.volume.as_ref() else {
            return;
        };
        if volume.asked == Some(revision) || self.editor.is_active() {
            return;
        }
        let Some((places, rois)) = self.volume_rois(volume) else {
            return;
        };
        let keys: Vec<_> = places.iter().map(|p| self.images.key(p)).collect();
        if !self.know(&keys) {
            return;
        }
        // The images are where their files say, also when their pixels have a size by hand.
        let mut by_hand = false;
        let plane = |key: &ImageKey| {
            let source = &self.images.facts(*key)?.source;
            let mut plane = source.geometry?;
            if source.spacing.is_by_hand() {
                by_hand = true;
                [plane.col_spacing, plane.row_spacing] = source.spacing.pixel();
            }
            Some(plane)
        };
        let planes: Option<Vec<_>> = keys.iter().map(plane).collect();
        let generated = rois.iter().filter(|r| r.1.is_generated()).count();
        let job = planes.map(|planes| Job::Volume(revision, planes, rois));
        if let Some(volume) = &mut self.volume {
            volume.asked = Some(revision);
            (volume.generated, volume.by_hand) = (generated, by_hand);
            if job.is_none() {
                let why = "not all images of the series have a position in the patient";
                volume.result = Some((revision, Err(why.into())));
            }
        }
        if let Some(job) = job {
            self.ask(job);
        }
    }

    pub(super) fn volume_ended(&mut self, of: u64, result: Result<SeriesVolume, String>) {
        if let Some(volume) = &mut self.volume
            && volume.asked == Some(of)
        {
            volume.result = Some((of, result));
        }
    }

    /// The text of the window. `None` while it is being worked out for the ROIs as they are.
    pub(super) fn volume_text(&self) -> Option<Vec<String>> {
        let volume = self.volume.as_ref()?;
        let (of, result) = volume.result.as_ref()?;
        if *of != self.document.revision() {
            return None;
        }
        let found = match result {
            Ok(found) => found,
            Err(why) => return Some(vec![format!("No volume: {why}.")]),
        };
        Some(super::solid::about(found, volume.by_hand, volume.generated))
    }

    pub(super) fn volume_window(&mut self, ui: &Ui) {
        let Some(volume) = &self.volume else {
            return;
        };
        let title = match volume.name.as_str() {
            "" => "All ROIs without a name".to_owned(),
            name => format!("All ROIs named \u{201c}{name}\u{201d}"),
        };
        let order = self.order.as_ref();
        let series = order.and_then(|o| o.series.iter().find(|s| s.id == volume.series));
        let series = series.map_or(String::new(), |s| s.title.clone());
        let text = self.volume_text();
        let result = volume.result.as_ref().and_then(|r| r.1.as_ref().ok());
        let missing = result.is_some_and(|r| !r.missing.is_empty()) && self.can_edit();
        let (mut fill, mut show) = (None, None);
        let open = self.floating(ui, "volume", "Volume over the series", |ui| {
            ui.label(title);
            ui.weak(format!("Series {series}"));
            ui.separator();
            match text {
                Some(lines) => lines.iter().for_each(|l| {
                    ui.add(egui::Label::new(l).wrap());
                }),
                None => {
                    ui.weak("Volume: \u{2026}");
                }
            }
            let hint = "The ROIs as a body in volume rendering";
            let body = ui.add_enabled(result.is_some(), egui::Button::new("Show in 3D"));
            if body.on_hover_text(hint).clicked() {
                show = Some(Command::ShowBody(volume.series, volume.name.clone()));
            }
            if missing && ui.button("Generate Missing ROIs").clicked() {
                fill = Some(volume.name.clone());
            }
        });
        if let Some(command) = show {
            let request = Request::To(crate::feature::Kind::Volume3d, command);
            self.bus.send(Message::Request(request));
        }
        if !open {
            self.volume = None;
        } else if let (Some(name), Some((series, places, here))) = (
            fill,
            self.volume.as_ref().and_then(|v| {
                let (places, rois) = self.volume_rois(v)?;
                Some((v.series, places, rois.first()?.0))
            }),
        ) {
            let all: Vec<_> = places.iter().map(|p| self.images.key(p)).collect();
            if let Some(here) = all.get(here).copied() {
                let images = super::pixels::Images { series, all, here };
                self.pending = Some(super::pixels::Waiting::Missing(images, name));
            }
        }
    }

    // Tables

    pub fn start_table(&mut self) {
        self.table = Some(Table::new());
    }

    pub(super) fn table_window(&mut self, ui: &Ui) {
        let Some(table) = &self.table else {
            return;
        };
        let (busy, mut scope, mut patient) = (table.busy, table.scope, table.patient);
        let mut save = false;
        let open = self.floating(ui, "table", "Values as a table", |ui| {
            ui.add_enabled_ui(!busy, |ui| {
                ui.radio_value(&mut scope, Scope::Image, "ROIs of this image");
                ui.radio_value(&mut scope, Scope::Series, "ROIs of this series");
                ui.radio_value(&mut scope, Scope::Study, "All ROIs of the study");
                ui.checkbox(&mut patient, "With the name and ID of the patient");
                told(
                    ui,
                    "Names and comments of ROIs are written as they were typed.",
                    theme::DIM,
                );
                save = ui.button("Save\u{2026}").clicked();
            });
        });
        let Some(table) = &mut self.table else {
            return;
        };
        (table.scope, table.patient) = (scope, patient);
        if save {
            table.busy = true;
            let name = rfd::AsyncFileDialog::new()
                .set_title("Save values of ROIs")
                .add_filter("Table (CSV)", &["csv"])
                .set_file_name("rois.csv")
                .save_file();
            let view = self.view;
            self.on_thread("roi-dialog", move |bus| {
                let path = pollster::block_on(name).map(|f| f.path().to_owned());
                let answer = viewer::Answer::Rois(Answer::TablePath(path));
                bus.send(Message::View(view, answer));
            });
        } else if !open {
            self.table = None;
        }
    }

    /// The file was chosen, or not.
    pub(super) fn write_table(&mut self, path: Option<PathBuf>) {
        let (Some(table), Some(path)) = (&self.table, path) else {
            if let Some(table) = &mut self.table {
                table.busy = false;
            }
            return;
        };
        let options = CsvOptions {
            patient: table.patient,
        };
        let scope = table.scope;
        self.finish_form();
        let here = self.active_canvas().map(|c| c.place.clone());
        let order = self.order.clone();
        let at = |place: &Place| order.as_ref().and_then(|o| o.find(place));
        let mut snapshot = self.snapshot(false);
        let series = here.as_ref().and_then(at).map(|a| a.0);
        snapshot.images.retain(|image| {
            let same = match scope {
                Scope::Image => here.as_ref() == Some(&image.place),
                Scope::Series => series.is_some() && at(&image.place).map(|a| a.0) == series,
                Scope::Study => true,
            };
            same && !image.rois.is_empty()
        });
        snapshot.images.sort_by_key(|i| at(&i.place));
        if snapshot.images.is_empty() {
            self.table = None;
            self.notes
                .push("No table was written: there are no ROIs.".into());
            return;
        }
        self.ask(Job::Table(snapshot, options, path));
    }

    pub(super) fn table_ended(&mut self, result: Result<usize, String>) {
        self.table = None;
        self.notes.push(match result {
            Ok(n) => format!("A table with {} was written.", count(n, "ROI", "ROIs")),
            Err(why) => format!("The table was not written: {why}."),
        });
    }

    // Files of Horos

    pub(super) fn pick_files(&mut self) {
        let Some(canvas) = self.active_canvas() else {
            self.notes.push(horos_file::NO_IMAGE.into());
            return;
        };
        let place = canvas.place.clone();
        let files = rfd::AsyncFileDialog::new()
            .set_title("ROI files of Horos, for the image that is shown")
            .add_filter("ROIs of Horos", &["roi", "rois_series", "xml"])
            .pick_files();
        let view = self.view;
        self.on_thread("roi-dialog", move |bus| {
            let files = pollster::block_on(files).unwrap_or_default();
            let paths = files.iter().map(|f| f.path().to_owned()).collect();
            let answer = viewer::Answer::Rois(Answer::Picked(place, paths));
            bus.send(Message::View(view, answer));
        });
    }

    /// For the first image of the active tile.
    pub fn open_files(&mut self, paths: Vec<PathBuf>) {
        match self.active_canvas().map(|c| c.place.clone()) {
            Some(place) => self.open_files_on(place, paths),
            None => {
                let why = horos_file::refused_without_image(&paths);
                self.notes.push(why.into());
            }
        }
    }

    pub(super) fn open_files_on(&mut self, place: Place, paths: Vec<PathBuf>) {
        if paths.is_empty() {
            return;
        }
        let key = self.images.key(&place);
        let series = self.order.clone().and_then(|order| {
            let places = &order.series_of(&place)?.places;
            let keyed = places.iter().map(|p| (self.images.key(p), p.clone()));
            Some(keyed.collect())
        });
        let style = self.editor.settings.style.clone();
        self.ask(Job::Open(key, place, series, paths, style));
    }

    pub(super) fn files_opened(&mut self, result: Result<horos_file::Opened, String>) {
        let opened = match result {
            Ok(opened) => opened,
            Err(why) => {
                self.notes.push(format!("No ROI file was opened. {why}"));
                return;
            }
        };
        if !opened.offered.is_empty() {
            // Instead of an earlier one, which may be for another series.
            self.offered = Some(opened.offered);
        }
        if opened.rois.is_empty() {
            self.notes.extend(opened.notes);
            return;
        }
        if let Some(why) = self.refusal() {
            self.notes.push(format!("No ROI file was opened. {why}"));
            return;
        }
        self.notes.extend(opened.notes);
        self.add_opened(opened.rois);
    }

    /// As one step.
    pub(super) fn add_opened(&mut self, rois: Vec<(ImageKey, Roi)>) {
        // What is half drawn is given up, and the new ones can be moved at once.
        self.set_tool(Some(viewer_roi_tools::Tool::Select));
        let add = |(image, roi)| viewer_roi_tools::Change::Add { image, roi };
        match self.document.apply(rois.into_iter().map(add)) {
            Ok(applied) => {
                let text = "This step is too large to be undone.";
                self.notes
                    .extend((!applied.undoable).then(|| text.to_owned()));
                // Of a whole series only those that are seen.
                let here = self.active_canvas().map(|c| c.key);
                let is_here = |id: &RoiId| self.document.image_of(*id) == here;
                let here: Vec<RoiId> = applied.added.into_iter().filter(is_here).collect();
                self.editor.select(here);
            }
            Err(why) => self.notes.push(format!("No ROI file was opened: {why}")),
        }
    }

    /// "Save Selected ROI(s)" and "Save All ROIs of this Series" of Horos.
    pub(super) fn start_for_horos(&mut self, ui: &Ui, whole_series: bool) {
        self.finish_form();
        let order = if whole_series {
            self.series_for_horos()
        } else {
            self.selected_for_horos()
        };
        let order = match order {
            Ok(order) => order,
            Err(why) => {
                self.tell(ui, why);
                return;
            }
        };
        let texts = if whole_series {
            (
                "Save All ROIs of this Series",
                "ROIs of a series",
                "rois_series",
            )
        } else {
            ("Save Selected ROI(s)", "ROIs of an image", "roi")
        };
        self.ask_for_path(order, texts);
    }

    /// "Export to XML" of the ROI window of Horos.
    pub(super) fn start_xml(&mut self, ui: &Ui, which: Exported) {
        self.finish_form();
        match self.for_xml(which) {
            Ok(order) => {
                // Seen before the file is written.
                let title = "Export to XML, with the names and comments of the ROIs";
                self.ask_for_path(order, (title, "XML with ROIs", "xml"));
            }
            Err(why) => self.tell(ui, why),
        }
    }

    pub(super) fn for_xml(&mut self, which: Exported) -> Result<horos_file::Order, &'static str> {
        let ids = self.selected();
        let name = ids.first().and_then(|id| self.document.get(*id));
        let name = name.map(|r| r.name.clone());
        if which != Exported::Series && name.is_none() {
            return Err("Select an ROI first.");
        }
        if let ([_], Exported::Selected) = (&ids[..], which) {
            return Ok(horos_file::Order {
                xml: true,
                ..self.selected_for_horos()?
            });
        }
        let mut order = self.series_for_horos()?;
        order.xml = true;
        let mut left = false;
        for image in &mut order.images {
            let rois = self.document.rois(image.key);
            let rois = rois.filter(|(id, roi)| match which {
                Exported::Selected => ids.contains(id),
                Exported::Named => Some(&roi.name) == name.as_ref(),
                Exported::Series => true,
            });
            image.rois = rois.map(|r| Arc::clone(r.1)).collect();
            left |= !image.rois.is_empty();
        }
        left.then_some(order)
            .ok_or("The selected ROIs are not in the series that is shown.")
    }

    fn ask_for_path(
        &mut self,
        order: horos_file::Order,
        (title, kind, ending): (&'static str, &'static str, &'static str),
    ) {
        self.for_horos = Some(order);
        let name = rfd::AsyncFileDialog::new()
            .set_title(title)
            .add_filter(format!("{kind}, for Horos"), &[ending])
            .set_file_name(format!("rois.{ending}"))
            .save_file();
        let view = self.view;
        self.on_thread("roi-dialog", move |bus| {
            let path = pollster::block_on(name).map(|f| f.path().to_owned());
            let answer = viewer::Answer::Rois(Answer::HorosPath(path));
            bus.send(Message::View(view, answer));
        });
    }

    pub(super) fn selected_for_horos(&self) -> Result<horos_file::Order, &'static str> {
        let ids = self.selected();
        let key = ids.first().and_then(|id| self.document.image_of(*id));
        let key = key.ok_or("Select an ROI first.")?;
        if ids
            .iter()
            .any(|id| self.document.image_of(*id) != Some(key))
        {
            return Err("The selected ROIs are on several images. Such a file is for one image.");
        }
        let is_selected = |r: &(RoiId, &Arc<Roi>)| ids.contains(&r.0);
        let rois = self.document.rois(key).filter(is_selected);
        let image = horos_file::OfImage {
            key,
            rois: rois.map(|r| Arc::clone(r.1)).collect(),
            place: self
                .images
                .place(key)
                .cloned()
                .ok_or("The image is gone.")?,
        };
        Ok(horos_file::Order {
            images: vec![image],
            whole_series: false,
            xml: false,
        })
    }

    pub(super) fn series_for_horos(&mut self) -> Result<horos_file::Order, &'static str> {
        let here = self.active_canvas().map(|c| c.place.clone());
        let order = self.order.clone();
        let series = order.as_ref().and_then(|o| o.series_of(here.as_ref()?));
        let series = series.ok_or("The images of the series are not known.")?;
        let of_image = |place: &Place| {
            let key = self.images.key(place);
            horos_file::OfImage {
                key,
                place: place.clone(),
                rois: self.document.rois(key).map(|r| Arc::clone(r.1)).collect(),
            }
        };
        let images: Vec<_> = series.places.iter().map(of_image).collect();
        if images.iter().all(|i| i.rois.is_empty()) {
            return Err("There are no ROIs in this series.");
        }
        Ok(horos_file::Order {
            images,
            whole_series: true,
            xml: false,
        })
    }

    /// All ROIs of the series, without a dialog, for `--flow`.
    pub fn save_for_horos(&mut self, path: PathBuf) -> Result<(), String> {
        self.for_horos = Some(self.series_for_horos()?);
        self.write_for_horos(Some(path));
        Ok(())
    }

    /// As XML, for `--flow`.
    pub fn save_xml(&mut self, path: PathBuf) -> Result<(), String> {
        self.for_horos = Some(self.for_xml(Exported::Series)?);
        self.write_for_horos(Some(path));
        Ok(())
    }

    /// For `--flow`.
    pub fn deselect(&mut self) {
        self.editor.select([]);
    }

    /// The file was chosen, or not.
    pub(super) fn write_for_horos(&mut self, path: Option<PathBuf>) {
        if let (Some(order), Some(path)) = (self.for_horos.take(), path) {
            self.ask(Job::HorosFile(order, path));
        }
    }

    pub(super) fn written_for_horos(&mut self, result: Result<String, String>) {
        self.notes.push(match result {
            Ok(text) => text,
            Err(why) => format!("The file for Horos was not written: {why}."),
        });
    }

    // Every frame

    /// Goes on with what waits for descriptions of images.
    pub(super) fn continue_commands(&mut self) {
        self.end_range();
        self.end_waiting();
        self.compute_volume();
    }

    /// Files or descriptions may be others now.
    pub(super) fn forget_volume(&mut self) {
        if let Some(volume) = &mut self.volume {
            volume.asked = None;
            volume.result = None;
        }
    }

    /// True when the settings changed.
    pub fn windows(&mut self, ui: &Ui, settings: &mut Settings) -> bool {
        let before = settings.clone();
        self.contours_window(ui, settings);
        self.growing_window(ui);
        self.range_window(ui);
        self.volume_window(ui);
        self.table_window(ui);
        self.calibrate_window(ui);
        self.pixels_window(ui);
        self.graph_windows(ui);
        self.offered_window(ui);
        *settings != before
    }
}
