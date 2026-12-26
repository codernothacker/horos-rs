//! The tab with the nodes, what others see of this viewer, and the routing rules.

use super::auto::node_choice;
use super::files::Purpose;
use super::form::{ListenerForm, NodeForm, OPEN_LOGIN, Reach, listener_text, must_ask};
use super::rules::Rules;
use super::shared::{Check, fingerprint};
use super::widgets::{
    Answered, button, field, hint, main_button, named, page, question, title, warn,
};
use super::{Answer, Common};
use crate::feature::{FeatureContext, Request};
use crate::theme;
use crate::web::secret;
use eframe::egui::{self, Align, ComboBox, Frame, Layout, RichText, ScrollArea, Ui, vec2};
use std::path::Path;
use viewer_pacs::{ListenerState, Node, NodeId, Reason, RetrieveMethod, Settings};

pub enum Step {
    /// The node is stored under this number, or could not be.
    Saved(Result<NodeId, String>),
    Removed(Result<(), String>),
    /// Of the test with this number.
    Tested(u32, Result<(), Reason>),
    Listener(Result<(), String>),
    /// What the web service of the node shows.
    Certificate(u32, Result<[u8; 32], String>),
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Test {
    #[default]
    Not,
    Running,
    Done(Result<(), Reason>),
}

pub struct Nodes {
    /// The node in the fields.
    pub form: NodeForm,
    stored: NodeForm,
    wrong: Option<String>,
    saving: bool,
    pub test: Test,
    tests: u32,
    pub removes: bool,
    /// The certificate of its web service.
    pub check: Check,
    /// The listener in the fields. None until the settings are known.
    pub listener: Option<ListenerForm>,
    listener_stored: Option<ListenerForm>,
    listener_wrong: Option<String>,
    listener_saving: bool,
    /// The user has to agree to this text before others can reach the listener.
    pub asks: Option<String>,
    /// The question is new, and may be below what is on screen.
    show_question: bool,
    pub rules: Rules,
}

impl Default for Nodes {
    fn default() -> Self {
        Self {
            form: NodeForm::empty(),
            stored: NodeForm::empty(),
            wrong: None,
            saving: false,
            test: Test::Not,
            tests: 0,
            removes: false,
            check: Check::default(),
            listener: None,
            listener_stored: None,
            listener_wrong: None,
            listener_saving: false,
            asks: None,
            show_question: false,
            rules: Rules::default(),
        }
    }
}

/// What can be done when a connection test has failed. Reasons may be added later.
pub fn advice(why: Reason) -> &'static str {
    match why {
        Reason::CannotConnect | Reason::TimedOut => {
            "Check the address and port, and whether a firewall is between."
        }
        Reason::CallingAeRefused => {
            "The node has to know the AE title of this viewer, which is further down."
        }
        Reason::CalledAeRefused => "Check the AE title of the node.",
        Reason::CertificateRefused => {
            "Check the file with trusted certificates and the name in the certificate."
        }
        Reason::TlsFiles => {
            "Check the certificate files. They must be PEM files, and the key without a password."
        }
        Reason::TlsRefused => "The node may demand a certificate of this viewer that it trusts.",
        Reason::TlsFailed | Reason::ConnectionLost | Reason::Protocol => {
            "Check whether the node expects an encrypted connection on this port."
        }
        Reason::Login => "Check the user name and the password, and what the account may do.",
        Reason::NotWeb => {
            "Check the web address. It ends where the word studies would follow, or for WADO-URI with the service itself."
        }
        Reason::NotProtected | Reason::OpenLogin => "Ask for its address with https://.",
        Reason::OtherServer => "Ask for the address of the service itself, and type that one here.",
        _ => "",
    }
}

