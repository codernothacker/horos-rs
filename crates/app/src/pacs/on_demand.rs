//! "PACS On-Demand": studies that other nodes have of the patient who is selected.
//!
//! Nothing is asked until the user has chosen a node for it. A study that is found is not in
//! the library: it is marked wherever it is shown, and fetched when somebody opens it. Whether
//! it is of the same patient is said, not assumed.

use super::retrieve::{Here, Retrieves};
use super::service::in_lots;
use super::{Answer, Common};
use std::collections::BTreeMap;
use std::sync::mpsc::channel;
use std::time::{Duration, Instant};
use viewer_library::{StudyId, StudyRow};
use viewer_pacs::{
    LocalCopy, NodeId, PatientKey, QueryEnd, QueryEvent, QueryJob, RetrieveRequest, StudyResult,
};

/// Somebody who goes through the list does not ask for every patient on the way.
const WAIT: Duration = Duration::from_millis(500);
/// Of one patient, from each node.
const MOST: u32 = 200;

pub enum Step {
    Started(QueryJob),
    Refused(String),
    Lot(Vec<QueryEvent>),
    Over,
}

/// A study that is on a node and not here, or not surely as that of this patient.
#[derive(Clone, Debug, PartialEq)]
pub struct Distant {
    pub node: NodeId,
    pub node_name: String,
    pub uid: String,
    pub date: String,
    pub time: String,
    pub modalities: Vec<String>,
    pub description: String,
    pub images: Option<u32>,
    /// The library has it, but perhaps for somebody else.
    pub here: bool,
    /// Why it may be of somebody else. Empty when ID, name and birth date are the same.
    pub doubts: Vec<&'static str>,
    /// On its way, or why it did not come.
    pub transfer: Option<(String, bool)>,
}

impl Distant {
    /// The same words wherever such a study is shown.
    pub fn place(&self) -> String {
        match self.doubts.is_empty() {
            true => format!("on {}", self.node_name),
            false => format!("on {}, doubtful", self.node_name),
        }
    }

    pub fn doubt(&self) -> Option<String> {
        let doubts = self.doubts.join(", ");
        (!doubts.is_empty()).then(|| format!("Perhaps of another patient: it has {doubts}."))
    }
}

/// What the library says about a study that it does not surely have for this patient.
fn apart(study: &StudyResult) -> Option<&'static str> {
    match study.local {
        Some(l) if l.differs => Some("other data of the patient in the library"),
        Some(l) if l.unknown => Some("too little about the patient in the library"),
        None if study.other_patient => Some("a UID that the library has for another patient"),
        _ => None,
    }
}

struct Row {
    node: NodeId,
    study: Box<StudyResult>,
    doubts: Vec<&'static str>,
}

#[derive(Default)]
pub struct OnDemand {
    /// Whose page is shown. The study is only to know the patient again.
    patient: Option<(PatientKey, Vec<NodeId>)>,
    shown: Option<StudyId>,
    /// When to ask.
    due: Option<Instant>,
    number: u64,
    job: Option<QueryJob>,
    running: bool,
    rows: Vec<Row>,
    ends: BTreeMap<i64, QueryEnd>,
    problem: Option<String>,
}

impl OnDemand {
    /// Before each frame of the study list. `nodes` is empty when this is switched off.
    pub fn look_at(&mut self, row: Option<&StudyRow>, nodes: Vec<NodeId>) {
        let row = row.filter(|_| !nodes.is_empty());
        let same = |p: &(PatientKey, Vec<NodeId>), r: &StudyRow| {
            p.1 == nodes
                && p.0.name == r.patient_name
                && p.0.id == r.patient_id
                && p.0.birth_date == r.patient_birth_date
        };
        match (row, &self.patient) {
            (None, None) => return,
            (Some(row), Some(patient)) if same(patient, row) => {
                self.shown = Some(row.id);
                return;
            }
            _ => {}
        }
        // Dropping the job ends a search under way.
        *self = Self {
            number: self.number + 1,
            ..Self::default()
        };
        if let Some(row) = row {
            let key = PatientKey {
                name: row.patient_name.clone(),
                id: row.patient_id.clone(),
                birth_date: row.patient_birth_date.clone(),
            };
            self.due = key.can_be_found().then(|| Instant::now() + WAIT);
            if self.due.is_none() {
                let why = "This patient has no ID, and not both name and birth date";
                self.problem = Some(why.into());
            }
            self.shown = Some(row.id);
            self.patient = Some((key, nodes));
        }
    }

    /// Asks when it is time. Returns how long that is still, when it is not.
    pub fn go_on(&mut self, common: &Common) -> Option<Duration> {
        let due = self.due?;
        let left = due.saturating_duration_since(Instant::now());
        if !left.is_zero() {
            return Some(left);
        }
        self.due = None;
        let (key, nodes) = self.patient.clone()?;
        let number = self.number;
        self.running = true;
        common.link.ask(move |service, post| {
            let send = move |post: &crate::tasks::Post<Answer>, step| {
                post.send(Answer::OnDemand(number, step));
            };
            let mut job = match service.query_patient(&nodes, &key, Some(MOST)) {
                Ok(job) => job,
                Err(e) => return send(post, Step::Refused(e.to_string())),
            };
            let events = std::mem::replace(&mut job.events, channel().1);
            send(post, Step::Started(job));
            let answers = post.clone();
            let follow = in_lots("pacs-on-demand", events, move |lot, over| {
                let step = if over { Step::Over } else { Step::Lot(lot) };
                send(&answers, step);
            });
            if let Err(e) = follow {
                send(post, Step::Refused(e));
            }
        });
        None
    }

