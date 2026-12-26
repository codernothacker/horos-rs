//! The tab: the switch, who may log in, and who has looked at what.

use super::share::{self, Share};
use super::{Answer, Link, News, Purpose};
use crate::browser::date_example;
use crate::feature::FeatureContext;
use crate::pacs::widgets::{
    Answered, Column, button, count, date_field, field, header, hint, main_button, page, page_look,
    part, places, question, row, row_width, time, title, warn,
};
use crate::theme;
use eframe::egui::{
    self, Button, Color32, Layout, OpenUrl, RichText, ScrollArea, Sense, TextEdit, Ui, vec2,
};
use std::cell::Cell;
use std::path::PathBuf;
use viewer_library::AlbumId;
use viewer_web::{
    Account, AccountConfig, AccountId, Announced, WebSettings, WebState, WebTls, own_address,
};

/// The settings as typed.
#[derive(Clone, Debug, PartialEq)]
pub struct Form {
    pub enabled: bool,
    pub port: String,
    pub others: bool,
    pub certificate: String,
    pub key: String,
    pub names: String,
    /// Other viewers on the network can find the library, under this name.
    pub announce: bool,
    pub shown_as: String,
}

impl Form {
    pub fn of(s: &WebSettings) -> Self {
        let shown = |p: Option<&PathBuf>| p.map_or(String::new(), |p| p.to_string_lossy().into());
        Self {
            enabled: s.enabled,
            port: s.port.to_string(),
            others: s.others,
            certificate: shown(s.tls.as_ref().map(|t| &t.certificate)),
            key: shown(s.tls.as_ref().map(|t| &t.key)),
            names: s.names.join(", "),
            announce: s.announce,
            shown_as: s.shown_as.clone(),
        }
    }

    pub fn read(&self) -> Result<WebSettings, String> {
        let port = self.port.trim().parse().ok().filter(|p| *p > 0);
        let (certificate, key) = (self.certificate.trim(), self.key.trim());
        let tls = match (certificate.is_empty(), key.is_empty()) {
            (true, true) => None,
            (false, false) => Some(WebTls {
                certificate: certificate.into(),
                key: key.into(),
            }),
            _ => return Err("A certificate needs both files, itself and its key.".into()),
        };
        if self.others && tls.is_none() {
            return Err("Other computers can only connect with a certificate. \
                        Make one, or choose the files of yours."
                .into());
        }
        let names = self.names.split([',', ' ', ';']).map(str::trim);
        Ok(WebSettings {
            enabled: self.enabled,
            port: port.ok_or("A port is a number from 1 to 65535.")?,
            others: self.others,
            tls,
            names: names.filter(|n| !n.is_empty()).map(str::to_owned).collect(),
            announce: self.announce && self.enabled,
            shown_as: self.shown_as.trim().into(),
        })
    }
}

/// An account as typed. The password is in no other place, and gone with this.
#[derive(Clone, Default)]
pub struct AccountForm {
    pub id: Option<AccountId>,
    pub name: String,
    pub password: String,
    pub again: String,
    /// Only these albums.
    pub some: bool,
    pub albums: Vec<AlbumId>,
    pub files: bool,
    pub upload: bool,
    /// The last day on which it can be used, or nothing.
    pub last_day: String,
}

impl AccountForm {
    pub fn read(&self) -> Result<AccountConfig, String> {
        if self.name.trim().is_empty() {
            return Err("The account needs a name.".into());
        }
        if self.password != self.again {
            return Err("The two passwords are not the same.".into());
        }
        if self.id.is_none() || !self.password.is_empty() {
            let checked = viewer_web::check_password(&self.name, &self.password);
            checked.map_err(|e| format!("Not possible: {e}."))?;
        }
        Ok(AccountConfig {
            name: self.name.trim().into(),
            albums: self.some.then(|| self.albums.clone()),
            files: self.files,
            upload: self.upload,
            until: share::end_of(&self.last_day)?,
        })
    }
}

const LOG: [Column; 5] = [
    Column::new("Time", 124.0, 0.0),
    Column::new("Account", 110.0, 0.6),
    Column::new("What", 200.0, 1.2),
    Column::new("Study", 90.0, 0.0),
    Column::new("From", 120.0, 0.6),
];

