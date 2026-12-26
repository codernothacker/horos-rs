//! Searches that repeat, and fetch what is new: "Auto Query / Retrieve".
//!
//! Each search runs at most once at a time, and at most two studies are fetched at the same
//! time by all of them. What the library has as a whole is not fetched again, neither is a study
//! that somebody has deleted after it was fetched. A node that fails is asked less and less
//! often, and a study that cannot be fetched as a whole is given up after some attempts, until
//! the node has another number of images. That starts anew only so many times.
//!
//! The searches and what is known about earlier attempts are in `pacs.sqlite`, by UID and a
//! hash for the patient. The list
//! of what was found is in memory only.

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::sync::{Notify, Semaphore};
use tokio::task::spawn_blocking;
use tokio::time::sleep;
use viewer_library::{StudyRow, UnixTime};
use viewer_net::CancellationToken;

use crate::db::{Db, lock, now};
use crate::error::{Error, Reason, Result};
use crate::model::*;
use crate::patient::{Copies, PatientKey};
use crate::query::{self, QueryEnd, QueryEvent, QueryJob, StudyResult, StudySearch, study_keys};
use crate::retrieve::{self, RetrieveCounts, RetrieveEnd, RetrieveEvent, RetrieveRequest};
use crate::service::Shared;

const SEARCHES: &str = "auto";
const STATES: &str = "auto-state";

const LEAST_EVERY: Duration = if cfg!(test) {
    Duration::from_millis(20)
} else {
    Duration::from_secs(60)
};
const MOST_EVERY: Duration = Duration::from_secs(7 * 86_400);
/// A program that has just been started has other things to do.
const BEGIN: i64 = if cfg!(test) { 0 } else { 15_000 };
/// A node that fails is asked at least this often, unless the search is slower anyway.
const LONGEST_PAUSE: i64 = 3_600_000;
/// For a study that could not be fetched: the first pause, doubled each time.
const STUDY_PAUSE: i64 = if cfg!(test) { 20 } else { 300_000 };
const LONGEST_STUDY_PAUSE: i64 = 6 * 3_600_000;
const ATTEMPTS: u32 = 5;
/// However often the node changes its mind about the number of images.
const MOST_TRIES: u32 = 20;
/// Studies that all searches together fetch at the same time.
const AT_ONCE: usize = 2;
const ROWS: usize = 1000;
/// What was fetched stays in the list for so long.
const STAYS: i64 = 86_400_000;
/// What no answer has had for so long is forgotten.
const FORGOTTEN: i64 = 60 * 86_400_000;
const RESULTS: u32 = 1000;
/// Studies that a search remembers something about.
const KNOWN: usize = 20_000;

/// Earlier studies of the same patient that are fetched along with a new one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Earlier {
    pub count: u32,
    /// With both, one of them is enough. With none, every study counts.
    pub same_modality: bool,
    pub same_description: bool,
}

impl Default for Earlier {
    fn default() -> Self {
        Self {
            count: 1,
            same_modality: true,
            same_description: false,
        }
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AutoConfig {
    pub name: String,
    pub enabled: bool,
    /// Where several have a study, the one with the most images counts, then the first.
    pub nodes: Vec<NodeId>,
    /// Without dates when `days` is given.
    pub search: StudySearch,
    /// Studies of so many days before today, and later ones. 0 begins today.
    pub days: Option<u32>,
    pub every: Duration,
    /// Fetch what is new, and not only list it.
    pub retrieve: bool,
    /// Studies fetched in one run. The others wait for the next one.
    pub most: u32,
    pub earlier: Option<Earlier>,
}

impl Default for AutoConfig {
    /// Off, and only listing.
    fn default() -> Self {
        Self {
            name: String::new(),
            enabled: false,
            nodes: Vec::new(),
            search: StudySearch::default(),
            days: Some(0),
            every: Duration::from_secs(600),
            retrieve: false,
            most: 20,
            earlier: None,
        }
    }
}

impl fmt::Debug for AutoConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AutoConfig")
            .field("enabled", &self.enabled)
            .field("nodes", &self.nodes)
            .field("every", &self.every)
            .field("retrieve", &self.retrieve)
            .finish_non_exhaustive()
    }
}

impl AutoConfig {
    fn check(&self) -> Result<()> {
        let wrong = |why| Err(Error::Invalid(why));
        if self.name.trim().is_empty() {
            return wrong("a search needs a name");
        }
        if self.nodes.is_empty() {
            return wrong("a search needs at least one node");
        }
        if !(LEAST_EVERY..=MOST_EVERY).contains(&self.every) {
            return wrong("a search repeats every minute at the most, and at least once a week");
        }
        if !(1..=1000).contains(&self.most) {
            return wrong("one run fetches 1 to 1000 studies");
        }
        if self.days.is_none() && self.search.is_everything() {
            return wrong("a search that repeats needs a condition, such as the days");
        }
        if self.days.is_some_and(|d| d > 36_500) {
            return wrong("there are too many days");
        }
        study_keys(&self.search).map(drop)
    }

    /// Another answer is wanted, so that what runs has to end.
    fn asks_the_same(&self, other: &Self) -> bool {
        self.nodes == other.nodes
            && self.search == other.search
            && self.days == other.days
            && self.enabled == other.enabled
            && self.retrieve == other.retrieve
    }
}

