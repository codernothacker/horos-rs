//! "Plugins Manager": what is installed, what each one may do, and how to get another one.

use super::{Change, File, Item};
use crate::look::{self, Weight};
use crate::pacs::widgets::{
    Answered, button, hint, main_button, page, page_look, part, question, title, warn,
};
use crate::theme;
use eframe::egui::{Align, Layout, RichText, ScrollArea, Ui};
use std::path::PathBuf;
use viewer_plugin::{Gives, Manifest, Package, WorksOn};

/// Lines do not get longer than can be read.
const WIDTH: f32 = 860.0;

const ABOUT: &str = "Plug-ins add functions to this program. The plug-ins of Horos and OsiriX are \
     bundles for macOS and cannot run on Windows, so this program has a kind of its own: a file \
     with a WebAssembly module, which computes in a sandbox. It has no access to files, network, \
     clock or other programs, and gets only the images that you use it on.";
const NO_DOWNLOAD: &str = "This program never looks for plug-ins and never downloads one. You \
     choose a file that you have got from somebody.";
const NOT_CHECKED: &str = "The makers of this program have not checked this plug-in. The sandbox \
     protects this computer, but nobody can tell from outside whether the results are right. \
     Install it only when you trust its author. The author's name is what the file says, and \
     is not proven.";

/// A file that was read, before the user has agreed.
struct Offered {
    bytes: Vec<u8>,
    package: Package,
    patient: bool,
}

#[derive(Default)]
pub struct Page {
    offered: Option<Box<Offered>>,
    /// The one that is to be removed, before the user has agreed.
    removing: Option<String>,
    pub said: Option<Result<String, String>>,
    /// What to say when the change has been made.
    saying: Option<String>,
    pub wants_file: bool,
    /// One that lies in the library is to be read, and then the user is asked.
    pub wants_look: Option<PathBuf>,
    /// The dialog of the system is open.
    pub choosing: bool,
    pub changes: Vec<Change>,
}

fn works_on(manifest: &Manifest) -> &'static str {
    match manifest.works_on {
        WorksOn::Image => "Gets the image that is shown, and its ROIs",
        WorksOn::Series => "Gets the series that is shown, and its ROIs",
        WorksOn::Study => "Gets all images of the study, and its ROIs",
    }
}

fn gives(manifest: &Manifest) -> String {
    let words = |g: &Gives| match g {
        Gives::Images => "images, which become a new series",
        Gives::Rois => "new ROIs",
        Gives::Table => "a table",
        Gives::Message => "a message",
    };
    let all: Vec<_> = manifest.gives.iter().map(words).collect();
    format!("Gives {}", all.join(", "))
}

fn limits(manifest: &Manifest) -> String {
    let Manifest {
        memory_mb, seconds, ..
    } = manifest;
    format!("At most {memory_mb} MB of memory and {seconds} s for a run")
}

/// What could be taken for one that is installed.
fn mistaken(manifest: &Manifest, items: &[Item]) -> Vec<String> {
    let name = |m: &Manifest| -> String {
        let letters = m.name.chars().filter(|c| c.is_alphanumeric());
        letters.flat_map(char::to_lowercase).collect()
    };
    let mut out = Vec::new();
    for item in items {
        let Ok(old) = item.package.as_ref().map(|p| &p.manifest) else {
            continue;
        };
        let title = &item.entry.title;
        if old.id != manifest.id && name(old) == name(manifest) {
            out.push(format!(
                "{title} by {} has the same name and is another plug-in: this is no new version \
                 of it. Both will be there.",
                old.author
            ));
        }
        if old.id == manifest.id && old.author != manifest.author {
            out.push(format!(
                "{title} says that it is by {}, and this one names another author.",
                old.author
            ));
        }
    }
    out
}

/// Name, version and author, and what it says about itself.
fn about(ui: &mut Ui, manifest: &Manifest) {
    ui.horizontal_wrapped(|ui| {
        title(ui, &manifest.name);
        hint(ui, &format!("Version {}", manifest.version));
        hint(ui, &format!("by {}", manifest.author));
        hint(ui, manifest.kind.name());
    });
    if !manifest.description.is_empty() {
        ui.label(&manifest.description);
    }
}

