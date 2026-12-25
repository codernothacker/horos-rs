//! Runs a plug-in to its end, or ends it.

use crate::input::{Input, VolumeInfo};
use crate::sandbox::{self, Clock, Module, Part};
use crate::{Gives, INTERFACE, Manifest, Output};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

/// All instances together, in MB.
const ALL_MEMORY: usize = 2048;
/// JSON for more images than any study has.
const LONGEST_INPUT: usize = 64 << 20;

/// Where the values come from and go to. Called from several threads.
pub trait Images: Send + Sync {
    /// Row by row. The error is for the user.
    fn read(&self, image: usize) -> Result<Arc<[f32]>, String>;
    /// A byte for each pixel of its image, 1 inside. `None` for an ROI without area.
    fn mask(&self, roi: usize) -> Option<Vec<u8>>;
    /// Once for each image that was asked for, in any order. All numbers are finite. Nothing
    /// of it counts before the run has ended well.
    fn write(&self, image: usize, values: Vec<f32>) -> Result<(), String>;
}

/// Shared with whoever waits.
#[derive(Default)]
pub struct Control {
    pub cancel: AtomicBool,
    parts: Mutex<Vec<f32>>,
}

impl Control {
    pub fn stop(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    pub(crate) fn report(&self, part: usize, done: f32) {
        let mut parts = self.parts.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(p) = parts.get_mut(part) {
            *p = p.max(done);
        }
    }

    /// From 0 to 1.
    pub fn progress(&self) -> f32 {
        let parts = self.parts.lock().unwrap_or_else(PoisonError::into_inner);
        parts.iter().sum::<f32>() / parts.len().max(1) as f32
    }
}

/// Below what the manifest says.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub seconds: u32,
    pub threads: usize,
}

pub struct Job {
    pub manifest: Arc<Manifest>,
    /// `interface`, `volume` and the kind of `write` are filled in.
    pub input: Input,
    pub images: Arc<dyn Images>,
    pub limits: Limits,
}

/// Why there is no result.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Ended {
    #[error("Stopped.")]
    Cancelled,
    #[error("The plug-in took longer than {0} s and was ended.")]
    TooLong(u32),
    #[error("The plug-in needs more memory than the {0} MB that it may use, and was ended.")]
    Memory(usize),
    #[error("The plug-in was ended: {0}.")]
    Broken(&'static str),
    #[error("The result of the plug-in is not used: {0}.")]
    Wrong(String),
    #[error("The plug-in says: {0}")]
    Said(String),
    #[error("{0}")]
    Unreadable(String),
    #[error("{0}")]
    Unwritable(String),
}

/// Blocks until all is done. The images that were asked for have been written when it ends
/// well, and only then.
pub fn run(module: &Module, job: Job, control: &Arc<Control>) -> Result<Output, Ended> {
    let Job {
        manifest,
        mut input,
        images,
        limits,
    } = job;
    let wrong = |why: &str| Err(Ended::Wrong(why.to_owned()));
    input.interface = INTERFACE;
    input.volume = input.volume.or_else(|| VolumeInfo::of(&input.images));
    input.parameters = manifest.settle(&input.parameters);
    if !manifest.patient {
        input.patient = None;
    }
    if !manifest.gives(Gives::Images) {
        input.write = [0, 0];
    }
    let [first, end] = input.write;
    if first > end || end > input.images.len() {
        return wrong("images were asked for that do not exist");
    }
    if input.rois.iter().any(|r| r.image >= input.images.len()) {
        return wrong("there are ROIs on images that do not exist");
    }
    if input.images[first..end].iter().any(|i| i.colour) {
        return Err(Ended::Unreadable(
            "There are colour images among them, and plug-ins get only images with single values."
                .into(),
        ));
    }
    let memory = manifest.memory_mb as usize;
    let instances = match manifest.parallel {
        true => limits
            .threads
            .min(ALL_MEMORY / memory.max(1))
            .min(end - first)
            .max(1),
        false => 1,
    };
    // More parts than threads, so that no thread waits long for the last one.
    let parts = match instances {
        1 => 1,
        n => (n * 4).min(end - first),
    };
    *control.parts.lock().unwrap_or_else(PoisonError::into_inner) = vec![0.0; parts];
    let infos = Arc::new(std::mem::take(&mut input.images));
    let rois = Arc::new(input.rois.iter().map(|r| r.image).collect::<Vec<_>>());
    let seconds = limits.seconds.min(manifest.seconds);
    let clock = Arc::new(Clock::new(seconds, infos.len()));
    let prepare = |number: usize| {
        let at = |n: usize| first + (end - first) * n / parts;
        let write = [at(number), at(number + 1)];
        let json = json(&input, &infos, write)?;
        Ok(Part {
            json,
            infos: Arc::clone(&infos),
            rois: Arc::clone(&rois),
            write,
            images: Arc::clone(&images),
            control: Arc::clone(control),
            number,
            manifest: Arc::clone(&manifest),
            memory: memory << 20,
            clock: Arc::clone(&clock),
        })
    };
    let next = AtomicUsize::new(0);
    let failed = Mutex::new(None);
    let work = || {
        let mut output = Output::default();
        loop {
            let n = next.fetch_add(1, Ordering::Relaxed);
            let over = failed.lock().is_ok_and(|f| f.is_some());
            if n >= parts || over {
                return output;
            }
            match prepare(n).and_then(|p| sandbox::part(module, p)) {
                Ok(out) => output = out,
                Err(e) => {
                    let mut failed = failed.lock().unwrap_or_else(PoisonError::into_inner);
                    failed.get_or_insert(e);
                }
            }
            control.report(n, 1.0);
        }
    };
    // Always on threads of its own, so that a mistake in the interpreter ends only the run.
    let output = std::thread::scope(|scope| {
        let threads: Vec<_> = (0..instances).map(|_| scope.spawn(work)).collect();
        let joined = threads.into_iter().map(|t| t.join());
        joined.collect::<Result<Vec<_>, _>>()
    });
    if let Some(why) = failed.into_inner().unwrap_or_else(PoisonError::into_inner) {
        return Err(why);
    }
    match output {
        Ok(mut all) if control.cancel.load(Ordering::Relaxed) => {
            all.clear();
            Err(Ended::Cancelled)
        }
        // Several instances give nothing but images.
        Ok(mut all) => Ok(all.pop().unwrap_or_default()),
        Err(_) => Err(Ended::Broken("the program could not go on with it")),
    }
}

fn json(
    input: &Input,
    infos: &Arc<Vec<crate::ImageInfo>>,
    write: [usize; 2],
) -> Result<Vec<u8>, Ended> {
    // The images are shared between the parts, so they are put in only here.
    let part = Input {
        images: infos.as_ref().clone(),
        write,
        ..input.clone()
    };
    let json = serde_json::to_vec(&part).ok();
    json.filter(|j| j.len() <= LONGEST_INPUT)
        .ok_or_else(|| Ended::Unreadable("There are too many images for a plug-in.".into()))
}
