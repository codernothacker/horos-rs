//! Received objects, from the listener or C-GET, into the library.
//!
//! The answer to the sender is "success" only when the library has recorded
//! the object. Before that its origin is written down, so that routing rules
//! see it even after a crash in between.

use std::hash::{BuildHasher, RandomState};
use std::net::IpAddr;
use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tokio::task::spawn_blocking;
use viewer_library::{Received, StudyId};
use viewer_net::{IncomingObject, Status, StoreHandler, StoredObject};

use crate::db::{Arrival, lock, now};
use crate::error::Reason;
use crate::model::*;
use crate::retrieve::Tracker;
use crate::service::Shared;
use crate::values;

/// How long to wait when the watch of the library has the file.
const WATCH_WAIT: Duration = Duration::from_secs(10);

#[derive(Clone)]
pub(crate) enum Source {
    /// Whoever connects.
    Listener,
    /// The node that was asked with C-GET.
    Get(Arc<Tracker>),
}

pub(crate) struct Intake {
    pub shared: Arc<Shared>,
    pub source: Source,
}

impl StoreHandler for Intake {
    async fn begin(&self, _: &IncomingObject) -> Result<(), Status> {
        if !self.shared.disk_full.load(Ordering::Relaxed) {
            return Ok(());
        }
        let shared = self.shared.clone();
        let space = spawn_blocking(move || (shared.store.has_space)()).await;
        if space.unwrap_or(false) {
            self.shared.disk_full.store(false, Ordering::Relaxed);
            Ok(())
        } else {
            Err(Status::OUT_OF_RESOURCES)
        }
    }

    async fn stored(&self, object: StoredObject) -> Status {
        let (shared, source) = (self.shared.clone(), self.source.clone());
        let done = spawn_blocking(move || shared.take_in(&object, &source));
        done.await.unwrap_or(Status::PROCESSING_FAILURE)
    }
}

/// One object at a time for each UID, so that copies which arrive together
/// can be compared.
pub(crate) struct UidLocks {
    locks: [Mutex<()>; 64],
    hasher: RandomState,
}

impl Default for UidLocks {
    fn default() -> Self {
        Self {
            locks: std::array::from_fn(|_| Mutex::default()),
            hasher: RandomState::new(),
        }
    }
}

impl UidLocks {
    fn of(&self, uid: &str) -> &Mutex<()> {
        &self.locks[self.hasher.hash_one(uid) as usize % self.locks.len()]
    }
}

/// The nodes that a sender may be.
///
/// They have its AE title. Many devices keep the title they were delivered
/// with, so when several nodes have it the address decides: first those whose
/// host is this address, then those with a host name, which is not looked up,
/// and only then those with another address. A node with several addresses, or
/// behind a router, is so still found by its title. An address alone does not
/// count, as several systems often share one.
///
/// **This is not authentication.** Anyone can claim an AE title, and an
/// address proves little more. It only names the sender in the activity log
/// and keeps rules from sending objects back.
pub(crate) fn senders(nodes: &[Node], ae_title: &str, address: Option<IpAddr>) -> Vec<NodeId> {
    let rank = |node: &Node| {
        let host = node.config.host.trim_matches(['[', ']']);
        match (address, host.parse::<IpAddr>()) {
            // An IPv6 socket shows IPv4 addresses in another form.
            (Some(a), Ok(b)) if a.to_canonical() == b.to_canonical() => 0,
            (Some(_), Ok(_)) => 2,
            _ => 1,
        }
    };
    // One without a DICOM connection has no title, and so none that somebody could have.
    let titled = |n: &&Node| !n.config.is_web_only() && n.config.ae_title.trim() == ae_title.trim();
    let best = nodes.iter().filter(titled).map(rank).min();
    let found = nodes.iter().filter(titled);
    found
        .filter(|n| Some(rank(n)) == best)
        .map(|n| n.id)
        .collect()
}

#[derive(Debug, PartialEq)]
pub(crate) enum Taken {
    Imported(StudyId),
    Duplicate(StudyId),
    /// A known UID with other content, and what became of it.
    Conflict(StudyId, Reason),
}

