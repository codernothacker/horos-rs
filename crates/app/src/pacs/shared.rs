//! "Shared Libraries": the libraries of other viewers, as the shared databases of Horos.
//!
//! The other viewer lets its web server in for it. Here the user finds it on the network or
//! types its address, compares the fingerprint of its certificate once, and logs in with an
//! account of the other side. It is a node from then on: searched and retrieved from like the
//! others, but nothing can be sent to it.

use super::nodes::advice;
use super::widgets::{button, field, hint, main_button, page, page_look, part, title, warn};
use super::{Answer, Common, SETTINGS};
use crate::feature::{Command, FeatureContext, FeatureTab, Kind, Request};
use crate::look;
use crate::tasks::Post;
use crate::theme;
use crate::web::secret;
use eframe::egui::{self, RichText, ScrollArea, Ui, vec2};
use std::net::Ipv4Addr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::Duration;
use viewer_nearby::Found;
use viewer_pacs::{Node, NodeConfig, NodeId, NodeWeb, Reason, RetrieveMethod, Secret};

/// Of our own web server, when somebody types an address without a port.
const PORT: u16 = 3333;
const LOOK_AROUND: Duration = Duration::from_secs(3);
const PATIENCE: Duration = Duration::from_secs(15);

type Print = [u8; 32];

pub enum Step {
    Found(Result<Vec<Found>, String>),
    Certificate(u32, Result<Print, String>),
    /// The test of the connection with this number.
    Passed(u32, Box<NodeConfig>),
    Refused(u32, Reason),
    Saved(u32, Result<NodeId, String>),
}

/// `AA:BB:…`, as the other computer shows it.
pub fn fingerprint(print: &Print) -> String {
    let pairs: Vec<String> = print.iter().map(|b| format!("{b:02X}")).collect();
    pairs.join(":")
}

/// Of all questions for a certificate, whoever asks, so that no answer is taken for that of
/// another question.
static ASKED: AtomicU32 = AtomicU32::new(0);

fn next_question() -> u32 {
    ASKED.fetch_add(1, Ordering::Relaxed).wrapping_add(1)
}

/// The certificate that a server shows, and what the user says to it.
#[derive(Clone, Default)]
pub struct Check {
    pub(super) number: u32,
    pub asks: bool,
    pub seen: Option<Result<Print, String>>,
    /// It is the one that the other computer shows.
    pub same: bool,
}

impl Check {
    /// Asks the server for nothing but its certificate.
    pub fn start(
        &mut self,
        address: &str,
        post: Post<Answer>,
        wrap: impl FnOnce(u32, Result<Print, String>) -> Answer + Send + 'static,
    ) {
        let number = next_question();
        *self = Self {
            number,
            asks: true,
            ..Self::default()
        };
        let address = match address.parse::<viewer_fetch::Address>() {
            Ok(address) => address,
            Err(e) => return self.receive(number, Err(e.to_string())),
        };
        let started = super::service::spawn("pacs-certificate", move || {
            let never = AtomicBool::new(false);
            let seen = viewer_fetch::certificate_of(&address, PATIENCE, &never);
            post.send(wrap(number, seen.map_err(|e| e.to_string())));
        });
        if let Err(e) = started {
            self.receive(number, Err(e));
        }
    }

    pub fn receive(&mut self, number: u32, seen: Result<Print, String>) {
        if number == self.number {
            // The user says it of the one that is shown, and of no later one.
            (self.asks, self.seen, self.same) = (false, Some(seen), false);
        }
    }

    /// What came of it belongs to another address.
    pub fn forget(&mut self) {
        *self = Self {
            number: next_question(),
            ..Self::default()
        };
    }

