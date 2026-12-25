//! The send queue: one association at a time for each node, all nodes at the
//! same time.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::runtime::Handle;
use tokio::task::{JoinSet, spawn_blocking};
use viewer_library::Library;
use viewer_net::{CancellationToken, StoreItem, StoreOutcome};

use crate::db::{Attempt, DueFile, lock, now};
use crate::error::{Reason, Result};
use crate::model::*;
use crate::service::Shared;
use crate::transcode::Decompress;

/// Files in one association.
const BATCH: u32 = 100;
/// The clock may be changed, so look now and then.
const LONGEST_WAIT: Duration = Duration::from_secs(60);
/// After our own database failed, so that files are not sent over and over.
const PAUSE: Duration = Duration::from_secs(60);

/// An open association.
pub(crate) struct Running {
    pub node: NodeId,
    pub jobs: Vec<JobId>,
    cancel: CancellationToken,
}

impl Shared {
    pub fn stop_sending(&self, which: impl Fn(&Running) -> bool) {
        for running in lock(&self.running).iter().filter(|r| which(r)) {
            running.cancel.cancel();
        }
    }
}

pub(crate) async fn run(shared: Arc<Shared>) {
    let mut busy: JoinSet<(NodeId, bool)> = JoinSet::new();
    let mut nodes: Vec<NodeId> = Vec::new();
    let mut paused: HashMap<NodeId, Instant> = HashMap::new();
    loop {
        let db = shared.clone();
        let due = spawn_blocking(move || db.db.due_nodes()).await;
        let (due, next) = match due {
            Ok(Ok(due)) => due,
            _ => {
                tracing::error!("could not read the send queue");
                (Vec::new(), None)
            }
        };
        paused.retain(|_, until| *until > Instant::now());
        for node in due {
            if !nodes.contains(&node) && !paused.contains_key(&node) {
                nodes.push(node);
                let shared = shared.clone();
                // On a thread for blocking work, as the outcome of every file
                // is written to the database at once.
                busy.spawn_blocking(move || (node, send(&shared, node)));
            }
        }
        let wait = next.map_or(LONGEST_WAIT, |next| {
            Duration::from_millis(u64::try_from(next - now()).unwrap_or(0))
        });
        // A few milliseconds more, as the clocks differ.
        let wait = wait.min(LONGEST_WAIT) + Duration::from_millis(5);
        tokio::select! {
            () = shared.stop.cancelled() => break,
            () = shared.send.notified() => {}
            () = tokio::time::sleep(wait) => {}
            Some(done) = busy.join_next() => match done {
                Ok((node, ok)) => {
                    nodes.retain(|n| *n != node);
                    if !ok {
                        paused.insert(node, Instant::now() + PAUSE);
                    }
                }
                Err(_) => {
                    tracing::error!("a send task failed");
                    // Which one is not known; all others go on.
                    shared.stop_sending(|_| true);
                    while busy.join_next().await.is_some() {}
                    nodes.clear();
                }
            }
        }
    }
    // Associations are broken off by the same token.
    while busy.join_next().await.is_some() {}
}

/// Send one batch. `false` when our own side failed.
fn send(shared: &Shared, node: NodeId) -> bool {
    let read = || -> Result<_> {
        Ok((
            shared.db.settings()?.retry,
            shared.db.node(node)?.config,
            shared.db.due_files(node, BATCH)?,
        ))
    };
    let (policy, config, files) = match read() {
        Ok(read) => read,
        // Removed just now.
        Err(crate::Error::NotFound(_)) => return true,
        Err(_) => return false,
    };
    let mut jobs: Vec<JobId> = files.iter().map(|f| f.job).collect();
    jobs.dedup();
    let cancel = shared.stop.child_token();
    lock(&shared.running).push(Running {
        node,
        jobs: jobs.clone(),
        cancel: cancel.clone(),
    });
    let batch = Batch {
        shared,
        policy,
        node,
        config,
        jobs,
    };
    let ok = batch.send(files, &cancel);
    lock(&shared.running).retain(|r| r.node != node);
    ok
}

struct Batch<'a> {
    shared: &'a Shared,
    policy: RetryPolicy,
    node: NodeId,
    config: NodeConfig,
    jobs: Vec<JobId>,
}

