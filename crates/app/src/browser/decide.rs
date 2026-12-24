//! Files that need a decision: conflicts, and files that could not be imported.

use super::dialog::{Asked, Dialog, choose, close};
use super::work::{Clash, Done, Overview, Quarantined};
use super::{Browser, words};
use crate::theme;
use eframe::egui::{self, Role, Sense, Ui, WidgetInfo, pos2, vec2};
use std::sync::Arc;
use viewer_library::{
    AttributeDifference, ConflictId, ConflictKind, ConflictOrigin, Differences, QuarantineId,
    Replaced,
};

#[derive(Clone, Copy, PartialEq)]
enum Item {
    Conflict(ConflictId),
    Quarantined(QuarantineId),
}

#[derive(Clone, Copy, PartialEq)]
enum Question {
    UseNew,
    Discard,
}

pub struct DecideDialog {
    chosen: Option<Item>,
    differences: Option<(ConflictId, Result<Differences, String>)>,
    asked_for: Option<ConflictId>,
    question: Option<Question>,
    /// The question has given its focus to "Cancel".
    focused: bool,
    /// The library carries out a decision.
    pub busy: bool,
}

impl DecideDialog {
    pub fn arrived(&mut self, id: ConflictId, result: Result<Differences, String>) {
        if self.chosen == Some(Item::Conflict(id)) {
            self.differences = Some((id, result));
        }
    }

    /// The library is done. What was compared may be out of date.
    pub fn free(&mut self) {
        self.busy = false;
        self.asked_for = None;
        self.differences = None;
    }

    fn choose(&mut self, item: Item) {
        if self.chosen != Some(item) {
            self.chosen = Some(item);
            self.question = None;
        }
    }

    pub fn ui(&mut self, ui: &mut Ui, list: &mut Browser) -> bool {
        let overview = Arc::clone(&list.overview);
        let there = |item: &Item| match item {
            Item::Conflict(id) => overview.conflicts.iter().any(|c| c.conflict.id == *id),
            Item::Quarantined(id) => overview.quarantine.iter().any(|q| q.entry.id == *id),
        };
        if self.chosen.as_ref().is_none_or(|i| !there(i)) {
            let first = overview.conflicts.first();
            let first = first.map(|c| Item::Conflict(c.conflict.id));
            let other = overview.quarantine.first();
            self.chosen = first.or(other.map(|q| Item::Quarantined(q.entry.id)));
            self.question = None;
        }
        ui.heading("Files that need a decision");
        let Some(chosen) = self.chosen else {
            ui.label("There are none. Every file is in use or was discarded.");
            ui.add_space(8.0);
            return close(ui, &mut false);
        };
        if let Item::Conflict(id) = chosen
            && self.asked_for != Some(id)
        {
            self.asked_for = Some(id);
            self.differences = None;
            list.long(move |library| {
                Done::Differences(id, library.differences(id).map_err(|e| e.to_string()))
            });
        }
        let height = (ui.ctx().content_rect().height() - 230.0).clamp(120.0, 440.0);
        let space = vec2(ui.available_width(), height);
        let side_by_side = egui::Layout::left_to_right(egui::Align::Min);
        ui.allocate_ui_with_layout(space, side_by_side, |ui| {
            let left = (ui.available_width() * 0.34).clamp(120.0, 290.0);
            let down = egui::Layout::top_down(egui::Align::Min);
            ui.allocate_ui_with_layout(vec2(left, height), down, |ui| {
                ui.set_width(left);
                self.items(ui, &overview, height);
            });
            ui.separator();
            ui.vertical(|ui| {
                ui.set_height(height);
                match chosen {
                    Item::Conflict(id) => {
                        let clash = overview.conflicts.iter().find(|c| c.conflict.id == id);
                        if let Some(clash) = clash {
                            self.conflict(ui, clash);
                        }
                    }
                    Item::Quarantined(id) => {
                        let file = overview.quarantine.iter().find(|q| q.entry.id == id);
                        if let Some(file) = file {
                            quarantined(ui, file);
                        }
                    }
                }
            });
        });
        ui.add_space(8.0);
        self.actions(ui, list, &overview, chosen)
    }

