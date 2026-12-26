//! The thread of an open study that reads files, counts pixels and saves.

use super::images::{Facts, Place};
use super::order::Order;
use super::store::{Loaded, SaveFailure, Saved, Snapshot, Store};
use super::values::Measured;
use super::{graphs, growing, horos_file, layer, list};
use crate::films;
use crate::tasks::{Bus, Message, lock};
use crate::viewer::{self, Shades, ViewId};
use std::collections::{HashMap, HashSet};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};
use viewer_engine::{CancelToken, FrameSource, LoadedFrame};
use viewer_library::{ImageId, SeriesId};
use viewer_roi::{Channel, Roi, SeriesVolume, volume_over_series};
use viewer_roi_store::{CsvOptions, Version};
use viewer_roi_tools::{ImageKey, RoiId, Style};
use viewer_types::PlaneGeometry;

/// The first number is that of the state of the study that the answer belongs to.
pub enum Answer {
    Loaded(Result<Box<Loaded>, String>),
    Files(Result<HashSet<ImageId>, String>),
    Facts(u64, ImageKey, Result<Arc<Facts>, String>),
    /// `None` when the image cannot be decoded.
    Stats(u64, RoiId, Arc<Roi>, Option<Measured>),
    Saved(Result<Box<Saved>, SaveFailure>),
    Order(Result<Arc<Order>, String>),
    /// Of a search with this number. `None` when nothing has changed.
    Contours(u64, Option<Arc<super::contours::Found>>),
    /// Files that the user chose for an image.
    Picked(Place, Vec<PathBuf>),
    Opened(Result<horos_file::Opened, String>),
    /// The number says which search it was.
    Grown(u64, Result<Box<growing::Found>, String>),
    /// Of this revision of the document.
    Volume(u64, Result<SeriesVolume, String>),
    /// The smallest value of a series, `None` when it cannot be read.
    Least(SeriesId, Option<f32>),
    /// Of a series, in the order with this number.
    Phases(u64, SeriesId, super::time::Known),
    /// Of the selected ROI.
    Graph(graphs::Kind, Result<graphs::Found, String>),
    /// A new ROI for this image.
    Layer(ImageKey, Result<Roi, String>),
    /// Where the ROIs that were chosen go, as a file of Horos.
    HorosPath(Option<PathBuf>),
    /// What there is to say about it.
    HorosFile(Result<String, String>),
    TablePath(Option<PathBuf>),
    /// How many ROIs were written.
    Table(Result<usize, String>),
}

pub enum Job {
    Load,
    /// Which files with ROIs there are now.
    Look,
    Facts(u64, ImageKey, Place),
    Stats {
        epoch: u64,
        id: RoiId,
        roi: Arc<Roi>,
        place: Place,
        /// The pixels on the screen, if it is there.
        frame: Option<Arc<LoadedFrame>>,
        histogram: bool,
    },
    Order,
    /// For this image, or for the images of its series.
    Open(
        ImageKey,
        Place,
        Option<Vec<(ImageKey, Place)>>,
        Vec<PathBuf>,
        Style,
    ),
    Graph(
        graphs::Kind,
        Arc<Roi>,
        Place,
        Option<Arc<LoadedFrame>>,
        graphs::Wish,
    ),
    Layer(ImageKey, Arc<Roi>, Arc<LoadedFrame>, Shades),
    HorosFile(horos_file::Order, PathBuf),
    Volume(u64, Vec<PlaneGeometry>, Vec<(usize, Arc<Roi>)>),
    Table(Snapshot, CsvOptions, PathBuf),
    /// The number says which one it was.
    Save(u64, Snapshot),
}

/// The outlines, and whether their histogram is wanted as well.
type Wanted = HashMap<RoiId, (Arc<Roi>, bool)>;

/// What the thread and the view both know.
#[derive(Default)]
pub struct Shared {
    /// Locked for as long as a version is saved.
    pub versions: Mutex<Versions>,
    /// The outlines whose pixels are wanted now. Work for others is left out.
    pub wanted: Mutex<Wanted>,
    /// The view has saved for the last time.
    pub ended: AtomicBool,
}

#[derive(Default)]
pub struct Versions {
    /// Those that the next save follows.
    pub before: Vec<Version>,
    /// The number of the last save, and what it gave.
    pub last: Option<(u64, Saved)>,
}

pub struct Worker {
    jobs: Sender<Job>,
    pub shared: Arc<Shared>,
}