#[derive(Default)]
pub struct Page {
    pub news: Option<News>,
    pub form: Option<Form>,
    stored: Option<Form>,
    pub wrong: Option<String>,
    pub(super) saving: bool,
    /// The user has to say yes to this before others can connect.
    pub asks: bool,
    pub account: Option<AccountForm>,
    pub account_wrong: Option<String>,
    removes: Option<AccountId>,
    /// Studies that are to be shared.
    pub share: Option<Share>,
    pub(super) wants: Cell<Option<Purpose>>,
}

impl Page {
    // Commands, used by the widgets, the tests and `--flow`.

    /// Stores the settings, or asks first when they let other computers in. `sure` is the
    /// answer to that.
    pub fn save(&mut self, link: &Link, sure: bool) {
        self.asks = false;
        let Some(form) = &self.form else {
            return;
        };
        let settings = match form.read() {
            Ok(settings) => settings,
            Err(e) => return self.wrong = Some(e),
        };
        self.wrong = None;
        let open = |s: &WebSettings| s.enabled && s.others;
        let was = self.news.as_ref().is_some_and(|n| open(&n.settings));
        if open(&settings) && !was && !sure {
            self.asks = true;
            return;
        }
        self.saving = true;
        link.ask(move |server, post| {
            let saved = server.set_settings(&settings).map_err(|e| e.to_string());
            post.send(Answer::Saved(saved));
        });
    }

    /// Makes a certificate for the names in the form and the address of this computer.
    pub fn make_certificate(&mut self, link: &Link) {
        let Some(form) = &self.form else {
            return;
        };
        let names = form.names.split([',', ' ', ';']).map(str::trim);
        let names: Vec<String> = names.filter(|n| !n.is_empty()).map(str::to_owned).collect();
        self.saving = true;
        link.ask(move |server, post| {
            let mut all = names;
            all.extend(own_address().map(|a| a.to_string()));
            // As people write it, without the prefix of Windows for long paths.
            let folder = server.folder();
            let folder = folder.to_string_lossy();
            let folder = match folder.strip_prefix(r"\\?\") {
                Some(plain) if !plain.starts_with("UNC") => PathBuf::from(plain),
                _ => PathBuf::from(&*folder),
            };
            let made = viewer_web::create_certificate(&folder, &all);
            post.send(Answer::Certificate(made.map_err(|e| e.to_string())));
        });
    }

    pub fn save_account(&mut self, link: &Link) {
        let Some(form) = &self.account else {
            return;
        };
        let config = match form.read() {
            Ok(config) => config,
            Err(e) => return self.account_wrong = Some(e),
        };
        (self.account_wrong, self.saving) = (None, true);
        let (id, password) = (form.id, form.password.clone());
        link.ask(move |server, post| {
            let saved =
                match id {
                    None => server.add_account(&config, &password).map(drop),
                    Some(id) => server.update_account(id, &config).and_then(|()| {
                        match password.is_empty() {
                            true => Ok(()),
                            false => server.set_password(id, &password),
                        }
                    }),
                };
            post.send(Answer::Account(saved.map_err(|e| e.to_string())));
        });
    }

    /// Puts an account into the form.
    pub fn edit(&mut self, account: &Account) {
        self.account_wrong = None;
        self.account = Some(AccountForm {
            id: Some(account.id),
            name: account.name.clone(),
            some: account.albums.is_some(),
            albums: account.albums.clone().unwrap_or_default(),
            files: account.files,
            upload: account.upload,
            last_day: account.until.map(share::last_day).unwrap_or_default(),
            ..AccountForm::default()
        });
    }

    fn remove(&mut self, id: AccountId, link: &Link) {
        (self.removes, self.saving) = (None, true);
        link.ask(move |server, post| {
            let removed = server.remove_account(id).map_err(|e| e.to_string());
            post.send(Answer::Account(removed));
        });
    }

    // Results

