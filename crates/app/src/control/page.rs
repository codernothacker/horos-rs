//! The tab with the switches, and the question about a link.

use super::{Match, Settings};
use crate::browser::date;
use crate::feature::FeatureContext;
use crate::pacs::widgets::{
    button, count, field, hint, main_button, page, page_look, part, title, warn,
};
use crate::theme;
use eframe::egui::{self, RichText, ScrollArea, Ui};
use std::net::SocketAddr;
use viewer_control::NotDone;
use viewer_control::links::Owner;
use viewer_library::display_name;
use viewer_pacs::Secret;

/// The settings as typed.
#[derive(Clone, PartialEq)]
pub struct Form {
    pub links: bool,
    pub links_of_horos: bool,
    pub calls: bool,
    pub port: String,
}

impl Form {
    fn of(s: &Settings) -> Self {
        Self {
            links: s.links,
            links_of_horos: s.links_of_horos,
            calls: s.calls,
            port: s.port.to_string(),
        }
    }
}

#[derive(Default)]
pub struct Page {
    /// Changed, and not saved yet.
    pub form: Option<Form>,
    pub wrong: Option<String>,
    /// Who gets the links.
    pub owners: Vec<(&'static str, Owner)>,
    /// Where programs can ask, or why they cannot.
    pub runs: Option<Result<SocketAddr, String>>,
    shows_token: bool,
}

/// A new one for the settings.
fn token() -> Result<Secret, String> {
    let token = viewer_control::new_token().ok_or("no token could be made")?;
    Secret::new(&token).ok_or_else(|| "Windows cannot keep the token".into())
}

impl Page {
    pub fn change(&mut self, now: &Settings) -> &mut Form {
        self.form.get_or_insert_with(|| Form::of(now))
    }

    /// `None` when something is wrong.
    pub fn read(&mut self, now: &Settings) -> Option<Settings> {
        let form = self.form.clone().unwrap_or_else(|| Form::of(now));
        let port: Option<u16> = form.port.trim().parse().ok().filter(|p| *p > 0);
        let settings = match port {
            None => Err("A port is a number from 1 to 65535.".to_owned()),
            Some(port) => {
                // Once made it stays, also while nobody may ask.
                let known = now.token.open().is_some_and(|t| !t.is_empty());
                let token = match form.calls && !known {
                    true => token().map_err(|e| format!("Not possible: {e}.")),
                    false => Ok(now.token.clone()),
                };
                token.map(|token| Settings {
                    links: form.links,
                    links_of_horos: form.links_of_horos,
                    calls: form.calls,
                    port,
                    token,
                })
            }
        };
        self.wrong = settings.as_ref().err().cloned();
        settings.ok()
    }

