//! What the user has to know or decide about the ROIs in the files.

use super::{Reading, Rois, store};
use crate::theme;
use eframe::egui::{self, Ui};
use std::time::Instant;

impl Rois {
    /// Whether [`Self::notices`] has anything to show.
    pub fn has_notices(&self) -> bool {
        !self.notes.is_empty()
            || !self.contours.notes.is_empty()
            || self.conflict.is_some()
            || self.misses()
            || self.save_problem.is_some()
            || matches!(self.reading, Reading::Failed(_))
    }

    /// For tests and `--flow`.
    pub fn notes(&self) -> &[String] {
        &self.notes
    }

    /// About structure sets, for tests and `--flow`.
    pub fn notes_on_contours(&self) -> &[String] {
        &self.contours.notes
    }

    /// Also for `--flow`.
    pub fn forget_notes(&mut self) {
        self.notes.clear();
        self.contours.notes.clear();
    }

    pub(super) fn left_out_text(&self) -> String {
        let n = store::count(self.left_out, "ROI", "ROIs");
        format!(
            "{n} in the files of this study cannot be shown here. A new version would be \
             without them. The earlier files stay in the library."
        )
    }

    pub fn notices(&mut self, ui: &mut Ui) {
        if let Reading::Failed(why) = &self.reading {
            let text = format!("The ROIs of this study could not be read: {why}");
            ui.horizontal_wrapped(|ui| {
                ui.colored_label(theme::ERROR, text);
                if ui.button("Read ROIs again").clicked() {
                    self.read_again();
                }
            });
        }
        if let Some(why) = self.save_problem.clone() {
            ui.horizontal_wrapped(|ui| {
                let text = format!("The ROIs are not saved: {why}.");
                ui.colored_label(theme::ERROR, text);
                if ui.button("Save now").clicked() {
                    self.save_problem = None;
                    self.not_before = None;
                    self.begin_save();
                }
            });
        }
        if self.misses() {
            ui.horizontal_wrapped(|ui| {
                ui.colored_label(theme::WARN, self.left_out_text());
                if ui.button("Save without them").clicked() {
                    self.left_out_accepted = true;
                    self.changed = Instant::now();
                }
            });
        }
        self.versions(ui);
        if self.notes.is_empty() && self.contours.notes.is_empty() {
            return;
        }
        ui.horizontal(|ui| {
            ui.colored_label(theme::WARN, "About the ROIs of this study");
            if theme::tool(ui, theme::Close, false, "Close notice about ROIs").clicked() {
                self.forget_notes();
            }
        });
        egui::ScrollArea::vertical()
            .max_height(120.0)
            .id_salt("roi-notes")
            .show(ui, |ui| {
                for note in self.notes.iter().chain(&self.contours.notes) {
                    ui.label(note);
                }
            });
    }

    fn versions(&mut self, ui: &mut Ui) {
        let Some(conflict) = &self.conflict else {
            return;
        };
        let titles: Vec<String> = conflict.choices.iter().map(|c| c.title.clone()).collect();
        let shown = conflict.shown;
        let mut show = None;
        let mut keep = false;
        ui.colored_label(
            theme::WARN,
            "The ROIs of this study were changed at two places at once. Look at the versions \
             and choose one. The others stay in the library.",
        );
        ui.horizontal_wrapped(|ui| {
            for (i, title) in titles.iter().enumerate() {
                if ui.radio(shown == Some(i), title).clicked() {
                    show = Some(Some(i));
                }
            }
            if ui.radio(shown.is_none(), "All ROIs together").clicked() {
                show = Some(None);
            }
            keep = ui.button("Keep the version on the screen").clicked();
        });
        if let Some(which) = show {
            self.show_choice(which);
        }
        if keep {
            self.choose();
        }
    }
}
