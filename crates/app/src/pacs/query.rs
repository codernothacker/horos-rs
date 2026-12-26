//! The tab for searching studies on nodes and fetching them.

use super::conditions::{self, Saved, more};
use super::form::{BOXES, Days, SearchForm, is_everything};
use super::retrieve::{Here, Retrieve, Retrieves, open_here};
use super::service::in_lots;
use super::widgets::{
    Answered, Column, Sort, address, button, count, date_field, field, header, hint, main_button,
    named, page, places, question, row, row_width, title,
};
use super::{Answer, Common, Destination, SETTINGS, show};
use crate::browser::{clear_date, date, date_example};
use crate::feature::{self, Command, FeatureContext, Kind, Request};
use crate::tasks::Post;
use crate::theme;
use eframe::egui::{
    self, Align, Button, Color32, ComboBox, Key, Layout, Modifiers, Popup, RichText, Role,
    ScrollArea, Sense, Ui, WidgetInfo,
};
use std::cmp::Ordering;
use std::collections::{BTreeMap, HashSet};
use std::sync::mpsc::channel;
use viewer_library::display_name;
use viewer_pacs::{
    Condition, LocalCopy, NodeId, PacsService, PatientKey, QueryEnd, QueryEvent, QueryJob,
    RetrieveRequest, SeriesResult, StudyResult,
};

const LIMITS: [Option<u32>; 4] = [Some(100), Some(500), Some(5000), None];
/// A tab of this height has room for the part below the results before there are any.
const ROOMY: f32 = 520.0;
/// From this width on several groups of conditions stand in one row.
const WIDE: f32 = 1200.0;
/// Of the part below the results: the name of the study and how its retrieve goes.
const STUDY_HEIGHT: f32 = 2.0 * theme::CONTROL + 26.0;
/// And its series.
const SERIES_HEIGHT: f32 = 190.0;
/// So many are fetched without a question.
const MANY: usize = 20;
/// In the menu, besides those with a button.
const RANGES: [(&str, Days); 7] = [
    ("Yesterday", days(1, Some(1))),
    ("Day before yesterday", days(2, Some(2))),
    ("Last 2 days", days(2, None)),
    ("Last 14 days", days(14, None)),
    ("Last 3 months", days(91, None)),
    ("Last 6 months", days(182, None)),
    ("Last 12 months", days(365, None)),
];

const fn days(from: u32, until: Option<u32>) -> Days {
    Days { from, until }
}

/// Node and Study Instance UID.
type RowKey = (NodeId, String);

pub enum Step {
    Started(QueryJob),
    Refused(String),
    Lot(Vec<QueryEvent>),
    Over,
}

/// How a node has answered.
#[derive(Clone, Debug, PartialEq)]
pub struct Ended {
    pub rows: u32,
    pub unusable: u32,
    /// Conditions that it has ignored.
    pub unchecked: Vec<Condition>,
    pub end: QueryEnd,
}

#[derive(Clone)]
pub struct Row {
    pub node: NodeId,
    node_name: String,
    pub study: Box<StudyResult>,
    /// Why it may be of another patient than the one who was asked for.
    pub doubts: Vec<&'static str>,
}

/// One search that runs or has ended.
#[derive(Default)]
struct Search {
    /// Answers to earlier ones are left out.
    number: u64,
    running: bool,
    cancelled: bool,
    job: Option<QueryJob>,
    nodes: Vec<NodeId>,
    ends: BTreeMap<i64, Ended>,
    problem: Option<String>,
}

impl Search {
    fn begin(&mut self, number: u64, nodes: Vec<NodeId>) {
        *self = Self {
            number,
            running: true,
            nodes,
            ..Self::default()
        };
    }

    fn cancel(&mut self) {
        self.cancelled = true;
        if let Some(job) = &self.job {
            job.cancel();
        }
    }

    /// Returns the rows.
    fn receive(&mut self, step: Step) -> Vec<QueryEvent> {
        match step {
            Step::Started(job) => {
                if self.cancelled {
                    job.cancel();
                }
                self.job = Some(job);
            }
            Step::Refused(why) => {
                self.running = false;
                self.problem = Some(why);
            }
            Step::Lot(mut lot) => {
                lot.retain(|event| {
                    let QueryEvent::NodeDone {
                        node,
                        rows,
                        unusable,
                        unchecked,
                        end,
                    } = event
                    else {
                        return true;
                    };
                    let ended = Ended {
                        rows: *rows,
                        unusable: *unusable,
                        unchecked: unchecked.clone(),
                        end: *end,
                    };
                    self.ends.insert(node.0, ended);
                    false
                });
                return lot;
            }
            Step::Over => {
                self.running = false;
                self.job = None;
            }
        }
        Vec::new()
    }
}

#[derive(Default)]
pub struct Query {
    pub form: SearchForm,
    /// The user has to say yes to a search without conditions.
    pub asks: bool,
    pub(super) wrong: Option<String>,
    /// Whose studies the results are, when a patient and not conditions were asked for.
    pub patient: Option<PatientKey>,
    /// The user has to say yes before the nodes get to know the patient.
    pub asks_patient: bool,
    pub saved: Saved,
    /// The part with more conditions is open.
    pub more: bool,
    search: Search,
    searched: bool,
    pub rows: Vec<Row>,
    sort: Option<Sort>,
    /// The one that the part below is about and that the keys start from, one of `marked`.
    pub selected: Option<RowKey>,
    marked: HashSet<RowKey>,
    /// Where a range starts.
    anchor: Option<RowKey>,
    /// Many are to be fetched, or some that may be of another patient. The user has to say yes.
    many: bool,
    series_of: Option<RowKey>,
    series_search: Search,
    pub series: Vec<SeriesResult>,
    last: u64,
    scroll: bool,
}

const COLUMNS: [Column; 11] = [
    Column::new("Node", 84.0, 0.2),
    Column::new("Name", 130.0, 1.2),
    Column::new("ID", 78.0, 0.6),
    Column::new("Born", 98.0, 0.0),
    Column::new("Study date", 98.0, 0.0),
    Column::new("Modality", 62.0, 0.2),
    Column::new("Description", 120.0, 1.4),
    Column::new("Accession", 74.0, 0.4),
    Column::number("Series", 52.0),
    Column::number("Images", 58.0),
    Column::new("In library", 84.0, 0.0),
];

