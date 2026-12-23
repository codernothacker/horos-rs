//! Several stacks of one shape: phases, time points or repetitions.
//!
//! What sets the phases apart is not known here. The engine's headers have no Trigger Time
//! (0018,1060), Nominal Percentage of Cardiac Phase (0020,9241), Temporal Position Identifier
//! (0020,0100) or Index (0020,9128), Acquisition Number (0020,0012), Acquisition Time
//! (0008,0032), Acquisition DateTime (0008,002A), Content Time (0008,0033), Frame Reference
//! Time (0054,1300), Echo Time (0018,0081) or b-value (0018,9087). So phases have an order and
//! no times, and [`PhaseOrder`] tells where the order comes from.

use std::sync::Arc;

use viewer_engine::{CancelToken, FrameHeader};
use viewer_types::{VoiFunction, Window, dot};

use crate::job::{Job, Progress};
use crate::math::{length, sub, unit};
use crate::source::Frames;
use crate::volume::{
    BuildError, BuildOptions, SAME_POSITION, SeriesVolume, StackPlan, check_parallel, read_headers,
};

/// How far the corners of two phases may be apart, as a part of the smallest voxel side.
const PHASE_TOLERANCE: f64 = 0.1;

/// Where the order of the phases comes from. `Display` gives a text for the user.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PhaseOrder {
    /// The order of the series that were given.
    Split,
    /// Instance Number, among the images at each position.
    InstanceNumber,
    /// Order in the file, among the frames at each position.
    FrameNumber,
}

impl std::fmt::Display for PhaseOrder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Split => "Phases in the order of the series",
            Self::InstanceNumber => "Phases in the order of the image numbers",
            Self::FrameNumber => "Phases in the order of the frames in the file",
        })
    }
}

/// Why there is no time series. The texts are for the user, with phases counted from one.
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
    #[error(
        "Images {} and {} are at one position and their order is not known, because the image \
         numbers are missing or equal.", .first + 1, .second + 1
    )]
    UnknownOrder { first: usize, second: usize },
    #[error("Phase {} differs from the first one in {what}.", .phase + 1)]
    DifferentPhase { phase: usize, what: &'static str },
    #[error("One phase needs {} MB, and the limit is {} MB.", .needed >> 20, .limit >> 20)]
    TooLarge { needed: u64, limit: u64 },
    #[error("Phase {}: {error}", .phase + 1)]
    Phase { phase: usize, error: BuildError },
    #[error(transparent)]
    Series(#[from] BuildError),
}

struct Phase {
    frames: Arc<dyn Frames>,
    stack: StackPlan,
}

/// The phases of a time series, made from headers alone.
pub struct TimePlan {
    phases: Vec<Phase>,
    order: PhaseOrder,
    options: BuildOptions,
}

type Report<'a> = &'a mut dyn FnMut(Progress);

/// Frames of each phase, in the order of the phases.
fn divide(headers: &[Arc<FrameHeader>]) -> Result<(Vec<Vec<usize>>, PhaseOrder), TimeError> {
    let all: Vec<usize> = (0..headers.len()).collect();
    if all.len() < 2 {
        return Err(BuildError::TooFewSlices(all.len()).into());
    }
    let planes = check_parallel(headers, &all)?;
    let normal = unit(planes[0].normal());
    let height = |i: usize| dot(planes[i].origin, normal);
    let mut sorted = all;
    sorted.sort_by(|a, b| height(*a).total_cmp(&height(*b)));
    let mut positions: Vec<Vec<usize>> = Vec::new();
    for frame in sorted {
        match positions.last_mut() {
            Some(p) if height(frame) - height(p[0]) < SAME_POSITION => {
                let offset_mm = length(sub(planes[frame].origin, planes[p[0]].origin));
                if offset_mm > PHASE_TOLERANCE * planes[0].col_spacing.min(planes[0].row_spacing) {
                    return Err(BuildError::NotAligned { frame, offset_mm }.into());
                }
                p.push(frame);
            }
            _ => positions.push(vec![frame]),
        }
    }
    let counts = || positions.iter().map(Vec::len);
    let (fewest, most) = (counts().min().unwrap_or(0), counts().max().unwrap_or(0));
    if fewest != most {
        return Err(TimeError::UnequalPhases { fewest, most });
    }
    if most < 2 {
        return Err(TimeError::OnePhase);
    }
    let mut order = PhaseOrder::InstanceNumber;
    for position in &mut positions {
        position.sort_by_key(|f| (headers[*f].file.instance_number, headers[*f].frame));
        for pair in position.windows(2) {
            let (a, b) = (&headers[pair[0]], &headers[pair[1]]);
            let uid = &a.file.instance_uid;
            let numbers = (a.file.instance_number, b.file.instance_number);
            if uid.is_some() && *uid == b.file.instance_uid && a.frame != b.frame {
                order = PhaseOrder::FrameNumber;
            } else if numbers.0.is_none() || numbers.0 == numbers.1 {
                return Err(TimeError::UnknownOrder {
                    first: pair[0].min(pair[1]),
                    second: pair[0].max(pair[1]),
                });
            }
        }
    }
    let phase = |k: usize| positions.iter().map(|p| p[k]).collect();
    Ok(((0..most).map(phase).collect(), order))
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
        let (parts, order) = divide(&headers)?;
        let phases = parts
            .iter()
            .enumerate()
            .map(|(phase, part)| {
                let stack = StackPlan::new(&headers, part, &options)
                    .map_err(|error| TimeError::Phase { phase, error })?;
                let frames = Arc::clone(&frames);
                Ok(Phase { frames, stack })
            })
            .collect::<Result<Vec<_>, TimeError>>()?;
        let first: Vec<&FrameHeader> = parts.iter().map(|p| &*headers[p[0]]).collect();
        Self::check(phases, &first, order, options)
    }

    /// One series per phase, in the order of the phases.
    pub fn from_split(
        series: Vec<Arc<dyn Frames>>,
        options: BuildOptions,
        cancel: &CancelToken,
        progress: Report,
    ) -> Result<Self, TimeError> {
        let total = series.iter().map(|s| s.len()).sum();
        let (mut phases, mut first, mut before) = (Vec::new(), Vec::new(), 0);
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
            first.push(Arc::clone(&headers[0]));
            phases.push(Phase { frames, stack });
        }
        let first: Vec<&FrameHeader> = first.iter().map(|h| &**h).collect();
        Self::check(phases, &first, PhaseOrder::Split, options)
    }

    /// All phases must have the same voxels in the same places.
    fn check(
        phases: Vec<Phase>,
        headers: &[&FrameHeader],
        order: PhaseOrder,
        options: BuildOptions,
    ) -> Result<Self, TimeError> {
        if phases.len() < 2 {
            return Err(TimeError::OnePhase);
        }
        let grid = *phases[0].stack.grid();
        let limit = PHASE_TOLERANCE * grid.smallest_voxel_side();
        for (phase, p) in phases.iter().enumerate() {
            let (a, b) = (&headers[0].file, &headers[phase].file);
            let other = p.stack.grid();
            let apart = grid.corners().into_iter().zip(other.corners());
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
            } else if !apart.into_iter().all(|(a, b)| length(sub(a, b)) <= limit) {
                "position"
            } else {
                continue;
            };
            return Err(TimeError::DifferentPhase { phase, what });
        }
        Ok(Self {
            phases,
            order,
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

    pub fn order(&self) -> PhaseOrder {
        self.order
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
