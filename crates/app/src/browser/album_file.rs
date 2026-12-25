//! "Save Albums" and "Import Albums": the files of Horos. What would be added is shown before
//! anything is.

use super::dialog::{Asked, Dialog, choose, close};
use super::work::Done;
use super::{Browser, words};
use crate::theme;
use chrono::{Local, NaiveDate, NaiveTime, Offset, TimeZone};
use eframe::egui::{self, Frame, RichText, Ui};
use std::path::{Path, PathBuf};
use viewer_library::Library;
use viewer_migrate::{
    AlbumComing, AlbumStep, AlbumsSaved, add_albums, compare_albums, read_albums, save_albums,
};

const NAME: &str = "DatabaseAlbums.albums";

/// The moment of a local date and time.
fn utc(date: &str, time: &str) -> Option<i64> {
    let date = NaiveDate::parse_from_str(date, "%Y%m%d").ok()?;
    let time = NaiveTime::parse_from_str(time.get(..6).unwrap_or("000000"), "%H%M%S").ok()?;
    let local = Local.from_local_datetime(&date.and_time(time));
    Some(local.earliest()?.timestamp())
}

/// Between local time and UTC, in summer and in winter.
fn offsets() -> Vec<i64> {
    let year = chrono::Datelike::year(&Local::now());
    let of = |month| {
        let day = NaiveDate::from_ymd_opt(year, month, 1)?;
        let offset = Local.offset_from_utc_date(&day);
        Some(i64::from(offset.fix().local_minus_utc()))
    };
    let mut all: Vec<i64> = [1, 7].into_iter().filter_map(of).collect();
    all.dedup();
    all
}

pub struct AlbumsDialog {
    /// `None` while the file is being read.
    coming: Option<Result<Vec<AlbumComing>, String>>,
    chosen: Vec<bool>,
    focused: bool,
}

impl AlbumsDialog {
    pub fn arrived(&mut self, mut coming: Result<Vec<AlbumComing>, String>) {
        self.focused = false;
        if let Ok(all) = &mut coming {
            // What is added comes first, then what cannot be, and last what stays as it is.
            all.sort_by_key(|a| (!a.changes(), !lines(a).iter().any(|l| l.1)));
            self.chosen = all.iter().map(AlbumComing::changes).collect();
        }
        self.coming = Some(coming);
    }

    pub fn ui(&mut self, ui: &mut Ui, list: &mut Browser) -> bool {
        ui.heading("Import Albums");
        let all = match &self.coming {
            None => {
                ui.colored_label(theme::DIM, "Reading the file");
                ui.add_space(8.0);
                return close(ui, &mut self.focused);
            }
            Some(Err(e)) => {
                ui.colored_label(theme::ERROR, format!("The file cannot be used: {e}"));
                ui.add_space(8.0);
                return close(ui, &mut self.focused);
            }
            Some(Ok(all)) => all,
        };
        let n = all.iter().filter(|a| a.changes()).count();
        ui.label(match (all.len(), n) {
            (0, _) => "There are no albums in the file.".into(),
            (_, 0) => "Everything that can be added is there already.".to_owned(),
            _ => "This would be added. Images are not in such a file, so an album gets only the \
                  studies that are in this library."
                .into(),
        });
        let height = (ui.ctx().content_rect().height() - 260.0).clamp(100.0, 460.0);
        Frame::new()
            .fill(theme::WELL)
            .inner_margin(8)
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("albums-coming")
                    .max_height(height)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        for (album, chosen) in all.iter().zip(&mut self.chosen) {
                            ui.add_enabled_ui(album.changes(), |ui| {
                                ui.checkbox(chosen, RichText::new(&album.name).strong());
                            });
                            ui.indent(&album.name, |ui| {
                                for (text, warn) in lines(album) {
                                    let color = if warn { theme::WARN } else { theme::DIM };
                                    ui.colored_label(color, text);
                                }
                            });
                            ui.add_space(4.0);
                        }
                    });
            });
        ui.add_space(8.0);
        if n == 0 {
            return close(ui, &mut self.focused);
        }
        let wanted = self.chosen.iter().filter(|c| **c).count();
        let yes = format!("Add {}", words::count(wanted as u64, "album", "albums"));
        match choose(ui, &yes, wanted > 0, false, &mut self.focused) {
            Asked::Yes => {
                let chosen = all.iter().zip(&self.chosen).filter(|(_, c)| **c);
                list.add_from_file(chosen.map(|(a, _)| a.clone()).collect());
                true
            }
            Asked::Cancel => true,
            Asked::Open => false,
        }
    }
}

