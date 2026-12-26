//! What can be done with the selected studies and series, and the bar that offers it.

use super::filter::conditions;
use super::fit::{Fit, RowSize};
use super::settings::Shown;
use super::table::Column;
use super::{Browser, BrowserContext, Request, icons, split, words};
use crate::look::search;
use crate::{feature, theme};
use eframe::egui::{self, Align, Key, Layout, Modifiers, Popup, Rect, Ui, vec2};
use std::sync::Arc;
use viewer_library::{AlbumKind, SeriesId, StudyStatus};

impl Browser {
    pub(super) fn import_entries(&mut self, ui: &mut Ui, cx: &mut BrowserContext) {
        // The dialogs of Windows choose either files or a folder.
        if ui.button("Import Files…").clicked() {
            cx.requests.push(Request::PickFiles);
        }
        if ui.button("Import Folder…").clicked() {
            cx.requests.push(Request::PickFolder);
        }
        self.more_imports(ui);
    }

    /// What comes from no DICOM file on this computer.
    pub fn more_imports(&mut self, ui: &mut Ui) {
        if ui.button("Import Pictures, PDF or NIfTI…").clicked() {
            self.ask_formats();
        }
        if ui.button("Import Raw Data…").clicked() {
            self.ask_raw();
        }
        if ui.button("Import from URL…").clicked() {
            self.ask_url();
        }
    }