    pub fn receive(&mut self, number: u64, step: Step) {
        // An answer for another patient ends here, and so does its search.
        if number != self.number {
            return;
        }
        match step {
            Step::Started(job) => self.job = Some(job),
            Step::Refused(why) => (self.problem, self.running) = (Some(why), false),
            Step::Over => (self.job, self.running) = (None, false),
            Step::Lot(lot) => {
                for event in lot {
                    match event {
                        QueryEvent::Study(node, study) => self.add(node, study),
                        QueryEvent::NodeDone { node, end, .. } => {
                            self.ends.insert(node.0, end);
                        }
                        QueryEvent::Series(..) => {}
                    }
                }
            }
        }
    }

    fn add(&mut self, node: NodeId, study: Box<StudyResult>) {
        let Some((key, _)) = &self.patient else {
            return;
        };
        let matching = key.matching(&study);
        if !matching.is_plausible() {
            return;
        }
        let mut doubts = matching.doubts();
        if let Some(more) = apart(&study) {
            doubts.push(more);
        }
        let row = Row {
            node,
            study,
            doubts,
        };
        let uid = &row.study.study_instance_uid;
        // From several nodes the one with the most images.
        let mut same = self.rows.iter_mut();
        match same.find(|r| r.study.study_instance_uid == *uid) {
            Some(old) if old.study.image_count >= row.study.image_count => {}
            Some(old) => *old = row,
            None => self.rows.push(row),
        }
    }

    /// The library has it now, and the list of the patient shows it, when it is of this one.
    pub fn arrived(&mut self, what: &RetrieveRequest, here: Here) {
        let mut rows = self.rows.iter_mut();
        let Some(row) = rows.find(|r| r.study.study_instance_uid == what.study_instance_uid) else {
            return;
        };
        let new = row.study.local.is_none();
        row.study.local = Some(LocalCopy {
            study: here.study,
            images: here.images,
            complete: row.study.image_count.map(|n| n == here.images),
            differs: here.differs,
            unknown: here.unknown,
        });
        if let Some(more) = apart(&row.study).filter(|_| new) {
            row.doubts.push(more);
        }
    }

    /// Those that are not here, the oldest first. Also those that the library has in a way that
    /// they may be of somebody else.
    pub fn distant(&self, common: &Common, retrieves: &Retrieves) -> Vec<Distant> {
        let sure = |r: &&Row| {
            let local = r.study.local.filter(|l| l.images > 0);
            !local.is_some_and(|l| l.is_sure())
        };
        let mut all: Vec<_> = self
            .rows
            .iter()
            .filter(sure)
            .map(|r| {
                let s = &r.study;
                let latest = retrieves.latest(r.node, &s.study_instance_uid, None);
                Distant {
                    node: r.node,
                    node_name: common.node_name(r.node),
                    uid: s.study_instance_uid.clone(),
                    date: s.study_date.clone(),
                    time: s.study_time.clone(),
                    modalities: s.modalities.clone(),
                    description: s.description.clone(),
                    images: s.image_count,
                    here: s.local.is_some_and(|l| l.images > 0),
                    doubts: r.doubts.clone(),
                    transfer: latest.map(|r| r.text()),
                }
            })
            .collect();
        all.sort_by(|a, b| (&a.date, &a.time).cmp(&(&b.date, &b.time)));
        all
    }

    /// What the search says beside its results.
    pub fn note(&self, common: &Common) -> Option<(String, bool)> {
        self.patient.as_ref()?;
        if let Some(why) = &self.problem {
            return Some((format!("Other nodes were not asked: {why}"), true));
        }
        if self.running || self.due.is_some() {
            return Some(("Asking other nodes".into(), false));
        }
        let failed = self.ends.iter().filter_map(|(node, end)| match end {
            QueryEnd::Failed(why) => Some(format!("{}: {why}", common.node_name(NodeId(*node)))),
            QueryEnd::LimitReached => Some(format!(
                "{}: only the first {MOST} studies",
                common.node_name(NodeId(*node))
            )),
            _ => None,
        });
        let failed: Vec<_> = failed.collect();
        (!failed.is_empty()).then(|| (failed.join(", "), true))
    }

    pub fn settled(&self) -> bool {
        !self.running && self.due.is_none()
    }

    /// Fetches one of them and opens it. Asks first when the library has it in another way.
    pub fn open(&self, uid: &str, common: &Common, retrieves: &mut Retrieves) {
        let row = self.rows.iter().find(|r| r.study.study_instance_uid == uid);
        if let Some(row) = row {
            let what = RetrieveRequest {
                study_instance_uid: uid.into(),
                series_instance_uid: None,
                expected: row.study.image_count,
                patient: Some(PatientKey::of(&row.study)),
            };
            match row.study.local.is_some_and(|l| l.images > 0) {
                true => common.open_local(what, row.node),
                false => retrieves.start(common, row.node, what, true),
            }
        }
    }
}
