//! Query, retrieve and send, the nodes for that, and de-identified copies.
//!
//! The work is in `viewer-pacs` and `viewer-deid`. `service.rs` and `export.rs` call them from
//! other threads; everything comes back as an [`Answer`].

pub mod auto;
pub mod conditions;
// Also for exports to discs, see `crate::media`.
pub mod distant;
pub mod doubt;
pub mod export;
mod export_names;
pub mod export_page;
mod files;
mod form;
mod nodes;
pub mod on_demand;
mod query;
mod retrieve;
mod rules;
mod send;
mod service;
pub mod shared;
#[cfg(test)]
mod tests;
mod transfers;
pub mod widgets;

use crate::browser::{self, Source};
use crate::feature::{Command, Feature, FeatureContext, FeatureTab, Kind, Request};
use crate::tasks::Post;
use crate::theme;
use eframe::egui::{Ui, ViewportId};
pub use files::Purpose;
pub use form::Reach;
pub use nodes::Test;
pub use query::Row as QueryRow;
pub use retrieve::State as RetrieveState;
use send::Next;
pub use send::{Send, When};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use service::{Changes, Link};
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};
use viewer_library::{Library, SeriesId, StudyId};
use viewer_pacs::{
    Activity, JobId, ListenerState, Node, NodeId, PacsService, RetrieveRequest, Rule, SavedSearch,
    SendFile, SendJob,
};

/// The tabs. There is one of each.
pub const QUERY: u32 = 1;
pub const TRANSFERS: u32 = 2;
pub const SETTINGS: u32 = 3;
pub const EXPORT: u32 = 4;
pub const AUTO: u32 = 5;
pub const SHARED: u32 = 6;
/// The rules of [`SETTINGS`] on a page of their own.
pub const RULES: u32 = 7;

/// While images arrive, the study list and open studies are read again this often.
const FOLLOW: Duration = Duration::from_secs(2);

/// Nodes and the listener are in the database of the PACS service.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Results from each node. None for all.
    pub limit: Option<u32>,
    /// Numbers of the nodes that a search does not ask.
    pub nodes_left_out: Vec<i64>,
    /// Numbers of the nodes that are asked for other studies of the selected patient: "PACS
    /// On-Demand". None is asked before somebody chooses it.
    pub on_demand: Vec<i64>,
    /// Where images were sent last, which the dialog for sending begins with.
    pub last_sent: Option<Destination>,
    /// Nodes that the user has allowed to be asked for the patient of a study.
    pub patient_nodes: Vec<Destination>,
    /// Choices for de-identified copies.
    pub copies: Vec<export_names::Saved>,
}

/// A node as it was when something was sent to it. Its number alone could mean another one by
/// now.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Destination {
    node: i64,
    host: String,
    port: u16,
    ae_title: String,
}

impl Destination {
    fn of(node: &Node) -> Self {
        let c = &node.config;
        Self {
            node: node.id.0,
            host: c.host.clone(),
            port: c.port,
            ae_title: c.ae_title.clone(),
        }
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            limit: Some(500),
            nodes_left_out: Vec::new(),
            on_demand: Vec::new(),
            last_sent: None,
            patient_nodes: Vec::new(),
            copies: Vec::new(),
        }
    }
}

/// Results of work on other threads.
pub enum Answer {
    Opened,
    Failed(String),
    /// The thread of the service has ended.
    Ended,
    Changes(Changes),
    Nodes(Vec<Node>),
    Settings(Box<viewer_pacs::Settings>),
    Rules(Vec<Rule>),
    Saved(Vec<SavedSearch>),
    /// For the conditions of a rule.
    Modalities(Vec<String>),
    Jobs(Vec<SendJob>),
    Files(JobId, Vec<SendFile>),
    Activity(Vec<Activity>),
    Query(u64, query::Step),
    Auto(auto::Step),
    OnDemand(u64, on_demand::Step),
    /// To be opened.
    Local(StudyId),
    /// To be opened, but it may be of another patient.
    Doubt(doubt::Doubt),
    Retrieve(u32, retrieve::Step),
    Page(nodes::Step),
    Shared(shared::Step),
    Send(u32, send::Step),
    Export(export_page::Step),
    Picked(Purpose, Option<PathBuf>),
    /// Something went wrong. Without patient data.
    Trouble(String),
}