    /// Messages about what was done or went wrong.
    pub(super) fn notes_ui(&mut self, ui: &mut Ui) {
        if self.notes.is_empty() {
            return;
        }
        egui::Panel::bottom("list-notes")
            .frame(theme::bar(false))
            .show_separator_line(true)
            .show(ui, |ui| {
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
                        let text = egui::RichText::new(&note.text).color(color);
                        ui.add(egui::Label::new(text).wrap());
                    });
                }
                if let Some(i) = close {
                    self.notes.remove(i);
                }
            });
    }

    /// What can be done with the selection, files that need a decision, what the list shows,
    /// and from `edge` on the slider of the large picture.
    pub(super) fn bottom_bar(
        &mut self,
        ui: &mut Ui,
        rect: Rect,
        edge: Option<f32>,
        cx: &mut BrowserContext,
    ) {
        crate::viewer::floating_style(ui);
        let inner = rect.shrink2(vec2(4.0, 4.0));
        let left = match edge {
            Some(edge) => {
                let right = inner.with_min_x(edge + 8.0);
                split::part(ui, right, "slider", |ui| self.slider(ui, cx));
                inner.with_max_x(edge - 8.0)
            }
            None => inner,
        };
        split::part(ui, left, "bottom-bar", |ui| {
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                if rect.width() >= super::albums::ROOM {
                    let on = cx.settings.albums;
                    let hint = "Albums, Sources and Activity";
                    if theme::tool(ui, icons::Side, on, hint).clicked() {
                        cx.settings.albums = !on;
                        cx.requests.push(Request::SaveSettings);
                    }
                }
                self.selection_ui(ui, cx);
                if self.deleting.is_some() {
                    ui.colored_label(theme::WARN, "Deleting");
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    self.undecided(ui);
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        let text = self.info(&cx.library_name);
                        let label = egui::Label::new(
                            egui::RichText::new(&text).size(12.0).color(theme::DIM),
                        );
                        ui.add(label.truncate()).on_hover_text(text);
                    });
                });
            });
        });
    }

    /// What the list shows, as in Horos.
    fn info(&self, library: &str) -> String {
        let album = match self.query.album.and_then(|a| self.overview.album(a)) {
            None => "No album selected".to_owned(),
            Some(a) if a.kind == AlbumKind::Manual => format!("Album selected: {}", a.name),
            Some(a) => format!("Smart Album selected: {}", a.name),
        };
        let mut parts = Vec::new();
        // First, as the end is cut in a narrow window.
        if let Some(total) = self.total {
            let images = self.images.filter(|_| self.counted == self.generation);
            let images = images.map_or_else(String::new, |n| {
                format!(" ({})", words::count(n, "image", "images"))
            });
            parts.push(format!(
                "Result = {}{images}",
                words::studies(total as usize)
            ));
        }
        parts.push(album);
        parts.extend(conditions(&self.active_filter()).into_iter().map(|c| c.1));
        if self.query.only.is_some() {
            parts.push("What another program asked for".into());
        }
        parts.push(format!("Local Database: {library}"));
        parts.join(" / ")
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
        Popup::menu(&button).show(|ui| search::in_reach(ui, |ui| self.actions(ui, cx)));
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
    pub fn actions(&mut self, ui: &mut Ui, cx: &mut BrowserContext) {
        ui.set_min_width(190.0);
        let studies = self.selected();
        if studies.is_empty() {
            ui.label("Nothing selected");
            return;
        }
        self.open_entries(ui, &studies);
        self.marked_entries(ui, cx);
        feature::study_entries(ui, cx.services, &studies);
        search::sub(ui, "Status", |ui| {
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
        let several = egui::Button::new("Merge Selected Studies…");
        let hint = "Shows them as one study. The files stay as they are.";
        let merge = ui.add_enabled(studies.len() > 1, several);
        let merge = merge.on_disabled_hover_text("Select two or more studies");
        if merge.on_hover_text(hint).clicked() {
            self.ask_merge();
        }
        let hint = "For studies with another spelling or ID. The files stay as they are.";
        let same = ui.button("Same Patient under Another Name…");
        if same.on_hover_text(hint).clicked() {
            self.ask_persons();
        }
        if studies.len() == 1 && self.merged().is_some() && ui.button("Merged Studies…").clicked()
        {
            self.show_merged();
        }
        self.query_entry(ui, &studies, cx);
        search::sub(ui, "DICOM files", |ui| {
            let hint = "Without loss. Files that are compressed with loss stay as they are.";
            for (text, how) in [
                ("Compress DICOM files…", viewer_media::Recode::Compress),
                ("Decompress DICOM files…", viewer_media::Recode::Decompress),
            ] {
                if ui.button(text).on_hover_text(hint).clicked() {
                    self.ask_pack(how);
                }
            }
        });
        search::sub(ui, "Add to album", |ui| {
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
        let delete = egui::Button::new(text).shortcut_text(search::key("Del"));
        if ui.add_enabled(self.deleting.is_none(), delete).clicked() {
            self.ask_delete();
        }
        if !self.series_selected.is_empty() {
            // On its own, or the menu is higher than a window.
            ui.separator();
            search::sub(ui, "Selected series", |ui| self.series_actions(ui, cx));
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
        self.album_menu_of_bar(ui);
        let panes = &mut cx.settings.panes;
        let history = ui.checkbox(&mut panes.show_history, "History Drawer");
        let sources = ui.checkbox(&mut cx.settings.albums, "Albums & Sources Drawer");
        if sources.changed() || history.changed() {
            cx.requests.push(Request::SaveSettings);
        }
        ui.separator();
        self.library_entries(ui, cx);
    }

    /// The menu "Albums".
    pub fn album_menu_of_bar(&mut self, ui: &mut Ui) {
        search::sub(ui, "Albums", |ui| {
            let overview = Arc::clone(&self.overview);
            self.new_album_entries(ui);
            if let Some(album) = self.query.album.and_then(|a| overview.album(a)) {
                ui.separator();
                self.album_menu(ui, album);
            }
            ui.separator();
            if ui.button("Create Default Albums").clicked() {
                self.create_default_albums();
            }
            if ui.button("Save Albums…").clicked() {
                self.ask_save_albums();
            }
            if ui.button("Import Albums…").clicked() {
                self.ask_import_albums();
            }
            ui.separator();
            let all = self.query.album.is_none();
            if ui.radio(all, "Database").clicked() {
                self.show_album(None);
            }
            for album in &overview.albums {
                let text = format!("{} ({})", album.name, album.study_count);
                let on = self.query.album == Some(album.id);
                if ui.radio(on, text).clicked() {
                    self.show_album(Some(album.id));
                }
            }
        });
    }

    /// About the library and how the list looks.
    pub fn library_entries(&mut self, ui: &mut Ui, cx: &mut BrowserContext) {
        if ui.button("Databases\u{2026}").clicked() {
            cx.requests.push(Request::Databases(None));
        }
        let keys = search::own_key(&crate::keys::of("settings"));
        let settings = egui::Button::new("Settings\u{2026}").shortcut_text(keys);
        if ui.add(settings).clicked() {
            cx.requests.push(Request::Settings);
        }
        search::sub(ui, "Columns", |ui| {
            columns_menu(ui, &self.columns, &self.fit, cx)
        });
        if ui.button("Save Database List As…").clicked() {
            self.ask_save_list();
        }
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

    /// The studies that were opened last.
    pub fn recent_menu(&mut self, ui: &mut Ui, cx: &mut BrowserContext) {
        ui.set_min_width(260.0);
        let overview = Arc::clone(&self.overview);
        if overview.recent.is_empty() {
            ui.label("No study was opened yet");
        }
        for row in &overview.recent {
            if ui.button(words::study(row)).clicked() {
                self.open(row.id, None, &mut cx.requests);
            }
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

/// With the columns that are shown now.
pub(super) fn columns_menu(ui: &mut Ui, now: &[Shown], fit: &Fit, cx: &mut BrowserContext) {
    let mut shown = now.to_vec();
    let mut changed = false;
    // What is below the columns has its place in a low window too.
    let room = (ui.ctx().content_rect().height() - 220.0).max(120.0);
    egui::ScrollArea::vertical()
        .max_height(room)
        .show(ui, |ui| {
            for column in Column::ALL {
                let mut on = column == Column::Name || shown.iter().any(|s| s.column == column);
                // The name stays, so that every row says whose study it is.
                let free = column != Column::Name;
                let check = egui::Checkbox::new(&mut on, column.info().title);
                if ui.add_enabled(free, check).changed() {
                    if on {
                        let width = fit.width(column);
                        shown.push(Shown { column, width });
                    } else {
                        shown.retain(|s| s.column != column);
                    }
                    changed = true;
                }
            }
        });
    ui.separator();
    if ui.button("As in the beginning").clicked() {
        shown.clear();
        changed = true;
    }
    ui.separator();
    ui.label("Height of the lines");
    ui.horizontal(|ui| {
        for (size, name) in RowSize::ALL.into_iter().zip(RowSize::NAMES) {
            if ui.radio(cx.settings.rows == size, name).clicked() {
                cx.settings.rows = size;
                cx.requests.push(Request::SaveSettings);
            }
        }
    });
    if changed {
        cx.settings.columns = shown;
        cx.requests.push(Request::SaveSettings);
    }
}