    pub fn ui(&mut self, ui: &mut Ui, before: Option<&Print>) {
        if self.asks {
            ui.colored_label(theme::DIM, "Asking for the certificate");
        }
        match &self.seen {
            None => {}
            Some(Err(why)) => drop(ui.colored_label(theme::ERROR, format!("Not possible: {why}."))),
            Some(Ok(print)) => {
                if before.is_some_and(|b| b != print) {
                    warn(
                        ui,
                        "This is another certificate than the one that was confirmed before. \
                         Go on only when you know why, for example because a new one was made \
                         on the other computer.",
                    );
                }
                ui.label("Fingerprint of its certificate (SHA-256)");
                ui.label(RichText::new(fingerprint(print)).monospace());
                hint(
                    ui,
                    "Compare it with the one on the page \"Web Server\" of the other computer, \
                     by looking there or by telephone. If it is another one, somebody is in \
                     between.",
                );
                ui.checkbox(&mut self.same, "It is the same fingerprint");
            }
        }
    }

    /// Of a certificate that the user has compared.
    pub fn agreed(&self) -> Option<Print> {
        let seen = self.seen.as_ref()?.as_ref().ok()?;
        self.same.then_some(*seen)
    }
}

/// The library that is about to be added.
#[derive(Clone, Default)]
pub struct Form {
    pub name: String,
    /// `https://…/dicom-web`.
    pub address: String,
    pub user: String,
    pub password: String,
    pub check: Check,
}

/// The address of the library from what somebody types: a name or an IP address, perhaps with
/// a port, or what the browser would be given.
pub fn library_address(text: &str) -> Result<String, String> {
    let wrong = |e: viewer_fetch::Error| e.to_string();
    let address: viewer_fetch::Address = text.parse().map_err(wrong)?;
    if !address.is_secure() {
        return Err("a shared library needs https://".into());
    }
    let host = match address.server() {
        host if host.contains(':') => format!("[{host}]"),
        host => host.to_owned(),
    };
    let port = match address.port() {
        443 if !text.contains(":443") => PORT,
        port => port,
    };
    Ok(format!("https://{host}:{port}/dicom-web"))
}

/// Where a node is, for comparing.
fn place(config: &NodeConfig) -> (String, u16) {
    (config.host.to_ascii_lowercase(), config.port)
}

impl Form {
    pub fn read(&self) -> Result<NodeConfig, String> {
        let address: Result<viewer_fetch::Address, _> = self.address.parse();
        let address = address.map_err(|e| e.to_string())?;
        let certificate = self.check.agreed();
        let certificate = certificate.ok_or("the fingerprint has to be compared first")?;
        if self.name.trim().is_empty() {
            return Err("it needs a name".into());
        }
        if self.user.trim().is_empty() || self.password.is_empty() {
            return Err("an account of the other computer is needed".into());
        }
        let password = Secret::new(&self.password);
        let mut config = NodeConfig::new(self.name.trim(), address.server(), address.port(), "");
        (config.for_send, config.retrieve) = (false, RetrieveMethod::WadoRs);
        config.web = Some(NodeWeb {
            user: self.user.trim().into(),
            password: password.ok_or("Windows cannot keep the password")?,
            certificate: Some(certificate),
            query: true,
            ..NodeWeb::new(self.address.clone())
        });
        Ok(config)
    }
}

#[derive(Default)]
pub struct Shared {
    /// Of the network. Anybody can have announced them.
    pub found: Option<Result<Vec<Found>, String>>,
    looks: bool,
    stop: Arc<AtomicBool>,
    /// The network is left out, for tests.
    pub only_here: bool,
    pub typed: String,
    pub form: Option<Form>,
    pub wrong: Option<String>,
    works: bool,
    number: u32,
}

impl Shared {
    // Commands, used by the widgets, the tests and `--flow`.

    /// Asks the network who shares a library. Nothing is asked before the user wants that.
    pub fn find(&mut self, common: &Common) {
        if std::mem::replace(&mut self.looks, true) {
            return;
        }
        self.found = None;
        let near = viewer_nearby::near(viewer_web::own_address());
        let mut own = vec![Ipv4Addr::LOCALHOST];
        own.extend(near.filter(|_| !self.only_here && !cfg!(test)));
        let (post, stop) = (common.post.clone(), Arc::clone(&self.stop));
        let started = super::service::spawn("pacs-shared", move || {
            let found = viewer_nearby::find(&own, LOOK_AROUND, &stop);
            let found = found.map_err(|e| format!("the network cannot be asked: {}", e.kind()));
            post.send(Answer::Shared(Step::Found(found)));
        });
        if let Err(e) = started {
            (self.looks, self.found) = (false, Some(Err(e)));
        }
    }