#[derive(Clone, Debug, PartialEq)]
enum State {
    Opening,
    Open,
    Failed(String),
}

/// What all tabs work with.
pub struct Common {
    link: Link,
    post: Post<Answer>,
    library: Library,
    state: State,
    pub nodes: Vec<Node>,
    pub settings: viewer_pacs::Settings,
    pub listener: ListenerState,
    pub rules: Vec<Rule>,
    pub saved: Vec<SavedSearch>,
    modalities: Vec<String>,
    dialog: files::Dialog,
    picking: bool,
    /// Set by a page that wants a dialog of the system.
    wants: std::cell::Cell<Option<Purpose>>,
}

impl Common {
    fn node_name(&self, node: NodeId) -> String {
        let found = self.nodes.iter().find(|n| n.id == node);
        found.map_or_else(|| "removed node".into(), |n| n.config.name.clone())
    }

    /// Connections to it are not encrypted.
    fn is_plain(&self, node: NodeId) -> bool {
        let found = self.nodes.iter().find(|n| n.id == node);
        found.is_some_and(|n| form::is_plain(&n.config))
    }

    /// Asks the service for a change. Its events tell about the result.
    pub fn change(
        &self,
        failed: &'static str,
        change: impl FnOnce(&PacsService) -> viewer_pacs::Result<()> + std::marker::Send + 'static,
    ) {
        self.link.ask(move |service, post| {
            if let Err(e) = change(service) {
                post.send(Answer::Trouble(format!("{failed}: {e}.")));
            }
        });
    }

    /// Those in the library, and the usual ones, which may arrive for the first time.
    fn read_modalities(&self) {
        let library = self.library.clone();
        self.link.ask(move |_, post| {
            let usual = [
                "CR", "CT", "DX", "MG", "MR", "NM", "OT", "PT", "RF", "SR", "US", "XA",
            ];
            let mut all: BTreeSet<String> = usual.map(String::from).into();
            all.extend(library.modalities().unwrap_or_default());
            post.send(Answer::Modalities(all.into_iter().collect()));
        });
    }

    pub fn read_rules(&self) {
        self.link.ask(|service, post| match service.rules() {
            Ok(rules) => post.send(Answer::Rules(rules)),
            Err(e) => post.send(Answer::Trouble(format!("The rules cannot be read: {e}."))),
        });
    }

    /// For `--flow`: a node that nobody answers at.
    pub fn add_example_node(&self) {
        self.link.ask(|service, _| {
            let _ = service.add_node(&viewer_pacs::NodeConfig::new(
                "Ward",
                "127.0.0.1",
                104,
                "WARD",
            ));
        });
        self.read_all();
    }

    fn read_all(&self) {
        self.link.ask(|service, post| {
            post.send(Answer::Settings(Box::new(service.settings())));
            post.send(Answer::Changes(Changes {
                listener: Some(service.listener_state()),
                ..Changes::default()
            }));
            match service.nodes() {
                Ok(nodes) => post.send(Answer::Nodes(nodes)),
                Err(e) => post.send(Answer::Trouble(format!("The nodes cannot be read: {e}."))),
            }
        });
        self.read_rules();
        self.read_saved();
    }

    /// Stores another node, as it is.
    pub fn add_node(&self, config: viewer_pacs::NodeConfig) {
        self.link.ask(move |service, post| {
            if let Err(e) = service.add_node(&config) {
                post.send(Answer::Trouble(format!("The node was not stored: {e}.")));
            }
            post.send(Answer::Nodes(service.nodes().unwrap_or_default()));
        });
    }