const SERIES_COLUMNS: [Column; 6] = [
    Column::number("No.", 50.0),
    Column::new("Modality", 70.0, 0.0),
    Column::new("Description", 180.0, 1.0),
    Column::new("Date", 90.0, 0.0),
    Column::number("Images", 70.0),
    Column::new("In library", 110.0, 0.3),
];

fn number(n: Option<u32>) -> String {
    n.map_or_else(String::new, |n| n.to_string())
}

/// What the library has of it.
fn local_text(local: Option<LocalCopy>) -> &'static str {
    match local {
        None => "",
        Some(l) if l.images == 0 => "",
        Some(l) => match l.complete {
            Some(true) => "Complete",
            Some(false) => "Partly",
            None => "Here",
        },
    }
}

fn local_color(local: Option<LocalCopy>) -> Color32 {
    match local.is_some_and(|l| l.complete == Some(false) || !l.is_sure()) {
        true => theme::WARN,
        false => theme::ACCENT,
    }
}

/// For a list: what the library has, or that it has the study for somebody else.
fn study_text(study: &StudyResult) -> (&'static str, Color32) {
    match local_text(study.local) {
        "" if study.other_patient => ("Other patient", theme::WARN),
        _ if study.local.is_some_and(|l| l.unknown) => ("Patient not sure", theme::WARN),
        text => (text, local_color(study.local)),
    }
}

/// Whether the library names the patient differently.
pub fn warning(study: &StudyResult) -> Option<&'static str> {
    match study.local {
        Some(l) if l.unknown => {
            Some("Too little is known here, or on the node, to be sure of the patient")
        }
        Some(l) if l.differs => Some("The library has another name, ID or birth date for it"),
        _ if study.other_patient => {
            Some("The library has a study with this UID for another patient")
        }
        _ => None,
    }
}

/// For the user, who has to see that it is the right one.
fn who(patient: &PatientKey) -> String {
    let name = display_name(&patient.name);
    let mut parts = vec![match name.trim() {
        "" => "a patient without a name".to_owned(),
        name => name.to_owned(),
    }];
    if !patient.id.trim().is_empty() {
        parts.push(format!("ID {}", patient.id.trim()));
    }
    if !patient.birth_date.trim().is_empty() {
        parts.push(format!("born {}", clear_date(&patient.birth_date)));
    }
    parts.join(", ")
}

/// The whole study.
fn request(row: &Row) -> RetrieveRequest {
    RetrieveRequest {
        study_instance_uid: row.study.study_instance_uid.clone(),
        series_instance_uid: None,
        expected: row.study.image_count,
        patient: Some(PatientKey::of(&row.study)),
    }
}

impl Row {
    fn cells(&self) -> [String; 11] {
        let s = &self.study;
        [
            self.node_name.clone(),
            display_name(&s.patient_name),
            s.patient_id.clone(),
            date(&s.patient_birth_date),
            date(&s.study_date),
            s.modalities.join(" "),
            s.description.clone(),
            s.accession_number.clone(),
            number(s.series_count),
            number(s.image_count),
            study_text(s).0.into(),
        ]
    }

    fn compare(&self, other: &Self, column: usize) -> Ordering {
        let (a, b) = (&self.study, &other.study);
        let text = |a: &str, b: &str| a.to_lowercase().cmp(&b.to_lowercase());
        match column {
            0 => text(&self.node_name, &other.node_name),
            1 => text(
                &display_name(&a.patient_name),
                &display_name(&b.patient_name),
            ),
            2 => text(&a.patient_id, &b.patient_id),
            3 => a.patient_birth_date.cmp(&b.patient_birth_date),
            4 => (&a.study_date, &a.study_time).cmp(&(&b.study_date, &b.study_time)),
            5 => a.modalities.cmp(&b.modalities),
            6 => text(&a.description, &b.description),
            7 => text(&a.accession_number, &b.accession_number),
            8 => a.series_count.cmp(&b.series_count),
            9 => a.image_count.cmp(&b.image_count),
            _ => study_text(a).0.cmp(study_text(b).0),
        }
    }

    pub fn key(&self) -> RowKey {
        (self.node, self.study.study_instance_uid.clone())
    }
}

/// How a node has answered, and in which colour that is said.
fn end_text(end: Option<&Ended>, cancelled: bool) -> (String, Color32) {
    let Some(Ended {
        rows,
        unusable,
        unchecked,
        end,
    }) = end
    else {
        return match cancelled {
            true => ("stopping".into(), theme::DIM),
            false => ("searching".into(), theme::DIM),
        };
    };
    let rows = count(*rows as usize, "result", "results");
    let (mut text, mut color) = match end {
        QueryEnd::Complete => (rows, theme::TEXT),
        QueryEnd::LimitReached => (format!("{rows}, and there are more"), theme::WARN),
        QueryEnd::Cancelled => (format!("cancelled, {rows}"), theme::DIM),
        QueryEnd::Failed(why) => (format!("{why}, {rows}"), theme::ERROR),
    };
    if !unchecked.is_empty() {
        text += &format!(", not all checked for: {}", conditions::names(unchecked));
        color = match color {
            theme::ERROR => theme::ERROR,
            _ => theme::WARN,
        };
    }
    if *unusable > 0 {
        text += &format!(", {unusable} without a valid UID left out");
        color = match color {
            theme::ERROR => theme::ERROR,
            _ => theme::WARN,
        };
    }
    (text, color)
}

impl Query {
    // Commands, used by the widgets, the tests and `--flow`.

    /// Nodes that the next search asks.
    pub fn nodes(&self, common: &Common, cx: &FeatureContext) -> Vec<NodeId> {
        let left_out = &cx.settings.pacs.nodes_left_out;
        let nodes = common.nodes.iter().filter(|n| n.config.for_query);
        let nodes = nodes.filter(|n| !left_out.contains(&n.id.0));
        nodes.map(|n| n.id).collect()
    }