    fn items(&mut self, ui: &mut Ui, overview: &Overview, height: f32) {
        const ROW: f32 = 36.0;
        let conflicts = overview.conflicts.len();
        ui.add_enabled_ui(!self.busy, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            egui::ScrollArea::vertical()
                .id_salt("undecided")
                .max_height(height)
                .auto_shrink([false, false])
                .show_rows(ui, ROW, overview.undecided(), |ui, visible| {
                    for i in visible {
                        let (item, name, detail) = if i < conflicts {
                            let c = &overview.conflicts[i].conflict;
                            let name = words::file(&c.original_name, &c.path);
                            (Item::Conflict(c.id), name, kind(c.kind))
                        } else {
                            let q = &overview.quarantine[i - conflicts].entry;
                            let name = words::file(&q.original_name, &q.path);
                            (Item::Quarantined(q.id), name, "Could not be imported")
                        };
                        if item_row(ui, ROW, &name, detail, self.chosen == Some(item)) {
                            self.choose(item);
                        }
                    }
                });
        });
    }

    fn conflict(&self, ui: &mut Ui, clash: &Clash) {
        let c = &clash.conflict;
        ui.strong(words::file(&c.original_name, &c.path));
        ui.label(match c.origin {
            ConflictOrigin::Import => {
                "Found by an import, with the ID of an image that was in the library already."
            }
            ConflictOrigin::Received => {
                "Received, with the ID of an image that was in the library already."
            }
            ConflictOrigin::Replaced => "In use until it was replaced by another file.",
        });
        let study = clash.study.as_ref().map(words::study).unwrap_or_default();
        ui.label(format!("Study: {study}"));
        let place = if c.indexed {
            "outside the library folder"
        } else {
            "kept in the library"
        };
        let (date, size) = (words::time(c.date), words::size(c.size));
        ui.colored_label(theme::DIM, format!("{date}, {size}, {place}"));
        ui.add_space(4.0);
        match &self.differences {
            Some((id, Ok(found))) if *id == c.id => differences(ui, found),
            Some((id, Err(e))) if *id == c.id => {
                ui.colored_label(theme::ERROR, format!("The files cannot be compared: {e}"));
            }
            _ => {
                ui.colored_label(theme::DIM, "Comparing the files");
            }
        }
    }

    /// Returns whether to close the dialog.
    fn actions(
        &mut self,
        ui: &mut Ui,
        list: &mut Browser,
        overview: &Overview,
        chosen: Item,
    ) -> bool {
        if self.busy {
            ui.colored_label(theme::DIM, "Working on it");
            return false;
        }
        let Some(question) = self.question else {
            return self.buttons(ui, chosen);
        };
        let (text, yes) = match chosen {
            Item::Conflict(id) => {
                let clash = overview.conflicts.iter().find(|c| c.conflict.id == id);
                let Some(clash) = clash else {
                    return false;
                };
                let c = &clash.conflict;
                let name = words::file(&c.original_name, &c.path);
                match question {
                    Question::UseNew => (
                        format!(
                            "Use \"{name}\" instead of the image that is in use? The file in use \
                             now goes out of the study and into this list, so you can change \
                             back. Nothing is deleted."
                        ),
                        "Use this file",
                    ),
                    Question::Discard if c.indexed => (
                        format!(
                            "Forget \"{name}\"? The image in use stays. This file is outside the \
                             library folder and stays where it is."
                        ),
                        "Forget it",
                    ),
                    Question::Discard => (
                        format!(
                            "Delete \"{name}\" for good? The image in use stays. This may be the \
                             only copy of the file."
                        ),
                        "Delete it",
                    ),
                }
            }
            Item::Quarantined(id) => {
                let file = overview.quarantine.iter().find(|q| q.entry.id == id);
                let name = file.map(|q| words::file(&q.entry.original_name, &q.entry.path));
                (
                    format!(
                        "Delete \"{}\" for good? It was never imported, and this may be the only \
                         copy of the file.",
                        name.unwrap_or_default()
                    ),
                    "Delete it",
                )
            }
        };
        ui.label(text);
        let harmful = question == Question::Discard;
        match choose(ui, yes, true, harmful, &mut self.focused) {
            Asked::Open => {}
            Asked::Cancel => self.question = None,
            Asked::Yes => {
                self.question = None;
                self.busy = true;
                match (chosen, question) {
                    (Item::Conflict(id), Question::UseNew) => list.use_new(id),
                    (Item::Conflict(id), Question::Discard) => list.discard(id),
                    (Item::Quarantined(id), _) => list.delete_quarantined(id),
                }
            }
        }
        false
    }

    fn buttons(&mut self, ui: &mut Ui, chosen: Item) -> bool {
        ui.horizontal_wrapped(|ui| {
            let ended = close(ui, &mut true);
            let mut question = None;
            if let Item::Conflict(_) = chosen {
                if ui.button("Use this file instead…").clicked() {
                    question = Some(Question::UseNew);
                }
                if ui.button("Discard this file…").clicked() {
                    question = Some(Question::Discard);
                }
            } else if ui.button("Delete this file…").clicked() {
                question = Some(Question::Discard);
            }
            if question.is_some() {
                self.question = question;
                self.focused = false;
            }
            ended
        })
        .inner
    }
}

