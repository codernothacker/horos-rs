//! The PACS service on its own thread. Nothing here draws, and nothing on the UI thread waits
//! for it.

use super::Answer;
use crate::tasks::Post;
use crate::timing::closing;
use std::collections::BTreeSet;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use viewer_library::{ImportEvent, Library, StopReason, StudyId, WatchOptions};
use viewer_pacs::{Event, ListenerState, PacsService};

/// Changes are gathered for this long, so that a thousand received images do not draw the
/// windows a thousand times.
const GATHER: Duration = Duration::from_millis(250);
/// Files in the incoming folder have to stay as they are for this long. The documentation of
/// the service asks for a second or more.
const SETTLE: Duration = Duration::from_secs(2);
/// An import has to be quiet for this long before the routing rules hear of it, but they do
/// not wait longer than the second time.
const QUIET: Duration = Duration::from_secs(1);
const LONGEST: Duration = Duration::from_secs(20);
/// For telling the rules about imports while the program ends.
const LAST_NOTES: Duration = Duration::from_secs(3);

type Job = Box<dyn FnOnce(&PacsService, &Post<Answer>) + Send>;

/// What has changed since the last time.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Changes {
    pub listener: Option<ListenerState>,
    pub received: BTreeSet<StudyId>,
    pub jobs: bool,
    pub auto: bool,
    pub activity: bool,
}

impl Changes {
    fn add(&mut self, event: Event) {
        match event {
            Event::Listener(state) => self.listener = Some(state),
            Event::Received(study) => drop(self.received.insert(study)),
            Event::Job(_) => self.jobs = true,
            Event::Auto(_) => self.auto = true,
            Event::Activity => self.activity = true,
            _ => {}
        }
    }
}

/// The way to the service.
pub struct Link {
    jobs: Option<Sender<Job>>,
    notes: Option<Sender<Vec<StudyId>>>,
    ended: Arc<AtomicBool>,
}

/// Also when the thread panics.
struct Ending(Arc<AtomicBool>, Post<Answer>);

impl Drop for Ending {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
        self.1.send(Answer::Ended);
    }
}

impl Link {
    pub fn start(library: Library, post: Post<Answer>) -> Result<Self, String> {
        let (jobs, work) = channel::<Job>();
        let (notes, noted) = channel();
        let ended = Arc::new(AtomicBool::new(false));
        let ending = Ending(Arc::clone(&ended), post.clone());
        let imports = notes.clone();
        spawn("pacs", move || {
            let _ending = ending;
            run(library, work, imports, noted, &post);
        })?;
        Ok(Self {
            jobs: Some(jobs),
            notes: Some(notes),
            ended,
        })
    }

    /// Calls `job` on the thread of the service, one after the other. It must be short.
    pub fn ask(&self, job: impl FnOnce(&PacsService, &Post<Answer>) + Send + 'static) {
        if let Some(jobs) = &self.jobs {
            let _ = jobs.send(Box::new(job));
        }
    }

    /// These studies have new images that did not come through the service.
    pub fn imported(&self, studies: &[StudyId]) {
        if let Some(notes) = &self.notes {
            let _ = notes.send(studies.to_vec());
        }
    }

    /// Ends the service. [`Self::ended`] tells when that is done.
    pub fn stop(&mut self) {
        self.jobs = None;
        self.notes = None;
    }

    pub fn ended(&self) -> bool {
        self.ended.load(Ordering::Acquire)
    }
}

pub fn spawn(name: &str, work: impl FnOnce() + Send + 'static) -> Result<JoinHandle<()>, String> {
    let thread = std::thread::Builder::new().name(name.into());
    let thread = thread.spawn(work);
    thread.map_err(|e| format!("could not start a thread: {}", e.kind()))
}

fn run(
    library: Library,
    work: Receiver<Job>,
    imports: Sender<Vec<StudyId>>,
    noted: Receiver<Vec<StudyId>>,
    post: &Post<Answer>,
) {
    let service = match PacsService::open(library.clone()) {
        Ok(service) => Arc::new(service),
        Err(e) => return post.send(Answer::Failed(e.to_string())),
    };
    let events = service.events();
    let answers = post.clone();
    if let Err(e) = spawn("pacs-events", move || {
        gathered(&events, |changes| answers.send(Answer::Changes(changes)));
    }) {
        return post.send(Answer::Failed(e));
    }
    let (rules, answers) = (Arc::clone(&service), post.clone());
    let notes = match spawn("pacs-imports", move || note(&rules, &noted, &answers)) {
        Ok(thread) => thread,
        Err(e) => return post.send(Answer::Failed(e)),
    };
    let watch = watch(&library, imports, post);
    post.send(Answer::Opened);
    for job in work {
        let _ = catch_unwind(AssertUnwindSafe(|| job(&service, post)));
    }

    // The program ends.
    if let Some((cancel, thread)) = watch {
        cancel.store(true, Ordering::Relaxed);
        let _ = thread.join();
    }
    closing("incoming folder");
    let _ = notes.join();
    closing("routing rules");
    // Nobody else has it now.
    if let Some(service) = Arc::into_inner(service) {
        service.shutdown();
    }
    closing("transfers");
}