/// What happens to a study that was found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Found {
    /// Not here, or not as a whole. The search only lists.
    Listed,
    /// More was found than one run fetches, or somebody else fetches it.
    Later,
    /// A part is here, and the node had another number of images the last time: the study is
    /// probably still being made.
    Growing,
    Fetching(RetrieveCounts),
    /// All of it is here now.
    Here,
    /// It was here before and is not any more, so it is not fetched again.
    Removed,
    /// All of it has come, and the library has it for another patient than the node says, as
    /// its files do, or as somebody has corrected it here. It is not fetched again.
    OtherPatient,
    Failed {
        reason: Reason,
        /// `None` when it is not tried again before the node has another number of images.
        again: Option<UnixTime>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AutoStudy {
    pub node: NodeId,
    pub study: Box<StudyResult>,
    pub state: Found,
    /// When the search found it first.
    pub first: UnixTime,
    /// Fetched for a new study of the same patient.
    pub earlier: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AutoNode {
    pub node: NodeId,
    /// Results, and how it ended. `None` when it was not asked yet.
    pub answer: Option<(u32, QueryEnd)>,
    /// In a row.
    pub failures: u32,
    /// After failures it is not asked before this time.
    pub again: Option<UnixTime>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AutoState {
    pub running: bool,
    /// When the last run began.
    pub last: Option<UnixTime>,
    /// When the next one begins. `None` when it is switched off or everything is paused.
    pub next: Option<UnixTime>,
    pub nodes: Vec<AutoNode>,
    /// The latest first. Not what was complete in the library before.
    pub found: Vec<AutoStudy>,
    /// Found since the user looked.
    pub new: u32,
    /// Nothing could be asked, and why.
    pub problem: Option<&'static str>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AutoSearch {
    pub id: AutoId,
    pub config: AutoConfig,
    pub state: AutoState,
}

/// About a study, from earlier runs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Known {
    /// Images that the node had then.
    count: Option<u32>,
    /// It was here as a whole, with any number of images.
    done: bool,
    /// It has come, and the library has it for another patient.
    misfiled: bool,
    /// Images of all patients with its UID after that, with this number of images on the node. 0
    /// when that is not known, as in what earlier versions have stored.
    all_images: u32,
    /// All attempts without success since somebody asked by hand.
    tries: u32,
    /// Without success, with this number of images.
    attempts: u32,
    not_before: i64,
    reason: i64,
    seen: i64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Patience {
    failures: u32,
    not_before: i64,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Kept {
    last: Option<i64>,
    nodes: BTreeMap<i64, Patience>,
    /// By what [`PatientKey::traces`] gives: two patients can have the same UID.
    known: BTreeMap<String, Known>,
}

fn traces(study: &StudyResult) -> Vec<String> {
    PatientKey::of(study).traces(&study.study_instance_uid)
}

/// Two nodes can write the name of one patient differently.
fn is_same(a: &StudyResult, b: &StudyResult) -> bool {
    a.study_instance_uid == b.study_instance_uid && PatientKey::of(a).matching(b).is_same_study()
}

impl Known {
    /// All of it is still here, a part of it with another patient.
    fn is_apart(&self, study: &StudyResult) -> bool {
        self.misfiled && self.all_images > 0 && study.all_images >= self.all_images
    }

    /// Another number of images is another study in some ways.
    fn with_count(self, count: Option<u32>) -> Self {
        match self.count == count {
            true => self,
            false => Self {
                count,
                done: self.done,
                misfiled: self.misfiled,
                tries: self.tries,
                ..Self::default()
            },
        }
    }
}

impl Kept {
    fn known(&self, study: &StudyResult) -> Option<Known> {
        let traces = traces(study);
        let all = traces.iter().filter_map(|t| self.known.get(t));
        all.max_by_key(|k| k.seen).copied()
    }

    fn keep(&mut self, study: &StudyResult, known: Known) {
        let traces = traces(study).into_iter();
        self.known.extend(traces.map(|t| (t, known)));
    }

    /// Those that no answer has had for the longest time.
    fn forget_some(&mut self) {
        let Some(many) = self.known.len().checked_sub(KNOWN).filter(|n| *n > 0) else {
            return;
        };
        let mut all: Vec<_> = self
            .known
            .iter()
            .map(|(u, k)| (k.seen, u.clone()))
            .collect();
        all.sort();
        for (_, uid) in &all[..many] {
            self.known.remove(uid);
        }
    }
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Stored {
    paused: bool,
    last_id: i64,
    searches: Vec<(i64, AutoConfig)>,
}

struct Entry {
    id: i64,
    config: AutoConfig,
    kept: Kept,
    answers: HashMap<NodeId, (u32, QueryEnd)>,
    found: Vec<AutoStudy>,
    looked: i64,
    problem: Option<&'static str>,
    /// Changes with what is asked for. A run for another one changes nothing any more.
    generation: u64,
    running: Option<CancellationToken>,
    run_now: bool,
}

impl Entry {
    fn new(id: i64, config: AutoConfig, kept: Kept) -> Self {
        Self {
            id,
            config,
            kept,
            answers: HashMap::new(),
            found: Vec::new(),
            looked: 0,
            problem: None,
            generation: 0,
            running: None,
            run_now: false,
        }
    }

    /// When it is to run. The clock of the computer may have been set back.
    fn next(&self, now: i64, begin: i64) -> i64 {
        let every = self.config.every.as_millis() as i64;
        let last = self.kept.last.map_or(0, |l| l.min(now) + every);
        let base = last.max(begin);
        let waits = self.config.nodes.iter().map(|n| {
            let not_before = self.kept.nodes.get(&n.0).map_or(0, |p| p.not_before);
            // Never longer than the longest pause, whatever the clock did.
            not_before.min(now + LONGEST_PAUSE.max(every))
        });
        base.max(waits.min().unwrap_or(0))
    }

    fn state(&self, now: i64, begin: i64, paused: bool) -> AutoState {
        let active = self.config.enabled && !paused;
        AutoState {
            running: self.running.is_some(),
            last: self.kept.last.map(|t| t / 1000),
            next: active.then(|| self.next(now, begin) / 1000),
            nodes: self
                .config
                .nodes
                .iter()
                .map(|n| self.node(*n, now))
                .collect(),
            found: self.found.clone(),
            new: self
                .found
                .iter()
                .filter(|f| f.first * 1000 > self.looked)
                .count() as u32,
            problem: self.problem,
        }
    }

    fn node(&self, node: NodeId, now: i64) -> AutoNode {
        let patience = self.kept.nodes.get(&node.0).copied().unwrap_or_default();
        AutoNode {
            node,
            answer: self.answers.get(&node).copied(),
            failures: patience.failures,
            again: (patience.not_before > now).then_some(patience.not_before / 1000),
        }
    }

    fn cancel(&self) {
        if let Some(token) = &self.running {
            token.cancel();
        }
    }
}

struct Inner {
    paused: bool,
    last_id: i64,
    begin: i64,
    entries: Vec<Entry>,
}

impl Inner {
    fn entry(&mut self, id: AutoId) -> Result<&mut Entry> {
        let mut entries = self.entries.iter_mut();
        entries
            .find(|e| e.id == id.0)
            .ok_or(Error::NotFound("search"))
    }

    fn stored(&self) -> Stored {
        let searches = self.entries.iter().map(|e| (e.id, e.config.clone()));
        Stored {
            paused: self.paused,
            last_id: self.last_id,
            searches: searches.collect(),
        }
    }
}

pub(crate) struct Auto {
    inner: Mutex<Inner>,
    wake: Notify,
    slots: Semaphore,
    /// Held between the look whether a study is on its way and the start.
    starting: Mutex<()>,
}

impl Auto {
    pub fn load(db: &Db) -> Result<Self> {
        let stored: Stored = db.stored(SEARCHES)?;
        // Only a memory. Without it something is tried once more.
        let mut states: BTreeMap<i64, Kept> = db.stored(STATES).unwrap_or_default();
        let entries = stored.searches.into_iter().map(|(id, config)| {
            let kept = states.remove(&id).unwrap_or_default();
            Entry::new(id, config, kept)
        });
        Ok(Self {
            inner: Mutex::new(Inner {
                paused: stored.paused,
                last_id: stored.last_id,
                begin: now() + BEGIN,
                entries: entries.collect(),
            }),
            wake: Notify::new(),
            slots: Semaphore::new(AT_ONCE),
            starting: Mutex::default(),
        })
    }

    fn inner(&self) -> MutexGuard<'_, Inner> {
        lock(&self.inner)
    }

    pub fn all(&self) -> Vec<AutoSearch> {
        let inner = self.inner();
        let now = now();
        let search = |e: &Entry| AutoSearch {
            id: AutoId(e.id),
            config: e.config.clone(),
            state: e.state(now, inner.begin, inner.paused),
        };
        inner.entries.iter().map(search).collect()
    }

    /// Stores the searches as they are after `change`, or changes nothing.
    fn change<T>(
        &self,
        shared: &Shared,
        change: impl FnOnce(&mut Stored) -> Result<T>,
    ) -> Result<(MutexGuard<'_, Inner>, T)> {
        let inner = self.inner();
        let mut stored = inner.stored();
        let out = change(&mut stored)?;
        shared.db.store(SEARCHES, &stored)?;
        Ok((inner, out))
    }

    pub fn save(&self, shared: &Shared, id: Option<AutoId>, config: &AutoConfig) -> Result<AutoId> {
        config.check()?;
        for node in &config.nodes {
            if !shared.db.node(*node)?.config.for_query {
                return Err(Error::Invalid("this node is not used for queries"));
            }
        }
        let (mut inner, id) = self.change(shared, |stored| {
            let mut others = stored.searches.iter();
            if others.any(|(i, c)| Some(AutoId(*i)) != id && c.name == config.name) {
                return Err(Error::Invalid("another search has this name"));
            }
            match id {
                Some(id) => {
                    let mut all = stored.searches.iter_mut();
                    let old = all.find(|(i, _)| *i == id.0);
                    old.ok_or(Error::NotFound("search"))?.1 = config.clone();
                    Ok(id)
                }
                None => {
                    stored.last_id += 1;
                    stored.searches.push((stored.last_id, config.clone()));
                    Ok(AutoId(stored.last_id))
                }
            }
        })?;
        inner.last_id = inner.last_id.max(id.0);
        match inner.entry(id) {
            Ok(entry) => {
                let same = entry.config.asks_the_same(config);
                let same_rows =
                    entry.config.nodes == config.nodes && entry.config.search == config.search;
                entry.config = config.clone();
                if !same {
                    entry.cancel();
                    entry.generation += 1;
                    entry.problem = None;
                    entry.answers.clear();
                    entry.kept.nodes.clear();
                    // The new question is asked soon, and not after the rest of the old interval.
                    entry.kept.last = None;
                }
                if !same_rows {
                    entry.found.clear();
                }
            }
            Err(_) => inner
                .entries
                .push(Entry::new(id.0, config.clone(), Kept::default())),
        }
        drop(inner);
        self.wake.notify_one();
        shared.emit(Event::Auto(id));
        Ok(id)
    }

    pub fn remove(&self, shared: &Shared, id: AutoId) -> Result<()> {
        let (mut inner, ()) = self.change(shared, |stored| {
            let before = stored.searches.len();
            stored.searches.retain(|(i, _)| *i != id.0);
            match stored.searches.len() == before {
                true => Err(Error::NotFound("search")),
                false => Ok(()),
            }
        })?;
        inner.entry(id)?.cancel();
        inner.entries.retain(|e| e.id != id.0);
        drop(inner);
        self.remember(shared);
        shared.emit(Event::Auto(id));
        Ok(())
    }

    pub fn is_paused(&self) -> bool {
        self.inner().paused
    }

    pub fn pause(&self, shared: &Shared, paused: bool) -> Result<()> {
        let (mut inner, ()) = self.change(shared, |stored| {
            stored.paused = paused;
            Ok(())
        })?;
        inner.paused = paused;
        if paused {
            inner.entries.iter().for_each(Entry::cancel);
        }
        drop(inner);
        self.wake.notify_one();
        shared.emit(Event::Auto(AutoId(0)));
        Ok(())
    }

    pub fn run_now(&self, id: AutoId) -> Result<()> {
        let mut inner = self.inner();
        inner.entry(id)?.run_now = true;
        self.wake.notify_one();
        Ok(())
    }

    pub fn looked(&self, id: AutoId) {
        if let Ok(entry) = self.inner().entry(id) {
            entry.looked = now();
        }
    }

    /// Those that are to run now, and when the next one is.
    fn take_due(&self, stop: &CancellationToken) -> (Vec<Run>, Option<i64>) {
        let mut inner = self.inner();
        let (now, begin, paused) = (now(), inner.begin, inner.paused);
        let (mut due, mut next) = (Vec::new(), None::<i64>);
        for entry in inner.entries.iter_mut().filter(|e| e.running.is_none()) {
            let at = entry.next(now, begin);
            if entry.run_now || (entry.config.enabled && !paused && at <= now) {
                let cancel = stop.child_token();
                entry.running = Some(cancel.clone());
                due.push(Run {
                    id: AutoId(entry.id),
                    generation: entry.generation,
                    config: entry.config.clone(),
                    by_hand: std::mem::take(&mut entry.run_now),
                    cancel,
                    started: now,
                });
            } else if entry.config.enabled && !paused {
                next = Some(next.map_or(at, |n| n.min(at)));
            }
        }
        (due, next)
    }

    /// Changes the search that a run is for, unless it is gone or is another one now.
    fn update<T>(&self, run: &Run, change: impl FnOnce(&mut Entry) -> T) -> Option<T> {
        let mut inner = self.inner();
        let entry = inner.entry(run.id).ok()?;
        (entry.generation == run.generation).then(|| change(entry))
    }

    /// Only what helps to do less the next time, so that a failure does not matter.
    fn remember(&self, shared: &Shared) {
        let states: BTreeMap<i64, Kept> = {
            let inner = self.inner();
            let kept = inner.entries.iter().map(|e| (e.id, e.kept.clone()));
            kept.collect()
        };
        if let Err(e) = shared.db.store(STATES, &states) {
            tracing::warn!("could not store the state of the searches: {e}");
        }
    }
}

pub(crate) async fn run(shared: Arc<Shared>) {
    loop {
        let (due, next) = shared.auto.take_due(&shared.stop);
        for run in due {
            shared.emit(Event::Auto(run.id));
            let own = shared.clone();
            shared.tasks.spawn(async move {
                // Also when the run panics, or the task is dropped.
                let _ending = Ending(own.clone(), run.id);
                run.go(&own).await;
            });
        }
        // Not longer, as the clock may be set.
        let wait = next.map_or(LONGEST_PAUSE, |n| (n - now()).clamp(10, LONGEST_PAUSE / 60));
        tokio::select! {
            () = shared.stop.cancelled() => return,
            () = shared.auto.wake.notified() => {}
            () = sleep(Duration::from_millis(wait as u64)) => {}
        }
    }
}

struct Ending(Arc<Shared>, AutoId);

impl Drop for Ending {
    fn drop(&mut self) {
        if let Ok(entry) = self.0.auto.inner().entry(self.1) {
            entry.running = None;
        }
        self.0.auto.wake.notify_one();
        self.0.emit(Event::Auto(self.1));
    }
}

/// What to do with a study that a node has.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Step {
    Here,
    Fetch,
    Growing,
    Removed,
    OtherPatient,
    Wait,
    GivenUp,
}

fn step(study: &StudyResult, known: Option<&Known>, now: i64) -> Step {
    let here = study.local.map(|l| l.images).filter(|n| *n > 0);
    let same = known.filter(|k| k.count == study.image_count);
    let attempts = same.map_or(0, |k| k.attempts);
    let (done, tries) = known.map_or((false, 0), |k| (k.done, k.tries));
    let before = |k: &Known| k.done || k.misfiled;
    let enough = match (here, study.image_count) {
        (None, _) => false,
        (Some(here), Some(there)) => here >= there,
        // It is not known how many there are. Something is here, and nothing has gone wrong.
        (Some(_), None) => attempts == 0,
    };
    match same {
        _ if enough => Step::Here,
        // Nobody has deleted it.
        _ if here.is_none() && study.other_patient && known.is_some_and(before) => {
            Step::OtherPatient
        }
        // It has come as a whole, and a part of it is with another patient. When some of all that
        // was deleted, or the node has another number, it comes again.
        Some(k) if here.is_some() && k.is_apart(study) => Step::OtherPatient,
        // Whoever has removed it does not want what was added to it either.
        _ if done && here.is_none() => Step::Removed,
        _ if attempts >= ATTEMPTS || tries >= MOST_TRIES => Step::GivenUp,
        Some(k) if attempts > 0 && now < k.not_before.min(now + LONGEST_STUDY_PAUSE) => Step::Wait,
        None if here.is_some() => Step::Growing,
        _ => Step::Fetch,
    }
}

struct Run {
    id: AutoId,
    generation: u64,
    config: AutoConfig,
    by_hand: bool,
    cancel: CancellationToken,
    started: i64,
}

type Answers = (Vec<(NodeId, StudyResult)>, Vec<(NodeId, u32, QueryEnd)>);

/// Nobody looks at what is fetched by itself, so a node that ignores a condition must not lead
/// to studies that were not asked for.
fn only_checked((mut rows, mut ends): Answers) -> Answers {
    for (node, count, end) in &mut ends {
        let unsure = |r: &&(NodeId, StudyResult)| r.0 == *node && !r.1.unchecked.is_empty();
        let unsure = rows.iter().filter(unsure).count() as u32;
        if unsure > 0 {
            *count = count.saturating_sub(unsure);
            if matches!(end, QueryEnd::Complete | QueryEnd::LimitReached) {
                *end = QueryEnd::Failed(Reason::NotChecked);
            }
        }
    }
    rows.retain(|r| r.1.unchecked.is_empty());
    (rows, ends)
}

/// Waits for the end of a query.
async fn collect(job: QueryJob, cancel: &CancellationToken) -> Answers {
    let token = job.token();
    let mut all = spawn_blocking(move || {
        let (mut rows, mut ends) = (Vec::new(), Vec::new());
        for event in &job.events {
            match event {
                QueryEvent::Study(node, row) => rows.push((node, *row)),
                QueryEvent::NodeDone {
                    node, rows, end, ..
                } => ends.push((node, rows, end)),
                QueryEvent::Series(..) => {}
            }
        }
        (rows, ends)
    });
    tokio::select! {
        () = cancel.cancelled() => token.cancel(),
        done = &mut all => return done.unwrap_or_default(),
    }
    all.await.unwrap_or_default()
}

impl Run {
    async fn go(&self, shared: &Arc<Shared>) {
        let rows = match self.ask(shared).await {
            Ok(rows) => rows,
            Err(problem) => {
                shared.auto.update(self, |entry| {
                    entry.problem = Some(problem);
                    entry.kept.last = Some(self.started);
                });
                return;
            }
        };
        let fetch = shared.auto.update(self, |entry| self.sort_in(entry, rows));
        shared.auto.remember(shared);
        shared.emit(Event::Auto(self.id));
        for (node, study) in fetch.unwrap_or_default() {
            if self.cancel.is_cancelled() {
                break;
            }
            let fetched = self.fetch(shared, node, &study, false).await;
            if let (true, Some(earlier)) = (fetched, self.config.earlier) {
                self.earlier(shared, node, &study, earlier).await;
            }
            shared.auto.remember(shared);
        }
        // What was not reached.
        shared.auto.update(self, |entry| {
            for found in &mut entry.found {
                if matches!(found.state, Found::Fetching(_)) {
                    found.state = Found::Later;
                }
            }
        });
    }

    async fn ask(&self, shared: &Arc<Shared>) -> Result<Vec<(NodeId, StudyResult)>, &'static str> {
        const NO_SETTINGS: &str = "the settings cannot be read";
        let (known, wanted) = (shared.clone(), self.config.nodes.clone());
        let days = self.config.days;
        let read = spawn_blocking(move || -> Result<(Vec<NodeId>, Option<String>)> {
            let nodes = known.db.nodes()?.into_iter();
            let nodes = nodes.filter(|n| n.config.for_query && wanted.contains(&n.id));
            let from = days.map(|d| known.db.local_day(d)).transpose()?;
            Ok((nodes.map(|n| n.id).collect(), from))
        });
        let (there, from) = read
            .await
            .map_err(|_| NO_SETTINGS)?
            .map_err(|_| NO_SETTINGS)?;
        if there.is_empty() {
            return Err("none of its nodes is there any more, or used for queries");
        }
        let patience = shared.auto.update(self, |entry| {
            entry.problem = None;
            entry.kept.last = Some(self.started);
            entry.kept.nodes.clone()
        });
        let patience = patience.ok_or("the search was changed")?;
        let nodes: Vec<NodeId> = there
            .into_iter()
            .filter(|n| {
                let waits = patience.get(&n.0).map_or(0, |p| p.not_before);
                self.by_hand || waits <= self.started
            })
            .collect();
        let mut search = self.config.search.clone();
        search.limit = Some(search.limit.map_or(RESULTS, |l| l.clamp(1, RESULTS)));
        if from.is_some() {
            (search.date_from, search.date_to) = (from, None);
        }
        let job = query::studies(shared, &nodes, &search, |_| true);
        let job = job.map_err(|_| "the conditions cannot be used")?;
        let (rows, ends) = only_checked(collect(job, &self.cancel).await);
        shared.auto.update(self, |entry| {
            for (node, rows, end) in ends {
                entry.answers.insert(node, (rows, end));
                let patience = entry.kept.nodes.entry(node.0).or_default();
                match end {
                    // It has answered, and asking less often does not make it better.
                    QueryEnd::Complete
                    | QueryEnd::LimitReached
                    | QueryEnd::Failed(Reason::NotChecked) => *patience = Patience::default(),
                    QueryEnd::Cancelled => {}
                    QueryEnd::Failed(_) => {
                        patience.failures += 1;
                        patience.not_before = now() + pause(self.config.every, patience.failures);
                    }
                }
            }
        });
        Ok(rows)
    }

    /// Takes over what was found, and returns what to fetch.
    fn sort_in(
        &self,
        entry: &mut Entry,
        rows: Vec<(NodeId, StudyResult)>,
    ) -> Vec<(NodeId, StudyResult)> {
        // Each study once, from the node that has the most of it.
        let place = |n: &NodeId| self.config.nodes.iter().position(|o| o == n);
        let mut best: BTreeMap<String, Vec<(NodeId, StudyResult)>> = BTreeMap::new();
        for (node, study) in rows {
            let same = best.entry(study.study_instance_uid.clone()).or_default();
            match same.iter_mut().find(|(_, s)| is_same(s, &study)) {
                None => same.push((node, study)),
                Some((n, s)) => {
                    let better = (study.image_count, std::cmp::Reverse(place(&node)))
                        > (s.image_count, std::cmp::Reverse(place(n)));
                    if better {
                        (*n, *s) = (node, study);
                    }
                }
            }
        }
        let mut all: Vec<_> = best.into_values().flatten().collect();
        // The latest first, also when there are too many.
        let when = |s: &StudyResult| (s.study_date.clone(), s.study_time.clone());
        all.sort_by_cached_key(|(_, s)| std::cmp::Reverse(when(s)));

        let now = now();
        let mut fetch = Vec::new();
        let mut old = std::mem::take(&mut entry.found);
        for (node, study) in all {
            let mut known = entry.kept.known(&study);
            // Somebody asks for it: also what was given up is tried again.
            if let Some(known) = known.as_mut().filter(|_| self.by_hand) {
                known.tries = 0;
                if known.count.is_some() {
                    known.attempts = 0;
                }
            }
            let step = step(&study, known.as_ref(), now);
            let before = old.iter().position(|f| is_same(&f.study, &study));
            let before = before.map(|i| old.swap_remove(i));
            let mut note = match known {
                Some(k) => k.with_count(study.image_count),
                None => Known::default().with_count(study.image_count),
            };
            (note.seen, note.done) = (now, note.done || step == Step::Here);
            entry.kept.keep(&study, note);
            // One that may be of somebody else is said.
            let sure = study.local.is_some_and(|l| l.is_sure());
            if step == Step::Here && before.is_none() && sure {
                continue;
            }
            let failed = |again| Found::Failed {
                reason: Reason::from_code(note.reason),
                again,
            };
            let state = match step {
                Step::Here => Found::Here,
                Step::Removed => Found::Removed,
                Step::OtherPatient => Found::OtherPatient,
                _ if !self.config.retrieve => Found::Listed,
                Step::Growing => Found::Growing,
                Step::Wait => failed(Some(note.not_before / 1000)),
                Step::GivenUp => failed(None),
                Step::Fetch if fetch.len() < self.config.most as usize => {
                    fetch.push((node, study.clone()));
                    Found::Later
                }
                Step::Fetch => Found::Later,
            };
            let (first, earlier) = match &before {
                Some(before) => (before.first, before.earlier),
                None => (now / 1000, false),
            };
            entry.found.push(AutoStudy {
                node,
                study: Box::new(study),
                state,
                first,
                earlier,
            });
        }
        // What was fetched stays for a while, although nobody asks for its day any more.
        old.retain(|f| f.state == Found::Here && f.first * 1000 > now - STAYS);
        entry.found.append(&mut old);
        entry.found.sort_by_cached_key(|f| {
            (
                std::cmp::Reverse(f.first),
                std::cmp::Reverse(when(&f.study)),
            )
        });
        entry.found.truncate(ROWS);
        entry.kept.known.retain(|_, k| k.seen > now - FORGOTTEN);
        entry.kept.forget_some();
        fetch
    }

    fn show(
        &self,
        shared: &Shared,
        node: NodeId,
        study: &StudyResult,
        state: Found,
        earlier: bool,
    ) {
        shared.auto.update(self, |entry| {
            let mut found = entry.found.iter_mut();
            match found.find(|f| is_same(&f.study, study)) {
                Some(found) => {
                    found.state = state;
                    found.study.local = study.local.or(found.study.local);
                }
                None => entry.found.insert(
                    0,
                    AutoStudy {
                        node,
                        study: Box::new(study.clone()),
                        state,
                        first: now() / 1000,
                        earlier,
                    },
                ),
            }
        });
        shared.emit(Event::Auto(self.id));
    }

    /// Fetches a study. `true` when it is here as a whole.
    async fn fetch(
        &self,
        shared: &Arc<Shared>,
        node: NodeId,
        study: &StudyResult,
        earlier: bool,
    ) -> bool {
        let uid = &study.study_instance_uid;
        let slot = tokio::select! {
            () = self.cancel.cancelled() => return false,
            slot = shared.auto.slots.acquire() => slot,
        };
        let Ok(_slot) = slot else {
            return false;
        };
        // It may have come meanwhile.
        let copies = copies_here(shared, study).await;
        let here = copies.images;
        if here > 0 && study.image_count.is_some_and(|n| here >= n) {
            let mut study = study.clone();
            study.local = copies.local(study.image_count);
            self.show(shared, node, &study, Found::Here, earlier);
            return true;
        }
        let what = RetrieveRequest {
            study_instance_uid: uid.clone(),
            series_instance_uid: None,
            expected: study.image_count,
            patient: Some(PatientKey::of(study)),
        };
        let job = {
            let _starting = lock(&shared.auto.starting);
            match shared.fetching.has(uid) {
                true => None,
                false => Some(retrieve::start(shared, node, &what)),
            }
        };
        let end = match job {
            None => {
                self.show(shared, node, study, Found::Later, earlier);
                return false;
            }
            Some(Err(Error::ListenerOff)) => RetrieveEnd::Failed(Reason::ListenerOff),
            Some(Err(_)) => RetrieveEnd::Failed(Reason::InvalidSettings),
            Some(Ok(job)) => {
                let begun = RetrieveCounts {
                    requested: study.image_count,
                    ..RetrieveCounts::default()
                };
                self.show(shared, node, study, Found::Fetching(begun), earlier);
                self.follow(shared, node, study, job, earlier).await
            }
        };
        // What the node says about it is one thing, and what the library has another one.
        let here = match end {
            RetrieveEnd::Complete => copies_here(shared, study).await,
            _ => Copies::default(),
        };
        let whole = here.images > 0 && study.image_count.is_none_or(|n| here.images >= n);
        // All of it is there, but not all of it is with this patient. Images that somebody else
        // had before do not stand for missing ones: a retrieve is only complete when as many
        // came as the node has.
        let there = here.all_images > here.images
            && study.image_count.is_some_and(|n| here.all_images >= n);
        let misfiled = !whole && (there || (here.own.is_none() && here.other_patient));
        let state = shared.auto.update(self, |entry| {
            let mut known = entry.kept.known(study).unwrap_or_default();
            known = known.with_count(study.image_count);
            known.seen = now();
            let reason = match end {
                RetrieveEnd::Complete if whole || misfiled => {
                    (known.done, known.misfiled) = (known.done || whole, misfiled);
                    known.all_images = if misfiled { here.all_images } else { 0 };
                    known.attempts = 0;
                    entry.kept.keep(study, known);
                    return if whole {
                        Found::Here
                    } else {
                        Found::OtherPatient
                    };
                }
                RetrieveEnd::Complete => Reason::CountsDisagree,
                RetrieveEnd::Cancelled => return Found::Later,
                RetrieveEnd::Incomplete(reason) | RetrieveEnd::Failed(reason) => reason,
            };
            known.all_images = 0;
            known.attempts += 1;
            known.tries += 1;
            known.reason = reason.code();
            known.not_before = now() + study_pause(known.attempts);
            entry.kept.keep(study, known);
            Found::Failed {
                reason,
                again: (known.attempts < ATTEMPTS).then_some(known.not_before / 1000),
            }
        });
        if let Some(state) = state {
            let mut study = study.clone();
            study.local = here.local(study.image_count).or(study.local);
            self.show(shared, node, &study, state, earlier);
        }
        end == RetrieveEnd::Complete && whole
    }

    async fn follow(
        &self,
        shared: &Arc<Shared>,
        node: NodeId,
        study: &StudyResult,
        job: retrieve::RetrieveJob,
        earlier: bool,
    ) -> RetrieveEnd {
        let token = job.token();
        let latest: Arc<Mutex<RetrieveCounts>> = Arc::default();
        let (seen, counts) = (Arc::new(AtomicI64::new(0)), latest.clone());
        let tick = seen.clone();
        let mut done = spawn_blocking(move || {
            let mut end = RetrieveEnd::Failed(Reason::Internal);
            for event in &job.events {
                match event {
                    RetrieveEvent::Progress(c) => {
                        *lock(&counts) = c;
                        tick.fetch_add(1, Ordering::Relaxed);
                    }
                    RetrieveEvent::Done(report) => end = report.end,
                }
            }
            end
        });
        let mut shown = 0;
        let mut told = false;
        loop {
            tokio::select! {
                end = &mut done => return end.unwrap_or(RetrieveEnd::Failed(Reason::Internal)),
                () = self.cancel.cancelled(), if !told => {
                    token.cancel();
                    told = true;
                }
                () = sleep(Duration::from_millis(250)) => {
                    let ticks = seen.load(Ordering::Relaxed);
                    if ticks != shown {
                        shown = ticks;
                        let counts = *lock(&latest);
                        self.show(shared, node, study, Found::Fetching(counts), earlier);
                    }
                }
            }
        }
    }

    /// Fetches earlier studies of the patient from the same node. Only those that surely are of
    /// the same patient, as nobody looks at it.
    async fn earlier(
        &self,
        shared: &Arc<Shared>,
        node: NodeId,
        study: &StudyResult,
        wanted: Earlier,
    ) {
        let who = PatientKey::of(study);
        let Ok(search) = who.search(Some(RESULTS)) else {
            return;
        };
        let own = study.clone();
        let suits = move |s: &StudyResult| {
            who.matching(s).is_sure() && is_earlier(s, &own) && is_like(s, &own, wanted)
        };
        let Ok(job) = query::studies(shared, &[node], &search, suits) else {
            return;
        };
        let (rows, _) = collect(job, &self.cancel).await;
        let mut rows: Vec<StudyResult> = rows.into_iter().map(|r| r.1).collect();
        rows.sort_by(|a, b| (&b.study_date, &b.study_time).cmp(&(&a.study_date, &a.study_time)));
        rows.truncate(wanted.count as usize);
        for row in rows {
            if self.cancel.is_cancelled() {
                return;
            }
            let known = shared.auto.update(self, |entry| entry.kept.known(&row));
            if step(&row, known.flatten().as_ref(), now()) == Step::Fetch {
                self.fetch(shared, node, &row, true).await;
            }
        }
    }
}

/// What the library has of this study, and whether another patient has the same UID there.
async fn copies_here(shared: &Arc<Shared>, study: &StudyResult) -> Copies {
    let library = shared.library.clone();
    let (uid, who) = (study.study_instance_uid.clone(), PatientKey::of(study));
    let look = spawn_blocking(move || {
        let filed = Copies::filed(&library, &uid).ok()?;
        Some(Copies::of(&filed, Some(&who)))
    });
    look.await.ok().flatten().unwrap_or_default()
}

/// What a study is compared by, on a node or in the library.
#[derive(Clone, Copy)]
pub(crate) struct Kind<'a> {
    uid: &'a str,
    date: &'a str,
    time: &'a str,
    modalities: &'a [String],
    description: &'a str,
}

impl<'a> From<&'a StudyResult> for Kind<'a> {
    fn from(s: &'a StudyResult) -> Self {
        Self {
            uid: &s.study_instance_uid,
            date: &s.study_date,
            time: &s.study_time,
            modalities: &s.modalities,
            description: &s.description,
        }
    }
}