fn hash_line(ui: &mut Ui, hash: &str) {
    // In two halves, so that it can be compared by eye, and in a narrow window.
    let (a, b) = hash.split_at(hash.len() / 2);
    let text = format!("SHA-256 {a} {b}");
    ui.label(RichText::new(text).size(theme::SMALL).color(theme::DIM));
}

impl Page {
    #[cfg(test)]
    pub fn asks(&self) -> bool {
        self.offered.is_some()
    }

    pub fn file(&mut self, file: Option<File>) {
        self.choosing = false;
        self.said = None;
        match file {
            None => {}
            Some(Err(e)) => (self.said, self.offered) = (Some(Err(e)), None),
            Some(Ok(read)) => {
                let (bytes, package) = *read;
                self.offered = Some(Box::new(Offered {
                    bytes,
                    package,
                    patient: false,
                }));
            }
        }
    }

    pub fn changed(&mut self, result: Result<(), String>) {
        let said = self.saying.take();
        match result {
            Ok(()) => self.said = said.map(Ok).or(self.said.take()),
            Err(e) => self.said = Some(Err(e)),
        }
    }

    pub fn ui(
        &mut self,
        ui: &mut Ui,
        items: &[Item],
        ready: Option<&Result<(), String>>,
        own_window: bool,
    ) {
        page(ui, own_window, |ui| {
            page_look(ui);
            ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    let spare = ((ui.available_width() - WIDTH) / 2.0).max(20.0);
                    let width = (ui.available_width() - 2.0 * spare).max(200.0);
                    ui.horizontal(|ui| {
                        ui.add_space(spare);
                        ui.vertical(|ui| {
                            ui.set_width(width);
                            self.content(ui, items, ready);
                        });
                    });
                });
        });
    }

    fn content(&mut self, ui: &mut Ui, items: &[Item], ready: Option<&Result<(), String>>) {
        ui.add_space(20.0);
        ui.heading("Plugins Manager");
        ui.add_space(6.0);
        ui.label(ABOUT);
        hint(ui, NO_DOWNLOAD);
        ui.add_space(8.0);
        let usable = matches!(ready, Some(Ok(()))) && !self.choosing && self.offered.is_none();
        if self.offered.is_none()
            && main_button(ui, "Install from a file\u{2026}", usable).clicked()
        {
            self.wants_file = true;
        }
        match &self.said {
            Some(Ok(text)) => drop(ui.label(text)),
            Some(Err(text)) => warn(ui, text),
            None => {}
        }
        if self.offered.is_some() {
            self.agree(ui, items);
        }
        ui.add_space(12.0);
        match ready {
            None => hint(ui, "The installed plug-ins are being read\u{2026}"),
            Some(Err(e)) => warn(ui, e),
            Some(Ok(())) if items.is_empty() => {
                hint(ui, "No plug-in is installed.");
            }
            Some(Ok(())) => {}
        }
        for item in items {
            self.one(ui, item);
            ui.add_space(8.0);
        }
        ui.add_space(20.0);
    }

    fn agree(&mut self, ui: &mut Ui, items: &[Item]) {
        let Some(offered) = &mut self.offered else {
            return;
        };
        let manifest = &offered.package.manifest;
        let mut answer = Answered::NotYet;
        ui.add_space(8.0);
        part().show(ui, |ui| {
            ui.set_width(ui.available_width());
            hint(ui, "To be installed");
            about(ui, manifest);
            ui.add_space(6.0);
            hint(ui, works_on(manifest));
            hint(ui, &gives(manifest));
            hint(ui, &limits(manifest));
            hash_line(ui, &offered.package.hash);
            let same = |i: &&Item| {
                let old = i.package.as_ref();
                old.is_ok_and(|p| p.manifest.id == manifest.id)
            };
            if let Some(old) = items.iter().find(same) {
                let text = match old.entry.hash == offered.package.hash {
                    true => "The same file is installed already.".to_owned(),
                    false => format!("It takes the place of {}.", old.entry.title),
                };
                ui.label(text);
            }
            for text in mistaken(manifest, items) {
                warn(ui, &text);
            }
            ui.add_space(6.0);
            if manifest.patient {
                warn(
                    ui,
                    "It asks for the name, ID, birth date and sex of the patient.",
                );
                ui.checkbox(
                    &mut offered.patient,
                    "Allow that. Without it, it runs as well.",
                );
            } else {
                hint(
                    ui,
                    "It does not ask for the name or ID of the patient and never gets them.",
                );
            }
            ui.add_space(6.0);
            warn(ui, NOT_CHECKED);
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if main_button(ui, "Install", true).clicked() {
                    answer = Answered::Yes;
                }
                if button(ui, "Cancel", true).clicked() {
                    answer = Answered::No;
                }
            });
        });
        match answer {
            Answered::Yes => self.install(None),
            Answered::No => self.offered = None,
            Answered::NotYet => {}
        }
    }

    /// `patient` instead of what is chosen on the page.
    pub fn install(&mut self, patient: Option<bool>) {
        if let Some(mut offered) = self.offered.take() {
            offered.patient = patient.unwrap_or(offered.patient);
            let title = offered.package.manifest.title();
            self.saying = Some(format!("{title} is installed. It is in the menu Plugins."));
            let change = Change::Install(offered.bytes, offered.patient);
            self.changes.push(change);
        }
    }

    /// Of a library that comes from another computer.
    fn unknown(&mut self, ui: &mut Ui, item: &Item) {
        let hash = &item.entry.hash;
        ui.push_id(hash, |ui| {
            part().show(ui, |ui| {
                ui.set_width(ui.available_width());
                title(ui, &item.entry.title);
                ui.label(
                    "It was installed on another computer that uses this library. Here it does \
                     nothing until you have agreed to it.",
                );
                hash_line(ui, hash);
                ui.add_space(4.0);
                let free = self.offered.is_none() && !self.choosing;
                if button(ui, "Look at it\u{2026}", free).clicked() {
                    self.wants_look = Some(item.file.clone());
                }
            });
        });
    }

    fn one(&mut self, ui: &mut Ui, item: &Item) {
        if !item.agreed {
            return self.unknown(ui, item);
        }
        let entry = &item.entry;
        ui.push_id(&entry.hash, |ui| {
            part().show(ui, |ui| {
                ui.set_width(ui.available_width());
                match &item.package {
                    Ok(package) => {
                        about(ui, &package.manifest);
                        ui.add_space(4.0);
                        hint(ui, works_on(&package.manifest));
                        hint(ui, &gives(&package.manifest));
                        hint(ui, &limits(&package.manifest));
                        let patient = match (package.manifest.patient, entry.patient) {
                            (false, _) => "Never gets the name or ID of the patient",
                            (true, true) => "Gets name, ID, birth date and sex of the patient",
                            (true, false) => "Asked for the name of the patient, not allowed",
                        };
                        hint(ui, patient);
                    }
                    Err(why) => {
                        title(ui, &entry.title);
                        warn(ui, why);
                    }
                }
                hash_line(ui, &entry.hash);
                hint(ui, "Not checked by the makers of this program");
                if let Some(error) = &entry.error {
                    warn(ui, &format!("The last run: {error}"));
                }
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    let mut on = entry.on;
                    let usable = item.package.is_ok();
                    let words = RichText::new("Switched on");
                    let words = words.font(look::text(look::NOTE, Weight::Medium));
                    ui.add_enabled_ui(usable, |ui| {
                        if ui.checkbox(&mut on, words).changed() {
                            self.changes.push(Change::Switch(entry.hash.clone(), on));
                        }
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let asked = self.removing.as_ref() == Some(&entry.hash);
                        if button(ui, "Remove\u{2026}", !asked).clicked() {
                            self.removing = Some(entry.hash.clone());
                        }
                    });
                });
                if self.removing.as_ref() == Some(&entry.hash) {
                    let text = format!(
                        "Remove {}? Series and ROIs that it has made stay.",
                        entry.title
                    );
                    let answer = question(ui, &text, "Remove");
                    if answer != Answered::NotYet {
                        self.removing = None;
                    }
                    if answer == Answered::Yes {
                        self.saying = Some(format!("{} is removed.", entry.title));
                        self.changes.push(Change::Remove(entry.hash.clone()));
                    }
                }
            });
        });
    }
}