    /// Lists what one node has, as far as the limit goes. The other nodes are no longer chosen,
    /// which is to be seen.
    pub fn browse(&mut self, node: NodeId, common: &Common, cx: &mut FeatureContext) {
        let others = common.nodes.iter().filter(|n| n.id != node);
        cx.settings.pacs.nodes_left_out = others.map(|n| n.id.0).collect();
        cx.services.ask(Request::SaveSettings);
        self.form = SearchForm::default();
        self.search(common, cx, true);
    }

    /// Searches, or asks first when there is no condition. `sure` is the answer to that.
    pub fn search(&mut self, common: &Common, cx: &FeatureContext, sure: bool) {
        self.asks = false;
        self.wrong = None;
        let nodes = self.nodes(common, cx);
        if nodes.is_empty() {
            self.wrong = Some("Choose at least one node.".into());
            return;
        }
        let search = match self.form.read(cx.settings.pacs.limit) {
            Ok(search) => search,
            Err(e) => {
                self.wrong = Some(e);
                return;
            }
        };
        if is_everything(&search) && !sure {
            self.asks = true;
            return;
        }
        (self.patient, self.asks_patient) = (None, false);
        let number = self.begin(&nodes);
        common.link.ask(move |service, post| {
            let start = |s: &PacsService| s.query(&nodes, &search);
            begin(service, post, number, start);
        });
    }

    fn begin(&mut self, nodes: &[NodeId]) -> u64 {
        self.last += 1;
        self.searched = true;
        self.search.begin(self.last, nodes.to_vec());
        self.rows.clear();
        self.select(None);
        self.last
    }

    /// Looks for the studies of a patient. The fields show what is asked. Nodes get to know who
    /// is looked for, so the user says yes to each of them once, and again when it is at another
    /// address.
    pub fn look_for(&mut self, patient: PatientKey, common: &Common, cx: &mut FeatureContext) {
        // What was found for somebody else goes away, also when this one is not looked for.
        self.search = Search::default();
        self.rows.clear();
        self.select(None);
        self.searched = false;
        (self.asks, self.wrong) = (false, None);
        (self.patient, self.asks_patient) = (None, false);
        self.form = SearchForm::default();
        let search = match patient.search(cx.settings.pacs.limit) {
            Ok(search) => search,
            Err(_) => {
                let why = "This patient has no ID, and not both name and birth date. Others would \
                           be found.";
                self.wrong = Some(why.into());
                return;
            }
        };
        self.form = SearchForm::of(&search);
        self.patient = Some(patient);
        let nodes = self.nodes(common, cx);
        let known = |id: &NodeId| {
            let node = common.nodes.iter().find(|n| n.id == *id);
            let allowed = &cx.settings.pacs.patient_nodes;
            node.is_some_and(|n| allowed.contains(&Destination::of(n)))
        };
        match !nodes.is_empty() && nodes.iter().all(known) {
            true => self.ask_for_patient(common, cx),
            false => self.asks_patient = true,
        }
    }

    /// The user has said yes to the nodes that are chosen now.
    pub fn ask_for_patient(&mut self, common: &Common, cx: &mut FeatureContext) {
        let nodes = self.nodes(common, cx);
        let Some(patient) = self.patient.clone().filter(|_| !nodes.is_empty()) else {
            return;
        };
        self.asks_patient = false;
        let chosen = common.nodes.iter().filter(|n| nodes.contains(&n.id));
        let chosen: Vec<Destination> = chosen.map(Destination::of).collect();
        let allowed = &mut cx.settings.pacs.patient_nodes;
        if chosen.iter().any(|c| !allowed.contains(c)) {
            // An old address of the same node is not one that was agreed to for later.
            allowed.retain(|a| !chosen.iter().any(|c| c.node == a.node));
            allowed.extend(chosen);
            cx.services.ask(Request::SaveSettings);
        }
        let number = self.begin(&nodes);
        let limit = cx.settings.pacs.limit;
        common.link.ask(move |service, post| {
            begin(service, post, number, |s| {
                s.query_patient(&nodes, &patient, limit)
            });
        });
    }

    /// Before the name of a patient goes to nodes that did not get one before.
    fn patient_question(&mut self, ui: &mut Ui, common: &Common, cx: &mut FeatureContext) {
        let nodes = self.nodes(common, cx);
        let names: Vec<String> = nodes.iter().map(|n| common.node_name(*n)).collect();
        let Some(patient) = self.patient.as_ref().filter(|_| !common.nodes.is_empty()) else {
            return;
        };
        let who = who(patient);
        if nodes.is_empty() {
            let text = format!("Choose above which nodes are asked for the studies of {who}.");
            ui.colored_label(theme::WARN, text);
            return;
        }
        let text = format!(
            "Ask {} for all studies of {who}? They get to know who is looked for. Choose above \
             if not all of them are to be asked.",
            names.join(", ")
        );
        let yes = match names.as_slice() {
            [one] => format!("Ask {one}"),
            some => format!("Ask {} nodes", some.len()),
        };
        match question(ui, &text, &yes) {
            Answered::Yes => self.ask_for_patient(common, cx),
            Answered::No => (self.asks_patient, self.patient) = (false, None),
            Answered::NotYet => {}
        }
    }

    pub fn cancel(&mut self) {
        self.search.cancel();
    }

    pub fn is_running(&self) -> bool {
        self.search.running || self.series_search.running
    }

    /// How a node has answered the last search.
    pub fn ended(&self, node: NodeId) -> Option<Ended> {
        self.search.ends.get(&node.0).cloned()
    }

    /// What is wrong with the search as a whole.
    pub fn problem(&self) -> Option<&str> {
        self.wrong.as_deref().or(self.search.problem.as_deref())
    }

    pub fn select(&mut self, key: Option<RowKey>) {
        self.marked = key.iter().cloned().collect();
        self.anchor.clone_from(&key);
        self.look_at(key);
    }

    fn look_at(&mut self, key: Option<RowKey>) {
        self.many = false;
        if self.selected != key {
            self.close_series();
            self.selected = key;
        }
    }