fn quarantined(ui: &mut Ui, file: &Quarantined) {
    let q = &file.entry;
    ui.strong(words::file(&q.original_name, &q.path));
    ui.label("Received, but it could not be imported. It is kept, so that nothing is lost.");
    ui.label(format!("Reason: {}", q.reason));
    let size = match file.size {
        Some(bytes) => words::size(bytes),
        None => "the file is gone".into(),
    };
    ui.colored_label(theme::DIM, format!("{}, {size}", words::time(q.date)));
}

fn kind(kind: ConflictKind) -> &'static str {
    match kind {
        ConflictKind::Identity => "Another patient or study",
        ConflictKind::Pixels => "Other image data",
        ConflictKind::Attributes => "Other details",
        ConflictKind::Unknown => "Could not be compared",
    }
}

/// Returns whether it was clicked.
fn item_row(ui: &mut Ui, height: f32, name: &str, detail: &str, on: bool) -> bool {
    let size = vec2(ui.available_width(), height);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let text = format!("{name}, {detail}");
    response.widget_info(|| WidgetInfo::selected(Role::Button, true, on, &text));
    let fill = match () {
        _ if on => theme::SELECTED,
        _ if response.hovered() || response.has_focus() => theme::HOVER,
        _ => theme::WELL,
    };
    ui.painter().rect_filled(rect, 0.0, fill);
    let width = rect.width() - 12.0;
    let name = theme::line(ui, name, theme::BODY, theme::TEXT, width);
    let detail = theme::line(ui, detail, theme::SMALL, theme::DIM, width);
    let left = rect.left() + 6.0;
    ui.painter()
        .galley(pos2(left, rect.top() + 2.0), name, theme::TEXT);
    ui.painter()
        .galley(pos2(left, rect.top() + 18.0), detail, theme::DIM);
    response.clicked()
}