    /// Begins with a library: its certificate is what is asked for.
    pub fn choose(&mut self, name: &str, address: &str, common: &Common) {
        self.wrong = None;
        self.forget();
        let address = match library_address(address) {
            Ok(address) => address,
            Err(e) => {
                self.form = None;
                return self.wrong = Some(format!("Not possible: {e}."));
            }
        };
        let mut form = Form {
            name: name.into(),
            address,
            ..Form::default()
        };
        let known = common.nodes.iter().find(|n| is_at(n, &form.address));
        if let Some(node) = known {
            form.name.clone_from(&node.config.name);
            if let Some(web) = &node.config.web {
                form.user.clone_from(&web.user);
            }
        }
        form.check
            .start(&form.address, common.post.clone(), |number, seen| {
                Answer::Shared(Step::Certificate(number, seen))
            });
        self.form = Some(form);
    }

    fn forget(&mut self) {
        // Whatever still comes is for nobody.
        self.number += 1;
        self.works = false;
    }

    /// Logs in, and keeps the library when that works.
    pub fn connect(&mut self, common: &Common) {
        let Some(form) = &self.form else {
            return;
        };
        let config = match form.read() {
            Ok(config) => config,
            Err(e) => return self.wrong = Some(format!("Not possible: {e}.")),
        };
        (self.wrong, self.works) = (None, true);
        self.number += 1;
        let number = self.number;
        common.link.ask(move |service, post| {
            let refused = |why| Answer::Shared(Step::Refused(number, why));
            let Ok(answer) = service.test_node(&config) else {
                return post.send(refused(Reason::InvalidSettings));
            };
            let later = post.clone();
            let wait = move || {
                // It has its own limits of time.
                let answer = answer.recv().unwrap_or(Err(Reason::Cancelled));
                later.send(match answer {
                    Ok(()) => Answer::Shared(Step::Passed(number, Box::new(config))),
                    Err(why) => Answer::Shared(Step::Refused(number, why)),
                });
            };
            if super::service::spawn("pacs-test", wait).is_err() {
                post.send(refused(Reason::Internal));
            }
        });
    }

    fn store(number: u32, config: NodeConfig, common: &Common) {
        // The same library is not there twice.
        let at = place(&config);
        let known = common.nodes.iter().filter(|n| n.config.is_web_only());
        let known = known
            .filter(|n| place(&n.config) == at)
            .map(|n| n.id)
            .next();
        common.link.ask(move |service, post| {
            let saved = match known {
                Some(id) => service.update_node(id, &config).map(|()| id),
                None => service.add_node(&config),
            };
            post.send(Answer::Nodes(service.nodes().unwrap_or_default()));
            let saved = saved.map_err(|e| e.to_string());
            post.send(Answer::Shared(Step::Saved(number, saved)));
        });
    }

    pub fn receive(&mut self, step: Step, common: &Common) {
        match step {
            Step::Found(found) => (self.looks, self.found) = (false, Some(found)),
            Step::Certificate(number, seen) => {
                if let Some(form) = &mut self.form {
                    form.check.receive(number, seen);
                }
            }
            Step::Passed(number, config) if number == self.number => {
                Self::store(number, *config, common);
            }
            Step::Refused(number, why) if number == self.number => {
                self.works = false;
                self.wrong = Some(format!(
                    "The library did not let us in: {why}. {}",
                    advice(why)
                ));
            }
            Step::Saved(number, saved) if number == self.number => {
                self.works = false;
                match saved {
                    // With it the password that was typed is gone.
                    Ok(_) => self.form = None,
                    Err(e) => self.wrong = Some(format!("Not stored: {e}.")),
                }
            }
            Step::Passed(..) | Step::Refused(..) | Step::Saved(..) => {}
        }
    }