/// Address, account and certificate of the web service that studies are retrieved from.
fn web_service(ui: &mut Ui, f: &mut NodeForm, check: &mut Check, common: &Common) {
    let rs = f.retrieve == RetrieveMethod::WadoRs;
    let w = &mut f.web;
    let before = w.address.clone();
    let example = match rs {
        true => "https://192.0.2.10/dicom-web",
        false => "https://192.0.2.10/wado",
    };
    field(ui, "Web address", &mut w.address, 420.0, example);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(10.0, 6.0);
        field(ui, "User name", &mut w.user, 150.0, "none");
        let example = if w.has_password() { "as it is" } else { "none" };
        secret(ui, "Password", &mut w.password, example);
    });
    if rs {
        ui.checkbox(&mut w.query, "Search over the web too (QIDO-RS)");
    } else {
        hint(
            ui,
            "WADO-URI gives one image at a time. Which ones there are is asked with a DICOM query.",
        );
    }
    if w.address != before {
        // Both were about another address.
        w.certificate = None;
        w.plain = false;
        check.forget();
    }
    if w.is_open() {
        let text = "Allow this connection, although it is not encrypted";
        ui.checkbox(&mut w.plain, text);
        hint(
            ui,
            "Names and images can be read by others on the way to this node.",
        );
        if w.has_open_login() {
            warn(ui, OPEN_LOGIN);
        }
        return;
    }
    match &w.certificate {
        Some(print) => {
            ui.label("Only the certificate with this fingerprint is trusted (SHA-256)");
            ui.label(RichText::new(fingerprint(print)).monospace());
        }
        None => hint(ui, "Certificates that this computer trusts are accepted."),
    }
    ui.horizontal_wrapped(|ui| {
        let ready = !check.asks && !w.address.trim().is_empty();
        if button(ui, "Look at its certificate…", ready).clicked() {
            check.start(&w.address, common.post.clone(), |number, seen| {
                Answer::Page(Step::Certificate(number, seen))
            });
        }
        if w.certificate.is_some() && button(ui, "Do not pin it", true).clicked() {
            w.certificate = None;
        }
    });
    check.ui(ui, w.certificate.as_ref());
    if let Some(print) = check.agreed() {
        w.certificate = Some(print);
        check.forget();
    }
}

impl Nodes {
    // Commands, used by the widgets, the tests and `--flow`.

    pub fn edit(&mut self, node: Option<&Node>) {
        self.form = node.map_or_else(NodeForm::empty, |n| NodeForm::of(n.id, &n.config));
        self.stored = self.form.clone();
        self.wrong = None;
        self.removes = false;
        self.check.forget();
        self.forget_test();
    }

    fn forget_test(&mut self) {
        // The answer of one that runs is for nobody then.
        self.tests += 1;
        self.test = Test::Not;
    }

    pub fn save(&mut self, common: &Common) {
        let config = match self.form.read() {
            Ok(config) => config,
            Err(e) => {
                self.wrong = Some(e);
                return;
            }
        };
        (self.wrong, self.saving) = (None, true);
        let id = self.form.id;
        common.link.ask(move |service, post| {
            let saved = match id {
                Some(id) => service.update_node(id, &config).map(|()| id),
                None => service.add_node(&config),
            };
            let step = Step::Saved(saved.map_err(|e| e.to_string()));
            post.send(Answer::Nodes(service.nodes().unwrap_or_default()));
            post.send(Answer::Page(step));
        });
    }

    /// Tests what is in the fields, stored or not.
    pub fn try_connection(&mut self, common: &Common) {
        let config = match self.form.read() {
            Ok(config) => config,
            Err(e) => {
                self.wrong = Some(e);
                return;
            }
        };
        self.wrong = None;
        self.tests += 1;
        self.test = Test::Running;
        let number = self.tests;
        common.link.ask(move |service, post| {
            let send = move |post: &crate::tasks::Post<Answer>, result| {
                post.send(Answer::Page(Step::Tested(number, result)));
            };
            let answer = match service.test_node(&config) {
                Ok(answer) => answer,
                Err(_) => return send(post, Err(Reason::InvalidSettings)),
            };
            let later = post.clone();
            let wait = move || {
                send(&later, answer.recv().unwrap_or(Err(Reason::Cancelled)));
            };
            if super::service::spawn("pacs-test", wait).is_err() {
                send(post, Err(Reason::Internal));
            }
        });
    }

    pub fn remove(&mut self, common: &Common) {
        self.removes = false;
        let Some(node) = self.form.id else {
            return;
        };
        self.saving = true;
        common.link.ask(move |service, post| {
            let removed = service.remove_node(node).map_err(|e| e.to_string());
            post.send(Answer::Nodes(service.nodes().unwrap_or_default()));
            post.send(Answer::Page(Step::Removed(removed)));
        });
    }