fn differences(ui: &mut Ui, found: &Differences) {
    let (text, color) = match found.same_pixels {
        Some(true) => ("The image itself is the same.", theme::TEXT),
        Some(false) => ("The image itself is different.", theme::WARN),
        None => (
            "It is not known whether the image itself is the same.",
            theme::WARN,
        ),
    };
    ui.colored_label(color, text);
    if found.attributes.is_empty() {
        return;
    }
    let row = 20.0;
    let width = ui.available_width() - ui.spacing().scroll.allocated_width();
    let places = [0.0, width * 0.34, width * 0.67, width];
    let cells = |ui: &mut Ui, texts: [&str; 3], colors: [egui::Color32; 3], spoken: &str| {
        let (rect, response) = ui.allocate_exact_size(vec2(width, row), Sense::hover());
        response.widget_info(|| WidgetInfo::labeled(Role::Label, true, spoken));
        for i in 0..3 {
            let room = places[i + 1] - places[i] - 8.0;
            let line = theme::line(ui, texts[i], theme::SMALL + 0.5, colors[i], room);
            let at = rect.min + vec2(places[i], 2.0);
            ui.painter().galley(at, line, colors[i]);
        }
        response
    };
    ui.spacing_mut().item_spacing.y = 0.0;
    cells(
        ui,
        ["Detail", "Image in use", "This file"],
        [theme::DIM; 3],
        "Image in use and this file",
    );
    egui::ScrollArea::vertical()
        .id_salt("differences")
        .auto_shrink([false, false])
        .show_rows(ui, row, found.attributes.len(), |ui, visible| {
            for a in &found.attributes[visible] {
                let AttributeDifference {
                    name, kept, new, ..
                } = a;
                let show = |v: &Option<String>| v.clone().unwrap_or_else(|| "missing".into());
                let color = |v: &Option<String>| match v {
                    Some(_) => theme::TEXT,
                    None => theme::DIM,
                };
                let texts = [name.as_str(), &show(kept), &show(new)];
                let hint = format!("{name}\nIn use: {}\nThis file: {}", texts[1], texts[2]);
                let colors = [theme::DIM, color(kept), color(new)];
                cells(ui, texts, colors, &hint).on_hover_text(&hint);
            }
        });
}

/// What the user should know after the files have changed places.
pub fn replaced(r: &Replaced) -> String {
    let mut text = "The other file is in use now.".to_owned();
    if r.conflict.is_some() {
        text += " The one before is in the list of files that need a decision.";
    }
    if r.key_images_dropped > 0 {
        let marks = words::count(
            r.key_images_dropped.into(),
            "key image mark",
            "key image marks",
        );
        text += &format!(" Lost: {marks}, because the new file does not have these images.");
    }
    if r.series_changed {
        text += " It belongs to another series.";
    }
    if r.frame_count_changed {
        text += " It has another number of images.";
    }
    text
}

impl Browser {
    /// Shows the files that need a decision.
    pub fn decide(&mut self) {
        self.overview_due = true;
        self.dialog = Some(Dialog::Decide(DecideDialog {
            chosen: None,
            differences: None,
            asked_for: None,
            question: None,
            focused: false,
            busy: false,
        }));
    }

    /// Whether both sides of the chosen conflict are on the screen.
    pub fn compared(&self) -> bool {
        matches!(&self.dialog, Some(Dialog::Decide(d)) if d.differences.is_some())
    }

    pub fn conflicts(&self) -> Vec<ConflictId> {
        let all = self.overview.conflicts.iter();
        all.map(|c| c.conflict.id).collect()
    }

    pub fn use_new(&mut self, id: ConflictId) {
        self.change(move |library| Done::Replaced(library.use_new(id).map_err(|e| e.to_string())));
    }

    pub fn discard(&mut self, id: ConflictId) {
        self.change(move |library| Done::Decided(library.discard(id).map_err(|e| e.to_string())));
    }

    fn delete_quarantined(&mut self, id: QuarantineId) {
        self.change(move |library| {
            Done::Decided(library.delete_quarantined(id).map_err(|e| e.to_string()))
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use viewer_library::{ImageId, StudyId};

    #[test]
    fn lost_key_images_are_told() {
        let mut r = Replaced {
            study: StudyId(1),
            image: ImageId(1),
            conflict: Some(ConflictId(2)),
            series_changed: false,
            frame_count_changed: false,
            key_images_dropped: 0,
        };
        assert!(!replaced(&r).contains("key image"));
        r.key_images_dropped = 2;
        r.frame_count_changed = true;
        r.series_changed = true;
        let text = replaced(&r);
        assert!(text.contains("Lost: 2 key image marks"));
        assert!(text.contains("another series") && text.contains("another number"));
    }
}