/// What becomes of an album, and whether that is less than the file says.
fn lines(album: &AlbumComing) -> Vec<(String, bool)> {
    let n = album.studies.len();
    let mut out = vec![match (&album.step, album.smart) {
        (AlbumStep::New, true) => ("New smart album".into(), false),
        (AlbumStep::New, false) => (format!("New album with {}", words::studies(n)), false),
        (AlbumStep::Joins(_), _) if n == 0 => ("There already, nothing to add".into(), false),
        (AlbumStep::Joins(_), _) => (
            format!("There already: gets {} more", words::studies(n)),
            false,
        ),
        (AlbumStep::Kept, _) => (
            "There is an album with this name. It stays as it is.".into(),
            false,
        ),
        (AlbumStep::NotReadable(why), _) => (format!("Not added: {why}"), true),
    }];
    if album.missing > 0 {
        let text = format!("{} not in this library", words::studies(album.missing));
        out.push((text, true));
    }
    if album.other_patient > 0 {
        let text = format!(
            "{} here of another patient or of nobody certain, not added",
            words::studies(album.other_patient)
        );
        out.push((text, true));
    }
    out
}

fn saved(saved: AlbumsSaved) -> String {
    let mut text = format!(
        "Saved {} with {}. The file has the names of the patients in it.",
        words::count(saved.albums as u64, "album", "albums"),
        words::studies(saved.studies)
    );
    if saved.not_for_horos > 0 {
        let n = words::count(saved.not_for_horos as u64, "smart album", "smart albums");
        text +=
            &format!(" Horos has no words for the conditions of {n} and shows no studies there.");
    }
    if saved.without_uid > 0 {
        let n = words::studies(saved.without_uid);
        text += &format!(" {n} without a Study Instance UID left out.");
    }
    text
}

impl Browser {
    pub fn ask_save_albums(&mut self) {
        // Made on this thread, as macOS demands, and awaited on another one.
        let dialog = rfd::AsyncFileDialog::new()
            .add_filter("Albums", &["albums"])
            .set_file_name(NAME)
            .save_file();
        self.long(move |library| {
            let path = pollster::block_on(dialog).map(|f| f.path().to_owned());
            Done::AlbumsSaved(path.map(|path| save(library, &path)))
        });
    }

    pub fn ask_import_albums(&mut self) {
        let dialog = rfd::AsyncFileDialog::new()
            .add_filter("Albums", &["albums"])
            .add_filter("All files", &["*"])
            .pick_file();
        self.look_into(move || pollster::block_on(dialog).map(|f| f.path().to_owned()));
    }

    /// Also for the tests and `--flow`.
    pub fn import_albums(&mut self, path: PathBuf) {
        self.look_into(move || Some(path));
    }

    pub fn save_albums(&mut self, path: PathBuf) {
        self.long(move |library| Done::AlbumsSaved(Some(save(library, &path))));
    }

    fn look_into(&mut self, path: impl FnOnce() -> Option<PathBuf> + Send + 'static) {
        self.long(move |library| {
            let read = |path: &Path| {
                let file = read_albums(path, library, offsets())?;
                compare_albums(&file, library)
            };
            let read = path().map(|path| read(&path).map_err(|e| e.to_string()));
            Done::AlbumsRead(read)
        });
    }

    pub(super) fn albums_read(&mut self, coming: Option<Result<Vec<AlbumComing>, String>>) {
        let Some(coming) = coming else {
            return;
        };
        if self.dialog.is_some() {
            self.say(
                "Another question is open. Please import the albums again.",
                true,
            );
            return;
        }
        let mut dialog = AlbumsDialog {
            coming: None,
            chosen: Vec::new(),
            focused: false,
        };
        dialog.arrived(coming);
        self.dialog = Some(Dialog::Albums(dialog));
    }

    fn add_from_file(&mut self, albums: Vec<AlbumComing>) {
        self.change(move |library| {
            let failed = add_albums(library, &albums).err();
            Done::Changed(failed.map(|e| format!("Not all albums were added: {e}")))
        });
    }

    pub(super) fn albums_saved(&mut self, done: Option<Result<String, String>>) {
        match done {
            None => {}
            Some(Ok(text)) => self.say(text, false),
            Some(Err(e)) => self.say(format!("The albums were not saved: {e}"), true),
        }
    }
}

fn save(library: &Library, path: &Path) -> Result<String, String> {
    save_albums(library, path, &utc)
        .map(saved)
        .map_err(|e| e.to_string())
}