    /// Returns whether to save.
    pub fn ui(&mut self, ui: &mut Ui, cx: &mut FeatureContext) -> bool {
        let mut save = false;
        page(ui, cx.own_window, |ui| {
            page_look(ui);
            ScrollArea::vertical()
                .id_salt("control-page")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    egui::Frame::new().inner_margin(12).show(ui, |ui| {
                        ui.set_max_width(ui.available_width().min(1000.0));
                        let whole = ui.available_width();
                        save = self.content(ui, whole, cx);
                    });
                });
        });
        save
    }

    fn content(&mut self, ui: &mut Ui, whole: f32, cx: &mut FeatureContext) -> bool {
        let stored = Form::of(&cx.settings.control);
        let mut form = self.form.take().unwrap_or_else(|| stored.clone());
        let group = |ui: &mut Ui, content: &mut dyn FnMut(&mut Ui)| {
            part().show(ui, |ui| {
                ui.set_width(whole - 34.0);
                content(ui);
            });
        };
        group(ui, &mut |ui| self.links(ui, &mut form));
        let mut renew = false;
        group(ui, &mut |ui| renew |= self.calls(ui, &mut form, cx));
        hint(
            ui,
            "Neither way can delete, send, export or change anything, or fetch something from \
             another place.",
        );
        let changed = form != stored;
        let (mut save, mut undo) = (false, false);
        ui.horizontal_wrapped(|ui| {
            save = main_button(ui, "Save", changed).clicked();
            undo = button(ui, "Undo", changed).clicked();
        });
        if let Some(wrong) = &self.wrong {
            ui.colored_label(theme::ERROR, wrong);
        }
        if undo {
            self.wrong = None;
            form.clone_from(&stored);
        }
        self.form = (form != stored).then_some(form);
        if renew {
            match token() {
                Ok(token) => {
                    cx.settings.control.token = token;
                    self.wrong = None;
                }
                Err(e) => {
                    self.wrong = Some(format!("Not possible: {e}."));
                    return false;
                }
            }
        }
        save || renew
    }

    fn links(&self, ui: &mut Ui, form: &mut Form) {
        title(ui, "Links");
        let text = "Show studies for links that begin with dicom-viewer://";
        ui.checkbox(&mut form.links, text);
        let text = "Also for links made for Horos and OsiriX (horos://, osirix://)";
        ui.checkbox(&mut form.links_of_horos, text);
        hint(
            ui,
            "For example in a reporting program or on a web page: \
             dicom-viewer://?methodName=DisplayStudy&StudyInstanceUID=1.2.3.4. \
             Any page can have such a link, so you are asked each time before something is shown.",
        );
        hint(
            ui,
            "PatientID and AccessionNumber are possible, too. But other programs that you run, \
             and the history of a browser, can see what is in a link: a StudyInstanceUID tells \
             them nothing about the patient.",
        );
        for (scheme, owner) in &self.owners {
            let on = match *scheme {
                "dicom-viewer" => form.links,
                _ => form.links_of_horos,
            };
            match owner {
                Owner::Other if on => warn(
                    ui,
                    &format!(
                        "{scheme}:// belongs to another program on this computer, and stays with it."
                    ),
                ),
                Owner::Nobody if on && cfg!(windows) => {
                    warn(ui, &format!("Windows did not take {scheme}://."));
                }
                Owner::Ours if !on => {}
                Owner::Ours => hint(ui, &format!("Windows gives {scheme}:// to this program.")),
                _ => {}
            }
        }
    }

    /// Returns whether to make another token.
    fn calls(&mut self, ui: &mut Ui, form: &mut Form, cx: &FeatureContext) -> bool {
        title(ui, "Programs on this computer");
        let text = "Let programs with the token show studies (XML-RPC)";
        ui.checkbox(&mut form.calls, text);
        hint(
            ui,
            "Such as DisplayStudy, DisplaySeries, DisplayStudyListByPatientName and \
             DisplayStudyListByPatientId, as in Horos. Other computers and web pages cannot ask. \
             You are not asked again, but a notice below tells you each time. The token is as \
             good as access: whoever has it can show studies here at any time, and learns \
             which ones there are. Give it only to programs that you trust.",
        );
        field(ui, "Port for programs", &mut form.port, 70.0, "8080");
        match &self.runs {
            None => {}
            Some(Ok(address)) => {
                let text = format!("Waiting for programs at http://{address}/");
                ui.colored_label(theme::ACCENT, text);
            }
            Some(Err(why)) => drop(ui.colored_label(theme::ERROR, format!("Not working: {why}."))),
        }
        if !cx.settings.control.calls {
            return false;
        }
        let token = cx.settings.control.token.open().filter(|t| !t.is_empty());
        let mut renew = false;
        ui.horizontal_wrapped(|ui| {
            let shown = match &token {
                Some(token) if self.shows_token => token.as_str(),
                Some(_) => "\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}",
                None => "",
            };
            ui.label("Token");
            ui.label(RichText::new(shown).monospace());
            let name = if self.shows_token {
                "Hide it"
            } else {
                "Show it"
            };
            if button(ui, name, token.is_some()).clicked() {
                self.shows_token = !self.shows_token;
            }
            if button(ui, "Copy the token", token.is_some()).clicked()
                && let Some(token) = &token
            {
                ui.ctx().copy_text(token.clone());
            }
            renew = button(ui, "Make a new token", true).clicked();
        });
        hint(
            ui,
            "The program sends it as \"Authorization: Bearer \u{2026}\", or as the password of \
             any user name. A new token shuts out everybody who has the old one.",
        );
        renew
    }
}

/// What a link wants. `Some` when the user has answered, with `true` to show it.
pub fn ask(ui: &mut Ui, question: &Result<Match, NotDone>, hide_identity: bool) -> Option<bool> {
    let mut answer = None;
    // A room of its own below everything, so that it covers neither an image nor a button.
    egui::Panel::bottom("link-question")
        .frame(part().corner_radius(0.0).fill(theme::PANEL))
        .show(ui, |ui| {
            page_look(ui);
            answer = question_ui(ui, question, hide_identity);
        });
    answer
}

fn question_ui(
    ui: &mut Ui,
    question: &Result<Match, NotDone>,
    hide_identity: bool,
) -> Option<bool> {
    let mut answer = None;
    let found = match question {
        Ok(found) => found,
        Err(why) => {
            title(ui, "A link asked for a study");
            ui.label(match why {
                NotDone::NotFound => "The library has nothing that fits it.",
                NotDone::SeveralPatients => {
                    "It fits studies of more than one patient, so nothing is shown."
                }
                NotDone::NotNow => "The library could not be searched.",
            });
            return button(ui, "Close", true).clicked().then_some(false);
        }
    };
    title(ui, "Show this patient?");
    hint(
        ui,
        "A link on a web page or in another program asks for it. Go on only when you have \
         clicked on it yourself.",
    );
    if let Some(study) = found.studies.first() {
        if hide_identity {
            ui.label("The identity is hidden");
        } else {
            let name = display_name(&study.patient_name);
            let born = date(&study.patient_birth_date);
            ui.label(RichText::new(name).strong());
            let parts = [study.patient_id.clone(), born];
            let parts: Vec<String> = parts.into_iter().filter(|p| !p.is_empty()).collect();
            ui.colored_label(theme::DIM, parts.join(", born "));
        }
        let text = match found.studies.len() {
            1 => {
                let modalities = study.modalities.join(" ");
                let parts = [
                    date(&study.study_date),
                    modalities,
                    study.description.clone(),
                ];
                let parts: Vec<String> = parts.into_iter().filter(|p| !p.is_empty()).collect();
                parts.join("  ")
            }
            n => count(n, "study", "studies"),
        };
        ui.label(text);
    }
    ui.horizontal(|ui| {
        if main_button(ui, "Show", true).clicked() {
            answer = Some(true);
        }
        if button(ui, "Do not show", true).clicked() {
            answer = Some(false);
        }
    });
    answer
}
