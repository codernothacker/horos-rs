//! Studies and series on their way from a node into the library.

use super::service::in_lots;
use super::{Answer, Common, doubt};
use crate::feature::{FeatureContext, Request};
use crate::tasks::Post;
use std::sync::mpsc::channel;
use std::time::{Duration, Instant};
use viewer_library::{StudyId, UnixTime};
use viewer_pacs::{
    Copies, Error, NodeId, PacsService, Reason, RetrieveCounts, RetrieveEnd, RetrieveEvent,
    RetrieveJob, RetrieveReport, RetrieveRequest,
};

/// Between two looks into the library while images arrive.
const LOOK: Duration = Duration::from_millis(500);
const MISFILED: &str = "The library has it for another patient than the node named";

pub enum Step {
    Started(RetrieveJob),
    Refused(String),
    Counts(RetrieveCounts),
    Done(RetrieveReport),
    /// Nothing more comes.
    Over,
    /// Also whether the library has the study for another patient than the one asked for.
    Here(Option<Here>, bool),
}

/// What the library has of the study now.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Here {
    pub study: StudyId,
    /// Of the study, or of the series that was asked for.
    pub images: u32,
    /// Display series.
    pub series: u32,
    /// With another name, ID or birth date than on the node.
    pub differs: bool,
    /// Nothing says whose it is.
    pub unknown: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum State {
    Waiting,
    Running,
    Refused(String),
    Ended(RetrieveEnd),
}

pub struct Retrieve {
    pub number: u32,
    pub node: NodeId,
    pub node_name: String,
    pub what: RetrieveRequest,
    pub started: UnixTime,
    pub counts: RetrieveCounts,
    pub state: State,
    /// Open the study as soon as its first series is there.
    open: bool,
    pub here: Option<Here>,
    /// The library has it only for another patient. It is not opened by itself then.
    pub misfiled: bool,
    job: Option<RetrieveJob>,
    cancelled: bool,
    /// When the library was asked last, and whether it has not answered yet.
    looked: Option<Instant>,
    looking: bool,
    look_again: bool,
}

impl Retrieve {
    pub fn is_running(&self) -> bool {
        matches!(self.state, State::Waiting | State::Running)
    }

    pub fn cancel(&mut self) {
        self.cancelled = true;
        self.open = false;
        if let Some(job) = &self.job {
            job.cancel();
        }
    }

    pub fn cancelled(&self) -> bool {
        self.cancelled
    }

    /// Whether this one brings the study, or the series if one is given.
    fn brings(&self, node: NodeId, study: &str, series: Option<&str>) -> bool {
        let own = self.what.series_instance_uid.as_deref();
        self.node == node
            && self.what.study_instance_uid == study
            && (own.is_none() || own == series)
    }

    /// The state for a list, and whether it is a problem.
    pub fn text(&self) -> (String, bool) {
        let (text, bad) = self.progress();
        match self.misfiled && !self.is_running() {
            true => (format!("{text}. {MISFILED}"), true),
            false => (text, bad),
        }
    }

    fn progress(&self) -> (String, bool) {
        let c = &self.counts;
        let of = |n: u32| match c.requested {
            Some(all) => format!("{n} of {all} images"),
            None => format!("{n} images"),
        };
        let failed = match c.failed {
            0 => String::new(),
            n => format!(", {n} failed"),
        };
        match &self.state {
            _ if self.is_running() && self.cancelled => ("Stopping".into(), false),
            State::Waiting => ("Connecting".into(), false),
            State::Running if c.received == 0 && c.failed == 0 => {
                ("Waiting for images".into(), false)
            }
            State::Running => (format!("{}{failed}", of(c.received)), c.failed > 0),
            State::Refused(why) => (why.clone(), true),
            State::Ended(RetrieveEnd::Complete) => {
                (format!("Complete, {} images", c.received), false)
            }
            State::Ended(RetrieveEnd::Cancelled) => {
                (format!("Cancelled, {} are kept", of(c.received)), false)
            }
            State::Ended(RetrieveEnd::Incomplete(why)) => (
                format!("Not complete, {}{failed}: {why}", of(c.received)),
                true,
            ),
            State::Ended(RetrieveEnd::Failed(why)) => match c.received {
                0 => (format!("Failed: {why}"), true),
                n => (format!("Failed, {} are kept{failed}: {why}", of(n)), true),
            },
        }
    }