    pub fn settled(&self) -> bool {
        let asks = self.form.as_ref().is_some_and(|f| f.check.asks);
        !self.looks && !self.works && !asks
    }

    pub fn cancel(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }

    // Drawing

    pub fn ui(&mut self, ui: &mut Ui, common: &Common, cx: &mut FeatureContext) {
        page(ui, cx.own_window, |ui| {
            page_look(ui);
            ScrollArea::vertical()
                .id_salt("shared-page")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    egui::Frame::new().inner_margin(12).show(ui, |ui| {
                        ui.set_max_width(ui.available_width().min(1000.0));
                        let whole = ui.available_width();
                        let mut group = |content: &mut dyn FnMut(&mut Ui)| {
                            part().show(ui, |ui| {
                                ui.set_width(whole - 34.0);
                                content(ui);
                            });
                        };
                        group(&mut |ui| known(ui, common, cx));
                        group(&mut |ui| self.search(ui, common));
                        if self.form.is_some() {
                            group(&mut |ui| self.form_ui(ui, common));
                        } else if let Some(wrong) = &self.wrong {
                            ui.colored_label(theme::ERROR, wrong);
                        }
                    });
                });
        });
    }

    fn search(&mut self, ui: &mut Ui, common: &Common) {
        title(ui, "Add a library");
        hint(
            ui,
            "On the other computer the web server has to be on, open to other computers, with \
             an account that may take the DICOM files.",
        );
        let mut chosen = None;
        ui.horizontal_wrapped(|ui| {
            if main_button(ui, "Find on the network", !self.looks).clicked() {
                self.find(common);
            }
            if self.looks {
                ui.colored_label(theme::DIM, "Looking around");
            }
        });
        match &self.found {
            None => {}
            Some(Err(why)) => drop(ui.colored_label(theme::ERROR, format!("{why}."))),
            Some(Ok(found)) if found.is_empty() => hint(
                ui,
                "Nobody answers. The other computer has to be in the same network and let \
                 others find it; its address below works also without that.",
            ),
            Some(Ok(found)) => {
                hint(
                    ui,
                    "These names come from the network, and anybody can take any name. Only the \
                     fingerprint tells who it is.",
                );
                for f in found {
                    ui.horizontal_wrapped(|ui| {
                        if button(ui, &f.name, true).clicked() {
                            chosen = Some((f.name.clone(), f.address.to_string()));
                        }
                        let here = match f.address.ip().is_loopback() {
                            true => ", this computer",
                            false => "",
                        };
                        ui.colored_label(theme::DIM, format!("{}{here}", f.address));
                    });
                }
            }
        }
        ui.horizontal(|ui| {
            let name = "Or its address";
            let line = field(ui, name, &mut self.typed, 260.0, "192.168.1.20:3333");
            let enter = line.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
                let ready = !self.typed.trim().is_empty();
                if button(ui, "Go on", ready).clicked() || (enter && ready) {
                    chosen = Some(("Shared library".into(), self.typed.clone()));
                }
            });
        });
        if let Some((name, address)) = chosen {
            self.choose(&name, &address, common);
        }
    }

    fn form_ui(&mut self, ui: &mut Ui, common: &Common) {
        let Some(form) = &mut self.form else {
            return;
        };
        let known = common.nodes.iter().find(|n| is_at(n, &form.address));
        let before = known.and_then(|n| n.config.web.as_ref()?.certificate);
        title(ui, "Is it the right one?");
        let shown = form.address.trim_end_matches("/dicom-web");
        ui.label(RichText::new(shown).monospace());
        form.check.ui(ui, before.as_ref());
        let agreed = form.check.agreed().is_some();
        if agreed {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(10.0, 6.0);
                field(ui, "Name for it here", &mut form.name, 180.0, "Ward 3");
                field(ui, "Account", &mut form.user, 150.0, "");
                secret(ui, "Password", &mut form.password, "");
            });
            let text = match cfg!(windows) {
                true => "Windows keeps the password encrypted for your user account.",
                false => "The password is forgotten when the program ends.",
            };
            hint(ui, text);
        }
        let ready = agreed && !form.user.is_empty() && !form.password.is_empty() && !self.works;
        let (mut go, mut close) = (false, false);
        ui.horizontal_wrapped(|ui| {
            go = main_button(ui, "Connect", ready).clicked();
            close = button(ui, "Cancel", true).clicked();
            if self.works {
                ui.colored_label(theme::DIM, "Logging in");
            }
        });
        if let Some(wrong) = &self.wrong {
            ui.colored_label(theme::ERROR, wrong);
        }
        if close {
            self.forget();
            (self.form, self.wrong) = (None, None);
        } else if go {
            self.connect(common);
        }
    }
}

