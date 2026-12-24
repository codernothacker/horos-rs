//! What is shown instead of the study list when the database of the library is damaged or
//! older than its files. Nothing is changed until the user has decided.

use crate::browser;
use crate::tasks::{Message, Tasks};
use crate::theme;
use eframe::egui::{Button, RichText, ScrollArea, Ui, vec2};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use viewer_library::{Library, Loss, Rebuilt, Upgraded};

/// The former library is let go of first, which may take a moment.
const WAIT: Duration = Duration::from_secs(10);

pub enum Choice {
    Look(Library),
    Again,
}

pub struct Lost {
    /// Until it is made again.
    library: Option<Library>,
    text: String,
    rest: String,
    /// Files done, and all.
    progress: Arc<[AtomicU64; 2]>,
    failed: Option<String>,
}

const WHY: &str = "This happens when the file library.sqlite-wal was removed, damaged or not \
    copied along with the library. If you have that file or a backup of your own, close the \
    viewer, put it back, and start again: then nothing is lost.";

/// What making the database again brings back, and what not.
fn rest(loss: &Loss) -> String {
    let from = match loss.backup.map(browser::time) {
        Some(time) => format!(
            "The viewer can also make the database again. It has a copy of its own from {time}: \
             comments, states, albums, key images and attachments come back as they were then, \
             and all images from the files in the library folder, also newer ones. Lost is only \
             what was written or marked after {time}, and which images were left in their own \
             folders since then."
        ),
        None => "The viewer can also make the database again from the files in the library \
                 folder. All images in it come back. Lost are comments, states, albums and key \
                 images from after the last state that can still be read, and the list of images \
                 that were left in their own folders. There is no copy of the database that is \
                 newer."
            .into(),
    };
    format!(
        "{WHY}\n\n{from}\n\nNo image is changed or deleted, and the old database is kept in the \
         folder \"replaced\"."
    )
}

impl Lost {
    /// Of a library that has a loss.
    pub fn new(library: Library) -> Self {
        Self {
            text: library
                .loss()
                .map(|l: Loss| l.to_string())
                .unwrap_or_default(),
            rest: library.loss().as_ref().map(rest).unwrap_or_default(),
            library: Some(library),
            progress: Arc::default(),
            failed: None,
        }
    }

    /// `None` while something is done about it.
    pub fn error(&self) -> Option<&str> {
        self.library.as_ref().map(|_| self.text.as_str())
    }

    pub fn ui(&mut self, ui: &mut Ui, folder: &Path, tasks: &Tasks) -> Option<Choice> {
        if self.library.is_none() {
            let [done, all] = &*self.progress;
            let (done, all) = (done.load(Ordering::Relaxed), all.load(Ordering::Relaxed));
            let detail = match all {
                0 => "Reading the folder of the library".into(),
                _ => format!("{done} of {all} files"),
            };
            let title = "Making the database again";
            theme::notice(ui, ui.max_rect(), title, &detail, theme::DIM);
            ui.ctx().request_repaint_after(Duration::from_millis(100));
            return None;
        }
        let mut choice = None;
        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            let width = (ui.available_width() - 32.0).clamp(80.0, 560.0);
            let side = ((ui.available_width() - width) / 2.0).max(0.0);
            ui.add_space(48.0);
            ui.horizontal(|ui| {
                ui.add_space(side);
                ui.vertical(|ui| {
                    ui.set_max_width(width);
                    let title = "The library is not complete";
                    ui.label(RichText::new(title).size(17.0).color(theme::ERROR));
                    ui.add_space(8.0);
                    ui.label(&self.text);
                    ui.add_space(8.0);
                    ui.label(RichText::new(&self.rest).color(theme::DIM));
                    if let Some(failed) = &self.failed {
                        ui.add_space(8.0);
                        ui.colored_label(theme::ERROR, failed);
                    }
                    ui.add_space(16.0);
                    ui.horizontal_wrapped(|ui| {
                        let button = |text: &'static str| {
                            Button::new(text).min_size(vec2(0.0, theme::CONTROL))
                        };
                        if ui.add(button("Make the database again")).clicked() {
                            self.rebuild(folder, tasks);
                        }
                        if ui.add(button("Look at it, changing nothing")).clicked() {
                            choice = self.library.take().map(Choice::Look);
                        }
                        if ui.add(button("Try again")).clicked() {
                            choice = Some(Choice::Again);
                        }
                    });
                });
            });
        });
        choice
    }

    fn rebuild(&mut self, folder: &Path, tasks: &Tasks) {
        let library = self.library.take();
        let (folder, progress) = (folder.to_owned(), Arc::clone(&self.progress));
        let started = tasks.detached("library-rebuild", move |bus| {
            drop(library);
            let result = Library::rebuild(&folder, WAIT, |done, all| {
                progress[0].store(done, Ordering::Relaxed);
                progress[1].store(all, Ordering::Relaxed);
            });
            bus.send(Message::Rebuilt(result.map_err(|e| e.to_string())));
        });
        self.failed = started.err();
    }
}

/// Says why the database of an older version was not copied, and asks. `true` is to upgrade it
/// all the same, `false` to try again.
pub fn no_copy(ui: &mut Ui, why: &str) -> Option<bool> {
    let mut choice = None;
    ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
        let width = (ui.available_width() - 32.0).clamp(80.0, 560.0);
        let side = ((ui.available_width() - width) / 2.0).max(0.0);
        ui.add_space(48.0);
        ui.horizontal(|ui| {
            ui.add_space(side);
            ui.vertical(|ui| {
                ui.set_max_width(width);
                let title = "The library was not upgraded";
                ui.label(RichText::new(title).size(17.0).color(theme::WARN));
                ui.add_space(8.0);
                ui.label(format!("Reason: {why}."));
                ui.add_space(8.0);
                let text = "Nothing was changed. This version of the viewer needs another form of \
                    the database, and older versions cannot open it any more after that. The copy \
                    is the way back. Make room on the disk and try again, or go on without a \
                    copy.";
                ui.label(RichText::new(text).color(theme::DIM));
                ui.add_space(16.0);
                ui.horizontal_wrapped(|ui| {
                    for (text, answer) in [("Try again", false), ("Upgrade without a copy", true)] {
                        let button = Button::new(text).min_size(vec2(0.0, theme::CONTROL));
                        if ui.add(button).clicked() {
                            choice = Some(answer);
                        }
                    }
                });
            });
        });
    });
    choice
}

/// For the line at the bottom.
pub fn upgraded(done: &Upgraded) -> String {
    let start =
        "The library was upgraded, and older versions of the viewer cannot open it any more.";
    match &done.copy {
        Some(copy) => format!(
            "{start} Its database as it was before is kept until the next upgrade: {}",
            copy.display()
        ),
        None => format!("{start} There is no copy of its database from before."),
    }
}

/// For the line at the bottom.
pub fn outcome(done: &Rebuilt) -> String {
    let from = match done.backup.map(browser::time) {
        Some(time) => format!(" from the copy of {time}"),
        None => String::new(),
    };
    let mut text = format!(
        "The database was made again{from}. Images that came back from their files: {}",
        done.images
    );
    let mut add = |n: u32, what: &str| {
        if n > 0 {
            text += &format!(", {what}: {n}");
        }
    };
    add(done.conflicts, "conflicts");
    add(done.missing, "listed without a file and dropped");
    add(done.unreadable, "files that cannot be read");
    add(done.spare, "files that are there twice");
    let attached = "attached files whose study is not known any more";
    add(done.attachments, attached);
    text + "."
}
