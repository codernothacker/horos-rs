//! "Import from URL": one DICOM file or a zip file of a web server, through a temporary file
//! and the normal import. The address may have an identifier of a patient in it, so it is kept
//! nowhere and stands in no message.

use super::dialog::{Asked, Dialog, choose};
use super::filter::input;
use super::incoming::{Coming, Kind, Progress};
use super::raw::running;
use super::work::Done;
use super::{Browser, words};
use crate::theme;
use eframe::egui::{self, Ui, vec2};
use std::fs::File;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use viewer_fetch::{Address, Error, Fetch, Limits, Login, is_zip, unpack};
use viewer_library::Library;

#[derive(Default)]
pub struct UrlDialog {
    pub address: String,
    pub user: String,
    pub password: String,
    state: State,
    error: Option<String>,
    focused: bool,
}

#[derive(Default, PartialEq)]
enum State {
    #[default]
    Form,
    /// Whether to do it without protection.
    Plain,
    Running,
}

impl UrlDialog {
    pub fn runs(&self) -> bool {
        self.state == State::Running
    }

    pub fn ended(&mut self, error: Option<String>) {
        (self.state, self.error, self.focused) = (State::Form, error, false);
    }

    pub fn ui(&mut self, ui: &mut Ui, list: &mut Browser) -> bool {
        match self.state {
            State::Form => self.form(ui, list),
            State::Plain => self.plain(ui, list),
            State::Running => {
                ui.heading("Import from URL");
                running(ui, list)
            }
        }
    }

    fn form(&mut self, ui: &mut Ui, list: &mut Browser) -> bool {
        ui.heading("Import from URL");
        ui.label("The address of a DICOM file, or of a zip file with DICOM files in it.");
        let width = ui.available_width();
        let label = ui.colored_label(theme::DIM, "Address");
        let field = input(ui, &mut self.address, width, "https://");
        let field = field.labelled_by(label.id);
        if !std::mem::replace(&mut self.focused, true) {
            field.request_focus();
        }
        let enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        ui.horizontal(|ui| {
            let half = (width - 12.0) / 2.0;
            ui.vertical(|ui| {
                ui.set_width(half);
                let label = ui.colored_label(theme::DIM, "User name, if the server asks for one");
                input(ui, &mut self.user, half, "").labelled_by(label.id);
            });
            ui.vertical(|ui| {
                ui.set_width(half);
                let label = ui.colored_label(theme::DIM, "Password");
                let field = egui::TextEdit::singleline(&mut self.password)
                    .password(true)
                    .desired_width(half - 8.0)
                    .align(egui::Align2::LEFT_CENTER)
                    .min_size(vec2(0.0, theme::CONTROL));
                ui.add(field).labelled_by(label.id);
            });
        });
        let address = self.address.parse::<Address>();
        match (&address, &self.error) {
            (Err(e), _) if !self.address.trim().is_empty() => {
                ui.colored_label(theme::WARN, format!("Not possible: {e}."));
            }
            (_, Some(e)) => {
                ui.colored_label(theme::ERROR, format!("Nothing was imported: {e}."));
            }
            _ => {
                let limits = Limits::default();
                ui.colored_label(
                    theme::DIM,
                    format!(
                        "At most {} are fetched, and {} unpacked. Neither the address nor the \
                         password is kept.",
                        words::size(limits.download),
                        words::size(limits.unpacked)
                    ),
                );
            }
        }
        ui.add_space(8.0);
        let ready = address.is_ok() && list.incoming.is_none();
        let asked = choose(ui, "Fetch", ready, false, &mut true);
        match asked {
            Asked::Cancel => return true,
            Asked::Open if !(enter && ready) => return false,
            _ => {}
        }
        match address.is_ok_and(|a| a.is_secure()) {
            true => self.start(list, false),
            false => (self.state, self.focused) = (State::Plain, false),
        }
        false
    }

    fn plain(&mut self, ui: &mut Ui, list: &mut Browser) -> bool {
        ui.heading("Fetch without protection?");
        ui.label(
            "The address begins with http://. Everybody on the way can see the images with the \
             name of the patient, and can change them. Nobody checks that it is the right server.",
        );
        if !self.user.is_empty() || !self.password.is_empty() {
            ui.colored_label(
                theme::WARN,
                "Your user name and password can be seen as well.",
            );
        }
        ui.label("Within the network of a hospital this may be usual. Ask if you do not know.");
        ui.add_space(8.0);
        let yes = "Fetch without protection";
        match choose(ui, yes, true, true, &mut self.focused) {
            Asked::Yes => self.start(list, true),
            Asked::Cancel => self.ended(None),
            Asked::Open => {}
        }
        false
    }

    fn start(&mut self, list: &mut Browser, plain: bool) {
        let Ok(address) = self.address.parse::<Address>() else {
            return;
        };
        if list.incoming.is_some() {
            return;
        }
        let login = (!self.user.is_empty() || !self.password.is_empty()).then(|| Login {
            user: self.user.clone(),
            password: self.password.clone(),
        });
        (self.state, self.error) = (State::Running, None);
        let progress = list.begin_incoming(Kind::Url);
        list.long(move |library| {
            Done::CameIn(
                match fetch(library, &address, login.as_ref(), plain, &progress) {
                    Err(Error::Cancelled) => None,
                    done => Some(done.map_err(|e| e.to_string())),
                },
            )
        });
    }
}

/// Runs on its own thread.
fn fetch(
    library: &Library,
    address: &Address,
    login: Option<&Login>,
    plain: bool,
    progress: &Progress,
) -> viewer_fetch::Result<PathBuf> {
    let limits = Limits::default();
    let free = || library.available_space().map_err(std::io::Error::other);
    let coming = Coming::begin(library).map_err(Error::Io)?;
    let (file, folder) = (coming.path().join("fetched"), coming.path().join("files"));
    let mut out = File::create_new(&file).map_err(Error::Io)?;
    Fetch {
        address,
        login,
        ask: Default::default(),
        plain,
        stays: false,
        limits,
        free: &free,
        cancel: &progress.cancel,
        progress: &|done, all| {
            progress.done.store(done, Ordering::Relaxed);
            progress.all.store(all.unwrap_or(0), Ordering::Relaxed);
        },
    }
    .run(&mut out)?;
    drop(out);
    let mut fetched = File::open(&file).map_err(Error::Io)?;
    if is_zip(&mut fetched).map_err(Error::Io)? {
        progress.all.store(0, Ordering::Relaxed);
        progress.unpacks.store(true, Ordering::Relaxed);
        std::fs::create_dir(&folder).map_err(Error::Io)?;
        unpack(
            fetched,
            &folder,
            &limits,
            &free,
            &progress.cancel,
            &|done| progress.done.store(done, Ordering::Relaxed),
        )?;
        std::fs::remove_file(&file).map_err(Error::Io)?;
    } else {
        // Windows moves no folder in which a file is open.
        drop(fetched);
    }
    coming.finish().map_err(Error::Io)
}

impl Browser {
    pub fn ask_url(&mut self) {
        // The one that goes on is shown, to see it or to stop it.
        let state = match &self.incoming {
            Some(i) if i.kind == Kind::Url => State::Running,
            _ => State::Form,
        };
        self.dialog = Some(Dialog::Url(Box::new(UrlDialog {
            state,
            ..UrlDialog::default()
        })));
    }

    /// For the tests and `--flow`.
    pub fn url_dialog(&mut self) -> Option<&mut UrlDialog> {
        match &mut self.dialog {
            Some(Dialog::Url(d)) => Some(d),
            _ => None,
        }
    }
}
