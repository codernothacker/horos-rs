//! Several stacks of one shape that follow each other in time or in the cardiac cycle.
//!
//! What sets the stacks apart is taken from the headers, see [`Dimension`]. Echoes, b-values
//! and anything that is not clear are refused here, because they must not be played as time.

use std::sync::Arc;

use viewer_engine::{CancelToken, Dimension, FrameHeader, PhaseError, Split, split_positions};
use viewer_types::{VoiFunction, Window};

use crate::job::{Job, Progress};
use crate::math::{length, sub};
use crate::source::Frames;
use crate::volume::{
    BuildError, BuildOptions, SeriesVolume, StackPlan, check_parallel, read_headers,
};

/// How far the corners of two phases may be apart, as a part of the smallest voxel side.
const PHASE_TOLERANCE: f64 = 0.1;

/// Why there is no time series. The texts are for the user, with phases, stacks and images
/// counted from one.
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
#[non_exhaustive]
pub enum TimeError {
    #[error("A time series needs at least two phases.")]
    OnePhase,
    #[error(
        "Some positions have {fewest} images and others {most}, so the series cannot be divided \
         into phases."
    )]
    UnequalPhases { fewest: usize, most: usize },
    /// The stacks differ in something known that is not time. Each can be shown on its own,
    /// see [`crate::Selection`]. When several series were given, the frames are counted
    /// through all of them.
    #[error("This is not a series in time. The images differ in {}.", .0.dimension)]
    NotTime(Box<Split>),
    /// The names of all attributes that differ.
    #[error(
        "The images at one position differ in {}, so they are not a series in time alone.",
        .varying.join(", ")
    )]
    Mixed { varying: Vec<&'static str> },
    #[error("The images do not tell what sets those at one position apart.")]
    Unknown,
    #[error(
        "These are diffusion images without a readable b-value for each, so what sets them apart \
         is not known."
    )]
    DiffusionWithoutBValues,
    #[error(
        "{} and {} put the images in different orders.", .attributes[0], .attributes[1]
    )]
    Contradiction { attributes: [&'static str; 2] },
    #[error(
        "The slices were not acquired phase by phase ({attribute}), so no phase shows one moment."
    )]
    Overlap { attribute: &'static str },
    /// Of series that were given in an order.
    #[error("Phase {} is not in the order of time.", .phase + 1)]
    OutOfOrder { phase: usize },
    #[error("Phase {} differs from the first one in {what}.", .phase + 1)]
    DifferentPhase { phase: usize, what: &'static str },
    #[error("One phase needs {} MB, and the limit is {} MB.", .needed >> 20, .limit >> 20)]
    TooLarge { needed: u64, limit: u64 },
    #[error("Phase {}: {error}", .phase + 1)]
    Phase { phase: usize, error: BuildError },
    #[error(transparent)]
    Series(#[from] BuildError),
}

impl From<PhaseError> for TimeError {
    fn from(error: PhaseError) -> Self {
        match error {
            PhaseError::OnePhase => Self::OnePhase,
            PhaseError::UnequalPhases { fewest, most } => Self::UnequalPhases { fewest, most },
            PhaseError::NotTime(split) => Self::NotTime(split),
            PhaseError::Mixed { varying } => Self::Mixed { varying },
            PhaseError::Unknown => Self::Unknown,
            PhaseError::DiffusionWithoutBValues => Self::DiffusionWithoutBValues,
            PhaseError::Contradiction { attributes } => Self::Contradiction { attributes },
            PhaseError::Overlap { attribute } => Self::Overlap { attribute },
            PhaseError::NoPosition { frame } => BuildError::NoGeometry { frame }.into(),
            PhaseError::Differs { frame, what } => BuildError::Mixed { frame, what }.into(),
            PhaseError::NotAligned { frame, offset_mm } => {
                BuildError::NotAligned { frame, offset_mm }.into()
            }
        }
    }
}

struct Phase {
    frames: Arc<dyn Frames>,
    stack: StackPlan,
}

/// The phases of a time series, made from headers alone.
pub struct TimePlan {
    phases: Vec<Phase>,
    dimension: Dimension,
    options: BuildOptions,
}

type Report<'a> = &'a mut dyn FnMut(Progress);

/// Divides a series that holds every position several times, by whatever sets the images at
/// one position apart. [`Dimension::is_time`] tells whether the stacks are phases.
pub fn split_repeated(headers: &[Arc<FrameHeader>]) -> Result<Split, TimeError> {
    let all: Vec<usize> = (0..headers.len()).collect();
    if all.len() < 2 {
        return Err(BuildError::TooFewSlices(all.len()).into());
    }
    // First, as its reasons are about a volume.
    check_parallel(headers, &all)?;
    Ok(viewer_engine::split_repeated(headers)?)
}

/// Only what is time goes on.
fn in_time(split: Split) -> Result<Split, TimeError> {
    if split.dimension.is_time() {
        Ok(split)
    } else {
        Err(TimeError::NotTime(Box::new(split)))
    }
}

/// All phases must have the same voxels in the same places. `headers` holds one of each.
fn check(phases: &[Phase], headers: &[&FrameHeader]) -> Result<(), TimeError> {
    if phases.len() < 2 {
        return Err(TimeError::OnePhase);
    }
    let grid = *phases[0].stack.grid();
    let limit = PHASE_TOLERANCE * grid.smallest_voxel_side();
    for (phase, p) in phases.iter().enumerate() {
        let (a, b) = (&headers[0].file, &headers[phase].file);
        let other = p.stack.grid();
        let mut apart = grid.corners().into_iter().zip(other.corners());
        let what = if a.study_uid != b.study_uid {
            "study"
        } else if a.frame_of_reference_uid != b.frame_of_reference_uid
            || a.frame_of_reference_uid.is_none()
                && (a.series_uid.is_none() || a.series_uid != b.series_uid)
        {
            "frame of reference"
        } else if headers[0].unit != headers[phase].unit {
            "unit"
        } else if grid.dims() != other.dims() {
            "size"
        } else if !apart.all(|(a, b)| length(sub(a, b)) <= limit) {
            "position"
        } else {
            continue;
        };
        return Err(TimeError::DifferentPhase { phase, what });
    }
    Ok(())
}

impl TimePlan {
    /// One series that holds every position several times. Reads all headers, so call it on a
    /// worker, for example with [`Job::spawn`].
    pub fn from_repeated(
        frames: Arc<dyn Frames>,
        options: BuildOptions,
        cancel: &CancelToken,
        progress: Report,
    ) -> Result<Self, TimeError> {
        let total = frames.len();
        let headers = read_headers(&*frames, cancel, &mut |done| {
            progress(Progress { done, total });
        })?;
        let split = in_time(split_repeated(&headers)?)?;
        let phases = split
            .stacks
            .iter()
            .enumerate()
            .map(|(phase, part)| {
                let stack = StackPlan::new(&headers, part, &options)
                    .map_err(|error| TimeError::Phase { phase, error })?;
                let frames = Arc::clone(&frames);
                Ok(Phase { frames, stack })
            })
            .collect::<Result<Vec<_>, TimeError>>()?;
        let first: Vec<&FrameHeader> = split.stacks.iter().map(|p| &*headers[p[0]]).collect();
        check(&phases, &first)?;
        Ok(Self {
            phases,
            dimension: split.dimension,
            options,
        })
    }

    /// One series per phase, in the order of time.
    pub fn from_split(
        series: Vec<Arc<dyn Frames>>,
        options: BuildOptions,
        cancel: &CancelToken,
        progress: Report,
    ) -> Result<Self, TimeError> {
        let total = series.iter().map(|s| s.len()).sum();
        let (mut phases, mut all_headers, mut before) = (Vec::new(), Vec::new(), 0);
        for (phase, frames) in series.into_iter().enumerate() {
            let headers = read_headers(&*frames, cancel, &mut |done| {
                let done = before + done;
                progress(Progress { done, total });
            });
            let wrap = |error| match error {
                BuildError::Cancelled => TimeError::Series(error),
                error => TimeError::Phase { phase, error },
            };
            let headers = headers.map_err(wrap)?;
            before += headers.len();
            let all: Vec<usize> = (0..headers.len()).collect();
            let stack = StackPlan::new(&headers, &all, &options).map_err(wrap)?;
            all_headers.push(headers);
            phases.push(Phase { frames, stack });
        }
        let first: Vec<&FrameHeader> = all_headers.iter().map(|h| &*h[0]).collect();
        check(&phases, &first)?;

        // Slice by slice, one image of each series.
        let mut start = 0;
        let mut positions: Vec<Vec<usize>> = Vec::new();
        for (phase, headers) in phases.iter().zip(&all_headers) {
            let order = phase.stack.order();
            positions.resize(order.len().max(positions.len()), Vec::new());
            for (position, frame) in positions.iter_mut().zip(order) {
                position.push(start + frame);
            }
            start += headers.len();
        }
        let missing = |p: &Vec<usize>| p.len() != phases.len();
        if positions.iter().any(missing) {
            // The same grid from other slices.
            let other = |p: &Phase| p.stack.order().len() != phases[0].stack.order().len();
            let phase = phases.iter().position(other).unwrap_or(0);
            let what = "slices";
            return Err(TimeError::DifferentPhase { phase, what });
        }
        let flat: Vec<&FrameHeader> = all_headers.iter().flatten().map(|h| &**h).collect();
        let split = in_time(split_positions(&flat, positions.clone())?)?;
        for (phase, stack) in split.stacks.iter().enumerate() {
            let given = positions.iter().map(|p| p[phase]);
            if !stack.iter().copied().eq(given) {
                return Err(TimeError::OutOfOrder { phase });
            }
        }
        Ok(Self {
            phases,
            dimension: split.dimension,
            options,
        })
    }

    /// Number of phases, at least 2.
    pub fn len(&self) -> usize {
        self.phases.len()
    }

    pub fn is_empty(&self) -> bool {
        self.phases.is_empty()
    }

    /// What sets the phases apart, with a value for each: time or cardiac phase.
    pub fn dimension(&self) -> &Dimension {
        &self.dimension
    }

    /// The plan of one phase. All have the same grid within a tenth of a voxel.
    pub fn stack(&self, phase: usize) -> Option<&StackPlan> {
        self.phases.get(phase).map(|p| &p.stack)
    }

    /// Loads one phase. Blocks.
    pub fn load(
        &self,
        phase: usize,
        cancel: &CancelToken,
        progress: Report,
    ) -> Result<SeriesVolume, BuildError> {
        let Some(Phase { frames, stack }) = self.phases.get(phase) else {
            return Err(BuildError::TooFewSlices(0));
        };
        let total = stack.order().len();
        stack.load(&**frames, &self.options, cancel, &mut |done| {
            progress(Progress { done, total });
        })
    }
}

#[derive(Clone, Debug)]
pub enum PhaseStatus {
    Ready(Arc<SeriesVolume>),
    Loading(Progress),
    /// Waits for others that are nearer to the current phase.
    Waiting,
    /// Does not fit in memory now. It is loaded when the current phase comes near.
    OutOfMemory,
    Failed(BuildError),
    OutOfRange,
}

enum Slot {
    Missing,
    Ready(Arc<SeriesVolume>),
    Failed(BuildError),
}

/// The phases that fit in memory: the current one and those around it, as in a loop. One
/// phase is loaded at a time. Volumes that a caller still holds after they were dropped here
/// are not counted.
pub struct PhaseStore {
    plan: Arc<TimePlan>,
    slots: Vec<Slot>,
    capacity: usize,
    current: usize,
    job: Option<(usize, Job<SeriesVolume>)>,
    window: Option<(Option<Window>, VoiFunction)>,
    wake: Arc<dyn Fn() + Send + Sync>,
}

impl PhaseStore {
    /// `max_bytes` covers all phases together, the one being loaded included. `wake` is called
    /// on the worker when [`Self::poll`] is worth calling.
    pub fn new(
        plan: Arc<TimePlan>,
        max_bytes: u64,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Result<Self, TimeError> {
        let stacks = || plan.phases.iter().map(|p| &p.stack);
        let volume = stacks().map(StackPlan::volume_bytes).max().unwrap_or(0);
        let peak = stacks().map(StackPlan::peak_bytes).max().unwrap_or(0);
        if peak > max_bytes || volume == 0 {
            return Err(TimeError::TooLarge {
                needed: peak,
                limit: max_bytes,
            });
        }
        // The two slices of the one that is loaded come on top.
        let fit = (max_bytes - (peak - volume)) / volume;
        let capacity = usize::try_from(fit).unwrap_or(usize::MAX).min(plan.len());
        let mut store = Self {
            slots: plan.phases.iter().map(|_| Slot::Missing).collect(),
            plan,
            capacity,
            current: 0,
            job: None,
            window: None,
            wake: Arc::new(wake),
        };
        store.start_next();
        Ok(store)
    }

    pub fn plan(&self) -> &TimePlan {
        &self.plan
    }

    /// The same for a thread that reads the phases on its own.
    pub fn shared_plan(&self) -> Arc<TimePlan> {
        Arc::clone(&self.plan)
    }

    /// Number of phases that are kept at once.
    pub fn capacity(&self) -> usize {
        self.capacity
    }

    pub fn current(&self) -> usize {
        self.current
    }

    /// Steps from the current phase, in the direction that is nearer.
    fn distance(&self, phase: usize) -> usize {
        let n = self.slots.len();
        let up = (phase + n - self.current) % n;
        // Forward first.
        if up * 2 <= n {
            up * 2
        } else {
            (n - up) * 2 + 1
        }
    }

    /// The phases to keep, the nearest first.
    fn wanted(&self) -> Vec<usize> {
        let mut order: Vec<usize> = (0..self.slots.len()).collect();
        order.sort_by_key(|p| self.distance(*p));
        order.truncate(self.capacity);
        order
    }

    /// Drops what is too far away and loads what is near. Phases beyond the last one are
    /// ignored.
    pub fn set_current(&mut self, phase: usize) {
        if phase >= self.slots.len() || phase == self.current {
            return;
        }
        self.current = phase;
        let wanted = self.wanted();
        for (i, slot) in self.slots.iter_mut().enumerate() {
            if matches!(slot, Slot::Ready(_)) && !wanted.contains(&i) {
                *slot = Slot::Missing;
            }
        }
        // It keeps its place until it has ended, so that the limit holds.
        if let Some((loading, job)) = &self.job
            && !wanted.contains(loading)
        {
            job.cancel();
        }
        self.poll();
    }

    /// Takes a finished phase and starts the next one. Call it after `wake`. `true` when a
    /// status changed.
    pub fn poll(&mut self) -> bool {
        let done = self
            .job
            .as_ref()
            .and_then(|(phase, job)| Some((*phase, job.poll()?)));
        let changed = done.is_some();
        if let Some((phase, result)) = done {
            self.job = None;
            let wanted = self.wanted().contains(&phase);
            match result {
                Ok(volume) if wanted => {
                    self.window
                        .get_or_insert((volume.window(), volume.voi_function()));
                    self.slots[phase] = Slot::Ready(Arc::new(volume));
                }
                Ok(_) | Err(BuildError::Cancelled) => {}
                Err(error) => self.slots[phase] = Slot::Failed(error),
            }
        }
        self.start_next();
        changed
    }

    fn start_next(&mut self) {
        if self.job.is_some() {
            return;
        }
        let missing = |p: &usize| matches!(self.slots[*p], Slot::Missing);
        let Some(phase) = self.wanted().into_iter().find(missing) else {
            return;
        };
        let (plan, wake) = (Arc::clone(&self.plan), Arc::clone(&self.wake));
        let job = Job::spawn(
            move |cancel, progress| plan.load(phase, cancel, progress),
            move || wake(),
        );
        self.job = Some((phase, job));
    }

    /// Tries a failed phase again.
    pub fn retry(&mut self, phase: usize) {
        if let Some(slot @ Slot::Failed(_)) = self.slots.get_mut(phase) {
            *slot = Slot::Missing;
            self.start_next();
        }
    }

    pub fn get(&self, phase: usize) -> PhaseStatus {
        match self.slots.get(phase) {
            None => PhaseStatus::OutOfRange,
            Some(Slot::Ready(volume)) => PhaseStatus::Ready(Arc::clone(volume)),
            Some(Slot::Failed(error)) => PhaseStatus::Failed(error.clone()),
            Some(Slot::Missing) => match &self.job {
                Some((loading, job)) if *loading == phase => PhaseStatus::Loading(job.progress()),
                _ if self.wanted().contains(&phase) => PhaseStatus::Waiting,
                _ => PhaseStatus::OutOfMemory,
            },
        }
    }

    /// The window to start with in every phase, from the first one that was loaded.
    pub fn window(&self) -> Option<(Window, VoiFunction)> {
        let (window, function) = self.window?;
        Some((window?, function))
    }
}