    pub fn fraction(&self) -> Option<f32> {
        let all = self.counts.requested.filter(|n| *n > 0)?;
        Some(self.counts.received as f32 / all as f32)
    }
}

#[derive(Default)]
pub struct Retrieves {
    /// The newest is the last.
    pub list: Vec<Retrieve>,
    last: u32,
}

impl Retrieves {
    /// Does nothing when the same is already on its way, except that it may be opened then.
    pub fn start(&mut self, common: &Common, node: NodeId, what: RetrieveRequest, open: bool) {
        let running = self.running(
            node,
            &what.study_instance_uid,
            what.series_instance_uid.as_deref(),
        );
        if let Some(running) = running {
            running.open |= open;
            return;
        }
        self.last += 1;
        let number = self.last;
        self.list.push(Retrieve {
            number,
            node,
            node_name: common.node_name(node),
            started: chrono::Utc::now().timestamp(),
            counts: RetrieveCounts {
                requested: what.expected,
                ..RetrieveCounts::default()
            },
            state: State::Waiting,
            open,
            here: None,
            misfiled: false,
            job: None,
            cancelled: false,
            looked: None,
            looking: false,
            look_again: false,
            what: what.clone(),
        });
        common
            .link
            .ask(move |service, post| begin(service, post, number, node, &what));
    }

    pub fn running(
        &mut self,
        node: NodeId,
        study: &str,
        series: Option<&str>,
    ) -> Option<&mut Retrieve> {
        let mut list = self.list.iter_mut().rev();
        list.find(|r| r.is_running() && r.brings(node, study, series))
    }

    /// The latest one for a row of the query.
    pub fn latest(&self, node: NodeId, study: &str, series: Option<&str>) -> Option<&Retrieve> {
        let mut list = self.list.iter().rev();
        list.find(|r| r.brings(node, study, series))
    }

    pub fn active(&self) -> usize {
        self.list.iter().filter(|r| r.is_running()).count()
    }

    pub fn clear_ended(&mut self) {
        self.list.retain(Retrieve::is_running);
    }

    /// Returns what the library has now, for the marks in the query.
    pub fn receive(
        &mut self,
        number: u32,
        step: Step,
        cx: &FeatureContext,
        post: &Post<Answer>,
    ) -> Option<(RetrieveRequest, Here)> {
        let r = self.list.iter_mut().find(|r| r.number == number)?;
        let mut found = None;
        match step {
            Step::Started(job) => {
                if r.cancelled {
                    job.cancel();
                }
                r.job = Some(job);
                r.state = State::Running;
            }
            Step::Refused(why) => r.state = State::Refused(why),
            Step::Counts(counts) => r.counts = counts,
            Step::Done(report) => {
                r.counts = report.counts;
                r.state = State::Ended(report.end);
                r.job = None;
                r.looked = None;
            }
            Step::Over => {
                if r.is_running() {
                    r.state = State::Ended(RetrieveEnd::Failed(Reason::Internal));
                }
                r.job = None;
                return None;
            }
            Step::Here(here, others) => {
                r.looking = false;
                r.misfiled = here.is_none() && r.here.is_none() && others;
                r.here = here.or(r.here);
                found = here.map(|h| (r.what.clone(), h));
                let ready = |h: &Here| !r.is_running() || h.series > 1;
                if let Some(here) = here.filter(ready)
                    && std::mem::take(&mut r.open)
                {
                    open_here(&r.what, here, r.node_name.clone(), cx, post);
                } else if r.misfiled && !r.is_running() && std::mem::take(&mut r.open) {
                    ask(&r.what, r.node_name.clone(), cx, post);
                }
            }
        }
        let wanted = r.counts.received > 0 && (r.open || !r.is_running());
        let due = r.looked.is_none_or(|l| l.elapsed() >= LOOK);
        if std::mem::take(&mut r.look_again) || (wanted && due && found.is_none()) {
            if r.looking {
                r.look_again = true;
            } else {
                (r.looking, r.looked) = (true, Some(Instant::now()));
                look(number, r.what.clone(), cx, post.clone());
            }
        }
        found
    }
}