    /// Opens a study that a node has and the library too. Asks when it may be of somebody else.
    pub fn open_local(&self, what: RetrieveRequest, node: NodeId) {
        let (library, name) = (self.library.clone(), self.node_name(node));
        self.link
            .ask(move |_, post| post.send(doubt::look(&library, what, node, name)));
    }

    /// Opens a dialog of the system before the next frame.
    fn pick(&self, purpose: Purpose, _: &FeatureContext) {
        self.wants.set(Some(purpose));
        self.post.send(Answer::Changes(Changes::default()));
    }
}

/// Opens a tab.
fn show(cx: &FeatureContext, tab: u32) {
    let tab = FeatureTab(Kind::Pacs, tab);
    cx.services.ask(Request::Show(tab));
}

/// Everything after the start.
pub struct Desk {
    pub common: Common,
    mail: Receiver<Answer>,
    pub query: query::Query,
    pub retrieves: retrieve::Retrieves,
    pub transfers: transfers::Transfers,
    pub auto: auto::Auto,
    pub on_demand: on_demand::OnDemand,
    pub nodes: nodes::Nodes,
    pub shared: shared::Shared,
    pub send: Option<Send>,
    pub doubt: Option<doubt::Doubt>,
    dialogs: u32,
    pub export: export_page::Export,
    /// Studies that have got images since the lists were read.
    arrived: BTreeSet<StudyId>,
    followed: Option<Instant>,
    /// Open tabs.
    tabs: BTreeSet<u32>,
}

#[derive(Default)]
pub struct Pacs {
    pub desk: Option<Desk>,
    /// Why it did not even start.
    failed: Option<String>,
}

impl Desk {
    fn new(cx: &FeatureContext) -> Result<Self, String> {
        let (post, mail) = cx.services.tasks.bus.mailbox();
        let library = cx.services.library.clone();
        let link = Link::start(library.clone(), post.clone())?;
        Ok(Self {
            common: Common {
                link,
                post,
                library,
                state: State::Opening,
                nodes: Vec::new(),
                settings: viewer_pacs::Settings::default(),
                listener: ListenerState::Off,
                rules: Vec::new(),
                saved: Vec::new(),
                modalities: Vec::new(),
                dialog: files::dialog,
                picking: false,
                wants: std::cell::Cell::new(None),
            },
            mail,
            query: query::Query::default(),
            retrieves: retrieve::Retrieves::default(),
            transfers: transfers::Transfers::default(),
            auto: auto::Auto::default(),
            on_demand: on_demand::OnDemand::default(),
            nodes: nodes::Nodes::default(),
            shared: shared::Shared::default(),
            send: None,
            doubt: None,
            dialogs: 0,
            export: export_page::Export::default(),
            arrived: BTreeSet::new(),
            followed: None,
            tabs: BTreeSet::new(),
        })
    }