    /// With Ctrl: this one too, or no longer.
    pub fn toggle(&mut self, key: RowKey) {
        if !self.marked.remove(&key) {
            self.marked.insert(key.clone());
        }
        self.anchor = Some(key.clone());
        // What is said below is about what is selected.
        let left = match self.marked.contains(&key) {
            true => Some(key),
            false => self.marked().last().map(Row::key),
        };
        self.look_at(left);
    }

    /// With Shift: everything from the last click to this row. With `add` the others stay.
    pub fn select_to(&mut self, row: usize, add: bool) {
        let Some(key) = self.rows.get(row).map(Row::key) else {
            return;
        };
        let from = self.anchor.as_ref();
        let from = from.and_then(|a| self.rows.iter().position(|r| r.key() == *a));
        let from = from.unwrap_or(row);
        if !add {
            self.marked.clear();
        }
        let range = &self.rows[from.min(row)..=from.max(row)];
        self.marked.extend(range.iter().map(Row::key));
        if self.anchor.is_none() {
            self.anchor = Some(key.clone());
        }
        self.look_at(Some(key));
    }

    pub fn select_all(&mut self) {
        self.many = false;
        self.marked = self.rows.iter().map(Row::key).collect();
        if self.selected.is_none() {
            self.look_at(self.rows.first().map(Row::key));
        }
    }

    /// In the order of the list.
    pub fn marked(&self) -> impl Iterator<Item = &Row> {
        self.rows.iter().filter(|r| self.marked.contains(&r.key()))
    }

    /// What of the selected studies is not whole in the library, or all when everything is.
    fn wanted(&self) -> Vec<&Row> {
        let whole = |r: &&Row| {
            let local = r.study.local.as_ref();
            local.is_some_and(|l| l.complete == Some(true) && l.is_sure())
        };
        let missing: Vec<&Row> = self.marked().filter(|r| !whole(r)).collect();
        match missing.is_empty() {
            true => self.marked().collect(),
            false => missing,
        }
    }

    /// Fetches all selected studies, or asks when they are many. `sure` is the answer.
    pub fn fetch_selected(&mut self, common: &Common, retrieves: &mut Retrieves, sure: bool) {
        let wanted = self.wanted();
        let doubtful = wanted.iter().any(|r| !r.doubts.is_empty());
        if (wanted.len() > MANY || (doubtful && wanted.len() > 1)) && !sure {
            self.many = true;
            return;
        }
        for row in wanted {
            retrieves.start(common, row.node, request(row), false);
        }
        self.many = false;
    }

    fn close_series(&mut self) {
        // This also cancels a query under way.
        self.series_search = Search::default();
        self.series_of = None;
        self.series.clear();
    }

    /// Asks the node for the series of the selected study.
    pub fn show_series(&mut self, common: &Common) {
        let Some((node, uid)) = self.selected.clone() else {
            return;
        };
        self.close_series();
        self.last += 1;
        self.series_search.begin(self.last, vec![node]);
        self.series_of = self.selected.clone();
        let number = self.last;
        let patient = self.selected_row().map(|r| PatientKey::of(&r.study));
        common.link.ask(move |service, post| {
            begin(service, post, number, |s| {
                s.query_series(node, &uid, patient.as_ref())
            });
        });
    }

    pub fn selected_row(&self) -> Option<&Row> {
        let (node, uid) = self.selected.as_ref()?;
        let mut rows = self.rows.iter();
        rows.find(|r| r.node == *node && r.study.study_instance_uid == *uid)
    }

    /// Fetches the selected study, or one of its series. With `open` it is also shown; when
    /// all of it is here already, nothing is fetched for that.
    pub fn fetch(
        &self,
        series: Option<&SeriesResult>,
        open: bool,
        common: &Common,
        retrieves: &mut Retrieves,
        cx: &FeatureContext,
    ) {
        let Some(row) = self.selected_row() else {
            return;
        };
        let mut what = request(row);
        if let Some(series) = series {
            what.series_instance_uid = Some(series.series_instance_uid.clone());
            what.expected = series.image_count;
        }
        let local = series.map_or(row.study.local, |s| s.local);
        if let Some(local) = local.filter(|l| open && l.complete == Some(true)) {
            if !local.is_sure() {
                return common.open_local(what, row.node);
            }
            cx.services.ask(Request::OpenStudy(local.study, None));
            return;
        }
        retrieves.start(common, row.node, what, open);
    }

    // Results

    pub fn receive(&mut self, number: u64, step: Step, common: &Common) {
        if number == self.search.number {
            for event in self.search.receive(step) {
                if let QueryEvent::Study(node, study) = event {
                    let patient = self.patient.as_ref();
                    let doubts = patient.map(|p| p.matching(&study).doubts());
                    self.rows.push(Row {
                        node,
                        node_name: common.node_name(node),
                        study,
                        doubts: doubts.unwrap_or_default(),
                    });
                }
            }
            self.sort_rows();
        } else if number == self.series_search.number {
            for event in self.series_search.receive(step) {
                if let QueryEvent::Series(_, series) = event {
                    self.series.push(*series);
                }
            }
            self.series.sort_by_key(|s| s.series_number);
        }
    }

    /// Marks what has arrived in the library.
    pub fn arrived(&mut self, what: &RetrieveRequest, here: Here) {
        let copy = |count: Option<u32>| LocalCopy {
            study: here.study,
            images: here.images,
            complete: count.map(|n| n == here.images),
            differs: here.differs,
            unknown: here.unknown,
        };
        // Two patients can have the same UID.
        let own = |r: &Row| {
            let same = |p: &PatientKey| p.matching(&r.study).is_same_study();
            r.study.study_instance_uid == what.study_instance_uid
                && what.patient.as_ref().is_none_or(same)
        };
        let shown = self.series_of.as_ref();
        let shown = self.rows.iter().find(|r| Some(&r.key()) == shown);
        let shown = shown.is_some_and(own);
        match &what.series_instance_uid {
            None => {
                for row in &mut self.rows {
                    if own(row) {
                        row.study.local = Some(copy(row.study.image_count));
                    }
                }
                let whole = |r: &Row| own(r) && r.study.image_count == Some(here.images);
                if shown && self.rows.iter().any(whole) {
                    for series in &mut self.series {
                        series.local = Some(LocalCopy {
                            study: here.study,
                            images: series.image_count.unwrap_or(1),
                            complete: Some(true),
                            differs: here.differs,
                            unknown: here.unknown,
                        });
                    }
                }
            }
            Some(_) if !shown => {}
            Some(uid) => {
                for series in &mut self.series {
                    if series.series_instance_uid == *uid {
                        series.local = Some(copy(series.image_count));
                    }
                }
            }
        }
    }

