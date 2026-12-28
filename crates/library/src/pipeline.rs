//! Running imports: one thread finds files, a few parse and copy them, and
//! one writes them to the database in batches.
//!
//! The rules for which files to look at, and the polling watch with its test
//! for finished files, are adapted from Ruthos64
//! (https://github.com/Ruthos/Ruthos64), commit
//! 2f9aaa5f5406aaca946a7130a56982a9808f4305, files import.rs, incoming.rs and
//! watch.rs in crates/ruthos-core/src, Copyright The Ruthos contributors,
//! LGPL-3.0-only. Changed: bounded queues, batches, cancellation, stopping on
//! a full disk, a journal for crashes, and no file name filter by extension.

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, SyncSender, channel, sync_channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::error::{Error, Result};
use crate::import::*;
use crate::inner::{Inner, Mode, Prepared, Recorded, Refusal, Stamp, Step, full_path, lock};
use crate::model::StudyId;

/// Files per transaction, and how long the first of them waits for more.
const BATCH: usize = 100;
const LINGER: Duration = Duration::from_millis(150);
const PROGRESS: Duration = Duration::from_millis(200);
/// Before a file that stayed in the incoming folder is tried again.
const RETRY: Duration = Duration::from_secs(30);

#[derive(Clone, Copy)]
struct Limits {
    mode: Mode,
    workers: usize,
    min_free: u64,
}

impl Limits {
    fn new(mode: Mode, workers: usize, min_free: u64) -> Self {
        let workers = match workers {
            0 => std::thread::available_parallelism().map_or(2, |n| n.get().min(4)),
            n => n.min(64),
        };
        Self {
            mode,
            workers,
            min_free,
        }
    }
}

fn start(
    run: impl FnOnce(&AtomicBool, &Sender<ImportEvent>) + Send + 'static,
) -> Result<ImportJob> {
    let (sender, events) = channel();
    let cancel = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&cancel);
    let thread = std::thread::Builder::new()
        .name("library-import".into())
        .spawn(move || run(&flag, &sender))
        .map_err(Error::io("start the import"))?;
    Ok(ImportJob {
        events,
        cancel,
        thread,
    })
}

pub(crate) fn import(
    library: Arc<Inner>,
    sources: Vec<PathBuf>,
    options: &ImportOptions,
) -> Result<ImportJob> {
    if library.loss.is_some() {
        return Err(Error::ReadOnly);
    }
    let mode = match options.mode {
        ImportMode::Copy => Mode::Copy,
        ImportMode::Index => Mode::Index,
    };
    let limits = Limits::new(mode, options.workers, options.min_free_bytes);
    start(move |cancel, events| {
        run(&library, sources, limits, cancel, events);
    })
}

pub(crate) fn watch(library: Arc<Inner>, options: WatchOptions) -> Result<ImportJob> {
    if library.loss.is_some() {
        return Err(Error::ReadOnly);
    }
    let limits = Limits::new(Mode::Take, options.workers, options.min_free_bytes);
    start(move |cancel, events| {
        let mut seen: HashMap<PathBuf, (Stamp, Instant)> = HashMap::new();
        while !cancel.load(Ordering::Relaxed) {
            let ready = settled(&library.root.join("incoming"), &mut seen, options.settle);
            if !ready.is_empty() {
                let summary = run(&library, ready.clone(), limits, cancel, events);
                if matches!(
                    summary.stopped,
                    Some(StopReason::DiskFull | StopReason::Failed(_))
                ) {
                    return;
                }
                // Whatever is still there could not be read or removed.
                let later = Instant::now() + RETRY;
                for path in ready {
                    match Stamp::of(&path) {
                        Ok(stamp) => seen.insert(path, (stamp, later)),
                        Err(_) => seen.remove(&path),
                    };
                }
            }
            let wake = Instant::now() + options.interval;
            while Instant::now() < wake && !cancel.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(50).min(options.interval));
            }
        }
    })
}