    /// Stores the listener, or asks first when others could reach it then. `sure` is the
    /// answer to that.
    pub fn save_listener(&mut self, common: &Common, sure: bool) {
        self.asks = None;
        let Some(form) = &self.listener else {
            return;
        };
        let listener = match form.read() {
            Ok(listener) => listener,
            Err(e) => {
                self.listener_wrong = Some(e);
                return;
            }
        };
        self.listener_wrong = None;
        if must_ask(&common.settings.listener, &listener) && !sure {
            self.asks = Some(listener_text(&listener));
            self.show_question = true;
            return;
        }
        let settings = Settings {
            ae_title: form.ae_title.trim().into(),
            listener,
            ..common.settings.clone()
        };
        self.listener_saving = true;
        common.link.ask(move |service, post| {
            let stored = service.set_settings(&settings).map_err(|e| e.to_string());
            post.send(Answer::Settings(Box::new(service.settings())));
            post.send(Answer::Page(Step::Listener(stored)));
        });
    }

    // Results

    /// Fields that nobody has touched follow what is stored.
    pub fn settings_arrived(&mut self, settings: &Settings) {
        let new = ListenerForm::of(&settings.ae_title, &settings.listener);
        if self.listener == self.listener_stored {
            self.listener = Some(new.clone());
        }
        self.listener_stored = Some(new);
    }

    pub fn receive(&mut self, step: Step, common: &Common) {
        match step {
            Step::Saved(saved) => {
                self.saving = false;
                match saved {
                    Ok(id) => {
                        self.form.id = Some(id);
                        if let Some(node) = common.nodes.iter().find(|n| n.id == id) {
                            let test = self.test;
                            self.edit(Some(node));
                            if matches!(test, Test::Done(_)) {
                                self.test = test;
                            }
                        }
                    }
                    Err(e) => self.wrong = Some(e),
                }
            }
            Step::Removed(removed) => {
                self.saving = false;
                match removed {
                    Ok(()) => self.edit(None),
                    Err(e) => self.wrong = Some(e),
                }
            }
            Step::Certificate(number, seen) => self.check.receive(number, seen),
            Step::Tested(number, result) => {
                if number == self.tests {
                    self.test = Test::Done(result);
                }
            }
            Step::Listener(stored) => {
                self.listener_saving = false;
                match stored {
                    Ok(()) => self.listener = self.listener_stored.clone(),
                    Err(e) => self.listener_wrong = Some(e),
                }
            }
        }
    }

    pub fn picked(&mut self, purpose: Purpose, path: &Path) {
        let path = path.to_string_lossy().into_owned();
        let (form, listener) = (&mut self.form, self.listener.as_mut());
        match (purpose, listener) {
            (Purpose::NodeRoots, _) => form.roots = path,
            (Purpose::NodeCertificate, _) => form.certificate = path,
            (Purpose::NodeKey, _) => form.key = path,
            (Purpose::ListenerCertificate, Some(l)) => l.certificate = path,
            (Purpose::ListenerKey, Some(l)) => l.key = path,
            (Purpose::ListenerRoots, Some(l)) => l.client_roots = path,
            _ => {}
        }
    }

    pub fn settled(&self) -> bool {
        !self.saving
            && !self.check.asks
            && !self.listener_saving
            && self.test != Test::Running
            && self.listener.is_some()
    }

    pub fn wrong(&self) -> Option<&str> {
        self.wrong.as_deref().or(self.listener_wrong.as_deref())
    }

    // Drawing