impl<'a> From<&'a StudyRow> for Kind<'a> {
    fn from(s: &'a StudyRow) -> Self {
        Self {
            uid: s.study_instance_uid.as_deref().unwrap_or_default(),
            date: &s.study_date,
            time: &s.study_time,
            modalities: &s.modalities,
            description: &s.description,
        }
    }
}

pub(crate) fn is_earlier<'a>(s: impl Into<Kind<'a>>, than: impl Into<Kind<'a>>) -> bool {
    let (s, than) = (s.into(), than.into());
    s.uid != than.uid && !s.date.is_empty() && (s.date, s.time) <= (than.date, than.time)
}

/// As in Horos: objects that come with images of any kind say nothing.
pub(crate) fn is_like<'a>(
    s: impl Into<Kind<'a>>,
    to: impl Into<Kind<'a>>,
    wanted: Earlier,
) -> bool {
    let (s, to) = (s.into(), to.into());
    let companion = |m: &String| ["SR", "SC", "PR", "KO"].contains(&m.as_str());
    let mut kinds = to.modalities.iter().filter(|m| !companion(m));
    let modality = kinds.any(|m| s.modalities.contains(m));
    let text = to.description.trim().to_lowercase();
    let description = !text.is_empty() && s.description.to_lowercase().contains(&text);
    match (wanted.same_modality, wanted.same_description) {
        (false, false) => true,
        (m, d) => (m && modality) || (d && description),
    }
}