/// Files that have kept size and date for the given time. `seen` holds since
/// when each file is like it is.
fn settled(
    folder: &Path,
    seen: &mut HashMap<PathBuf, (Stamp, Instant)>,
    settle: Duration,
) -> Vec<PathBuf> {
    let mut found = HashMap::new();
    let mut ready = Vec::new();
    let mut folders = vec![folder.to_owned()];
    while let Some(folder) = folders.pop() {
        for entry in folder.read_dir().into_iter().flatten().flatten() {
            let (path, name) = (entry.path(), entry.file_name());
            if is_hidden(&name.to_string_lossy()) || is_unfinished(&name.to_string_lossy()) {
                continue;
            }
            match entry.file_type() {
                Ok(t) if t.is_dir() => folders.push(path),
                Ok(t) if t.is_file() => {
                    let Ok(stamp) = Stamp::of(&path) else {
                        continue;
                    };
                    let now = Instant::now();
                    let since = match seen.get(&path) {
                        Some((old, since)) if *old == stamp => *since,
                        _ => now,
                    };
                    // `since` can lie in the future, see RETRY.
                    if now
                        .checked_duration_since(since)
                        .is_some_and(|d| d >= settle)
                    {
                        ready.push(path.clone());
                    }
                    found.insert(path, (stamp, since));
                }
                _ => {}
            }
        }
    }
    *seen = found;
    ready.sort();
    ready
}

fn is_hidden(name: &str) -> bool {
    name.starts_with('.')
}

fn is_unfinished(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    [".part", ".tmp", ".crdownload"]
        .iter()
        .any(|end| name.ends_with(end))
}

/// Files that are not worth opening.
fn is_ignored(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    is_hidden(&name) || matches!(name.as_str(), "dicomdir" | "thumbs.db" | "desktop.ini")
}

struct Found {
    path: PathBuf,
    /// Named by the caller, not found in a folder.
    named: bool,
}

enum Message {
    Ready(Prepared),
    Duplicate,
    NotDicom(PathBuf),
    Failed(FileIssue),
    /// Imported by somebody else.
    Skipped,
    Stop(Error),
}

struct Shared<'a> {
    library: &'a Inner,
    limits: Limits,
    cancel: &'a AtomicBool,
    /// Stop because of an error.
    halt: AtomicBool,
    /// Nothing may be deleted any more.
    full: AtomicBool,
    found: AtomicU64,
    scanning: AtomicBool,
}

impl Shared<'_> {
    fn stopping(&self) -> bool {
        self.halt.load(Ordering::Relaxed) || self.cancel.load(Ordering::Relaxed)
    }

    fn stop(&self, e: &Error) {
        if matches!(e, Error::DiskFull) {
            self.full.store(true, Ordering::SeqCst);
        }
        self.halt.store(true, Ordering::SeqCst);
    }
}

fn run(
    library: &Inner,
    sources: Vec<PathBuf>,
    limits: Limits,
    cancel: &AtomicBool,
    events: &Sender<ImportEvent>,
) -> ImportSummary {
    let shared = Shared {
        library,
        limits,
        cancel,
        halt: AtomicBool::new(false),
        full: AtomicBool::new(false),
        found: AtomicU64::new(0),
        scanning: AtomicBool::new(true),
    };
    // Make room first: copies left by an earlier, stopped import.
    let _ = library.sweep();
    let mut summary = std::thread::scope(|scope| {
        let (paths, queue) = sync_channel(256);
        let (messages, inbox) = sync_channel(limits.workers * 2);
        let queue = Arc::new(Mutex::new(queue));
        let shared = &shared;
        let issues = messages.clone();
        scope.spawn(move || {
            find(shared, sources, &paths, &issues);
            shared.scanning.store(false, Ordering::SeqCst);
        });
        for _ in 0..limits.workers {
            let (queue, messages) = (Arc::clone(&queue), messages.clone());
            scope.spawn(move || work(shared, &queue, &messages));
        }
        // The channels close when the last thread is done with them.
        drop((queue, messages));
        collect(shared, &inbox, events)
    });
    if !shared.full.load(Ordering::SeqCst)
        && let Err(e) = library.sweep()
        && summary.stopped.is_none()
    {
        summary.stopped = Some(reason(e));
    }
    if summary.imported + summary.restored + summary.conflicts > 0 {
        library.checkpoint();
    }
    let _ = events.send(ImportEvent::Finished(summary.clone()));
    summary
}