    pub fn ui(&mut self, ui: &mut Ui, common: &Common, cx: &mut FeatureContext) {
        egui::Panel::left("nodes")
            .frame(theme::well().inner_margin(8))
            .exact_size(220.0)
            .resizable(false)
            .show(ui, |ui| self.list(ui, common));
        page(ui, cx.own_window, |ui| {
            ScrollArea::vertical()
                .id_salt("node-page")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    Frame::new().inner_margin(14).show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 7.0;
                        self.node(ui, common, cx);
                        ui.add_space(8.0);
                        ui.separator();
                        on_demand(ui, common, cx);
                        ui.add_space(8.0);
                        ui.separator();
                        self.listener_ui(ui, common, cx);
                        ui.add_space(8.0);
                        ui.separator();
                        self.rules.ui(ui, common);
                    });
                });
        });
    }

    fn list(&mut self, ui: &mut Ui, common: &Common) {
        ui.horizontal(|ui| {
            title(ui, "Nodes");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if button(ui, "New", true).clicked() {
                    self.edit(None);
                }
            });
        });
        if common.nodes.is_empty() {
            hint(
                ui,
                "A node is another DICOM system, such as an archive or a scanner.",
            );
        }
        ScrollArea::vertical().id_salt("node-list").show(ui, |ui| {
            for node in &common.nodes {
                let chosen = self.form.id == Some(node.id);
                let name = node.config.name.as_str();
                let size = vec2(ui.available_width(), theme::CONTROL);
                let button = egui::Button::selectable(chosen, name)
                    .truncate()
                    .min_size(size);
                if ui.add(button).clicked() {
                    self.edit(Some(node));
                }
                if super::form::is_plain(&node.config) {
                    ui.horizontal(|ui| {
                        ui.add_space(6.0);
                        theme::chip(ui, "not encrypted", theme::WARN);
                    });
                }
            }
        });
    }

    fn node(&mut self, ui: &mut Ui, common: &Common, cx: &FeatureContext) {
        let before = self.form.clone();
        title(
            ui,
            match self.form.id {
                Some(_) => "Node",
                None => "New node",
            },
        );
        let f = &mut self.form;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(10.0, 6.0);
            field(ui, "Name", &mut f.name, 150.0, "Archive");
            if !f.is_web_only() {
                field(ui, "Host or IP address", &mut f.host, 180.0, "192.0.2.10");
                field(ui, "Port", &mut f.port, 60.0, "104");
                field(ui, "AE title", &mut f.ae_title, 130.0, "ARCHIVE");
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.checkbox(&mut f.for_query, "Search and retrieve");
            ui.checkbox(&mut f.for_send, "Send to it");
        });
        if f.for_query {
            ui.horizontal_wrapped(|ui| {
                ui.label("Retrieve with");
                ui.radio_value(&mut f.retrieve, RetrieveMethod::Get, "C-GET");
                ui.radio_value(&mut f.retrieve, RetrieveMethod::Move, "C-MOVE");
                ui.radio_value(
                    &mut f.retrieve,
                    RetrieveMethod::WadoRs,
                    "WADO-RS (DICOMweb)",
                );
                ui.radio_value(&mut f.retrieve, RetrieveMethod::WadoUri, "WADO-URI");
            });
            match f.retrieve {
                RetrieveMethod::Get => hint(
                    ui,
                    "The images come over the connection that this viewer opens. Nothing has to be set up at the node, but not every node can do this.",
                ),
                RetrieveMethod::Move => {
                    let text = format!(
                        "The node opens a connection of its own to this viewer. It has to know the address, port {} and AE title {} of this viewer, and the listener has to be on.",
                        common.settings.listener.port, common.settings.ae_title
                    );
                    hint(ui, &text);
                    if !matches!(common.listener, ListenerState::Running { .. }) {
                        warn(ui, "The listener is not running, so nothing can arrive.");
                    }
                }
                RetrieveMethod::WadoRs | RetrieveMethod::WadoUri => {
                    web_service(ui, f, &mut self.check, common);
                }
            }
        }
        if f.is_web_only() {
            self.node_buttons(ui, common, &before);
            return;
        }
        ui.checkbox(&mut f.encrypted, "Encrypted connection (TLS)");
        if f.encrypted {
            for (name, text, purpose, example) in [
                (
                    "Trusted certificates",
                    &mut f.roots,
                    Purpose::NodeRoots,
                    "those of the operating system",
                ),
                (
                    "Certificate of this viewer",
                    &mut f.certificate,
                    Purpose::NodeCertificate,
                    "none; only needed when the node asks for one",
                ),
                (
                    "Key of that certificate",
                    &mut f.key,
                    Purpose::NodeKey,
                    "a file without a password",
                ),
            ] {
                file(ui, name, text, purpose, example, common, cx);
            }
            let name = "Name in the certificate of the node, if it is not the host";
            field(ui, name, &mut f.server_name, 320.0, "");
            hint(
                ui,
                "PEM files. Only their paths are stored. The certificate of the node is always checked.",
            );
        } else {
            theme::chip(ui, "not encrypted", theme::WARN);
            hint(
                ui,
                "Names and images can be read and changed by others on the way to this node.",
            );
        }
        self.node_buttons(ui, common, &before);
    }

    fn node_buttons(&mut self, ui: &mut Ui, common: &Common, before: &NodeForm) {
        if self.form != *before {
            // It was about another node.
            self.forget_test();
        }
        ui.horizontal_wrapped(|ui| {
            let changed = self.form != self.stored;
            if main_button(ui, "Save node", changed && !self.saving).clicked() {
                self.save(common);
            }
            if button(ui, "Test connection", self.test != Test::Running).clicked() {
                self.try_connection(common);
            }
            let stored = self.form.id.is_some();
            if stored && button(ui, "Remove node", !self.saving).clicked() {
                self.removes = true;
            }
            match self.test {
                Test::Not => {}
                Test::Running => drop(ui.colored_label(theme::DIM, "Testing the connection")),
                Test::Done(Ok(())) => {
                    ui.colored_label(theme::ACCENT, "The node answers.");
                }
                Test::Done(Err(why)) => {
                    let text = format!("The test failed: {why}. {}", advice(why));
                    ui.colored_label(theme::ERROR, text);
                }
            }
        });
        if let Some(wrong) = &self.wrong {
            ui.colored_label(theme::ERROR, wrong);
        }
        if self.removes {
            let text = format!(
                "Remove {}? Its routing rules and send jobs are removed as well, and files that wait are not sent.",
                self.stored.name
            );
            match question(ui, &text, "Remove it") {
                Answered::Yes => self.remove(common),
                Answered::No => self.removes = false,
                Answered::NotYet => {}
            }
        }
    }

    fn listener_ui(&mut self, ui: &mut Ui, common: &Common, cx: &FeatureContext) {
        title(ui, "This viewer");
        let Some(mut f) = self.listener.take() else {
            hint(ui, "The settings are being read.");
            return;
        };
        let before = f.clone();
        field(
            ui,
            "AE title of this viewer",
            &mut f.ae_title,
            150.0,
            "VIEWER",
        );
        hint(ui, "The name under which other systems know this viewer.");
        ui.checkbox(
            &mut f.enabled,
            "Receive images from other systems (listener)",
        );
        ui.checkbox(
            &mut f.answers,
            "Let the nodes in the list search here and fetch images",
        );
        if f.answers {
            hint(
                ui,
                "A node is known by its AE title and its address. When it asks to send images \
                 to another place, they only go to nodes with “Send to it”.",
            );
        }
        ui.add_enabled_ui(f.enabled || f.answers, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(10.0, 6.0);
                named(ui, "Can be reached from", |ui| {
                    let name = |r| match r {
                        Reach::Here => "This computer only",
                        Reach::Everywhere => "Every network",
                        Reach::One => "One address",
                    };
                    let list = ComboBox::from_id_salt("listener-reach")
                        .selected_text(name(f.reach))
                        .width(150.0)
                        .show_ui(ui, |ui| {
                            for r in [Reach::Here, Reach::Everywhere, Reach::One] {
                                ui.selectable_value(&mut f.reach, r, name(r));
                            }
                        });
                    list.response.widget_info(|| {
                        let name = "Can be reached from";
                        egui::WidgetInfo::labeled(egui::Role::ComboBox, true, name)
                    });
                });
                if f.reach == Reach::One {
                    let name = "Address of this computer";
                    field(ui, name, &mut f.address, 150.0, "192.0.2.10");
                }
                field(ui, "Port of the listener", &mut f.port, 60.0, "11112");
                if f.enabled || !f.answers {
                    let name = "Accept only these AE titles";
                    field(ui, name, &mut f.callers, 200.0, "all; or CT1, MR1");
                }
            });
            ui.checkbox(&mut f.encrypted, "Accept only encrypted connections (TLS)");
            if f.encrypted {
                for (name, text, purpose, example) in [
                    (
                        "Certificate of the listener",
                        &mut f.certificate,
                        Purpose::ListenerCertificate,
                        "",
                    ),
                    (
                        "Key of the listener",
                        &mut f.key,
                        Purpose::ListenerKey,
                        "a file without a password",
                    ),
                    (
                        "Accept only senders with a certificate from",
                        &mut f.client_roots,
                        Purpose::ListenerRoots,
                        "any sender",
                    ),
                ] {
                    file(ui, name, text, purpose, example, common, cx);
                }
            }
        });
        // Before it is done, not only afterwards.
        let changed = self.listener_stored.as_ref() != Some(&f);
        match f.read() {
            // The question says it already.
            Ok(_) if self.asks.is_some() => {}
            Ok(l) => {
                let what = if changed { "After saving: " } else { "" };
                let text = format!("{what}{}", listener_text(&l));
                if l.runs() && !l.address.is_loopback() {
                    warn(ui, &text);
                } else {
                    ui.label(text);
                }
            }
            Err(e) => drop(ui.colored_label(theme::DIM, e)),
        }
        ui.horizontal_wrapped(|ui| {
            let ready = changed && !self.listener_saving;
            let clicked = main_button(ui, "Save settings of this viewer", ready).clicked();
            if button(ui, "Undo", changed).clicked() {
                f = self.listener_stored.clone().unwrap_or_else(|| f.clone());
                self.asks = None;
                self.listener_wrong = None;
            }
            let (text, color) = state_text(common);
            ui.colored_label(color, text);
            if f != before {
                // The question was about something else.
                self.asks = None;
            }
            self.listener = Some(f);
            if clicked {
                self.save_listener(common, false);
            }
        });
        if let Some(wrong) = &self.listener_wrong {
            ui.colored_label(theme::ERROR, wrong);
        }
        if let Some(text) = &self.asks {
            let text = format!("{text}\nOpen this computer to the network?");
            match question(ui, &text, "Open the listener") {
                Answered::Yes => self.save_listener(common, true),
                Answered::No => self.asks = None,
                Answered::NotYet => {}
            }
            if std::mem::take(&mut self.show_question) {
                // At once: buttons that move away are hard to hit.
                let now = egui::style::ScrollAnimation::none();
                ui.scroll_to_cursor_animation(Some(Align::Max), now);
            }
        }
    }
}

