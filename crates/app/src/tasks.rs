//! Work that must not run on the UI thread: files, database, dialogs.

use crate::browser;
use crate::feature::Request;
use crate::viewer::marked::Marked;
use crate::viewer::{self, ViewId};
use eframe::egui::{self, ViewportId};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Mutex, MutexGuard, PoisonError};
use viewer_engine::FrameLoader;
use viewer_library::{ImportEvent, Library, SeriesId, StudyId};

pub fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Results for the UI thread. Error texts hold no patient data. A feature defines its own
/// answers and deals with them itself.
pub enum Message {
    Library(Result<Library, String>),
    /// The library is of an older version, and this is why its database was not copied before
    /// the upgrade. It was not upgraded.
    NoCopy(String),
    Rebuilt(Result<viewer_library::Rebuilt, String>),
    Import(ImportEvent),
    /// Files or a folder, or nothing.
    Picked(Vec<PathBuf>),
    /// The files that the program was to open are imported. The study, if it is only one.
    Opened(Option<StudyId>, browser::Report),
    Browser(browser::Answer),
    View(ViewId, viewer::Answer),
    /// Images arrived for these studies, or for what is merged into them.
    Arrived(Vec<StudyId>),
    /// Studies with such images, all of them or those of one series.
    Marked(Marked, Option<SeriesId>, Result<Vec<StudyId>, String>),
    /// The study of the next patient in the list, or of the one before with `false`.
    OtherPatient(ViewId, bool, Result<Option<StudyId>, String>),
    /// From anybody, see [`Services::ask`].
    Request(Request),
}

/// What features work with.
#[derive(Clone, Copy)]
pub struct Services<'a> {
    pub library: &'a Library,
    pub tasks: &'a Tasks,
    pub loader: &'a FrameLoader,
}

impl Services<'_> {
    /// The application does it before the next frame.
    #[allow(dead_code)] // Until viewer and study list use it.
    pub fn ask(&self, request: Request) {
        self.tasks.bus.send(Message::Request(request));
    }
}

/// Sends the answers for one feature from any thread and wakes the UI.
#[allow(dead_code)] // For PACS and MPR.
pub struct Post<T> {
    sender: Sender<T>,
    ctx: egui::Context,
}

impl<T> Clone for Post<T> {
    fn clone(&self) -> Self {
        Self {
            sender: self.sender.clone(),
            ctx: self.ctx.clone(),
        }
    }
}

#[allow(dead_code)] // For PACS and MPR.
impl<T> Post<T> {
    pub fn send(&self, answer: T) {
        // Without a receiver nobody waits any more.
        let _ = self.sender.send(answer);
        self.ctx.request_repaint_of(ViewportId::ROOT);
    }
}

/// Sends messages from any thread and wakes the UI.
#[derive(Clone)]
pub struct Bus {
    sender: Sender<Message>,
    ctx: egui::Context,
}

impl Bus {
    /// For the answers of a feature, which takes them over in its `logic`.
    #[allow(dead_code)] // For PACS and MPR.
    pub fn mailbox<T>(&self) -> (Post<T>, Receiver<T>) {
        let (sender, answers) = channel();
        let ctx = self.ctx.clone();
        (Post { sender, ctx }, answers)
    }

    pub fn ctx(&self) -> &egui::Context {
        &self.ctx
    }

    pub fn send(&self, message: Message) {
        // Without a receiver the program is closing.
        let _ = self.sender.send(message);
        // All windows are drawn with the main one.
        self.ctx.request_repaint_of(ViewportId::ROOT);
    }
}

type Job = Box<dyn FnOnce(&Bus) + Send>;

pub struct Tasks {
    pub bus: Bus,
    pub messages: Receiver<Message>,
    queries: Sender<Job>,
}

impl Tasks {
    pub fn new(ctx: &egui::Context) -> std::io::Result<Self> {
        let (sender, messages) = channel();
        let bus = Bus {
            sender,
            ctx: ctx.clone(),
        };
        let (queries, jobs) = channel::<Job>();
        let worker = bus.clone();
        std::thread::Builder::new()
            .name("library-queries".into())
            .spawn(move || {
                for job in jobs {
                    let _ = catch_unwind(AssertUnwindSafe(|| job(&worker)));
                }
            })?;
        Ok(Self {
            bus,
            messages,
            queries,
        })
    }

    /// A short database call. They run one after the other.
    pub fn query(&self, job: impl FnOnce(&Bus) + Send + 'static) {
        let _ = self.queries.send(Box::new(job));
    }

    /// Work that may wait long, on its own thread.
    pub fn detached(
        &self,
        name: &str,
        job: impl FnOnce(&Bus) + Send + 'static,
    ) -> Result<(), String> {
        let bus = self.bus.clone();
        std::thread::Builder::new()
            .name(name.into())
            .spawn(move || job(&bus))
            .map(drop)
            .map_err(|e| format!("could not start a thread: {}", e.kind()))
    }
}