impl Shared {
    pub(crate) fn take_in(&self, object: &StoredObject, source: &Source) -> Status {
        let uid = &object.object.sop_instance_uid;
        let _one = lock(self.uid_locks.of(uid));
        let ids = values::ids(&object.path);
        let (study_uid, series_uid) = match &ids {
            Some(ids) => (ids.study_uid.as_str(), ids.series_uid.as_str()),
            None => ("", ""),
        };
        let trackers: Vec<Arc<Tracker>> = match source {
            // What was not asked for is kept like anything that is sent, but does not count.
            Source::Get(t) if ids.is_none() || t.wants(study_uid, series_uid) => vec![t.clone()],
            Source::Get(_) => Vec::new(),
            Source::Listener => lock(&self.moves)
                .iter()
                .filter(|t| t.wants(study_uid, series_uid))
                .cloned()
                .collect(),
        };
        let nodes = self.db.nodes().unwrap_or_default();
        // The first one names the line in the activity log.
        let mut origins: Vec<NodeId> = Vec::new();
        match source {
            Source::Listener => {
                let address = object.object.peer_address.map(|a| a.ip());
                origins = senders(&nodes, &object.object.peer_ae, address);
            }
            Source::Get(tracker) => origins.push(tracker.node),
        }
        for tracker in &trackers {
            if !origins.contains(&tracker.node) {
                origins.push(tracker.node);
            }
        }
        let node = origins.first().and_then(|id| {
            let node = nodes.iter().find(|n| n.id == *id);
            node.map(|n| n.config.name.as_str())
        });

        let taken = self.record(object, study_uid, ids.is_some(), &origins);
        let mut counts = ActivityCounts::default();
        let (status, reason) = match &taken {
            Ok(taken) => {
                counts.ok = 1;
                let study = match taken {
                    Taken::Imported(study) => study,
                    Taken::Duplicate(study) => {
                        counts.duplicates = 1;
                        study
                    }
                    Taken::Conflict(study, what) => {
                        let one = ActivityCounts {
                            ok: 1,
                            ..Default::default()
                        };
                        self.log(node, ActivityKind::Conflict, one, Some(*what));
                        study
                    }
                };
                self.emit(Event::Received(*study));
                self.route_soon(*study);
                (Status::SUCCESS, None)
            }
            Err(reason) => {
                counts.failed = 1;
                let status = match reason {
                    Reason::Quarantined => Status::CANNOT_UNDERSTAND,
                    Reason::DiskFull => {
                        self.disk_full.store(true, Ordering::Relaxed);
                        Status::OUT_OF_RESOURCES
                    }
                    _ => Status::PROCESSING_FAILURE,
                };
                (status, Some(*reason))
            }
        };
        self.log(node, ActivityKind::Receive, counts, reason);
        for tracker in trackers {
            tracker.add(uid, taken.is_ok());
        }
        status
    }

    /// Write down the origin, then import.
    fn record(
        &self,
        object: &StoredObject,
        study_uid: &str,
        readable: bool,
        origins: &[NodeId],
    ) -> Result<Taken, Reason> {
        let time = now();
        let arrival = |node| Arrival {
            study_uid: study_uid.to_owned(),
            sop_uid: object.object.sop_instance_uid.clone(),
            origin: Origin::Received,
            node,
            time,
        };
        let mut arrivals: Vec<_> = origins.iter().map(|n| arrival(Some(*n))).collect();
        if arrivals.is_empty() {
            arrivals.push(arrival(None));
        }
        let new = if readable {
            self.db.add_arrivals(&arrivals).map_err(|e| {
                if e.is_disk_full() {
                    Reason::DiskFull
                } else {
                    Reason::Library
                }
            })?
        } else {
            Vec::new()
        };
        crash_point("before import");
        let taken = self.import(object, study_uid, readable);
        crash_point("after import");
        if taken.is_err() {
            for (arrival, _) in arrivals.iter().zip(new).filter(|(_, new)| *new) {
                let _ = self.db.remove_arrival(arrival);
            }
        }
        taken
    }