    fn sort_rows(&mut self) {
        // The latest first, until the user chooses.
        let (column, down) = self.sort.unwrap_or((4, true));
        self.rows.sort_by(|a, b| {
            let order = a.compare(b, column);
            if down { order.reverse() } else { order }
        });
    }

    fn sort_by(&mut self, column: usize) {
        let now = self.sort.unwrap_or((4, true));
        let down = matches!(column, 3 | 4 | 8 | 9);
        self.sort = Some(match now.0 == column {
            true => (column, !now.1),
            false => (column, down),
        });
        self.sort_rows();
    }

    // Drawing

    pub fn ui(
        &mut self,
        ui: &mut Ui,
        common: &Common,
        retrieves: &mut Retrieves,
        cx: &mut FeatureContext,
    ) {
        egui::Panel::top("query-form")
            .frame(theme::bar(cx.own_window).inner_margin(10))
            .show_separator_line(true)
            .show(ui, |ui| self.conditions(ui, common, cx));
        // As high as it is needed, but never higher because a study was clicked: the second
        // click has to meet the same row.
        // The buttons are there from the start where that leaves room for results.
        if !self.rows.is_empty() || ui.available_height() > ROOMY {
            let height = match self.series_of {
                Some(_) => SERIES_HEIGHT,
                None => STUDY_HEIGHT,
            };
            egui::Panel::bottom("query-study")
                .frame(theme::well().inner_margin(8))
                .exact_size(height)
                .show_separator_line(true)
                .show(ui, |ui| self.study(ui, common, retrieves, cx));
        }
        page(ui, cx.own_window, |ui| {
            self.table(ui, common, retrieves, cx);
        });
    }