impl Worker {
    pub fn start(view: ViewId, store: Store, bus: &Bus) -> std::io::Result<Self> {
        let (jobs, work) = channel::<Job>();
        let shared = Arc::new(Shared::default());
        let (bus, state) = (bus.clone(), Arc::clone(&shared));
        std::thread::Builder::new()
            .name("rois".into())
            .spawn(move || {
                let images = films::source();
                for job in work {
                    let saves = matches!(job, Job::Save(..));
                    let counts = matches!(job, Job::Open(..) | Job::Layer(..) | Job::HorosFile(..));
                    let graph = match &job {
                        Job::Graph(kind, ..) => Some(*kind),
                        _ => None,
                    };
                    let done = AssertUnwindSafe(|| run(job, &store, &state, &images));
                    let answer = match catch_unwind(done) {
                        Ok(answer) => answer,
                        // The view waits for this one.
                        Err(_) if saves => Some(Answer::Saved(Err(SaveFailure::Other(
                            "the program failed unexpectedly".into(),
                        )))),
                        Err(_) if counts => Some(Answer::Opened(Err(
                            "The program failed unexpectedly.".into(),
                        ))),
                        // Or the panel would never ask again.
                        Err(_) => graph.map(|kind| {
                            let why = "the program failed unexpectedly".to_owned();
                            Answer::Graph(kind, Err(why))
                        }),
                    };
                    if let Some(answer) = answer {
                        bus.send(Message::View(view, viewer::Answer::Rois(answer)));
                    }
                }
            })?;
        Ok(Self { jobs, shared })
    }

    pub fn ask(&self, job: Job) {
        let _ = self.jobs.send(job);
    }
}

fn run(job: Job, store: &Store, shared: &Shared, images: &films::Source) -> Option<Answer> {
    match job {
        Job::Load => Some(Answer::Loaded(store.load().map(Box::new))),
        Job::Look => Some(Answer::Files(store.files())),
        Job::Facts(epoch, key, place) => {
            let facts = Facts::read(key, &place, images).map(Arc::new);
            Some(Answer::Facts(epoch, key, facts))
        }
        Job::Stats {
            epoch,
            id,
            roi,
            place,
            frame,
            histogram,
        } => {
            let wanted = |w: &Wanted| w.get(&id).is_some_and(|now| Arc::ptr_eq(&now.0, &roi));
            if !wanted(&lock(&shared.wanted)) {
                return None;
            }
            let read = || images.decode(&place.source, &CancelToken::default()).ok();
            let frame = frame.or_else(|| read().map(Arc::new));
            let measured = frame.map(|f| Measured {
                result: roi.statistics(&f.frame, Channel::Value),
                histogram: histogram.then(|| roi.histogram(&f.frame, Channel::Value, list::BINS)),
                of: Arc::clone(&roi),
            });
            Some(Answer::Stats(epoch, id, roi, measured))
        }
        Job::Order => {
            let order = Order::read(&store.library, store.study);
            Some(Answer::Order(order.map(Arc::new)))
        }
        Job::Open(key, place, series, paths, style) => {
            let facts = Facts::read(key, &place, images);
            let series = series.as_deref();
            let opened =
                facts.map(|facts| horos_file::open(&paths, key, &facts, series, images, &style));
            Some(Answer::Opened(opened))
        }
        Job::Graph(kind, roi, place, frame, wish) => {
            let found = graphs::work(&roi, &place, frame, wish, images);
            Some(Answer::Graph(kind, found))
        }
        Job::Layer(key, roi, frame, shades) => Some(layer::answer(key, &roi, &frame, &shades)),
        Job::HorosFile(order, path) => {
            Some(Answer::HorosFile(horos_file::write(&order, &path, images)))
        }
        Job::Volume(revision, planes, rois) => {
            let rois: Vec<(usize, &Roi)> = rois.iter().map(|(i, r)| (*i, &**r)).collect();
            let result = volume_over_series(&planes, &rois).map_err(|e| e.to_string());
            Some(Answer::Volume(revision, result))
        }
        Job::Table(snapshot, options, path) => {
            Some(Answer::Table(store.write_table(&snapshot, options, &path)))
        }
        Job::Save(number, snapshot) => {
            let mut versions = lock(&shared.versions);
            // The view saved a later state by itself, because it was closed.
            if shared.ended.load(Ordering::Acquire) {
                return None;
            }
            let saved = save(store, snapshot, &mut versions);
            if let Ok(saved) = &saved {
                versions.last = Some((number, saved.clone()));
            }
            Some(Answer::Saved(saved.map(Box::new)))
        }
    }
}

/// The versions are up to date afterwards.
pub fn save(
    store: &Store,
    mut snapshot: Snapshot,
    versions: &mut Versions,
) -> Result<Saved, SaveFailure> {
    snapshot.before.clone_from(&versions.before);
    snapshot.images.retain(|i| !i.rois.is_empty());
    let saved = store.save(&snapshot)?;
    versions.before = saved.versions.clone();
    Ok(saved)
}
