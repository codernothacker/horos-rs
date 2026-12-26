//! The image on the screen for the clipboard, and the file of an image in its folder.
//!
//! The clipboard gets the picture that "Export Images" would write, so names, texts and ROIs
//! follow the same rules. The folder is shown by the system itself, which gets the path as a
//! path and never as a part of a command.

use crate::pacs::widgets::{button, main_button, title, warn};
use crate::shell;
use crate::tasks::{Message, Tasks};
use crate::theme;
use eframe::egui::{
    self, ColorImage, Frame, Id, Key, Label, Modal, Modifiers, RichText, ViewportId,
};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// A picture for the clipboard, and what the user has to know about it.
#[derive(Clone, Debug, PartialEq)]
pub struct Copied {
    pub image: Arc<ColorImage>,
    pub text: String,
}

type Copier = Box<dyn Fn(&egui::Context, &Copied)>;

/// What belongs to the system. Others in tests, as clipboard and windows are those of the user.
pub struct Handout {
    pub copier: Copier,
    pub shower: fn(&Path) -> Result<(), String>,
    asks: Option<(ViewportId, PathBuf)>,
}

impl Default for Handout {
    fn default() -> Self {
        Self {
            copier: Box::new(|ctx, copied| ctx.copy_image((*copied.image).clone())),
            shower: shell::show_file,
            asks: None,
        }
    }
}

impl Handout {
    /// The folder is shown when the user has read what the files are.
    pub fn ask(&mut self, window: ViewportId, file: PathBuf) {
        self.asks = Some((window, file));
    }

    pub fn asks(&self) -> bool {
        self.asks.is_some()
    }

    pub fn ui(&mut self, ctx: &egui::Context, tasks: &Tasks) {
        let here = |a: &&(ViewportId, PathBuf)| a.0 == ctx.viewport_id();
        let Some((_, file)) = self.asks.as_ref().filter(here) else {
            return;
        };
        let width = 460.0_f32.min(ctx.content_rect().width() - 56.0);
        let modal = Modal::new(Id::unique("show-in-folder"))
            .frame(
                Frame::new()
                    .fill(theme::PANEL)
                    .stroke(egui::Stroke::new(1.0, theme::LINE))
                    .corner_radius(theme::RADIUS)
                    .inner_margin(16),
            )
            .show(ctx, |ui| {
                ui.set_width(width);
                ui.spacing_mut().item_spacing.y = 8.0;
                title(ui, "Show in the Folder");
                warn(
                    ui,
                    "The database needs this file as it is and where it is. You can copy it, but \
                     do not change, rename, move or delete anything in this folder: images would \
                     be missing or wrong here.",
                );
                let path = RichText::new(file.to_string_lossy()).monospace();
                ui.add(Label::new(path).wrap());
                ui.horizontal(|ui| {
                    let show = main_button(ui, "Show the Folder", true).clicked();
                    let cancel = button(ui, "Cancel", true).clicked();
                    (show, cancel)
                })
                .inner
            });
        let key = |key| ctx.input_mut(|i| i.consume_key(Modifiers::NONE, key));
        let (show, cancel) = modal.inner;
        if show || key(Key::Enter) {
            let (file, shower, bus) = (file.clone(), self.shower, tasks.bus.clone());
            self.asks = None;
            // The system can take its time.
            let started = tasks.detached("show-in-folder", move |bus| {
                if let Err(why) = shower(&file) {
                    bus.send(Message::Request(crate::feature::Request::Trouble(why)));
                }
            });
            if let Err(why) = started {
                bus.send(Message::Request(crate::feature::Request::Trouble(why)));
            }
        } else if cancel || key(Key::Escape) {
            self.asks = None;
        }
    }
}

#[cfg(test)]
mod tests;
