//! What can be done with the selected studies and series, and the bar that offers it.

use super::table::Column;
use super::{Browser, BrowserContext, Request, words};
use crate::{feature, theme};
use eframe::egui::{self, Align, Key, Layout, Modifiers, Popup, Ui};
use std::sync::Arc;
use viewer_library::{AlbumKind, SeriesId, StudyStatus};

impl Browser {
    /// Selection and actions, work that goes on, files that need a decision, and messages.
    pub(super) fn status_bar(&mut self, ui: &mut Ui, cx: &mut BrowserContext) {
        egui::Panel::bottom("list-status")
            .frame(theme::bar(false))
            .show_separator_line(true)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.set_min_height(theme::CONTROL);
                    self.selection_ui(ui, cx);
                    if self.deleting.is_some() {
                        ui.colored_label(theme::WARN, "Deleting");
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        self.undecided(ui);
                    });
                });
                let mut close = None;
                for (i, note) in self.notes.iter().enumerate() {
                    ui.horizontal(|ui| {
                        if theme::tool(ui, theme::Close, false, "Close message").clicked() {
                            close = Some(i);
                        }
                        let color = if note.error {
                            theme::ERROR
                        } else {
                            theme::TEXT
                        };
                        ui.add(
                            egui::Label::new(egui::RichText::new(&note.text).color(color)).wrap(),
                        );
                    });
                }
                if let Some(i) = close {
                    self.notes.remove(i);
                }
            });
    }

    fn selection_ui(&mut self, ui: &mut Ui, cx: &mut BrowserContext) {
        let selected = self.selection.len();
        let text = match selected {
            0 => "Nothing selected".to_owned(),
            n => format!("{} selected", words::studies(n)),
        };
        let button = ui.add_enabled(selected > 0 && !self.locating, egui::Button::new("Actions"));
        if std::mem::take(&mut self.open_actions) && button.enabled() {
            Popup::toggle_id(ui.ctx(), Popup::default_response_id(&button));
        }
        Popup::menu(&button).show(|ui| self.actions(ui, cx));
        ui.colored_label(theme::DIM, text);
        if let Some(text) = self.papers().map(super::Papers::text)
            && selected == 1
        {
            let hint = "Taken over from another program";
            if ui.button(text).on_hover_text(hint).clicked() {
                self.show_papers();
            }
        }
    }

    /// Stays until everything is decided.
    fn undecided(&mut self, ui: &mut Ui) {
        let n = self.overview.undecided();
        if n == 0 {
            return;
        }
        let text = words::count(n as u64, "file needs a decision", "files need a decision");
        let button = egui::Button::new(egui::RichText::new(text).color(theme::WARN))
            .stroke(egui::Stroke::new(1.0, theme::WARN));
        let hint = "Files with the ID of another image but different content, and files that \
                    could not be imported";
        if ui.add(button).on_hover_text(hint).clicked() {
            self.decide();
        }
    }

    /// For the selected studies.
    pub(super) fn actions(&mut self, ui: &mut Ui, cx: &mut BrowserContext) {
        ui.set_min_width(190.0);
        let studies = self.selected();
        if studies.is_empty() {
            ui.label("Nothing selected");
            return;
        }
        if let Some((_, study)) = self.selection.focus() {
            let open = egui::Button::new("Open").shortcut_text("Enter");
            if ui.add(open).clicked() {
                self.open(study, None, &mut cx.requests);
            }
        }
        feature::study_entries(ui, cx.services, &studies);
        ui.menu_button("Status", |ui| {
            for status in StudyStatus::ALL {
                if ui.button(words::status(status)).clicked() {
                    self.set_status(status);
                }
            }
        });
        if ui.button("Comment…").clicked() {
            self.edit_comment();
        }
        if ui.button("Lock").clicked() {
            self.set_locked(true);
        }
        if ui.button("Unlock").clicked() {
            self.set_locked(false);
        }
        if studies.len() == 1 && self.papers().is_some() {
            let show = ui.button("Notes and attachments…");
            if show.clicked() {
                self.show_papers();
            }
        }
        ui.menu_button("Add to album", |ui| {
            let overview = Arc::clone(&self.overview);
            for album in &overview.albums {
                if album.kind == AlbumKind::Manual && ui.button(&album.name).clicked() {
                    self.add_to_album(album.id, studies.clone());
                }
            }
            if ui.button("New album…").clicked() {
                self.name_new_album(studies.clone());
            }
        });
        if let Some(album) = self.manual_album() {
            let text = format!("Take out of \"{}\"", album.name);
            if ui.button(text).clicked() {
                self.remove_from_album();
            }
        }
        ui.separator();
        let text = format!("Delete {}…", words::studies(studies.len()));
        let delete = egui::Button::new(text).shortcut_text("Del");
        if ui.add_enabled(self.deleting.is_none(), delete).clicked() {
            self.ask_delete();
        }
        if !self.series_selected.is_empty() {
            ui.separator();
            self.series_actions(ui, cx);
        }
    }

    pub(super) fn series_actions(&mut self, ui: &mut Ui, cx: &mut BrowserContext) {
        let chosen: Vec<SeriesId> = self.series_selected.iter().copied().collect();
        let rows = self.preview().into_iter().flatten();
        let rows: Vec<_> = rows.filter(|s| chosen.contains(&s.id)).cloned().collect();
        feature::series_entries(ui, cx.services, &rows);
        if let [row] = rows.as_slice() {
            let row = row.clone();
            let open = egui::Button::new("Open series");
            if ui.add_enabled(row.frame_count > 0, open).clicked() {
                self.open(row.study, Some(row.id), &mut cx.requests);
            }
            if ui.button("Comment on series…").clicked() {
                self.edit_series_comment(row);
            }
        }
        let text = match chosen.len() {
            1 => "Delete this series…".to_owned(),
            n => format!("Delete {n} series…"),
        };
        let delete = egui::Button::new(text);
        if ui.add_enabled(self.deleting.is_none(), delete).clicked() {
            self.ask_delete_series();
        }
    }

    /// What is not about the selection.
    pub(super) fn list_menu(&mut self, ui: &mut Ui, cx: &mut BrowserContext) {
        ui.set_min_width(210.0);
        ui.menu_button("Album", |ui| {
            let overview = Arc::clone(&self.overview);
            if ui.button("All studies").clicked() {
                self.show_album(None);
            }
            for album in &overview.albums {
                let text = format!("{} ({})", album.name, album.study_count);
                if ui.button(text).clicked() {
                    self.show_album(Some(album.id));
                }
            }
            ui.separator();
            if ui.button("New album…").clicked() {
                self.name_new_album(Vec::new());
            }
            if ui.button("New smart album…").clicked() {
                self.edit_smart_album(None, "", &Default::default());
            }
            if let Some(album) = self.query.album.and_then(|a| overview.album(a)) {
                ui.separator();
                self.album_menu(ui, album);
            }
        });
        ui.menu_button("Columns", |ui| columns_menu(ui, cx));
        if ui
            .checkbox(&mut cx.settings.albums, "Show albums at the left")
            .changed()
        {
            cx.requests.push(Request::SaveSettings);
        }
        ui.separator();
        if ui.button("Files that need a decision…").clicked() {
            self.decide();
        }
        if ui.button("Clean up the library…").clicked() {
            self.clean_up(&cx.settings.clean);
        }
        if ui.button("Take over a Horos database…").clicked() {
            let open = feature::Command::Open;
            cx.services
                .ask(feature::Request::To(feature::Kind::Migrate, open));
        }
    }

    /// Opens the menu for the selected studies, for the keyboard.
    pub(super) fn menu_key(&mut self, ui: &Ui) {
        let pressed = ui.input_mut(|i| {
            i.consume_key(Modifiers::SHIFT, Key::F10) || i.consume_key(Modifiers::NONE, Key::Menu)
        });
        if pressed {
            self.open_actions = true;
            ui.ctx().request_repaint();
        }
    }
}

pub(super) fn columns_menu(ui: &mut Ui, cx: &mut BrowserContext) {
    for column in Column::ALL {
        let mut on = cx.settings.columns.contains(&column);
        // The name stays, so that every row says whose study it is.
        let free = column != Column::Name;
        let check = egui::Checkbox::new(&mut on, column.info().title);
        if ui.add_enabled(free, check).changed() {
            if on {
                cx.settings.columns.push(column);
            } else {
                cx.settings.columns.retain(|c| *c != column);
            }
            cx.requests.push(Request::SaveSettings);
        }
    }
}