fn reason(e: Error) -> StopReason {
    match e {
        Error::DiskFull => StopReason::DiskFull,
        e => StopReason::Failed(e.to_string()),
    }
}

/// Send every file. Links to folders are not followed.
fn find(
    shared: &Shared,
    sources: Vec<PathBuf>,
    paths: &SyncSender<Found>,
    issues: &SyncSender<Message>,
) {
    let send = |path, named| {
        shared.found.fetch_add(1, Ordering::Relaxed);
        !shared.stopping() && paths.send(Found { path, named }).is_ok()
    };
    let failed = |path, e: std::io::Error| {
        shared.found.fetch_add(1, Ordering::Relaxed);
        let problem = FileProblem::Io(e.kind());
        let _ = issues.send(Message::Failed(FileIssue { path, problem }));
    };
    let own = shared.limits.mode != Mode::Take;
    for source in sources {
        let source = match full_path(&source) {
            Ok(path) => path,
            Err(e) => {
                failed(source, e);
                continue;
            }
        };
        if !source.is_dir() {
            if !send(source, true) {
                return;
            }
            continue;
        }
        let mut folders = vec![source];
        while let Some(folder) = folders.pop() {
            // The library must not import its own files.
            let made = shared.library.root.join(MADE);
            if own && folder.starts_with(&shared.library.root) && !folder.starts_with(made) {
                continue;
            }
            let mut entries = match folder.read_dir() {
                Ok(entries) => entries.flatten().collect::<Vec<_>>(),
                Err(e) => {
                    failed(folder, e);
                    continue;
                }
            };
            entries.sort_by_key(|e| e.file_name());
            let mut inside = Vec::new();
            for entry in entries {
                if shared.stopping() {
                    return;
                }
                let (path, name) = (entry.path(), entry.file_name());
                let Ok(kind) = entry.file_type() else {
                    continue;
                };
                if is_ignored(&name.to_string_lossy()) {
                    continue;
                }
                if kind.is_dir() {
                    inside.push(path);
                    continue;
                }
                let is_file = kind.is_file() || (kind.is_symlink() && path.is_file());
                if is_file && !send(path, false) {
                    return;
                }
            }
            folders.extend(inside.into_iter().rev());
        }
    }
}

fn work(shared: &Shared, queue: &Mutex<Receiver<Found>>, messages: &SyncSender<Message>) {
    loop {
        let next = lock(queue).recv();
        let Ok(found) = next else { return };
        if shared.stopping() {
            return;
        }
        let message = handle(shared, found);
        if let Message::Stop(e) = &message {
            shared.stop(e);
        }
        if messages.send(message).is_err() {
            return;
        }
    }
}