    fn import(
        &self,
        object: &StoredObject,
        study_uid: &str,
        readable: bool,
    ) -> Result<Taken, Reason> {
        let start = Instant::now();
        loop {
            match (self.store.import)(&object.path) {
                Ok(received) => {
                    if let Some(taken) = outcome(received) {
                        return taken;
                    }
                    // The watch has it, but may not be done: it removes the
                    // file only when the library has recorded it. Before that
                    // the library may know another object with this UID.
                    if !object.path.exists()
                        && let Some(done) = self.taken_by_watch(object, study_uid, readable)
                    {
                        return done;
                    }
                    if start.elapsed() >= self.store.watch_wait || self.stop.is_cancelled() {
                        return Err(Reason::Library);
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
                Err(viewer_library::Error::DiskFull) => return Err(Reason::DiskFull),
                Err(e) => {
                    tracing::error!("could not import a received object: {e}");
                    return Err(Reason::Library);
                }
            }
        }
    }

    /// What the watch did with a file that is gone. `None` when the library
    /// does not know it, or cannot tell now.
    fn taken_by_watch(
        &self,
        object: &StoredObject,
        study_uid: &str,
        readable: bool,
    ) -> Option<Result<Taken, Reason>> {
        // Names in the incoming folder are random, so this finds only it.
        let name = object.path.file_name()?.to_string_lossy();
        let quarantined = self.library.quarantined().ok()?;
        if quarantined.iter().any(|q| q.original_name == name) {
            return Some(Err(Reason::Quarantined));
        }
        let uid = &object.object.sop_instance_uid;
        self.find(uid, readable.then_some(study_uid))
            .map(|study| Ok(Taken::Imported(study)))
    }

    /// The study with this object. Other studies can have the same UID.
    fn find(&self, uid: &str, study_uid: Option<&str>) -> Option<StudyId> {
        let files = self.library.files_by_sop_instance_uid(uid).ok()?;
        files.into_iter().map(|f| f.study).find(|study| {
            study_uid.is_none_or(|wanted| {
                let row = self.library.study(*study).ok().flatten();
                row.is_some_and(|r| r.study_instance_uid.unwrap_or_default() == wanted)
            })
        })
    }
}

/// What the library's answer means for the sender. `None`: the watch has the
/// file.
pub(crate) fn outcome(received: Received) -> Option<Result<Taken, Reason>> {
    Some(match received {
        Received::Imported { study, .. } => Ok(Taken::Imported(study)),
        Received::Duplicate { study, .. } => Ok(Taken::Duplicate(study)),
        // Safely kept, so this is a success.
        Received::Conflict { study, .. } => Ok(Taken::Conflict(study, Reason::KeptBoth)),
        Received::Quarantined(_) => Err(Reason::Quarantined),
        Received::AlreadyTaken => return None,
    })
}

type ImportFn = dyn Fn(&Path) -> viewer_library::Result<Received> + Send + Sync;

/// The library, as tests can replace it.
pub(crate) struct Store {
    pub import: Box<ImportFn>,
    pub has_space: Box<dyn Fn() -> bool + Send + Sync>,
    pub watch_wait: Duration,
}

impl Store {
    pub fn new(library: &viewer_library::Library) -> Self {
        // The library refuses files when less than this would be left; some
        // more, so that it is not full again at once.
        const ENOUGH: u64 = 600 << 20;
        let (importer, root) = (library.clone(), library.root().to_owned());
        Self {
            import: Box::new(move |path| importer.import_received(path)),
            has_space: Box::new(move || fs4::available_space(&root).is_ok_and(|n| n >= ENOUGH)),
            watch_wait: WATCH_WAIT,
        }
    }
}

/// Tests kill the process here.
fn crash_point(_name: &str) {
    #[cfg(test)]
    if std::env::var("VIEWER_PACS_CRASH").is_ok_and(|n| n == _name) {
        std::process::abort();
    }
}