    fn conditions(&mut self, ui: &mut Ui, common: &Common, cx: &mut FeatureContext) {
        let mut go = false;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(10.0, 6.0);
            let f = &mut self.form;
            for (name, text, width, example) in [
                ("Patient name", &mut f.name, 140.0, "Doe John"),
                ("Patient ID", &mut f.id, 100.0, ""),
                ("Accession number", &mut f.accession, 104.0, ""),
                ("Study description", &mut f.description, 130.0, ""),
                ("Modalities", &mut f.modalities, 84.0, "CT, MR"),
            ] {
                let response = field(ui, name, text, width, example);
                go |= response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            }
            let example = date_example();
            for (name, text) in [("From", &mut f.from), ("To", &mut f.to)] {
                let response = date_field(ui, name, text, &example);
                go |= response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            }
            named(ui, "Dates", |ui| {
                ui.horizontal(|ui| {
                    for (name, days) in [("Today", 0), ("7 days", 7), ("30 days", 30)] {
                        if button(ui, name, true).clicked() {
                            f.last_days(days);
                        }
                    }
                    if button(ui, "Any date", true).clicked() {
                        (f.from, f.to) = (String::new(), String::new());
                        f.days = None;
                    }
                    let more = ui.menu_button("More", |ui| {
                        for (name, days) in RANGES {
                            if ui.button(name).clicked() {
                                f.choose_days(days);
                            }
                        }
                    });
                    more.response
                        .widget_info(|| WidgetInfo::labeled(Role::Button, true, "More dates"));
                });
            });
            named(ui, "Results per node", |ui| {
                let limit = &mut cx.settings.pacs.limit;
                let before = *limit;
                let name = |l: Option<u32>| l.map_or("All".to_owned(), |l| format!("up to {l}"));
                ComboBox::from_id_salt("query-limit")
                    .selected_text(name(*limit))
                    .width(90.0)
                    .show_ui(ui, |ui| {
                        for l in LIMITS {
                            ui.selectable_value(limit, l, name(l));
                        }
                    });
                if *limit != before {
                    cx.services.ask(Request::SaveSettings);
                }
            });
        });
        ui.add_space(4.0);
        let boxes = |ui: &mut Ui, form: &mut SearchForm| {
            for name in BOXES {
                let mut on = form.has_modality(name);
                if ui.checkbox(&mut on, name).changed() {
                    form.set_modality(name, on);
                }
            }
        };
        if ui.available_width() >= WIDE {
            ui.horizontal_wrapped(|ui| {
                boxes(ui, &mut self.form);
                ui.separator();
                self.node_choice(ui, common, cx);
            });
            ui.add_space(4.0);
            go |= more(ui, &mut self.form, &mut self.more);
        } else {
            ui.horizontal_wrapped(|ui| boxes(ui, &mut self.form));
            ui.add_space(4.0);
            go |= more(ui, &mut self.form, &mut self.more);
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| self.node_choice(ui, common, cx));
        }
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            let ready = !common.nodes.is_empty();
            go |= main_button(ui, "Search", ready).clicked();
            if button(
                ui,
                "Cancel search",
                self.search.running && !self.search.cancelled,
            )
            .clicked()
            {
                self.cancel();
            }
            if button(ui, "Clear", self.form != SearchForm::default()).clicked() {
                self.form = SearchForm::default();
                (self.asks_patient, self.asks) = (false, false);
            }
            self.saved_menu(ui, common, cx);
            if let Some(patient) = self.patient.as_ref().filter(|_| self.searched) {
                ui.label(format!("Only studies of {}", who(patient)));
            }
            if let Some(wrong) = self.problem() {
                ui.colored_label(theme::ERROR, wrong);
            }
            for node in &self.search.nodes {
                let end = self.search.ends.get(&node.0);
                if self.search.problem.is_some() || (end.is_none() && !self.search.running) {
                    continue;
                }
                let (text, color) = end_text(end, self.search.cancelled);
                ui.colored_label(color, format!("{}: {text}", common.node_name(*node)));
            }
        });
        self.saved_ui(ui, common, cx);
        if self.asks_patient {
            self.patient_question(ui, common, cx);
        } else if self.asks {
            let nodes = self.nodes(common, cx).len();
            let most = match cx.settings.pacs.limit {
                Some(limit) => format!("Up to {limit} studies come from each."),
                None => "The number is not limited.".into(),
            };
            let text = format!(
                "There is no condition, so this asks for every study of {}. {most} \
                 It can keep the node busy.",
                count(nodes, "node", "nodes")
            );
            match question(ui, &text, "Search everything") {
                Answered::Yes => self.search(common, cx, true),
                Answered::No => self.asks = false,
                Answered::NotYet => {}
            }
        }
        if go && !common.nodes.is_empty() {
            self.search(common, cx, false);
        }
    }

    fn node_choice(&mut self, ui: &mut Ui, common: &Common, cx: &mut FeatureContext) {
        ui.colored_label(theme::DIM, "Nodes");
        let nodes: Vec<_> = common.nodes.iter().filter(|n| n.config.for_query).collect();
        if nodes.is_empty() {
            ui.label("There is no node to search yet.");
            if button(ui, "Add a node", true).clicked() {
                show(cx, SETTINGS);
            }
            return;
        }
        for node in nodes {
            let left_out = &mut cx.settings.pacs.nodes_left_out;
            let mut chosen = !left_out.contains(&node.id.0);
            if ui
                .checkbox(&mut chosen, node.config.name.as_str())
                .changed()
            {
                left_out.retain(|n| *n != node.id.0);
                if !chosen {
                    left_out.push(node.id.0);
                }
                cx.services.ask(Request::SaveSettings);
            }
            address(ui, &node.config);
            if super::form::is_plain(&node.config) {
                theme::chip(ui, "not encrypted", theme::WARN)
                    .on_hover_text("Names and images can be read on the way to this node.");
            }
            ui.add_space(6.0);
        }
    }

    fn table(
        &mut self,
        ui: &mut Ui,
        common: &Common,
        retrieves: &mut Retrieves,
        cx: &mut FeatureContext,
    ) {
        ui.painter().rect_filled(ui.max_rect(), 0.0, theme::WELL);
        ui.spacing_mut().item_spacing.y = 0.0;
        let places = places(&COLUMNS, ui.max_rect().left(), row_width(ui));
        let sort = self.sort.unwrap_or((4, true));
        if let Some(column) = header(ui, &COLUMNS, &places, Some(sort)) {
            self.sort_by(column);
        }
        let body = ui.available_rect_before_wrap();
        if self.rows.is_empty() {
            let (title, detail) = match () {
                _ if self.search.running => ("Searching", ""),
                _ if self.searched => (
                    "Nothing was found",
                    "The line above says how each node has answered.",
                ),
                _ => (
                    "Search for studies on other systems",
                    "Type what you know. * stands for any text.\nA name begins with the last name.",
                ),
            };
            theme::notice(ui, body, title, detail, theme::DIM);
            return;
        }
        if cx.keys && !self.asks {
            self.keys(ui, common, retrieves, cx);
        }
        let mut area = ScrollArea::vertical()
            .id_salt("query-rows")
            .auto_shrink([false, false]);
        if std::mem::take(&mut self.scroll)
            && let Some(key) = &self.selected
            && let Some(at) = self.rows.iter().position(|r| r.key() == *key)
        {
            let id = ui.make_persistent_id(egui::IdSalt::new("query-rows"));
            let now = egui::scroll_area::State::load(ui.ctx(), id);
            let offset = now.map_or(0.0, |s| s.clamped_offset().y);
            let top = at as f32 * theme::ROW;
            let least = top + theme::ROW - body.height();
            area = area.vertical_scroll_offset(offset.clamp(least.max(0.0), top.max(least)));
        }
        let mut select = None;
        let mut open = false;
        let (mut menu_on, mut fetch) = (None, None);
        area.show_rows(ui, theme::ROW, self.rows.len(), |ui, visible| {
            let first = visible.start;
            for (i, r) in self.rows[visible].iter().enumerate() {
                let selected = self.marked.contains(&r.key());
                let mut cells = r.cells().map(|c| (c, theme::TEXT));
                cells[10].1 = study_text(&r.study).1;
                if !r.doubts.is_empty() {
                    cells[1].1 = theme::WARN;
                }
                let uid = &r.study.study_instance_uid;
                if let Some(running) = retrieves.latest(r.node, uid, None)
                    && running.is_running()
                {
                    cells[10] = ("Retrieving".into(), theme::ACCENT);
                }
                let response = row(ui, &COLUMNS, &places, &cells, selected, Sense::click());
                if response.clicked() {
                    select = Some(first + i);
                }
                open |= response.double_clicked();
                if response.secondary_clicked() && !selected {
                    menu_on = Some(r.key());
                }
                response.context_menu(|ui| {
                    if ui.button("Retrieve").clicked() {
                        fetch = Some(false);
                    }
                    let one = self.marked.len() < 2;
                    if ui
                        .add_enabled(one, Button::new("Retrieve and open"))
                        .clicked()
                    {
                        fetch = Some(true);
                    }
                    let ask = Button::new(feature::QUERY_PATIENT);
                    if ui.add_enabled(one, ask).clicked() {
                        let command = Command::QueryPatient(PatientKey::of(&r.study));
                        cx.services.ask(Request::To(Kind::Pacs, command));
                    }
                });
            }
        });
        // The menu is about the row that it was opened on.
        if menu_on.is_some() {
            self.select(menu_on);
        }
        match fetch {
            Some(true) => self.fetch(None, true, common, retrieves, cx),
            Some(false) => self.fetch_selected(common, retrieves, false),
            None => {}
        }
        let held = ui.input(|i| i.modifiers);
        if let Some(row) = select {
            let key = self.rows[row].key();
            match (held.shift, held.command) {
                (true, add) => self.select_to(row, add),
                (_, true) => self.toggle(key),
                _ => self.select(Some(key)),
            }
        }
        if open && !held.shift && !held.command {
            self.fetch(None, true, common, retrieves, cx);
        }
    }

    fn keys(&mut self, ui: &Ui, common: &Common, retrieves: &mut Retrieves, cx: &FeatureContext) {
        // Fields, and buttons that somebody went to with Tab, keep their keys.
        if ui.memory(|m| m.focused().is_some()) || Popup::is_any_open(ui.ctx()) {
            return;
        }
        let pressed = |modifiers, key| ui.input_mut(|i| i.consume_key(modifiers, key));
        let now = self.selected.as_ref();
        let now = now.and_then(|key| self.rows.iter().position(|r| r.key() == *key));
        let last = self.rows.len() - 1;
        let page = (ui.available_height() / theme::ROW).max(2.0) as usize - 1;
        let to = |key| match (now, key) {
            (_, Key::Home) => 0,
            (_, Key::End) => last,
            (None, _) => 0,
            (Some(i), Key::ArrowDown) => (i + 1).min(last),
            (Some(i), Key::ArrowUp) => i.saturating_sub(1),
            (Some(i), Key::PageDown) => (i + page).min(last),
            (Some(i), _) => i.saturating_sub(page),
        };
        for key in [
            Key::ArrowDown,
            Key::ArrowUp,
            Key::PageDown,
            Key::PageUp,
            Key::Home,
            Key::End,
        ] {
            // The one with more modifiers first, because the other matches as well.
            if pressed(Modifiers::SHIFT, key) {
                self.select_to(to(key), false);
            } else if pressed(Modifiers::NONE, key) {
                self.select(Some(self.rows[to(key)].key()));
            } else {
                continue;
            }
            self.scroll = true;
            break;
        }
        if pressed(Modifiers::COMMAND, Key::A) {
            self.select_all();
        }
        if self.marked.is_empty() {
            return;
        }
        let enter = pressed(Modifiers::NONE, Key::Enter);
        if enter && self.marked.len() == 1 {
            self.fetch(None, true, common, retrieves, cx);
        } else if enter || pressed(Modifiers::NONE, Key::Space) {
            // Several come without being opened.
            self.fetch_selected(common, retrieves, false);
        }
    }

    /// The selected study and its series.
    fn study(
        &mut self,
        ui: &mut Ui,
        common: &Common,
        retrieves: &mut Retrieves,
        cx: &mut FeatureContext,
    ) {
        let Some(r) = self.selected_row().cloned() else {
            ui.horizontal(|ui| {
                ui.set_min_height(theme::CONTROL);
                let text = "Select a study to retrieve it or to see its series";
                ui.colored_label(theme::DIM, text);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    main_button(ui, "Retrieve and open", false);
                    button(ui, "Retrieve", false);
                    button(ui, "Show series", false);
                });
            });
            return;
        };
        if self.marked.len() != 1 {
            self.several(ui, common, retrieves);
            return;
        }
        let uid = r.study.study_instance_uid.clone();
        let mut fetch = None;
        let mut ask_series = false;
        ui.horizontal(|ui| {
            title(ui, &display_name(&r.study.patient_name));
            ui.colored_label(theme::DIM, format!("on {}", r.node_name));
            if let Some(node) = common.nodes.iter().find(|n| n.id == r.node) {
                address(ui, &node.config);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let running = retrieves.running(r.node, &uid, None).is_some();
                let here = r.study.local.is_some_and(|l| l.complete == Some(true));
                let text = if here { "Open" } else { "Retrieve and open" };
                if main_button(ui, text, !running).clicked() {
                    fetch = Some((None, true));
                }
                if button(ui, "Retrieve", !running).clicked() {
                    fetch = Some((None, false));
                }
                ask_series = button(ui, "Show series", !self.series_search.running).clicked();
            });
        });
        self.transfer(ui, &r, common, retrieves, cx);
        if self.series_of.is_none() {
            hint(
                ui,
                "The series are asked for only when you want to see them.",
            );
        } else {
            ui.spacing_mut().item_spacing.y = 0.0;
            let places = places(&SERIES_COLUMNS, ui.max_rect().left(), row_width(ui) - 90.0);
            header(ui, &SERIES_COLUMNS, &places, None);
            if let Some((text, color)) = self.series_state(r.node) {
                ui.colored_label(color, text);
            }
            ScrollArea::vertical()
                .id_salt("query-series")
                .auto_shrink([false, false])
                .show_rows(ui, theme::ROW, self.series.len(), |ui, visible| {
                    for s in &self.series[visible] {
                        if let Some(open) = series_row(ui, s, &r, &places, retrieves) {
                            fetch = Some((Some(s.clone()), open));
                        }
                    }
                });
        }
        if ask_series {
            self.show_series(common);
        }
        if let Some((series, open)) = fetch {
            self.fetch(series.as_ref(), open, common, retrieves, cx);
        }
    }

    /// Instead of [`Self::study`] when another number than one is selected.
    fn several(&mut self, ui: &mut Ui, common: &Common, retrieves: &mut Retrieves) {
        let all = self.marked.len();
        let wanted = self.wanted();
        let (n, whole) = (wanted.len(), all - wanted.len());
        let idle = |r: &&Row| {
            let last = retrieves.latest(r.node, &r.study.study_instance_uid, None);
            !last.is_some_and(Retrieve::is_running)
        };
        let ready = wanted.iter().any(&idle);
        let doubtful = wanted.iter().filter(|r| !r.doubts.is_empty()).count();
        let images: u32 = wanted.iter().filter_map(|r| r.study.image_count).sum();
        let studies = |n| count(n, "study", "studies");
        let mut fetch = None;
        ui.horizontal(|ui| {
            title(ui, &format!("{} selected", studies(all)));
            if whole > 0 {
                let text = format!("{whole} of them already whole in the library");
                ui.colored_label(theme::DIM, text);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let text = format!("Retrieve {}", studies(n));
                if main_button(ui, &text, ready).clicked() {
                    fetch = Some(false);
                }
            });
        });
        if self.many {
            // On the place of the line below, where one looks after the click.
            ui.horizontal(|ui| {
                let text = match doubtful {
                    0 => format!("Retrieve all {}, {images} images?", studies(n)),
                    d => format!(
                        "Retrieve all {}? {d} of them may be of another patient.",
                        studies(n)
                    ),
                };
                ui.colored_label(theme::WARN, text);
                if button(ui, "Cancel", true).clicked() {
                    self.many = false;
                }
                if button(ui, "Retrieve them", true).clicked() {
                    fetch = Some(true);
                }
            });
        } else {
            let running = self.marked().filter(|r| !idle(r)).count();
            let text = match running {
                0 => format!(
                    "{}. The space bar retrieves them.",
                    count(images as usize, "image", "images")
                ),
                n => format!("{} on the way. \"Transfers\" shows each.", studies(n)),
            };
            hint(ui, &text);
        }
        if let Some(sure) = fetch {
            self.fetch_selected(common, retrieves, sure);
        }
    }

    fn series_state(&self, node: NodeId) -> Option<(String, Color32)> {
        if let Some(problem) = &self.series_search.problem {
            return Some((problem.clone(), theme::ERROR));
        }
        let end = self.series_search.ends.get(&node.0);
        let fine = end.is_some_and(|e| e.end == QueryEnd::Complete && e.unusable == 0);
        (!fine || self.series.is_empty()).then(|| end_text(end, self.series_search.cancelled))
    }

    /// How the last retrieve of this study goes.
    fn transfer(
        &self,
        ui: &mut Ui,
        r: &Row,
        common: &Common,
        retrieves: &mut Retrieves,
        cx: &FeatureContext,
    ) {
        let uid = &r.study.study_instance_uid;
        let mut list = retrieves.list.iter_mut().rev();
        let last = list.find(|t| t.node == r.node && t.what.study_instance_uid == *uid);
        ui.horizontal(|ui| {
            ui.set_min_height(theme::CONTROL);
            let Some(last) = last else {
                let c = |n, one, many| count(n as usize, one, many);
                let parts = [
                    r.study.series_count.map(|n| c(n, "series", "series")),
                    r.study.image_count.map(|n| c(n, "image", "images")),
                ];
                ui.label(parts.into_iter().flatten().collect::<Vec<_>>().join(", "));
                if let Some(local) = r.study.local {
                    let n = count(local.images as usize, "image", "images");
                    let text = format!("{}: {n} in the library", local_text(Some(local)));
                    ui.colored_label(local_color(Some(local)), text);
                }
                if !r.doubts.is_empty() {
                    let doubts = r.doubts.join(", ");
                    let text = format!("Perhaps of another patient: it has {doubts}.");
                    ui.colored_label(theme::WARN, text);
                }
                if let Some(text) = warning(&r.study) {
                    ui.colored_label(theme::WARN, text);
                }
                if !r.study.unchecked.is_empty() {
                    let names = conditions::names(&r.study.unchecked);
                    let text = format!("The node does not say that it meets: {names}");
                    ui.colored_label(theme::WARN, text);
                }
                return;
            };
            let (text, bad) = last.text();
            if last.is_running() {
                theme::progress(ui, 140.0, last.fraction());
            }
            ui.colored_label(if bad { theme::ERROR } else { theme::TEXT }, text);
            if last.is_running() {
                if button(ui, "Cancel retrieve", !last.cancelled()).clicked() {
                    last.cancel();
                }
                // What is here can be looked at while the rest is on its way.
                if let Some(here) = last.here
                    && button(ui, "Open what is here", true).clicked()
                {
                    let node = (last.node, last.node_name.clone());
                    open_here(&last.what, here, node, cx, &common.post);
                }
            } else if let Some(text) = warning(&r.study).filter(|_| !last.misfiled) {
                ui.colored_label(theme::WARN, text);
            }
        });
    }
}