    pub fn receive(&mut self, answer: Answer) {
        match answer {
            Answer::News(news) => {
                let new = Form::of(&news.settings);
                // Fields that nobody has touched follow what is stored.
                if self.form == self.stored {
                    self.form = Some(new.clone());
                }
                self.stored = Some(new);
                self.news = Some(*news);
            }
            Answer::Saved(saved) => {
                self.saving = false;
                match saved {
                    Ok(()) => self.stored = self.form.clone(),
                    Err(e) => self.wrong = Some(format!("Not stored: {e}.")),
                }
            }
            Answer::Account(saved) => {
                self.saving = false;
                match saved {
                    Ok(()) => self.account = None,
                    Err(e) => self.account_wrong = Some(format!("Not possible: {e}.")),
                }
            }
            Answer::Shared(shared) => {
                self.saving = false;
                match shared {
                    Ok(()) => self.share = None,
                    Err(e) => self.account_wrong = Some(format!("Not shared: {e}.")),
                }
            }
            Answer::TakenBack(done) => {
                self.saving = false;
                self.account_wrong = done.err().map(|e| format!("Not possible: {e}."));
            }
            Answer::Certificate(made) => {
                self.saving = false;
                match (made, &mut self.form) {
                    (Ok(tls), Some(form)) => {
                        form.certificate = tls.certificate.to_string_lossy().into();
                        form.key = tls.key.to_string_lossy().into();
                        self.wrong = None;
                    }
                    (Err(e), _) => self.wrong = Some(format!("No certificate was made: {e}.")),
                    _ => {}
                }
            }
            Answer::Picked(purpose, Some(path)) => {
                if let Some(form) = &mut self.form {
                    let path = path.to_string_lossy().into();
                    match purpose {
                        Purpose::Certificate => form.certificate = path,
                        Purpose::Key => form.key = path,
                    }
                }
            }
            Answer::Picked(_, None) | Answer::Failed(_) | Answer::Ended | Answer::Stored(_) => {}
        }
    }

    pub fn settled(&self) -> bool {
        let starting = |n: &News| n.state == WebState::Starting;
        !self.saving && self.news.as_ref().is_some_and(|n| !starting(n))
    }

    // Drawing

