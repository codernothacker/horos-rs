//! Work that must not run on the UI thread: files, database, dialogs.

use eframe::egui::{self, ViewportId};
use std::collections::HashMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use viewer_library::{
    ImageId, ImportEvent, Library, SeriesRow, StudyId, StudyPage, StudyRow, Thumbnail,
};
use viewer_types::FrameRef;

use crate::viewer::ViewId;

pub fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Results for the UI thread. Error texts hold no patient data.
pub enum Message {
    Library(Result<Library, String>),
    /// One page of the study list.
    Page {
        generation: u64,
        page: u32,
        result: Result<StudyPage, String>,
    },
    Modalities(Vec<String>),
    /// Series of the study selected in the list.
    Preview(StudyId, Result<Vec<SeriesRow>, String>),
    Import(ImportEvent),
    Picked(Option<PathBuf>),
    Opened(ViewId, Result<Box<(StudyRow, Vec<SeriesRow>)>, String>),
    /// Images for a tile. The number tells whether the tile still wants them.
    Frames(ViewId, u64, Result<Vec<FrameRef>, String>),
}

/// Sends messages from any thread and wakes the UI.
#[derive(Clone)]
pub struct Bus {
    sender: Sender<Message>,
    ctx: egui::Context,
}

impl Bus {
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

type Key = (ImageId, u32);

enum Picture {
    Waiting,
    Ready(egui::TextureHandle, u64),
    Failed,
}

struct Queue {
    /// The last one is made first, because it was asked for last.
    wanted: Vec<Key>,
    made: Vec<(Key, Option<Thumbnail>)>,
    library: Option<Library>,
    closed: bool,
}

/// Small pictures of series, made on two threads of their own.
pub struct Thumbnails {
    pictures: HashMap<Key, Picture>,
    queue: Arc<(Mutex<Queue>, Condvar)>,
    clock: u64,
}

/// Pictures kept as textures, 100 KB each at most.
const KEEP: usize = 600;

impl Thumbnails {
    pub fn new(ctx: &egui::Context) -> std::io::Result<Self> {
        let queue = Arc::new((
            Mutex::new(Queue {
                wanted: Vec::new(),
                made: Vec::new(),
                library: None,
                closed: false,
            }),
            Condvar::new(),
        ));
        for _ in 0..2 {
            let (queue, ctx) = (Arc::clone(&queue), ctx.clone());
            std::thread::Builder::new()
                .name("thumbnails".into())
                .spawn(move || make_thumbnails(&queue, &ctx))?;
        }
        Ok(Self {
            pictures: HashMap::new(),
            queue,
            clock: 0,
        })
    }

    pub fn set_library(&self, library: Library) {
        lock(&self.queue.0).library = Some(library);
        self.queue.1.notify_all();
    }

    /// Takes over what has been made. Call once per frame.
    pub fn update(&mut self, ctx: &egui::Context) {
        self.clock += 1;
        let made = std::mem::take(&mut lock(&self.queue.0).made);
        for (key, picture) in made {
            let picture = match picture {
                Some(t) => {
                    let size = [t.width as usize, t.height as usize];
                    let image = egui::ColorImage::from_rgba_unmultiplied(size, &t.rgba);
                    let texture = ctx.load_texture("thumbnail", image, Default::default());
                    Picture::Ready(texture, self.clock)
                }
                None => Picture::Failed,
            };
            self.pictures.insert(key, picture);
        }
        if self.pictures.len() > KEEP {
            let mut used: Vec<u64> = self.pictures.values().filter_map(age).collect();
            used.sort_unstable();
            let limit = used.get(used.len() / 2).copied().unwrap_or(0);
            let now = self.clock;
            self.pictures
                .retain(|_, p| age(p).is_none_or(|used| used > limit || used + 1 >= now));
        }
    }

    pub fn settled(&self) -> bool {
        let waiting = |p: &Picture| matches!(p, Picture::Waiting);
        !self.pictures.values().any(waiting)
    }

    /// Ask only for what is visible. The second value says that there will be no picture.
    pub fn get(&mut self, key: Key) -> (Option<&egui::TextureHandle>, bool) {
        let entry = self.pictures.entry(key).or_insert_with(|| {
            lock(&self.queue.0).wanted.push(key);
            self.queue.1.notify_one();
            Picture::Waiting
        });
        match entry {
            Picture::Ready(texture, used) => {
                *used = self.clock;
                (Some(texture), false)
            }
            Picture::Waiting => (None, false),
            Picture::Failed => (None, true),
        }
    }
}

impl Drop for Thumbnails {
    /// The threads would keep the library open.
    fn drop(&mut self) {
        lock(&self.queue.0).closed = true;
        self.queue.1.notify_all();
    }
}

fn age(p: &Picture) -> Option<u64> {
    match p {
        Picture::Ready(_, used) => Some(*used),
        _ => None,
    }
}

fn make_thumbnails(queue: &(Mutex<Queue>, Condvar), ctx: &egui::Context) {
    loop {
        let (library, key) = {
            let mut q = lock(&queue.0);
            loop {
                if q.closed {
                    return;
                }
                if let Some(library) = q.library.clone()
                    && let Some(key) = q.wanted.pop()
                {
                    break (library, key);
                }
                q = queue.1.wait(q).unwrap_or_else(PoisonError::into_inner);
            }
        };
        let make = AssertUnwindSafe(|| library.thumbnail(key.0, key.1).ok());
        let picture = catch_unwind(make).unwrap_or(None);
        lock(&queue.0).made.push((key, picture));
        ctx.request_repaint_of(ViewportId::ROOT);
    }
}