/// The node is the library with this address.
fn is_at(node: &Node, address: &str) -> bool {
    let address: Result<viewer_fetch::Address, _> = address.parse();
    let same = |a: viewer_fetch::Address| (a.server().to_owned(), a.port()) == place(&node.config);
    node.config.is_web_only() && address.is_ok_and(same)
}

/// Those that are nodes already.
fn known(ui: &mut Ui, common: &Common, cx: &mut FeatureContext) {
    title(ui, "Shared Libraries");
    let all = || common.nodes.iter().filter(|n| n.config.is_web_only());
    if all().next().is_none() {
        hint(
            ui,
            "The libraries of other viewers in your network. You can search them and retrieve \
             studies from them. Nothing in them is changed.",
        );
    }
    for node in all() {
        ui.horizontal_wrapped(|ui| {
            let name = RichText::new(&node.config.name).color(look::INK);
            ui.label(name);
            let at = format!("{}:{}", node.config.host, node.config.port);
            ui.colored_label(theme::DIM, at);
            if button(ui, "Show its studies", true).clicked() {
                let command = Command::Browse(node.id);
                cx.services.ask(Request::To(Kind::Pacs, command));
            }
            if button(ui, "Change…", true).clicked() {
                cx.services
                    .ask(Request::To(Kind::Pacs, Command::EditNode(node.id)));
                let tab = FeatureTab(Kind::Pacs, SETTINGS);
                cx.services.ask(Request::Show(tab));
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses() {
        for (text, expected) in [
            ("192.168.1.20", "https://192.168.1.20:3333/dicom-web"),
            ("192.168.1.20:4000", "https://192.168.1.20:4000/dicom-web"),
            (
                "https://ward.example/",
                "https://ward.example:3333/dicom-web",
            ),
            (
                "https://ward.example:443/x?y",
                "https://ward.example:443/dicom-web",
            ),
            ("[fe80::1]:3333", "https://[fe80::1]:3333/dicom-web"),
        ] {
            assert_eq!(library_address(text), Ok(expected.into()), "{text}");
        }
        for text in [
            "",
            "http://192.168.1.20",
            "user:pass@host",
            "a b",
            "ftp://x",
        ] {
            assert!(library_address(text).is_err(), "{text}");
        }
    }

    #[test]
    fn nothing_is_stored_before_the_fingerprint_is_compared() {
        let mut form = Form {
            name: "Ward".into(),
            address: "https://192.168.1.20:3333/dicom-web".into(),
            user: "friend".into(),
            password: "a long password".into(),
            ..Form::default()
        };
        assert!(form.read().is_err());
        form.check.receive(0, Ok([7; 32]));
        assert!(form.read().is_err());
        form.check.same = true;
        let config = form.read().unwrap();
        assert!(config.is_web_only() && !config.for_send);
        assert_eq!((config.host.as_str(), config.port), ("192.168.1.20", 3333));
        let web = config.web.unwrap();
        assert!(web.query && !web.plain && web.certificate == Some([7; 32]));
        // An answer about another address than the one that is shown now.
        form.check.forget();
        form.check.receive(0, Ok([8; 32]));
        assert_eq!(form.check.agreed(), None);
        assert!(form.check.seen.is_none());
    }
}