fn gathered(events: &Receiver<Event>, send: impl Fn(Changes)) {
    while let Ok(first) = events.recv() {
        let (mut changes, until) = (Changes::default(), Instant::now() + GATHER);
        changes.add(first);
        while let Ok(event) = events.recv_timeout(until.saturating_duration_since(Instant::now())) {
            changes.add(event);
        }
        send(changes);
    }
}

/// Tells the routing rules about imports, once for many.
fn note(service: &PacsService, studies: &Receiver<Vec<StudyId>>, post: &Post<Answer>) {
    let mut waiting = BTreeSet::new();
    let mut first = Instant::now();
    loop {
        let next = match waiting.is_empty() {
            true => studies.recv().map_err(|_| RecvTimeoutError::Disconnected),
            false => studies.recv_timeout(QUIET),
        };
        let ends = next == Err(RecvTimeoutError::Disconnected);
        if let Ok(more) = next {
            if waiting.is_empty() {
                first = Instant::now();
            }
            waiting.extend(more);
            if first.elapsed() < LONGEST {
                continue;
            }
        }
        let until = Instant::now() + LAST_NOTES;
        for study in std::mem::take(&mut waiting) {
            if ends && Instant::now() > until {
                return;
            }
            if service.note_imported(&[study]).is_err() {
                let text = "The routing rules could not be applied to an import.";
                post.send(Answer::Trouble(text.into()));
            }
        }
        if ends {
            return;
        }
    }
}

type Watch = (Arc<AtomicBool>, JoinHandle<()>);

/// Imports what a crash has left in the incoming folder.
fn watch(library: &Library, imports: Sender<Vec<StudyId>>, post: &Post<Answer>) -> Option<Watch> {
    let options = WatchOptions {
        settle: SETTLE,
        ..WatchOptions::default()
    };
    let failed = || {
        let text = "The incoming folder cannot be watched. Files left there are not imported.";
        post.send(Answer::Trouble(text.into()));
    };
    let Ok(job) = library.watch_incoming(options) else {
        failed();
        return None;
    };
    let cancel = Arc::new(AtomicBool::new(false));
    let (stop, answers) = (Arc::clone(&cancel), post.clone());
    let thread = spawn("pacs-incoming", move || {
        let mut full = false;
        loop {
            let event = job.events.recv_timeout(Duration::from_millis(100));
            if stop.load(Ordering::Relaxed) {
                job.cancel();
                for event in &job.events {
                    if let ImportEvent::Finished(summary) = event {
                        let _ = imports.send(summary.studies);
                    }
                }
                job.wait();
                return;
            }
            let summary = match event {
                Ok(ImportEvent::Finished(summary)) => summary,
                Ok(_) | Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => return,
            };
            let was_full = full;
            full = summary.stopped == Some(StopReason::DiskFull);
            if full && !was_full {
                let text = "The disk is full. Received images wait in the incoming folder.";
                answers.send(Answer::Trouble(text.into()));
            }
            if !summary.studies.is_empty() {
                let received = summary.studies.iter().copied().collect();
                let _ = imports.send(summary.studies);
                answers.send(Answer::Changes(Changes {
                    received,
                    ..Changes::default()
                }));
            }
        }
    });
    match thread {
        Ok(thread) => Some((cancel, thread)),
        Err(_) => {
            failed();
            None
        }
    }
}

/// Hands on events in lots, at most ten times a second. The last call says so and may have
/// none.
pub fn in_lots<T: Send + 'static>(
    name: &str,
    events: Receiver<T>,
    send: impl Fn(Vec<T>, bool) + Send + 'static,
) -> Result<(), String> {
    let work = move || {
        while let Ok(first) = events.recv() {
            let mut lot = vec![first];
            // The first one at once, so that something is on screen soon.
            lot.extend(events.try_iter());
            send(lot, false);
            std::thread::sleep(Duration::from_millis(100));
        }
        send(Vec::new(), true);
    };
    spawn(name, work).map(drop)
}