    pub fn ui(&mut self, ui: &mut Ui, link: &Link, cx: &mut FeatureContext) {
        page(ui, cx.own_window, |ui| {
            page_look(ui);
            let Some(news) = self.news.take() else {
                let text = "The web server is being read";
                return theme::notice(ui, ui.max_rect(), text, "", theme::DIM);
            };
            ScrollArea::vertical()
                .id_salt("web-page")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    egui::Frame::new().inner_margin(12).show(ui, |ui| {
                        ui.set_max_width(ui.available_width().min(1200.0));
                        let whole = ui.available_width();
                        let group = |ui: &mut Ui, content: &mut dyn FnMut(&mut Ui)| {
                            part().show(ui, |ui| {
                                ui.set_width(whole - 34.0);
                                content(ui);
                            });
                        };
                        if self.share.is_some() {
                            group(ui, &mut |ui| self.share(ui, &news, link));
                        }
                        group(ui, &mut |ui| self.server(ui, &news, link));
                        group(ui, &mut |ui| self.accounts(ui, &news, link));
                        group(ui, &mut |ui| log(ui, &news, link));
                    });
                });
            // Nothing new has come while it was drawn, as that is done before.
            self.news = Some(news);
        });
    }

    fn server(&mut self, ui: &mut Ui, news: &News, link: &Link) {
        ui.horizontal_wrapped(|ui| {
            title(ui, "Web Server");
            let (text, color) = state_text(&news.state);
            ui.colored_label(color, text);
        });
        address(ui, news);
        let Some(mut f) = self.form.take() else {
            return;
        };
        let before = f.clone();
        if news.accounts.is_empty() {
            hint(ui, "Nobody can log in yet. Make an account below first.");
        }
        ui.add_enabled_ui(!news.accounts.is_empty() || f.enabled, |ui| {
            let text = "Let browsers show the studies of this library";
            ui.checkbox(&mut f.enabled, text);
        });
        ui.checkbox(&mut f.others, "Also those of other computers");
        if !f.others {
            hint(ui, "Only programs on this computer can connect.");
        }
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(10.0, 6.0);
            field(ui, "Port of the web server", &mut f.port, 70.0, "3333");
            let name = "Names of this computer in the network";
            field(ui, name, &mut f.names, 260.0, "none; its address works");
        });
        if f.others || !f.certificate.is_empty() {
            for (name, text, purpose) in [
                ("Certificate", &mut f.certificate, Purpose::Certificate),
                ("Key of the certificate", &mut f.key, Purpose::Key),
            ] {
                ui.horizontal(|ui| {
                    let wide = (ui.available_width() - 110.0).clamp(160.0, 520.0);
                    field(ui, name, text, wide, "a PEM file");
                    ui.with_layout(Layout::bottom_up(egui::Align::Min), |ui| {
                        let choose = button(ui, "Choose…", true);
                        choose.widget_info(|| {
                            let name = format!("Choose a file: {name}");
                            egui::WidgetInfo::labeled(egui::Role::Button, true, name)
                        });
                        if choose.clicked() {
                            self.wants.set(Some(purpose));
                        }
                    });
                });
            }
            let mut make = false;
            ui.horizontal_wrapped(|ui| {
                make = button(ui, "Make a certificate", !self.saving).clicked();
                hint(ui, "This computer signs it itself, for a year.");
            });
            hint(
                ui,
                "A browser warns about such a certificate the first time. Compare the \
                 fingerprint that it shows with the one here before you go on.",
            );
            if make {
                self.form = Some(f.clone());
                self.make_certificate(link);
            }
        }
        if f.enabled && !f.certificate.is_empty() {
            announcing(ui, &mut f, news);
        }
        let changed = self.stored.as_ref() != Some(&f);
        let mut save = false;
        ui.horizontal_wrapped(|ui| {
            save = main_button(ui, "Save", changed && !self.saving).clicked();
            if button(ui, "Undo", changed).clicked() {
                f = self.stored.clone().unwrap_or_else(|| f.clone());
                (self.wrong, self.asks) = (None, false);
            }
        });
        if f != before {
            // The question was about something else.
            self.asks = false;
        }
        self.form = Some(f);
        if save {
            self.save(link, false);
        }
        if let Some(wrong) = &self.wrong {
            ui.colored_label(theme::ERROR, wrong);
        }
        if self.asks {
            let who = match news.accounts.len() {
                1 => "the account".into(),
                n => format!("one of the {n} accounts"),
            };
            let text = format!(
                "Every computer that can reach this one will be able to open its web server, and \
                 with the password of {who} see the studies. Windows may ask whether to let \
                 this program through its firewall; the program itself changes nothing there. \
                 Do not make the port reachable from the internet.\n\
                 Open this computer to the network?"
            );
            match question(ui, &text, "Let other computers in") {
                Answered::Yes => self.save(link, true),
                Answered::No => self.asks = false,
                Answered::NotYet => {}
            }
        }
    }

    fn accounts(&mut self, ui: &mut Ui, news: &News, link: &Link) {
        title(ui, "Accounts");
        hint(
            ui,
            "They are only for the web server. An account can be kept to the studies of some \
             albums, and to those that you share with it: with \"Share with a Web Account\" in the \
             menu Network.",
        );
        for account in &news.accounts {
            ui.horizontal_wrapped(|ui| {
                let on = self.account.as_ref().and_then(|a| a.id) == Some(account.id);
                let entry = Button::selectable(on, &account.name);
                if ui
                    .add(entry.min_size(vec2(140.0, theme::CONTROL)))
                    .clicked()
                {
                    match on {
                        true => (self.account, self.account_wrong) = (None, None),
                        false => self.edit(account),
                    }
                    self.removes = None;
                }
                let shared = account.shared.len();
                let mut what = match &account.albums {
                    None => "all studies".into(),
                    Some(albums) if albums.is_empty() && shared > 0 => String::new(),
                    Some(albums) if albums.is_empty() => "no studies yet".into(),
                    Some(albums) => count(albums.len(), "album", "albums"),
                };
                if account.albums.is_some() && shared > 0 {
                    let and = if what.is_empty() { "" } else { ", " };
                    let shared = count(shared, "shared study", "shared studies");
                    what = format!("{what}{and}{shared}");
                }
                let mut files = String::new();
                if account.files {
                    files += ", may download";
                }
                if account.upload {
                    files += ", may bring files";
                }
                let last = match account.last_login {
                    Some(t) => format!(", last here {}", time(t)),
                    None => ", never here".into(),
                };
                ui.colored_label(theme::DIM, format!("{what}{files}{last}"));
                if let Some(until) = account.until {
                    let day = share::last_day(until);
                    match account.has_ended(chrono::Utc::now().timestamp()) {
                        true => warn(ui, &format!("Ended after {day}")),
                        false => drop(ui.colored_label(theme::DIM, format!("until {day}"))),
                    }
                }
            });
        }
        if self.account.is_none() {
            if button(ui, "New account", true).clicked() {
                self.account = Some(AccountForm::default());
                self.account_wrong = None;
            }
            if let Some(wrong) = &self.account_wrong {
                ui.colored_label(theme::ERROR, wrong);
            }
            return;
        }
        ui.add_space(6.0);
        self.account_form(ui, news, link);
    }

    fn account_form(&mut self, ui: &mut Ui, news: &News, link: &Link) {
        let Some(mut f) = self.account.take() else {
            return;
        };
        let new = f.id.is_none();
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(10.0, 6.0);
            field(ui, "Name of the account", &mut f.name, 150.0, "");
            let name = if new { "Password" } else { "New password" };
            let example = if new { "" } else { "as it is" };
            secret(ui, name, &mut f.password, example);
            secret(ui, "Password again", &mut f.again, "");
            date_field(ui, "Last day", &mut f.last_day, "no end");
        });
        let text = format!(
            "The password has at least 12 characters, and is stored so that nobody can read it. \
             After its last day, as {}, nobody can log in with the account; it stays in this list.",
            date_example()
        );
        hint(ui, &text);
        ui.horizontal_wrapped(|ui| {
            ui.radio_value(&mut f.some, false, "All studies");
            ui.radio_value(&mut f.some, true, "Only studies in these albums");
        });
        if f.some {
            if f.albums.is_empty() {
                hint(ui, "Without an album it sees only what you share with it.");
            }
            if !news.albums.is_empty() {
                ui.horizontal_wrapped(|ui| {
                    for album in &news.albums {
                        let mut on = f.albums.contains(&album.id);
                        if ui.checkbox(&mut on, &album.name).changed() {
                            f.albums.retain(|a| *a != album.id);
                            if on {
                                f.albums.push(album.id);
                            }
                        }
                    }
                });
            }
        }
        let text = "May take the DICOM files, and not only look at pictures";
        ui.checkbox(&mut f.files, text);
        if f.files {
            hint(
                ui,
                "This also lets other programs in with DICOMweb (QIDO-RS, WADO-RS, WADO-URI).",
            );
        }
        ui.checkbox(&mut f.upload, "May bring DICOM files into this library");
        if f.upload {
            hint(
                ui,
                "They are checked as in every import, and never replace a file that is here. A new study is in no album until you put \
                 it there, also in none with conditions, and nothing is added to studies that \
                 the account does not see.",
            );
        }
        if let Some(id) = f.id {
            self.shared(ui, news, id, link);
        }
        let (mut save, mut close) = (false, false);
        ui.horizontal_wrapped(|ui| {
            let text = if new {
                "Make the account"
            } else {
                "Save account"
            };
            save = main_button(ui, text, !self.saving).clicked();
            close = button(ui, "Cancel", true).clicked();
            if let Some(id) = f.id
                && button(ui, "Remove account", !self.saving).clicked()
            {
                self.removes = Some(id);
            }
        });
        if let Some(wrong) = &self.account_wrong {
            ui.colored_label(theme::ERROR, wrong);
        }
        let name = f.name.clone();
        if close {
            self.account_wrong = None;
        } else {
            self.account = Some(f);
        }
        if save {
            self.save_account(link);
        }
        if let Some(id) = self.removes {
            let text = format!("Remove the account \"{name}\"? Whoever uses it is logged out.");
            match question(ui, &text, "Remove it") {
                Answered::Yes => self.remove(id, link),
                Answered::No => self.removes = None,
                Answered::NotYet => {}
            }
        }
    }
}