/// Which nodes are asked for other studies of the patient who is selected.
fn on_demand(ui: &mut Ui, common: &Common, cx: &mut FeatureContext) {
    title(ui, "PACS On-Demand");
    hint(
        ui,
        "Studies that these nodes have of the patient who is selected in the list are shown \
         beside those that are here, and fetched when you open them. For that, the ID of each \
         patient you select is sent to the nodes.",
    );
    let chosen = &mut cx.settings.pacs.on_demand;
    let mut nodes: Vec<_> = chosen.iter().map(|n| NodeId(*n)).collect();
    let before = nodes.clone();
    ui.horizontal_wrapped(|ui| node_choice(ui, &mut nodes, common));
    if nodes != before {
        *chosen = nodes.iter().map(|n| n.0).collect();
        cx.services.ask(Request::SaveSettings);
    }
}

/// The state of the listener now.
pub fn state_text(common: &Common) -> (String, egui::Color32) {
    match common.listener {
        ListenerState::Off => ("The listener is off.".into(), theme::DIM),
        ListenerState::Starting => ("The listener is starting.".into(), theme::DIM),
        ListenerState::Running { address, exposed } => {
            let color = if exposed { theme::WARN } else { theme::ACCENT };
            (format!("The listener runs on {address}."), color)
        }
        ListenerState::Failed(why) => (
            format!(
                "The listener does not work: {why}. Another program may use port {}. It is tried again.",
                common.settings.listener.port
            ),
            theme::ERROR,
        ),
    }
}

/// The path of a file, to be typed or chosen.
fn file(
    ui: &mut Ui,
    name: &str,
    text: &mut String,
    purpose: Purpose,
    example: &str,
    common: &Common,
    cx: &FeatureContext,
) {
    ui.horizontal(|ui| {
        field(ui, name, text, 420.0, example);
        ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
            let choose = button(ui, "Choose…", true);
            choose.widget_info(|| {
                let name = format!("Choose a file: {name}");
                egui::WidgetInfo::labeled(egui::Role::Button, true, name)
            });
            if choose.clicked() {
                common.pick(purpose, cx);
            }
        });
    });
}