/// Returns whether to open it when something is to be fetched.
fn series_row(
    ui: &mut Ui,
    s: &SeriesResult,
    r: &Row,
    places: &[(f32, f32)],
    retrieves: &mut Retrieves,
) -> Option<bool> {
    let running = retrieves.running(r.node, &s.study_instance_uid, Some(&s.series_instance_uid));
    let local = match running.is_some() {
        true => ("Retrieving".into(), theme::ACCENT),
        false => (local_text(s.local).into(), local_color(s.local)),
    };
    let cells = [
        (
            s.series_number.map_or_else(String::new, |n| n.to_string()),
            theme::TEXT,
        ),
        (s.modality.clone(), theme::TEXT),
        (s.description.clone(), theme::TEXT),
        (date(&s.date), theme::TEXT),
        (number(s.image_count), theme::TEXT),
        local,
    ];
    let mut clicked = None;
    ui.horizontal(|ui| {
        let width = ui.available_width() - 90.0;
        ui.allocate_ui(egui::vec2(width, theme::ROW), |ui| {
            let response = row(ui, &SERIES_COLUMNS, places, &cells, false, Sense::click());
            if response.double_clicked() {
                clicked = Some(true);
            }
        });
        let name = format!("Retrieve series {}", cells[0].0);
        let small = egui::Button::new(RichText::new("Retrieve").size(theme::SMALL));
        let response = ui.add_enabled(running.is_none(), small);
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::Role::Button, running.is_none(), &name)
        });
        if response.clicked() {
            clicked = Some(false);
        }
    });
    clicked
}

/// On the thread of the service.
fn begin(
    service: &PacsService,
    post: &Post<Answer>,
    number: u64,
    start: impl FnOnce(&PacsService) -> viewer_pacs::Result<QueryJob>,
) {
    let mut job = match start(service) {
        Ok(job) => job,
        Err(e) => return post.send(Answer::Query(number, Step::Refused(e.to_string()))),
    };
    let events = std::mem::replace(&mut job.events, channel().1);
    // First, so that nothing comes before it.
    post.send(Answer::Query(number, Step::Started(job)));
    let answers = post.clone();
    let follow = in_lots("pacs-query", events, move |lot, over| {
        let step = if over { Step::Over } else { Step::Lot(lot) };
        answers.send(Answer::Query(number, step));
    });
    if let Err(e) = follow {
        post.send(Answer::Query(number, Step::Refused(e)));
    }
}