    fn receive(&mut self, answer: Answer, cx: &mut FeatureContext) {
        let common = &mut self.common;
        match answer {
            Answer::Opened => {
                common.state = State::Open;
                common.read_all();
                self.transfers.read_jobs(common);
                self.auto.read(common);
            }
            Answer::Failed(why) => common.state = State::Failed(why),
            Answer::Ended => {
                if common.state == State::Opening || common.state == State::Open {
                    common.state = State::Failed("the PACS service has ended".into());
                }
            }
            Answer::Changes(changes) => {
                if let Some(state) = changes.listener {
                    common.listener = state;
                }
                self.arrived.extend(changes.received);
                if changes.auto {
                    self.auto.read(common);
                }
                self.transfers
                    .changed(changes.jobs, changes.activity, common);
            }
            Answer::Nodes(nodes) => common.nodes = nodes,
            Answer::Settings(settings) => {
                self.nodes.settings_arrived(&settings);
                common.settings = *settings;
            }
            Answer::Rules(rules) => common.rules = rules,
            Answer::Saved(saved) => common.saved = saved,
            Answer::Modalities(all) => common.modalities = all,
            Answer::Jobs(jobs) => self.transfers.jobs_arrived(jobs, common),
            Answer::Files(job, files) => self.transfers.files_arrived(job, files),
            Answer::Activity(activity) => self.transfers.activity_arrived(activity),
            Answer::Auto(step) => self.auto.receive(step, common),
            Answer::OnDemand(number, step) => self.on_demand.receive(number, step),
            Answer::Doubt(doubt) => self.doubt = Some(doubt),
            Answer::Local(study) => cx.services.ask(Request::OpenStudy(study, None)),
            Answer::Query(number, step) => self.query.receive(number, step, common),
            Answer::Retrieve(number, step) => {
                let post = common.post.clone();
                if let Some((what, here)) = self.retrieves.receive(number, step, cx, &post) {
                    self.query.arrived(&what, here);
                    if here.images > 0 {
                        self.on_demand.arrived(&what, here);
                    }
                }
                self.retrieves.go_on(common);
            }
            Answer::Page(step) => {
                // Removing a node takes its rules and jobs with it.
                let removed = matches!(step, nodes::Step::Removed(Ok(())));
                self.nodes.receive(step, common);
                if removed {
                    common.read_rules();
                    self.transfers.read_jobs(common);
                    self.auto.read(common);
                }
            }
            Answer::Shared(step) => self.shared.receive(step, common),
            Answer::Send(number, step) => self.sending(number, step, cx),
            Answer::Export(step) => self.export.receive(step, common, cx),
            Answer::Picked(purpose, path) => {
                common.picking = false;
                if let Some(path) = path {
                    self.nodes.picked(purpose, &path, common);
                    self.export.picked(purpose, &path);
                }
            }
            Answer::Trouble(text) => cx.services.ask(Request::Trouble(text)),
        }
    }

    fn sending(&mut self, number: u32, step: send::Step, cx: &mut FeatureContext) {
        let Some(dialog) = self.send.as_mut().filter(|d| d.number() == number) else {
            return;
        };
        match step {
            send::Step::Found(studies, files, mixed) => {
                (dialog.found, dialog.mixed) = (Some((studies, files)), mixed);
            }
            send::Step::Contents(contents) => dialog.contents = Some(contents),
            send::Step::Queued(Ok(note)) => {
                if let Some(note) = note {
                    cx.services.ask(Request::Trouble(note));
                }
                let sent = dialog.destination.take();
                self.send = None;
                if sent.is_some() && sent != cx.settings.pacs.last_sent {
                    cx.settings.pacs.last_sent = sent;
                    cx.services.ask(Request::SaveSettings);
                }
                self.transfers.read_jobs(&self.common);
                show(cx, TRANSFERS);
            }
            send::Step::Queued(Err(e)) => {
                dialog.busy = false;
                dialog.wrong = Some(format!("Nothing is sent: {e}."));
            }
        }
    }

    /// The study list and open studies follow what arrives, but not at every image.
    fn follow(&mut self, cx: &FeatureContext) {
        if self.arrived.is_empty() {
            return;
        }
        let since = self.followed.map_or(FOLLOW, |f| f.elapsed());
        if since < FOLLOW {
            let ctx = cx.services.tasks.bus.ctx();
            ctx.request_repaint_after_for(FOLLOW - since, ViewportId::ROOT);
            return;
        }
        self.followed = Some(Instant::now());
        cx.services.ask(Request::LibraryChanged);
        for study in std::mem::take(&mut self.arrived) {
            cx.services.ask(Request::ImagesArrived(study));
        }
    }

    pub fn open_send(&mut self, studies: Vec<StudyId>, node: Option<NodeId>, cx: &FeatureContext) {
        if !studies.is_empty() && self.send.as_ref().is_none_or(|s| !s.busy) {
            self.dialogs += 1;
            let mut send = Send::new(self.dialogs, studies, &self.common, cx);
            send.node = node.or(send.node);
            self.send = Some(send);
        }
    }

