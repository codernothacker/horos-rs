//! The thread of an open study that reads files, counts pixels and saves.

use super::images::{Facts, Place};
use super::store::{Loaded, SaveFailure, Saved, Snapshot, Store};
use super::values::Measured;
use crate::tasks::{Bus, Message, lock};
use crate::viewer::{self, ViewId};
use std::collections::{HashMap, HashSet};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};
use viewer_engine::{CancelToken, DicomSource, FrameSource, LoadedFrame};
use viewer_library::ImageId;
use viewer_roi::{Channel, Roi};
use viewer_roi_store::Version;
use viewer_roi_tools::{ImageKey, RoiId};

/// The first number is that of the state of the study that the answer belongs to.
pub enum Answer {
    Loaded(Result<Box<Loaded>, String>),
    Files(Result<HashSet<ImageId>, String>),
    Facts(u64, ImageKey, Result<Arc<Facts>, String>),
    /// `None` when the image cannot be decoded.
    Stats(u64, RoiId, Arc<Roi>, Option<Measured>),
    Saved(Result<Box<Saved>, SaveFailure>),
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
    },
    /// The number says which one it was.
    Save(u64, Snapshot),
}

/// What the thread and the view both know.
#[derive(Default)]
pub struct Shared {
    /// Locked for as long as a version is saved.
    pub versions: Mutex<Versions>,
    /// The outlines whose pixels are wanted now. Work for others is left out.
    pub wanted: Mutex<HashMap<RoiId, Arc<Roi>>>,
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
                let images = DicomSource::default();
                for job in work {
                    let saves = matches!(job, Job::Save(..));
                    let done = AssertUnwindSafe(|| run(job, &store, &state, &images));
                    let answer = match catch_unwind(done) {
                        Ok(answer) => answer,
                        // The view waits for this one.
                        Err(_) if saves => Some(Answer::Saved(Err(SaveFailure::Other(
                            "the program failed unexpectedly".into(),
                        )))),
                        Err(_) => None,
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

fn run(job: Job, store: &Store, shared: &Shared, images: &DicomSource) -> Option<Answer> {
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
        } => {
            let wanted =
                |w: &HashMap<RoiId, Arc<Roi>>| w.get(&id).is_some_and(|now| Arc::ptr_eq(now, &roi));
            if !wanted(&lock(&shared.wanted)) {
                return None;
            }
            let read = || images.decode(&place.source, &CancelToken::default()).ok();
            let frame = frame.or_else(|| read().map(Arc::new));
            let measured = frame.map(|f| Measured {
                result: roi.statistics(&f.frame, Channel::Value),
                of: Arc::clone(&roi),
            });
            Some(Answer::Stats(epoch, id, roi, measured))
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
    versions.before = vec![saved.version.clone()];
    Ok(saved)
}