impl Batch<'_> {
    fn send(&self, due: Vec<DueFile>, cancel: &CancellationToken) -> bool {
        let shared = self.shared;
        let (mut paths, mut files, mut ok) = (Vec::new(), Vec::new(), true);
        for file in due {
            match path(&shared.library, &file) {
                Ok(path) => {
                    paths.push(path);
                    files.push(file);
                }
                Err(attempt) => ok &= self.finish(&file, attempt, false),
            }
        }
        // Cancelled between the database and here.
        if paths.is_empty() || cancel.is_cancelled() {
            return ok;
        }
        let client = match shared.client_now(&self.config) {
            Ok(client) => client,
            Err(reason) => return self.finish_node(reason) && ok,
        };
        let (mut next, mut answered) = (0, 0);
        let mut recorded = true;
        let on_item = |item: &StoreItem| {
            let file = &files[next];
            next += 1;
            let no_file = matches!(
                item.outcome,
                StoreOutcome::Unreadable | StoreOutcome::TranscodeFailed
            ) && !item.path.exists();
            // A library that compresses its files puts a new one into the place of the old one.
            // It stays due, so the next batch sends the new one.
            let now = no_file.then(|| path(&shared.library, file));
            if matches!(&now, Some(Ok(now)) if *now != item.path) {
                answered += 1;
                return;
            }
            let warning = |s: &viewer_net::Status| s.code() != 0;
            let (attempt, warning) = match &item.outcome {
                StoreOutcome::Answered { status, .. } if status.is_accepted() => {
                    (Attempt::Sent, warning(status))
                }
                StoreOutcome::Answered { status, .. } => {
                    let reason = Reason::Answer(status.code());
                    if reason.is_temporary() {
                        (Attempt::Later(reason), false)
                    } else {
                        (Attempt::Failed(reason), false)
                    }
                }
                _ if let Some(now) = now => {
                    (now.err().unwrap_or(Attempt::Later(Reason::Library)), false)
                }
                StoreOutcome::Unreadable => (Attempt::Failed(Reason::Unreadable), false),
                StoreOutcome::NotAccepted => (Attempt::Failed(Reason::NotAccepted), false),
                StoreOutcome::NeedsTranscoding | StoreOutcome::TranscodeFailed => {
                    (Attempt::Failed(Reason::CannotTranscode), false)
                }
                // Decided below, when the cause is known.
                _ => return,
            };
            answered += 1;
            recorded &= self.finish(file, attempt, warning);
        };
        let sending = client.store(&paths, Some(Arc::new(Decompress)), on_item, cancel);
        let report = Handle::current().block_on(sending);
        ok &= recorded;
        match report.map(|r| r.interrupted) {
            Ok(None) => ok,
            // Whatever it looks like, we ended it.
            _ if cancel.is_cancelled() => ok,
            Err(e) => self.finish_node(Reason::of(&e)) && ok,
            // Broken off at the first file: the node is the more likely
            // cause. Later on it may be the file, so the others go first.
            Ok(Some(e)) if answered == 0 => self.finish_node(temporary(Reason::of(&e))) && ok,
            Ok(Some(e)) => {
                let attempt = Attempt::Later(temporary(Reason::of(&e)));
                files
                    .get(answered)
                    .is_none_or(|f| self.finish(f, attempt, false))
                    && ok
            }
        }
    }

    /// `false` when it could not be written down.
    fn finish(&self, file: &DueFile, attempt: Attempt, warning: bool) -> bool {
        let (ok, reason) = match attempt {
            Attempt::Sent => (true, None),
            Attempt::Later(r) | Attempt::Failed(r) => (false, Some(r)),
            Attempt::Missing => (false, Some(Reason::Missing)),
        };
        let counts = ActivityCounts {
            ok: ok.into(),
            warnings: warning.into(),
            failed: (!ok).into(),
            ..Default::default()
        };
        let name = Some(self.config.name.as_str());
        // First, so that a job that has finished is in the log completely.
        self.shared.log(name, ActivityKind::Send, counts, reason);
        let done = self.shared.db.finish_file(file.id, attempt, &self.policy);
        if let Err(e) = &done {
            tracing::error!("could not write the send queue: {e}");
        }
        self.shared.emit(Event::Job(file.job));
        done.is_ok()
    }

    fn finish_node(&self, reason: Reason) -> bool {
        let db = &self.shared.db;
        let done = db.finish_node(self.node, reason, &self.policy);
        if let Err(e) = &done {
            tracing::error!("could not write the send queue: {e}");
        }
        let counts = ActivityCounts {
            failed: 1,
            ..Default::default()
        };
        let name = Some(self.config.name.as_str());
        let kind = ActivityKind::Send;
        self.shared.log(name, kind, counts, Some(reason));
        for job in &self.jobs {
            self.shared.emit(Event::Job(*job));
        }
        done.is_ok()
    }
}

/// An association that was open and broke can be tried again in any case.
fn temporary(reason: Reason) -> Reason {
    if reason.is_temporary() {
        reason
    } else {
        Reason::ConnectionLost
    }
}

fn path(library: &Library, file: &DueFile) -> std::result::Result<std::path::PathBuf, Attempt> {
    let mut before = None;
    loop {
        match library.image_file(file.image) {
            Ok(found) if found.path.exists() => return Ok(found.path),
            // Replaced between the question and the look at it.
            Ok(found) if before.as_ref() != Some(&found.path) => before = Some(found.path),
            Ok(_) | Err(viewer_library::Error::NotFound(_)) => return Err(Attempt::Missing),
            Err(_) => return Err(Attempt::Later(Reason::Library)),
        }
    }
}