/// Milliseconds until a node is asked again after so many failures in a row.
fn pause(every: Duration, failures: u32) -> i64 {
    let every = every.as_millis() as i64;
    let longer = every.saturating_mul(1 << failures.min(20));
    longer.min(LONGEST_PAUSE.max(every))
}

fn study_pause(attempts: u32) -> i64 {
    let longer = STUDY_PAUSE.saturating_mul(1 << attempts.saturating_sub(1).min(20));
    longer.min(LONGEST_STUDY_PAUSE)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::query::LocalCopy;
    use viewer_library::StudyId;

    fn there(images: Option<u32>, here: u32) -> StudyResult {
        StudyResult {
            study_instance_uid: "1.2".into(),
            patient_name: String::new(),
            patient_id: String::new(),
            patient_birth_date: String::new(),
            patient_sex: String::new(),
            study_date: String::new(),
            study_time: String::new(),
            study_id: String::new(),
            description: String::new(),
            accession_number: String::new(),
            modalities: Vec::new(),
            referring_physician: String::new(),
            institution: String::new(),
            series_count: None,
            image_count: images,
            local: (here > 0).then_some(LocalCopy {
                study: StudyId(1),
                images: here,
                complete: images.map(|n| n == here),
                differs: false,
                unknown: false,
            }),
            other_patient: false,
            all_images: 0,
            unchecked: Vec::new(),
        }
    }

    #[test]
    fn what_is_done_with_a_study() {
        let now = 1_000_000_000;
        let known = |count, done, attempts, wait: i64| Known {
            count,
            done,
            attempts,
            not_before: now + wait,
            ..Known::default()
        };
        for (study, known, wanted) in [
            // New, and as a whole here.
            (there(Some(5), 0), None, Step::Fetch),
            (there(None, 0), None, Step::Fetch),
            (there(Some(5), 5), None, Step::Here),
            // More than there, as when own ROIs or reports are in it.
            (there(Some(5), 6), None, Step::Here),
            (there(None, 5), None, Step::Here),
            // A part: first when the number stays.
            (there(Some(5), 3), None, Step::Growing),
            (
                there(Some(5), 3),
                Some(known(Some(4), true, 1, 9)),
                Step::Growing,
            ),
            (
                there(Some(5), 3),
                Some(known(Some(5), false, 0, 0)),
                Step::Fetch,
            ),
            // Somebody deleted it here.
            (
                there(Some(5), 0),
                Some(known(Some(5), true, 1, 0)),
                Step::Removed,
            ),
            // Also when more of it was made.
            (
                there(Some(6), 0),
                Some(known(Some(5), true, 1, 0)),
                Step::Removed,
            ),
            // Tried too often, whatever number the node says now.
            (
                there(Some(6), 0),
                Some(Known {
                    tries: MOST_TRIES,
                    ..known(Some(5), false, 1, 0)
                }),
                Step::GivenUp,
            ),
            // It has failed.
            (
                there(Some(5), 0),
                Some(known(Some(5), false, 1, 9)),
                Step::Wait,
            ),
            (
                there(Some(5), 0),
                Some(known(Some(5), false, 1, 0)),
                Step::Fetch,
            ),
            (
                there(Some(5), 2),
                Some(known(Some(5), true, 1, 9)),
                Step::Wait,
            ),
            (there(None, 2), Some(known(None, false, 1, 0)), Step::Fetch),
            (
                there(Some(5), 2),
                Some(known(Some(5), true, 5, 0)),
                Step::GivenUp,
            ),
        ] {
            assert_eq!(step(&study, known.as_ref(), now), wanted, "{known:?}");
        }
        // Somebody else has the UID here. That alone says nothing about this one.
        let mut study = there(Some(5), 0);
        study.other_patient = true;
        assert_eq!(step(&study, None, now), Step::Fetch);
        for (done, misfiled) in [(true, false), (false, true)] {
            for count in [5, 4] {
                let known = Known {
                    misfiled,
                    ..known(Some(count), done, 0, 0)
                };
                assert_eq!(step(&study, Some(&known), now), Step::OtherPatient);
            }
        }
    }

    /// Three images are with this patient, and two with another one.
    #[test]
    fn a_partly_misfiled_study_is_fetched_when_something_changes() {
        let row = |count, all_images| StudyResult {
            all_images,
            ..there(Some(count), 3)
        };
        let known = Known {
            count: Some(5),
            misfiled: true,
            all_images: 5,
            ..Known::default()
        };
        let next = |study: &StudyResult, known: &Known| step(study, Some(known), 1_000);
        assert_eq!(next(&row(5, 5), &known), Step::OtherPatient);
        // The node has one more: the first round waits, and every later one fetches.
        assert_eq!(next(&row(6, 5), &known), Step::Growing);
        let mut later = known.with_count(Some(6));
        for _ in 0..3 {
            assert_eq!(next(&row(6, 5), &later), Step::Fetch);
            later = later.with_count(Some(6));
        }
        // The other copy was deleted.
        assert_eq!(next(&row(5, 3), &known), Step::Fetch);
        // What an earlier version has stored: once more, as it does not say enough.
        let old = r#"{"count":5,"done":false,"misfiled":true,"tries":2,"attempts":0,"seen":7}"#;
        let old: Known = serde_json::from_str(old).unwrap();
        assert_eq!((old.tries, next(&row(5, 5), &old)), (2, Step::Fetch));
        // Nothing of it is with this patient: never again, with any number.
        for (count, known) in [(5, known), (6, known), (6, later), (5, old), (6, old)] {
            let study = StudyResult {
                other_patient: true,
                all_images: 5,
                ..there(Some(count), 0)
            };
            assert_eq!(next(&study, &known), Step::OtherPatient);
        }
    }

    #[test]
    fn only_so_much_is_remembered() {
        let mut kept = Kept::default();
        for n in 0..KNOWN as i64 + 5 {
            let known = Known {
                seen: 1000 - n,
                ..Known::default()
            };
            kept.known.insert(format!("1.{n}"), known);
        }
        kept.forget_some();
        assert_eq!(kept.known.len(), KNOWN);
        assert!(kept.known.contains_key("1.0"));
        assert!(!kept.known.contains_key(&format!("1.{}", KNOWN + 4)));
    }

    #[test]
    fn pauses_get_longer_up_to_a_limit() {
        let minute = Duration::from_secs(60);
        let pauses: Vec<i64> = (1..9).map(|n| pause(minute, n) / 60_000).collect();
        assert_eq!(pauses, [2, 4, 8, 16, 32, 60, 60, 60]);
        // A slow search does not become faster by failing.
        assert_eq!(pause(Duration::from_secs(86_400), 3), 86_400_000);
        assert_eq!(pause(minute, u32::MAX), LONGEST_PAUSE);
        assert_eq!(
            study_pause(u32::MAX),
            (STUDY_PAUSE << 20).min(LONGEST_STUDY_PAUSE)
        );
    }

    #[test]
    fn a_clock_that_is_set_back_does_not_stop_a_search() {
        let config = AutoConfig {
            every: Duration::from_secs(600),
            nodes: vec![NodeId(1), NodeId(2)],
            ..AutoConfig::default()
        };
        let mut entry = Entry::new(1, config, Kept::default());
        assert_eq!(entry.next(1000, 5000), 5000);
        entry.kept.last = Some(9_000_000);
        assert_eq!(entry.next(9_100_000, 0), 9_600_000);
        assert_eq!(entry.next(1000, 0), 601_000);
        // One node waits: the other one is asked in time. Both wait: the first of them.
        let waits = |t| Patience {
            failures: 1,
            not_before: t,
        };
        entry.kept.nodes.insert(1, waits(9_900_000));
        assert_eq!(entry.next(9_100_000, 0), 9_600_000);
        entry.kept.nodes.insert(2, waits(10_000_000));
        assert_eq!(entry.next(9_100_000, 0), 9_900_000);
        assert_eq!(entry.next(1000, 0), 1000 + LONGEST_PAUSE);
    }

    #[test]
    fn conditions_are_needed() {
        let good = AutoConfig {
            name: "CT".into(),
            nodes: vec![NodeId(1)],
            ..AutoConfig::default()
        };
        assert!(good.check().is_ok());
        assert!(!good.enabled && !good.retrieve);
        let wrong = |change: fn(&mut AutoConfig)| {
            let mut config = good.clone();
            change(&mut config);
            assert!(config.check().is_err());
        };
        wrong(|c| c.name = " ".into());
        wrong(|c| c.nodes.clear());
        wrong(|c| c.days = None);
        wrong(|c| c.every = Duration::ZERO);
        wrong(|c| c.every = Duration::MAX);
        wrong(|c| c.most = 0);
        wrong(|c| c.search.date_from = Some("yesterday".into()));
        wrong(|c| c.days = Some(u32::MAX));
    }

    #[test]
    fn earlier_studies_have_to_be_alike() {
        let study = |uid: &str, date: &str, kinds: &[&str], text: &str| StudyResult {
            study_instance_uid: uid.into(),
            study_date: date.into(),
            modalities: kinds.iter().map(|k| (*k).to_owned()).collect(),
            description: text.into(),
            ..there(None, 0)
        };
        let new = study("1", "20260110", &["CT", "SR"], "Thorax");
        let old = study("2", "20250110", &["MR", "SR"], "CT THORAX low dose");
        let by = |same_modality, same_description| Earlier {
            count: 1,
            same_modality,
            same_description,
        };
        assert!(is_earlier(&old, &new) && !is_earlier(&new, &old) && !is_earlier(&new, &new));
        assert!(!is_earlier(&study("3", "", &["CT"], ""), &new));
        assert!(!is_like(&old, &new, by(true, false)));
        assert!(is_like(&old, &new, by(true, true)));
        assert!(is_like(&old, &new, by(false, false)));
        assert!(!is_like(
            &old,
            &study("1", "", &["SR"], " "),
            by(true, true)
        ));
    }
}