fn handle(shared: &Shared, found: Found) -> Message {
    let Limits { mode, min_free, .. } = shared.limits;
    let library = shared.library;
    let path = &found.path;
    let Some(_claim) = library.claim(path) else {
        return Message::Skipped;
    };
    let problem = match library.prepare(path, mode, min_free) {
        Ok(Step::Ready(item)) => return Message::Ready(item),
        Ok(Step::Duplicate { stamp, .. }) => {
            if mode == Mode::Take
                && !shared.full.load(Ordering::SeqCst)
                && let Err(e) = library.remove_sources(&[(path, stamp)])
            {
                return Message::Stop(e);
            }
            return Message::Duplicate;
        }
        Err(Refusal::Stop(e)) => return Message::Stop(e),
        Err(Refusal::File(problem)) => problem,
    };
    if mode == Mode::Take {
        // The network receiver was faster.
        if problem == FileProblem::Io(std::io::ErrorKind::NotFound) {
            return Message::Skipped;
        }
        if problem.is_final() {
            // After other errors it stays and is tried again.
            if let Err(e @ (Error::DiskFull | Error::Database(_))) =
                library.quarantine(path, problem)
            {
                return Message::Stop(e);
            }
        }
    } else if problem == FileProblem::NotDicom && !found.named {
        return Message::NotDicom(path.clone());
    }
    Message::Failed(FileIssue {
        path: path.clone(),
        problem,
    })
}

/// Take in what the workers have done, until all of them have ended.
fn collect(
    shared: &Shared,
    inbox: &Receiver<Message>,
    events: &Sender<ImportEvent>,
) -> ImportSummary {
    let mut summary = ImportSummary::default();
    let mut studies = BTreeSet::new();
    let mut batch: Vec<Prepared> = Vec::new();
    let mut batch_since = Instant::now();
    let mut reported = Instant::now();
    let mut open = true;
    while open {
        let message = match inbox.recv_timeout(LINGER) {
            Ok(m) => Some(m),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => {
                open = false;
                None
            }
        };
        match message {
            Some(Message::Ready(item)) => {
                if batch.is_empty() {
                    batch_since = Instant::now();
                }
                batch.push(item);
            }
            Some(Message::Duplicate) => summary.duplicates += 1,
            Some(Message::NotDicom(path)) => {
                summary.not_dicom += 1;
                let problem = FileProblem::NotDicom;
                let _ = events.send(ImportEvent::LeftOut(FileIssue { path, problem }));
            }
            Some(Message::Failed(issue)) => {
                summary.failed += 1;
                let _ = events.send(ImportEvent::FileFailed(issue));
            }
            // Counted as done; the other import reports it.
            Some(Message::Skipped) => {
                shared.found.fetch_sub(1, Ordering::Relaxed);
            }
            Some(Message::Stop(e)) => {
                // A full disk explains the other errors.
                if summary.stopped != Some(StopReason::DiskFull) {
                    summary.stopped = Some(reason(e));
                }
            }
            None => {}
        }
        let due = !open || batch.len() >= BATCH || batch_since.elapsed() >= LINGER;
        if due && !batch.is_empty() {
            let items = std::mem::take(&mut batch);
            if let Err(e) = commit(shared, &items, &mut summary, &mut studies, events) {
                shared.stop(&e);
                if summary.stopped != Some(StopReason::DiskFull) {
                    summary.stopped = Some(reason(e));
                }
            }
        }
        if reported.elapsed() >= PROGRESS || !open {
            reported = Instant::now();
            let _ = events.send(ImportEvent::Progress {
                found: shared.found.load(Ordering::Relaxed),
                done: summary.done(),
                scanning: shared.scanning.load(Ordering::Relaxed),
            });
        }
    }
    let missed = summary.done() < shared.found.load(Ordering::Relaxed);
    let cancelled = shared.cancel.load(Ordering::Relaxed);
    if summary.stopped.is_none() && cancelled && missed {
        summary.stopped = Some(StopReason::Cancelled);
    }
    summary.studies = studies.into_iter().collect();
    summary
}

