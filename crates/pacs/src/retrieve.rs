//! A study or series into the library, with C-GET, C-MOVE or WADO.

use std::collections::HashSet;
use std::fmt;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tokio::time::sleep;
use viewer_net::{
    CancellationToken, GetOptions, RetrieveTarget, Status, StorageConfig, SubOperations, uid,
};

use crate::db::lock;
use crate::error::{Error, Reason, Result};
use crate::model::*;
use crate::patient::PatientKey;
use crate::receive::{Intake, Source};
use crate::service::Shared;
use crate::wado;

/// With C-MOVE the last objects may still be on their way when the node says
/// that it is done.
const LATE_OBJECTS: Duration = Duration::from_secs(5);

/// What to fetch.
#[derive(Clone, PartialEq, Eq)]
pub struct RetrieveRequest {
    pub study_instance_uid: String,
    /// `None` for the whole study.
    pub series_instance_uid: Option<String>,
    /// Number of objects according to a query, to be compared as well.
    pub expected: Option<u32>,
    /// As the node named the patient, to find the study in the library afterwards: another
    /// patient can have the same UID there.
    pub patient: Option<PatientKey>,
}

impl fmt::Debug for RetrieveRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RetrieveRequest")
            .field("expected", &self.expected)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RetrieveCounts {
    /// Announced by the node, else the number from the query.
    pub requested: Option<u32>,
    /// Now safely in the library, whether new or known before.
    pub received: u32,
    /// Not sent according to the node, or not stored here.
    pub failed: u32,
    /// Sent with a warning, according to the node.
    pub warnings: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RetrieveEnd {
    /// All numbers agree and nothing has failed.
    Complete,
    /// Something is missing, or it is not known whether something is.
    Incomplete(Reason),
    /// What was received before stays in the library.
    Cancelled,
    Failed(Reason),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RetrieveReport {
    pub counts: RetrieveCounts,
    pub end: RetrieveEnd,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RetrieveEvent {
    Progress(RetrieveCounts),
    /// The last event.
    Done(RetrieveReport),
}

/// A running retrieve. Dropping it does not stop the transfer.
#[derive(Debug)]
pub struct RetrieveJob {
    pub events: Receiver<RetrieveEvent>,
    cancel: CancellationToken,
}

impl RetrieveJob {
    pub fn cancel(&self) {
        self.cancel.cancel();
    }

    pub(crate) fn token(&self) -> CancellationToken {
        self.cancel.clone()
    }

    /// Wait for the end. Not for the user interface thread.
    pub fn wait(self) -> Option<RetrieveReport> {
        self.events.iter().find_map(|e| match e {
            RetrieveEvent::Done(report) => Some(report),
            RetrieveEvent::Progress(_) => None,
        })
    }
}

/// Counts the objects of one retrieve as they are stored.
pub(crate) struct Tracker {
    pub node: NodeId,
    study_uid: String,
    series_uid: Option<String>,
    expected: Option<u32>,
    received: Mutex<HashSet<String>>,
    refused: AtomicU32,
    /// Largest total announced, plus one; 0 for none.
    announced: AtomicU32,
    failed: AtomicU32,
    warnings: AtomicU32,
    events: Sender<RetrieveEvent>,
}

impl Tracker {
    pub fn wants(&self, study_uid: &str, series_uid: &str) -> bool {
        self.study_uid == study_uid && self.series_uid.as_deref().is_none_or(|s| s == series_uid)
    }

    pub fn add(&self, sop_uid: &str, stored: bool) {
        if stored {
            lock(&self.received).insert(sop_uid.to_owned());
        } else {
            self.refused.fetch_add(1, Ordering::Relaxed);
        }
        self.progress();
    }

    /// As many objects there are.
    pub fn announce(&self, total: u32) {
        self.announced
            .fetch_max(total.saturating_add(1), Ordering::Relaxed);
        self.progress();
    }

    fn update(&self, s: SubOperations) {
        let sum = [s.remaining, s.completed, s.failed, s.warning];
        if sum.iter().any(Option::is_some) {
            let total: u32 = sum.iter().flatten().map(|n| u32::from(*n)).sum();
            self.announced.fetch_max(total + 1, Ordering::Relaxed);
        }
        for (value, counter) in [(s.failed, &self.failed), (s.warning, &self.warnings)] {
            counter.fetch_max(value.unwrap_or(0).into(), Ordering::Relaxed);
        }
        self.progress();
    }

    fn progress(&self) {
        let _ = self.events.send(RetrieveEvent::Progress(self.counts()));
    }

    fn announced(&self) -> Option<u32> {
        self.announced.load(Ordering::Relaxed).checked_sub(1)
    }

    fn counts(&self) -> RetrieveCounts {
        let (failed, refused) = (&self.failed, &self.refused);
        RetrieveCounts {
            requested: self.announced().or(self.expected),
            received: lock(&self.received).len() as u32,
            // What was refused here has failed for the node, too.
            failed: failed
                .load(Ordering::Relaxed)
                .max(refused.load(Ordering::Relaxed)),
            warnings: self.warnings.load(Ordering::Relaxed),
        }
    }

    /// Whether as many objects are here as were announced and expected.
    fn agrees(&self) -> bool {
        let received = self.counts().received;
        let numbers = [self.announced(), self.expected];
        numbers.iter().flatten().all(|n| *n == received)
    }

    /// `cancelled` by us. A node that stops by itself has not done its work.
    fn end(&self, status: Result<Status, Reason>, cancelled: bool) -> RetrieveEnd {
        let counts = self.counts();
        match status {
            Err(Reason::Cancelled) => RetrieveEnd::Cancelled,
            Ok(Status::CANCEL) if cancelled => RetrieveEnd::Cancelled,
            Err(reason) => RetrieveEnd::Failed(reason),
            Ok(status) if !status.is_accepted() => {
                let reason = Reason::Answer(status.code());
                if counts.received == 0 {
                    RetrieveEnd::Failed(reason)
                } else {
                    RetrieveEnd::Incomplete(reason)
                }
            }
            Ok(_) if counts.failed > 0 => RetrieveEnd::Incomplete(Reason::CountsDisagree),
            Ok(_) if counts.received == 0 => RetrieveEnd::Incomplete(Reason::NothingFound),
            Ok(_) if counts.requested.is_none() => RetrieveEnd::Incomplete(Reason::CountsUnknown),
            Ok(_) if !self.agrees() => RetrieveEnd::Incomplete(Reason::CountsDisagree),
            Ok(_) => RetrieveEnd::Complete,
        }
    }
}

/// Studies that are being fetched as a whole.
#[derive(Default)]
pub(crate) struct Fetching(Mutex<Vec<String>>);

impl Fetching {
    pub fn has(&self, study_uid: &str) -> bool {
        lock(&self.0).iter().any(|u| u == study_uid)
    }
}

/// Takes the study from the list, however the retrieve ends.
struct Entry(Arc<Shared>, String);

impl Drop for Entry {
    fn drop(&mut self) {
        let mut all = lock(&self.0.fetching.0);
        if let Some(at) = all.iter().position(|u| *u == self.1) {
            all.swap_remove(at);
        }
    }
}

pub(crate) fn start(
    shared: &Arc<Shared>,
    node: NodeId,
    what: &RetrieveRequest,
) -> Result<RetrieveJob> {
    let study_uid = what.study_instance_uid.clone();
    let series_uid = what.series_instance_uid.clone();
    if !uid::is_valid(&study_uid) || !series_uid.as_deref().is_none_or(uid::is_valid) {
        return Err(Error::Invalid("this is not a UID"));
    }
    let node = shared.db.node(node)?;
    if !node.config.for_query {
        return Err(Error::Invalid("this node is not used for queries"));
    }
    if node.config.retrieve == RetrieveMethod::Move {
        // It may also run for answering alone, and takes nothing then.
        let running = matches!(*lock(&shared.listener), ListenerState::Running { .. });
        if !running || !shared.db.settings()?.listener.enabled {
            return Err(Error::ListenerOff);
        }
    }
    let target = match series_uid.clone() {
        None => RetrieveTarget::Study {
            study_uid: study_uid.clone(),
        },
        Some(series_uid) => RetrieveTarget::Series {
            study_uid: study_uid.clone(),
            series_uid,
        },
    };
    let (sender, events) = channel();
    let tracker = Arc::new(Tracker {
        node: node.id,
        study_uid,
        series_uid,
        expected: what.expected,
        received: Mutex::default(),
        refused: AtomicU32::new(0),
        announced: AtomicU32::new(0),
        failed: AtomicU32::new(0),
        warnings: AtomicU32::new(0),
        events: sender.clone(),
    });
    let cancel = shared.stop.child_token();
    let entry = what.series_instance_uid.is_none().then(|| {
        lock(&shared.fetching.0).push(what.study_instance_uid.clone());
        Entry(shared.clone(), what.study_instance_uid.clone())
    });
    let spawner = shared;
    let (shared, token) = (shared.clone(), cancel.clone());
    spawner.spawn(async move {
        let entry = entry;
        let status = fetch(&shared, &node.config, &target, &tracker, &token).await;
        let report = RetrieveReport {
            end: tracker.end(status, token.is_cancelled()),
            counts: tracker.counts(),
        };
        let reason = match report.end {
            RetrieveEnd::Complete => None,
            RetrieveEnd::Cancelled => Some(Reason::Cancelled),
            RetrieveEnd::Incomplete(r) | RetrieveEnd::Failed(r) => Some(r),
        };
        let whole = matches!(report.end, RetrieveEnd::Complete | RetrieveEnd::Cancelled);
        let counts = ActivityCounts {
            ok: report.counts.received,
            warnings: report.counts.warnings,
            failed: report.counts.failed.max((!whole).into()),
            ..Default::default()
        };
        let name = Some(node.config.name.as_str());
        shared.log(name, ActivityKind::Retrieve, counts, reason);
        drop(entry);
        let _ = sender.send(RetrieveEvent::Done(report));
    });
    Ok(RetrieveJob { events, cancel })
}

async fn fetch(
    shared: &Arc<Shared>,
    node: &NodeConfig,
    target: &RetrieveTarget,
    tracker: &Arc<Tracker>,
    cancel: &CancellationToken,
) -> Result<Status, Reason> {
    if node.retrieve.is_web() {
        return wado::fetch(shared, node, target, tracker, cancel).await;
    }
    let client = shared.client(node).await?;
    let on_progress = |s| tracker.update(s);
    if node.retrieve == RetrieveMethod::Get {
        let storage = StorageConfig::new(shared.library.incoming_dir());
        let intake = Arc::new(Intake {
            shared: shared.clone(),
            source: Source::Get(tracker.clone()),
        });
        let options = GetOptions::default();
        let outcome = client.get(target, &options, storage, intake, on_progress, cancel);
        return Ok(outcome.await.map_err(|e| Reason::of(&e))?.status);
    }
    let settings = shared.db.settings().map_err(|_| Reason::Internal)?;
    lock(&shared.moves).push(tracker.clone());
    let outcome = client
        .move_to(target, &settings.ae_title, on_progress, cancel)
        .await;
    if outcome.as_ref().is_ok_and(|o| o.status.is_accepted()) {
        let start = Instant::now();
        while !tracker.agrees() && tracker.counts().failed == 0 && start.elapsed() < LATE_OBJECTS {
            tokio::select! {
                () = cancel.cancelled() => break,
                () = sleep(Duration::from_millis(50)) => {}
            }
        }
    }
    lock(&shared.moves).retain(|t| !Arc::ptr_eq(t, tracker));
    Ok(outcome.map_err(|e| Reason::of(&e))?.status)
}