/// On the thread of the service.
fn begin(
    service: &PacsService,
    post: &Post<Answer>,
    number: u32,
    node: NodeId,
    what: &RetrieveRequest,
) {
    let send = |step| post.send(Answer::Retrieve(number, step));
    let mut job = match service.retrieve(node, what) {
        Ok(job) => job,
        Err(Error::ListenerOff) => {
            let why = "This node sends with C-MOVE, which needs the listener of this viewer. \
                       Turn it on in the settings, or choose C-GET for the node.";
            return send(Step::Refused(why.into()));
        }
        Err(e) => return send(Step::Refused(e.to_string())),
    };
    let events = std::mem::replace(&mut job.events, channel().1);
    // First, so that nothing comes before it.
    send(Step::Started(job));
    let answers = post.clone();
    let follow = in_lots("pacs-retrieve", events, move |lot, over| {
        let mut done = None;
        let mut counts = None;
        for event in lot {
            match event {
                RetrieveEvent::Progress(c) => counts = Some(c),
                RetrieveEvent::Done(report) => done = Some(report),
            }
        }
        let step = match (done, counts) {
            _ if over => Step::Over,
            (Some(report), _) => Step::Done(report),
            (None, Some(counts)) => Step::Counts(counts),
            (None, None) => return,
        };
        answers.send(Answer::Retrieve(number, step));
    });
    if let Err(e) = follow {
        send(Step::Refused(e));
    }
}

/// Shows it, or asks when it may be of somebody else.
pub fn open_here(
    what: &RetrieveRequest,
    here: Here,
    node_name: String,
    cx: &FeatureContext,
    post: &Post<Answer>,
) {
    match here.differs || here.unknown {
        true => ask(what, node_name, cx, post),
        false => cx.services.ask(Request::OpenStudy(here.study, None)),
    }
}

fn ask(what: &RetrieveRequest, node_name: String, cx: &FeatureContext, post: &Post<Answer>) {
    let (library, post) = (cx.services.library.clone(), post.clone());
    let uid = what.study_instance_uid.clone();
    let patient = what.patient.clone().unwrap_or_default();
    cx.services
        .tasks
        .query(move |_| post.send(doubt::look(&library, &uid, patient, node_name)));
}

/// Asks the library what is there now.
fn look(number: u32, what: RetrieveRequest, cx: &FeatureContext, post: Post<Answer>) {
    let library = cx.services.library.clone();
    cx.services.tasks.query(move |_| {
        let find = || -> viewer_library::Result<(Option<Here>, bool)> {
            // Another study that is merged into it says nothing about this one.
            let filed = Copies::filed(&library, &what.study_instance_uid)?;
            let copies = Copies::of(&filed, what.patient.as_ref());
            let row = copies.own.map(|own| library.separate_study(own));
            let Some(row) = row.transpose()?.flatten() else {
                return Ok((None, copies.other_patient));
            };
            let mut images = copies.images;
            if let Some(uid) = &what.series_instance_uid {
                let series = library.series(row.id)?.into_iter();
                let own = series
                    .filter(|s| s.merged_from.is_none() && s.series_instance_uids.contains(uid));
                images = own.map(|s| s.image_count).sum();
            }
            let here = Here {
                study: row.id,
                images,
                series: row.series_count,
                differs: copies.differs,
                unknown: copies.unknown,
            };
            Ok((Some(here), copies.other_patient))
        };
        let (here, others) = find().unwrap_or_default();
        post.send(Answer::Retrieve(number, Step::Here(here, others)));
    });
}