fn commit(
    shared: &Shared,
    items: &[Prepared],
    summary: &mut ImportSummary,
    studies: &mut BTreeSet<StudyId>,
    events: &Sender<ImportEvent>,
) -> Result<()> {
    let recorded = shared.library.record(items)?;
    let mut stop = None;
    let mut new = Vec::new();
    let mut done = Vec::new();
    for (item, result) in items.iter().zip(recorded) {
        let (outcome, image, study) = match result {
            Ok(result) => result,
            Err(Refusal::File(problem)) => {
                summary.failed += 1;
                let path = item.source.clone();
                let _ = events.send(ImportEvent::FileFailed(FileIssue { path, problem }));
                continue;
            }
            Err(Refusal::Stop(e)) => {
                if matches!(e, Error::DiskFull) {
                    shared.stop(&e);
                }
                stop = Some(e);
                continue;
            }
        };
        match outcome {
            Recorded::Imported => {
                summary.imported += 1;
                studies.insert(study);
                new.push((image, study));
            }
            Recorded::Duplicate => summary.duplicates += 1,
            Recorded::Restored => summary.restored += 1,
            Recorded::Conflict(conflict) => {
                summary.conflicts += 1;
                let _ = events.send(ImportEvent::Conflict {
                    image,
                    study,
                    conflict,
                });
            }
        }
        done.push((item.source.as_path(), item.stamp));
    }
    if shared.limits.mode == Mode::Take
        && !shared.full.load(Ordering::SeqCst)
        && let Err(e) = shared.library.remove_sources(&done)
    {
        stop = Some(e);
    }
    if !new.is_empty() {
        let _ = events.send(ImportEvent::Imported(new));
    }
    stop.map_or(Ok(()), Err)
}

/// Trying again later may help, unless the file is gone: the watch gives its
/// claim back before it writes to the database and removes the file, so that
/// can happen at any time here.
fn unreadable(path: &Path, problem: FileProblem) -> Result<Received> {
    let kind = match problem {
        FileProblem::Io(kind) => kind,
        _ => std::io::ErrorKind::ResourceBusy,
    };
    match path.symlink_metadata() {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Received::AlreadyTaken),
        _ => Err(Error::io("read the received file")(kind.into())),
    }
}

/// One file from the network, on the thread of the caller.
pub(crate) fn receive(library: &Inner, path: &Path) -> Result<Received> {
    if library.loss.is_some() {
        return Err(Error::ReadOnly);
    }
    let missing = |e: &std::io::Error| e.kind() == std::io::ErrorKind::NotFound;
    let path = match full_path(path) {
        Err(e) if missing(&e) => return Ok(Received::AlreadyTaken),
        other => other.map_err(Error::io("read the received file"))?,
    };
    let Some(_claim) = library.claim(&path) else {
        return Ok(Received::AlreadyTaken);
    };
    let item = match library.prepare(&path, Mode::Take, WatchOptions::default().min_free_bytes) {
        Ok(Step::Ready(item)) => item,
        Ok(Step::Duplicate {
            image,
            study,
            stamp,
        }) => {
            library.remove_sources(&[(&path, stamp)])?;
            return Ok(Received::Duplicate { image, study });
        }
        Err(Refusal::Stop(e)) => return Err(e),
        Err(Refusal::File(problem)) if problem.is_final() => {
            library.quarantine(&path, problem)?;
            return Ok(Received::Quarantined(problem));
        }
        Err(Refusal::File(problem)) => return unreadable(&path, problem),
    };
    let recorded = library.record(std::slice::from_ref(&item))?.pop();
    let (outcome, image, study) = match recorded.ok_or(Error::NotFound("image"))? {
        Ok(done) => done,
        Err(Refusal::Stop(e)) => return Err(e),
        Err(Refusal::File(problem)) => return unreadable(&path, problem),
    };
    library.remove_sources(&[(&item.source, item.stamp)])?;
    if outcome != Recorded::Imported {
        // A file may have taken the place of another. What cannot be removed
        // now stays in the journal.
        let _ = library.sweep();
    }
    Ok(match outcome {
        Recorded::Duplicate => Received::Duplicate { image, study },
        Recorded::Conflict(conflict) => Received::Conflict {
            image,
            study,
            conflict,
        },
        Recorded::Imported | Recorded::Restored => Received::Imported { image, study },
    })
}