/// "Bonjour" of Horos, with our own web server behind it.
fn announcing(ui: &mut Ui, f: &mut Form, news: &News) {
    let text = "Let other viewers on the network find this library";
    ui.checkbox(&mut f.announce, text);
    if !f.announce {
        return;
    }
    let name = "Name that they see";
    field(ui, name, &mut f.shown_as, 260.0, "made up when it is empty");
    hint(
        ui,
        "Everybody on the network can read this name, so take none of a person. Finding the \
         library lets nobody in: that needs an account that may take the DICOM files, and the \
         fingerprint above, which the other side compares once.",
    );
    match news.announced {
        Announced::No => {}
        Announced::Yes if !f.others => hint(ui, "Only programs on this computer are told."),
        Announced::Yes => drop(ui.colored_label(theme::ACCENT, "Others can find it now.")),
        Announced::Failed => warn(
            ui,
            "It cannot be announced here: this is not the network of a house, or another \
             program is in the way. Others can still type the address.",
        ),
    }
}

/// A field for a password.
pub fn secret(ui: &mut Ui, name: &str, text: &mut String, example: &str) {
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 2.0;
        let label = ui.label(RichText::new(name).size(theme::SMALL).color(theme::DIM));
        ui.add(
            TextEdit::singleline(text)
                .id_salt(name)
                .password(true)
                .hint_text(RichText::new(example).color(theme::DIM.gamma_multiply(0.6)))
                .desired_width(150.0)
                .align(egui::Align2::LEFT_CENTER)
                .min_size(vec2(0.0, theme::CONTROL)),
        )
        .labelled_by(label.id);
    });
}