    /// The same dialog, for some series and not for whole studies.
    pub fn open_series(&mut self, series: Vec<(StudyId, SeriesId)>, cx: &FeatureContext) {
        if !series.is_empty() && self.send.as_ref().is_none_or(|s| !s.busy) {
            self.dialogs += 1;
            let send = Send::of_series(self.dialogs, series, &self.common, cx);
            self.send = Some(send);
        }
    }

    /// The same dialog, with a routing rule instead of a node.
    pub fn open_rule(&mut self, studies: Vec<StudyId>, cx: &FeatureContext) {
        self.open_send(studies, None, cx);
        if let Some(send) = self.send.as_mut().filter(|s| !s.busy) {
            send.choose_rules(&self.common);
        }
    }

    pub fn is_open(&self) -> bool {
        self.common.state == State::Open
    }

    fn settled(&self) -> bool {
        let fine = |tab: &u32| match *tab {
            QUERY => !self.query.is_running() && self.retrieves.active() == 0,
            TRANSFERS => self.transfers.settled(),
            SETTINGS | RULES => self.nodes.settled(),
            AUTO => self.auto.settled(),
            SHARED => self.shared.settled(),
            _ => self.export.settled(),
        };
        let dialog = |s: &Send| s.found.is_some() && s.contents.is_some() && !s.busy;
        self.common.state != State::Opening
            && self.arrived.is_empty()
            && self.send.as_ref().is_none_or(dialog)
            && self.tabs.iter().all(fine)
    }
}

fn cannot_send(cx: &FeatureContext) {
    let text = "Nothing can be sent, because the PACS service is not running.";
    cx.services.ask(Request::Trouble(text.into()));
}

impl Pacs {
    fn begin(&mut self, cx: &FeatureContext) {
        match Desk::new(cx) {
            Ok(desk) => (self.desk, self.failed) = (Some(desk), None),
            Err(e) => self.failed = Some(e),
        }
    }

    /// The nodes that are known, for the list beside the studies.
    pub fn sources(&self) -> Vec<Source> {
        let nodes = self.desk.iter().flat_map(|d| &d.common.nodes);
        let source = |n: &viewer_pacs::Node| Source {
            node: n.id,
            name: n.config.name.clone(),
            address: match n.config.is_web_only() {
                true => format!("Shared library at {}:{}", n.config.host, n.config.port),
                false => format!(
                    "{} at {}:{}",
                    n.config.ae_title, n.config.host, n.config.port
                ),
            },
            shared: n.config.is_web_only(),
            for_send: n.config.for_send,
        };
        nodes.map(source).collect()
    }

    /// The list of studies shows this one. Asks the chosen nodes for others of the patient.
    pub fn look_at(&mut self, row: Option<&viewer_library::StudyRow>, chosen: &[i64]) {
        if let Some(desk) = self.desk.as_mut().filter(|d| d.is_open()) {
            let nodes = desk.common.nodes.iter().filter(|n| n.config.for_query);
            let nodes = nodes.filter(|n| chosen.contains(&n.id.0)).map(|n| n.id);
            desk.on_demand.look_at(row, nodes.collect());
        }
    }

    /// Studies of that patient that are not here, and what is to be said about the search.
    pub fn distant(&self) -> (Vec<on_demand::Distant>, Option<(String, bool)>) {
        let Some(desk) = &self.desk else {
            return Default::default();
        };
        let all = desk.on_demand.distant(&desk.common, &desk.retrieves);
        (all, desk.on_demand.note(&desk.common))
    }

    /// Why nothing works, when that is so.
    fn why_not(&self) -> Option<&str> {
        match &self.desk {
            Some(desk) => match &desk.common.state {
                State::Failed(why) => Some(why),
                _ => None,
            },
            None => self.failed.as_deref(),
        }
    }
}

