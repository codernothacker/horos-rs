//! Copies of the database for the case that it is lost: once a day while the program runs, and
//! at its end. And what the database of an older version lacks. The work is in `viewer-library`; nothing here waits for it.

use crate::feature::Request;
use crate::tasks::{Message, Tasks};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use viewer_library::Library;

/// Other things come first after the start.
const FIRST: Duration = Duration::from_secs(60);
const LOOK: Duration = Duration::from_secs(1800);
const DAY: Duration = Duration::from_secs(24 * 3600);
/// Nothing is copied at the end when there is a copy that is as young.
const LATELY: Duration = Duration::from_secs(3600);

pub struct Backups {
    next: Instant,
    cancel: Arc<AtomicBool>,
    /// The thread has a copy.
    running: Arc<()>,
}

impl Default for Backups {
    fn default() -> Self {
        Self {
            next: Instant::now() + FIRST,
            cancel: Arc::default(),
            running: Arc::default(),
        }
    }
}

impl Backups {
    /// Before each frame. Cheap, as nearly always nothing is due.
    pub fn logic(&mut self, library: &Library, tasks: &Tasks) {
        if Instant::now() >= self.next {
            self.next = Instant::now() + LOOK;
            self.start(library, tasks, DAY);
        }
    }

    pub fn at_the_end(&mut self, library: &Library, tasks: &Tasks) {
        self.start(library, tasks, LATELY);
    }

    fn start(&self, library: &Library, tasks: &Tasks, age: Duration) {
        if self.is_running() || library.loss().is_some() {
            return;
        }
        let (library, running) = (library.clone(), Arc::clone(&self.running));
        let cancel = Arc::clone(&self.cancel);
        // Without a copy everything goes on. The next one is tried soon.
        let _ = tasks.detached("library-backup", move |_| {
            // Both go when the work is done, the library first.
            let _running = running;
            let _ = library.back_up(age, &cancel);
            crate::roi::back_up(library.root());
            drop(library);
        });
    }

    pub fn is_running(&self) -> bool {
        Arc::strong_count(&self.running) > 1
    }

    /// The time of the program is up. What there is of the copy is removed.
    pub fn stop(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

/// Looks up what older versions did not keep of a study, once after the start. See
/// `Library::complete`.
#[derive(Default)]
pub struct Completion {
    begun: bool,
    cancel: Arc<AtomicBool>,
    /// The thread has a copy.
    running: Arc<()>,
}

impl Completion {
    pub fn logic(&mut self, library: &Library, tasks: &Tasks) {
        if std::mem::replace(&mut self.begun, true) || library.loss().is_some() {
            return;
        }
        let (library, running) = (library.clone(), Arc::clone(&self.running));
        let cancel = Arc::clone(&self.cancel);
        // What is not done now is done after the next start.
        let _ = tasks.detached("library-completion", move |bus| {
            let _running = running;
            let done = library.complete(&cancel);
            drop(library);
            if done.is_ok_and(|n| n > 0) {
                bus.send(Message::Request(Request::LibraryChanged));
            }
        });
    }

    pub fn is_running(&self) -> bool {
        Arc::strong_count(&self.running) > 1
    }

    pub fn stop(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}