fn state_text(state: &WebState) -> (String, Color32) {
    match state {
        WebState::Off => ("Off".into(), theme::DIM),
        WebState::Starting => ("Starting".into(), theme::DIM),
        WebState::Running { others: true, .. } => {
            ("On, open to other computers".into(), theme::WARN)
        }
        WebState::Running { .. } => ("On, for this computer only".into(), theme::ACCENT),
        WebState::Failed(why) => (format!("Does not work: {why}."), theme::ERROR),
    }
}

/// What to type into a browser.
pub fn addresses(news: &News) -> Vec<String> {
    let WebState::Running {
        address,
        others,
        fingerprint,
    } = &news.state
    else {
        return Vec::new();
    };
    let (port, scheme) = (
        address.port(),
        ["http", "https"][usize::from(fingerprint.is_some())],
    );
    let mut out = vec![format!("{scheme}://127.0.0.1:{port}/")];
    if *others {
        let names = news.settings.names.iter().cloned();
        let own = own_address().map(|a| a.to_string());
        out.extend(names.chain(own).map(|n| format!("{scheme}://{n}:{port}/")));
    }
    out
}

fn address(ui: &mut Ui, news: &News) {
    for address in addresses(news) {
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(&address).monospace());
            if button(ui, "Open in the browser", true).clicked() {
                ui.ctx().open_url(OpenUrl::new_tab(&address));
            }
            if button(ui, "Copy", true).clicked() {
                ui.ctx().copy_text(address.clone());
            }
        });
    }
    if let WebState::Running {
        fingerprint: Some(fingerprint),
        ..
    } = &news.state
    {
        ui.label("Fingerprint of the certificate (SHA-256)");
        ui.label(RichText::new(fingerprint).monospace());
    }
}

fn log(ui: &mut Ui, news: &News, link: &Link) {
    ui.horizontal_wrapped(|ui| {
        title(ui, "Access log");
        let who = match news.sessions {
            0 => "Nobody is logged in.".into(),
            n => format!("{} logged in.", count(n, "browser is", "browsers are")),
        };
        ui.colored_label(theme::DIM, who);
        if news.sessions > 0 && button(ui, "Log all out", true).clicked() {
            link.ask(|server, _| server.log_all_out());
        }
    });
    hint(
        ui,
        "Patients are not named here. The study is its number in this library.",
    );
    if news.access.is_empty() {
        ui.colored_label(theme::DIM, "Nothing has happened yet.");
        return;
    }
    let high = (news.access.len() as f32 * theme::ROW).min(300.0);
    ui.spacing_mut().item_spacing.y = 0.0;
    let left = ui.available_rect_before_wrap().left();
    let places = places(&LOG, left, row_width(ui));
    header(ui, &LOG, &places, None);
    ScrollArea::vertical()
        .id_salt("web-log")
        .max_height(high)
        .auto_shrink([false, false])
        .show_rows(ui, theme::ROW, news.access.len(), |ui, visible| {
            for a in &news.access[visible] {
                let what = match a.count {
                    1 => a.action.text().to_owned(),
                    n => format!("{}, {n} times", a.action.text()),
                };
                let study = a.study.map_or_else(String::new, |s| s.0.to_string());
                let account = a.account.clone();
                let cells = [
                    time(a.time),
                    account.unwrap_or_else(|| "unknown name".into()),
                    what,
                    study,
                    a.from.clone(),
                ];
                let cells = cells.map(|c| (c, theme::TEXT));
                row(ui, &LOG, &places, &cells, false, Sense::hover());
            }
        });
}