impl Feature for Pacs {
    fn name(&self) -> &'static str {
        "PACS"
    }

    fn title(&self, tab: u32) -> String {
        match tab {
            QUERY => "Query",
            TRANSFERS => "Transfers",
            SETTINGS => "Nodes and listener",
            RULES => "Rules for sending on",
            AUTO => "DICOM Auto Query/Retrieve",
            SHARED => "Shared Libraries",
            _ => "De-identified copies",
        }
        .into()
    }

    fn start(&mut self, cx: &mut FeatureContext) {
        self.begin(cx);
    }

    fn logic(&mut self, cx: &mut FeatureContext) {
        let Some(desk) = &mut self.desk else {
            return;
        };
        while let Ok(answer) = desk.mail.try_recv() {
            desk.receive(answer, cx);
        }
        desk.follow(cx);
        if let Some(left) = desk.on_demand.go_on(&desk.common) {
            let ctx = cx.services.tasks.bus.ctx();
            ctx.request_repaint_after_for(left, ViewportId::ROOT);
        }
        let common = &mut desk.common;
        if let Some(purpose) = common.wants.take()
            && !std::mem::replace(&mut common.picking, true)
            && let Err(e) = (common.dialog)(cx.services.tasks, purpose, common.post.clone())
        {
            common.picking = false;
            cx.services.ask(Request::Trouble(e));
        }
    }

    fn command(&mut self, command: Command, cx: &mut FeatureContext) {
        let by_rule = matches!(command, Command::ApplyRule(_));
        let (studies, node) = match command {
            Command::Anonymize(studies) => {
                if let Some(desk) = &mut self.desk {
                    desk.export.choose(studies);
                }
                return show(cx, EXPORT);
            }
            Command::SendStudies(studies) | Command::ApplyRule(studies) => (studies, None),
            Command::SendSeries(series) => {
                return match &mut self.desk {
                    Some(desk) if desk.is_open() => desk.open_series(series, cx),
                    _ => cannot_send(cx),
                };
            }
            Command::FetchDistant(uid) => {
                if let Some(desk) = &mut self.desk {
                    let retrieves = &mut desk.retrieves;
                    desk.on_demand.open(&uid, &desk.common, retrieves);
                }
                return;
            }
            Command::Browse(node) => {
                if let Some(desk) = &mut self.desk {
                    desk.query.browse(node, &desk.common, cx);
                }
                return show(cx, QUERY);
            }
            Command::QueryPatient(patient) => {
                if let Some(desk) = &mut self.desk {
                    desk.query.look_for(patient, &desk.common, cx);
                }
                return show(cx, QUERY);
            }
            Command::EditNode(node) => {
                if let Some(desk) = &mut self.desk {
                    let node = desk.common.nodes.iter().find(|n| n.id == node);
                    desk.nodes.edit(node);
                }
                return;
            }
            Command::SendTo(node, studies) => (studies, Some(node)),
            _ => return,
        };
        match &mut self.desk {
            Some(desk) if desk.is_open() && by_rule => desk.open_rule(studies, cx),
            Some(desk) if desk.is_open() => desk.open_send(studies, node, cx),
            _ => cannot_send(cx),
        }
    }

    fn imported(&mut self, studies: &[StudyId], _: &mut FeatureContext) {
        if let Some(desk) = &self.desk {
            desk.common.link.imported(studies);
        }
    }

    fn ui(&mut self, tab: u32, ui: &mut Ui, cx: &mut FeatureContext) {
        if let Some(why) = self.why_not() {
            if cx.own_window {
                ui.painter().rect_filled(ui.max_rect(), 0.0, theme::PANEL);
            }
            let rect = ui.max_rect();
            let title = "Query, retrieve and send are not available";
            theme::notice(ui, rect, title, why, theme::ERROR);
            let center = rect.center() + eframe::egui::vec2(0.0, 56.0);
            let place = eframe::egui::Rect::from_center_size(
                center,
                eframe::egui::vec2(90.0, theme::CONTROL),
            );
            let ended = self.desk.as_ref().is_none_or(|d| d.common.link.ended());
            let again = eframe::egui::Button::new("Try again");
            if ended && ui.put(place, again).clicked() {
                self.begin(cx);
            }
            return;
        }
        let Some(desk) = &mut self.desk else {
            return;
        };
        desk.tabs.insert(tab);
        let common = &desk.common;
        match tab {
            QUERY => desk.query.ui(ui, common, &mut desk.retrieves, cx),
            TRANSFERS => desk.transfers.ui(ui, common, &mut desk.retrieves, cx),
            SETTINGS => desk.nodes.ui(ui, common, cx),
            RULES => desk.nodes.rules_page(ui, common, cx),
            AUTO => desk.auto.ui(ui, common, &mut desk.retrieves, cx),
            SHARED => desk.shared.ui(ui, common, cx),
            _ => desk.export.ui(ui, common, cx),
        }
    }

    /// What runs goes on: closing a list is not cancelling.
    fn tab_closed(&mut self, tab: u32) {
        if let Some(desk) = &mut self.desk {
            desk.tabs.remove(&tab);
        }
    }

    fn warning(&self) -> Option<(String, String)> {
        self.desk.as_ref().and_then(Desk::exposed)
    }

    fn serves(&self) -> Option<String> {
        let desk = self.desk.as_ref()?;
        let listener = match desk.common.listener {
            ListenerState::Running { address, .. } => {
                Some(format!("The DICOM listener on port {}", address.port()))
            }
            _ => None,
        };
        let searches = desk.auto.repeating();
        let searches = (searches > 0).then(|| match searches {
            1 => "1 search that repeats".to_owned(),
            n => format!("{n} searches that repeat"),
        });
        let all: Vec<String> = listener.into_iter().chain(searches).collect();
        (!all.is_empty()).then(|| all.join(" and "))
    }

    fn status(&mut self, ui: &mut Ui, cx: &mut FeatureContext) {
        ui.menu_button("PACS", |ui| {
            for (name, tab) in [
                ("Query and retrieve", QUERY),
                ("Auto Query/Retrieve", AUTO),
                ("Transfers and activity", TRANSFERS),
                ("Shared Libraries", SHARED),
                ("Nodes and listener", SETTINGS),
                ("Rules for sending on", RULES),
            ] {
                if ui.button(name).clicked() {
                    show(cx, tab);
                }
            }
        });
        if let Some(why) = self.why_not() {
            theme::chip(ui, "PACS is not available", theme::ERROR).on_hover_text(why);
            return;
        }
        let Some(desk) = &mut self.desk else {
            return;
        };
        desk.listener_note(ui);
        let mut work = Vec::new();
        match desk.retrieves.active() {
            0 => {}
            n => work.push(format!("Retrieving {n}")),
        }
        if let Some((sent, all)) = desk.transfers.sending() {
            work.push(format!("Sending {sent} of {all}"));
        }
        if !desk.export.settled() {
            work.push("Exporting".into());
        }
        if !work.is_empty() {
            ui.colored_label(theme::DIM, work.join(", "));
        }
        let text = match desk.auto.unseen() {
            0 => None,
            1 => Some("1 new study from other nodes".to_owned()),
            n => Some(format!("{n} new studies from other nodes")),
        };
        if text.is_some_and(|t| ui.link(t).clicked()) {
            show(cx, AUTO);
        }
        match desk.doubt.as_ref().map(|d| d.ui(ui.ctx())) {
            None | Some(doubt::Next::Stay) => {}
            Some(next) => {
                let asked = desk.doubt.take();
                match (next, asked) {
                    (doubt::Next::Open(study), _) => {
                        cx.services.ask(Request::OpenStudy(study, None));
                    }
                    (doubt::Next::Retrieve, Some(d)) => {
                        desk.retrieves.start(&desk.common, d.node, d.what, true);
                    }
                    _ => {}
                }
            }
        }
        let Some(dialog) = &mut desk.send else {
            return;
        };
        match dialog.ui(ui.ctx(), &desk.common, cx) {
            Next::Stay => {}
            Next::Close => desk.send = None,
            Next::Export => {
                let studies = std::mem::take(&mut dialog.studies);
                desk.send = None;
                desk.export.choose(studies);
                show(cx, EXPORT);
            }
        }
    }

    fn activity(&self) -> Vec<browser::Activity> {
        let Some(desk) = &self.desk else {
            return Vec::new();
        };
        let entry = |title: &str, detail: String, part, tab| browser::Activity {
            title: title.into(),
            detail,
            part,
            tab: Some(FeatureTab(Kind::Pacs, tab)),
        };
        let mut all = Vec::new();
        match desk.retrieves.active() {
            0 => {}
            1 => all.push(entry("Retrieving", "1 study".into(), None, TRANSFERS)),
            n => all.push(entry("Retrieving", format!("{n} studies"), None, TRANSFERS)),
        }
        if let Some((sent, files)) = desk.transfers.sending() {
            let part = sent as f32 / files.max(1) as f32;
            let text = format!("{sent} of {files} files");
            all.push(entry("Sending", text, Some(part), TRANSFERS));
        }
        if desk.auto.is_running() {
            let text = "Searching".into();
            all.push(entry("Auto Query/Retrieve", text, None, AUTO));
        }
        if desk.export.is_writing() {
            let text = "De-identified copies".into();
            all.push(entry("Exporting", text, None, EXPORT));
        }
        all
    }

    fn settled(&self) -> bool {
        self.desk.as_ref().is_none_or(Desk::settled)
    }

    fn error(&self) -> Option<String> {
        self.why_not().map(str::to_owned)
    }

    fn begin_close(&mut self) {
        if let Some(desk) = &mut self.desk {
            desk.query.cancel();
            desk.on_demand = Default::default();
            desk.export.cancel();
            desk.shared.cancel();
            desk.common.link.stop();
        }
    }

    fn closing(&self) -> Option<&'static str> {
        let desk = self.desk.as_ref()?;
        match () {
            _ if !desk.common.link.ended() => Some("Ending the transfers"),
            _ if desk.export.is_writing() => Some("Stopping the export"),
            _ => None,
        }
    }

    fn save(&self) -> Value {
        let Some(desk) = &self.desk else {
            return Value::Null;
        };
        let studies: Vec<i64> = desk.export.studies.iter().map(|s| s.0).collect();
        json!({ "export": studies })
    }

    fn restore(&mut self, saved: &Value, _: &mut FeatureContext) {
        let studies = Vec::<i64>::deserialize(&saved["export"]).unwrap_or_default();
        if let Some(desk) = &mut self.desk {
            let studies = studies.into_iter().map(StudyId).collect();
            desk.export.choose(studies);
        }
    }
}

impl Desk {
    /// Holds for as long as others can reach the listener.
    fn exposed(&self) -> Option<(String, String)> {
        match self.common.listener {
            ListenerState::Running {
                address,
                exposed: true,
            } => Some((
                format!("Open to the network on port {}", address.port()),
                form::listener_text(&self.common.settings.listener),
            )),
            _ => None,
        }
    }

    fn listener_note(&self, ui: &mut Ui) {
        let (text, _) = nodes::state_text(&self.common);
        match self.common.listener {
            // This one is in every window, see `exposed`.
            ListenerState::Running { exposed: true, .. } => {}
            ListenerState::Running { address, .. } => {
                let note = format!("Listening on port {}", address.port());
                theme::chip(ui, &note, theme::DIM).on_hover_text(text);
            }
            ListenerState::Failed(_) => {
                theme::chip(ui, "The listener does not work", theme::ERROR).on_hover_text(text);
            }
            ListenerState::Off | ListenerState::Starting => {}
        }
    }
}
