//! The volume and its picture on the GPU: upload, shaders, drafts, full pictures, and the
//! paint callback.
//!
//! A picture is computed in pieces between the frames. While something moves there are drafts
//! with fewer pixels and samples, chosen so that each fits into a frame if possible. The full
//! picture follows when nothing moves any more, and is dropped at the next change. What is on
//! the screen is always one whole picture, never a mixture; [`Picture::shown`] says from where
//! it was made, and everything drawn over it has to follow that.

use super::moving::{self, Seen, Trial};
use super::resting::Resting;
use crate::mpr::coarse::coarser;
use crate::mpr::gpu::{Looks, Tables};
use crate::mpr::look::{CLUTS, Look, Opacity};
use crate::tasks::lock;
use crate::timing;
use eframe::egui::{self, Rect, ViewportId};
use eframe::egui_wgpu::{self, CallbackResources, ScreenDescriptor};
use std::borrow::Cow;
use std::collections::BTreeMap;
use std::ops::ControlFlow;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use viewer_mpr::SeriesVolume;
use viewer_render::wgpu;
use viewer_render::{
    Affine2, Camera, CropBox, DisplayParams, Effort, FULL, Glass, GpuClut, GpuImage, GpuVolume,
    Interpolation, Isosurface, Layer, MOST_BODIES, MOST_SURFACES, Overlay, Pick, Preparation,
    Quality, RayMode, RaycastJob, RaycastPasses, RaycastTarget, Raycaster, RenderError, Renderer,
    ScalarFormat, Shading, Solids, Top, TransferFunction, ViewSlot, ViewTransform, VolumeMask,
    VolumeOptions, VolumeShape, headless,
};
use viewer_types::{Vec3, Volume};

/// How much work the adapter gets, in samples as `viewer-render` counts them.
#[derive(Clone, Copy, Debug)]
pub struct Pace {
    /// In one submission of the exports, at most.
    pub piece: u64,
    /// In one of a window, at most, where [`Speed::piece`] says that it is not too long.
    pub large: u64,
    /// In a frame of a full picture, until it is known how long that takes.
    pub frame: u64,
    /// Never less than this part of it. Frames can be slow for other reasons, and with less
    /// and less work the picture would never be done.
    pub least: f64,
    /// How long the adapter should have to do with it in a frame. The rest of the frame comes on
    /// top of that.
    pub work: Duration,
    /// How many times [`Self::work`] a frame may take when its rays are the heaviest there are,
    /// after rows that cost less.
    pub beyond: f64,
    /// Work of a draft, compared with that of a frame of a full picture.
    pub draft: f64,
    /// How long a whole draft may take, once it is known how long they do: less than a frame of
    /// the screen, which also has the window to draw. Zero: they are never timed, and get the work
    /// of a frame. See [`moving`].
    pub moving: Duration,
    /// The same of a frame of a full picture when nothing has moved for a while, at most. See
    /// [`Self::filled`].
    pub quiet: f64,
    /// Work that is done within this time is no reason to give less. Without a graphics card
    /// some of what the window needs is in that time, so that a little work seems to be slow.
    pub in_time: Duration,
}

impl Pace {
    pub const HARDWARE: Self = Self {
        piece: 8 << 20,
        large: 64 << 20,
        frame: 32 << 20,
        least: 0.125,
        work: Duration::from_millis(12),
        beyond: 4.0,
        draft: 1.3,
        moving: Duration::from_millis(12),
        quiet: 1.5,
        in_time: Duration::ZERO,
    };
    /// About 26 million samples in a second on a computer of GitHub, where the rest of a frame
    /// takes 90 ms.
    pub const SOFTWARE: Self = Self {
        piece: 1 << 20,
        large: 1 << 20,
        frame: 1 << 20,
        least: 0.125,
        work: Duration::from_millis(120),
        // Most rays end early, and then it does several times as much as in the trial.
        beyond: 4.0,
        draft: 1.5,
        moving: Duration::ZERO,
        // Its frames wait for the work, whatever they last.
        quiet: 1.0,
        // As long as a draft may take.
        in_time: Duration::from_millis(180),
    };
}

/// Nothing has moved for this long: time for the full picture.
const QUIET: Duration = Duration::from_millis(150);
/// The adapter has not done the work of so many frames before: it gets no more.
const WAITING: u32 = 2;
/// A full picture that needs more frames than this is preceded by a better draft ...
const SOON: u64 = 8;
/// ... which may take so many times the work of the draft before.
const FINER: u64 = 4;
/// While something moves, what a draft may have grows by no more than this from one to the next:
/// one that is too large is seen as a stop. Not the draft itself, as some of [`DRAFTS`] have more
/// than twice the work of the one before.
const STEP: u64 = 2;
/// Without a sign of the adapter for this long, the next frame looks whether it is there.
const LOST: Duration = Duration::from_secs(1);
/// Frames while a thread hands out the full picture.
const TOLD: Duration = Duration::from_millis(100);
/// So long the shader for volume rendering waits for the first projection.
const FIRST_PICTURE: Duration = Duration::from_millis(500);
/// In one frame, at most. Each takes some time of this thread.
const PIECES: u32 = 256;
/// Bars of a histogram. The editor of the curve shows a part of the values only, and joins
/// those that have no room.
pub const BARS: usize = 1024;

/// From good to bad. The last one is used even when it does not fit into a frame.
pub(super) const DRAFTS: [Quality; 6] = [
    Quality {
        gap: 1.0,
        pixels: 2,
    },
    Quality {
        gap: 1.0,
        pixels: 3,
    },
    Quality {
        gap: 1.5,
        pixels: 4,
    },
    Quality {
        gap: 2.0,
        pixels: 4,
    },
    Quality {
        gap: 2.0,
        pixels: 6,
    },
    Quality {
        gap: 2.0,
        pixels: 8,
    },
];

pub struct Gfx {
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    pub renderer: Renderer,
    /// For red and cyan glasses. Made when somebody wants them.
    glasses: OnceLock<Result<[Renderer; 2], RenderError>>,
    glasses_wanted: AtomicBool,
    target: wgpu::TextureFormat,
    pub caster: Raycaster,
    /// Of [`CLUTS`], those that were needed until now.
    cluts: Mutex<BTreeMap<(usize, Opacity), GpuClut>>,
    pub(super) pace: Pace,
    /// For projections, for volume rendering, for that with another series in it, and for that
    /// with bodies or surfaces.
    speeds: Mutex<[Speed; 4]>,
    /// The same when a thread hands out a full picture. The adapter does more in the same time
    /// when it gets much at once, and a draft that counted on that would come late.
    resting: Mutex<[Option<Speed>; 4]>,
    /// What whole drafts have shown.
    seen: Mutex<[Seen; 4]>,
    /// What `viewer-render` measured, samples in a second.
    trials: Mutex<[Option<f64>; 4]>,
    /// What each shader took, for the output of `--flow`.
    shaders: Mutex<Vec<String>>,
    /// How many pictures were handed out.
    pictures: AtomicU64,
    /// Somebody waits for the shader for volume rendering.
    rendering_wanted: AtomicBool,
    /// The shader for a volume rendering with another series in it is being made.
    making_pair: AtomicBool,
    /// It could not be made. Then the picture says why.
    no_pair: AtomicBool,
    /// The same for bodies and surfaces.
    making_solids: AtomicBool,
    no_solids: AtomicBool,
    /// As if the shader for volume rendering was still being made.
    #[cfg(test)]
    pub no_rendering: AtomicBool,
    wake: Arc<dyn Fn() + Send + Sync>,
}

/// How many times the work of [`Pace::frame`] fits into [`Pace::work`]. This is learned from the
/// time that the adapter spent on it alone. When it is done after its submission says nothing:
/// the queue can hold many frames of the window, and then the least work seems to take a second.
#[derive(Clone, Copy, Debug)]
pub(super) struct Speed {
    now: f64,
    /// That of the slow rows of the last picture. The outer rows often miss the volume and cost
    /// nothing. What they seem to say would be far too much for the rows in the middle.
    known: Option<f64>,
    /// The two lowest of this picture. One alone can be a disturbance.
    low: [f64; 2],
    /// What the adapter has shown to do with the heaviest rays, or 0. A picture during which the
    /// computer was busy must not make the next ones slow.
    trial: f64,
}

impl Speed {
    const MOST: f64 = 256.0;
    const START: Self = Self {
        now: 1.0,
        known: None,
        low: [f64::INFINITY; 2],
        trial: 0.0,
    };

    /// Samples of one submission, at most: twice [`Pace::work`] for the heaviest rays, so that it
    /// takes little more than a second even on an adapter that is fifty times slower than its
    /// trial. Windows resets it after two. Submissions of the software adapter have one size.
    fn piece(&self, pace: &Pace) -> u64 {
        if pace.large <= pace.piece {
            return pace.large;
        }
        let safe = match self.trial > 0.0 {
            true => 2.0 * self.trial * pace.frame as f64,
            false => 1e6,
        };
        (safe as u64).clamp(1 << 16, pace.large)
    }

    /// The adapter did `samples` in `took`. `whole` when that was all a frame may have.
    pub(super) fn learn(&mut self, samples: u64, took: Duration, whole: bool, pace: &Pace) {
        let fits = pace.work.as_secs_f64() / took.as_secs_f64().max(1e-6);
        let new = samples as f64 * fits / pace.frame as f64;
        if new < self.now && took <= pace.in_time {
            return;
        }
        // Down at once. Up in steps, because the rays of the next rows can be much longer than
        // these, and not from a little work, which is mostly the effort to begin.
        if new < self.now || whole {
            let quick = self.now * 1.5;
            let most = self.known.map_or(quick, |known| {
                // Quickly to what is known, slowly beyond it, and never far: there can be many
                // frames of empty rows. The next picture may begin from there.
                let safe = known.max(self.trial);
                let far = (known * 2.0).max(self.trial * pace.beyond);
                quick.min(safe * 1.3).max(self.now * 1.05).min(far)
            });
            self.now = new.min(most).clamp(pace.least, Self::MOST);
            // As it was believed and not as it was measured: a time can be far too short when the
            // signs that a frame began and ended come together. In a draft of two frames the
            // second lowest is the higher one.
            let new = self.now;
            self.low = match self.low {
                [a, _] if new < a => [new, a],
                [a, b] => [a, new.min(b)],
            };
        }
    }

    /// All work of a picture is handed out.
    fn finish(&mut self, pace: &Pace) {
        if self.low[1].is_finite() {
            let known = self.low[1].clamp(pace.least, Self::MOST);
            (self.known, self.now) = (Some(known), known);
        }
        self.low = [f64::INFINITY; 2];
    }

    /// What a trial says, in samples in a second. Only the best one counts, as they are never
    /// too fast.
    fn tried(&mut self, samples: f64, pace: &Pace) {
        let fits = samples * pace.work.as_secs_f64() / pace.frame as f64;
        self.trial = self.trial.max(fits).min(Self::MOST);
    }

    /// The first trial: the adapter may be faster than expected.
    fn measured(&mut self, samples: f64, pace: &Pace) {
        self.tried(samples, pace);
        self.now = self.now.max(self.trial);
    }
}

impl Pace {
    /// How much of the usual work the next frame of a full picture gets when nobody waits for
    /// another one. The rest of a frame is time in which the adapter has nothing to do. Then it
    /// also lowers its clock, seems to be slower, and would get less and less.
    /// `idle` when it had done everything before this frame, which `took` so long.
    fn filled(&self, now: f64, idle: bool, took: Duration) -> f64 {
        let part = took.as_secs_f64() / self.work.as_secs_f64().max(1e-6);
        let next = if part > 2.0 {
            now / 1.25
        } else if idle && part < 1.5 {
            now * 1.25
        } else {
            now
        };
        next.clamp(1.0, self.quiet.max(1.0))
    }
}

/// Of [`Gfx::speeds`].
const PROJECTION: usize = 0;
const RENDERING: usize = 1;
const TOGETHER: usize = 2;
const WITHIN: usize = 3;

/// Volumes and pictures cannot be compared, so each gets a number.
static NUMBERS: AtomicU64 = AtomicU64::new(1);

fn number() -> u64 {
    NUMBERS.fetch_add(1, Ordering::Relaxed)
}

impl Gfx {
    /// Compiles shaders, so not on the UI thread. Those for rays are made with the volume.
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        target: wgpu::TextureFormat,
        pace: Pace,
        wake: Arc<dyn Fn() + Send + Sync>,
    ) -> Result<Arc<Self>, RenderError> {
        let caster = Raycaster::new(device)?.with_pass_limit(pace.piece);
        Ok(Arc::new(Self {
            renderer: Renderer::new(device, queue, target)?,
            glasses: OnceLock::new(),
            glasses_wanted: AtomicBool::new(false),
            target,
            caster,
            cluts: Mutex::default(),
            pace,
            speeds: Mutex::new([Speed::START; 4]),
            resting: Mutex::new([None; 4]),
            seen: Mutex::default(),
            trials: Mutex::default(),
            shaders: Mutex::default(),
            pictures: AtomicU64::new(0),
            rendering_wanted: AtomicBool::new(false),
            making_pair: AtomicBool::new(false),
            no_pair: AtomicBool::new(false),
            making_solids: AtomicBool::new(false),
            no_solids: AtomicBool::new(false),
            #[cfg(test)]
            no_rendering: AtomicBool::new(false),
            device: device.clone(),
            queue: queue.clone(),
            wake,
        }))
    }

    /// The shaders for a picture are there.
    pub fn is_ready(&self, wanted: &Wanted) -> bool {
        #[cfg(test)]
        if self.no_rendering.load(Ordering::Relaxed) && matches!(wanted.mode, RayMode::Volume(_)) {
            return false;
        }
        let masked = wanted.mask.is_some();
        let ready = self.caster.is_ready(&wanted.volume, &wanted.mode, masked);
        if !ready && matches!(wanted.mode, RayMode::Volume(_)) {
            self.rendering_wanted.store(true, Ordering::Relaxed);
        }
        ready
    }

    /// The same for what the series on top needs besides. Asking has it made, so that the volume
    /// can be turned meanwhile.
    pub fn is_ready_with_top(self: &Arc<Self>, wanted: &Wanted) -> bool {
        let Some(top) = &wanted.top else {
            return true;
        };
        let masked = wanted.mask.is_some();
        if let How::Over { .. } = top.how {
            return self.caster.is_ready(&top.volume, &wanted.mode, false);
        }
        if self
            .caster
            .is_ready_with_top(&wanted.volume, &top.volume, masked)
            || self.no_pair.load(Ordering::Relaxed)
        {
            return true;
        }
        if !self.making_pair.swap(true, Ordering::Relaxed) {
            let (gfx, volumes) = (
                Arc::clone(self),
                (wanted.volume.clone(), top.volume.clone()),
            );
            let thread = std::thread::Builder::new().name("3d-pair".into());
            let started = thread.spawn(move || {
                let made = caught(|| gfx.prepare_pair(&volumes.0, &volumes.1, masked));
                drop(volumes);
                gfx.no_pair.store(made.is_err(), Ordering::Relaxed);
                gfx.making_pair.store(false, Ordering::Relaxed);
                (gfx.wake)();
            });
            if started.is_err() {
                self.no_pair.store(true, Ordering::Relaxed);
            }
        }
        false
    }

    /// Makes the shader for a volume rendering with another series in it. Waits for it.
    pub fn prepare_pair(
        &self,
        volume: &GpuVolume,
        top: &GpuVolume,
        masked: bool,
    ) -> Result<(), RenderError> {
        let (device, queue) = (&self.device, &self.queue);
        let made = self
            .caster
            .prepare_with_top(device, queue, volume, top, masked)?;
        self.learn(made, TOGETHER);
        Ok(())
    }

    /// The same for bodies and surfaces, which have a shader of their own.
    pub fn is_ready_with_solids(self: &Arc<Self>, wanted: &Wanted) -> bool {
        let masked = wanted.mask.is_some();
        if wanted.within.is_none()
            || self.caster.is_ready_with_solids(&wanted.volume, masked)
            || self.no_solids.load(Ordering::Relaxed)
        {
            return true;
        }
        if !self.making_solids.swap(true, Ordering::Relaxed) {
            let (gfx, volume) = (Arc::clone(self), wanted.volume.clone());
            let thread = std::thread::Builder::new().name("3d-solids".into());
            let started = thread.spawn(move || {
                let made = caught(|| gfx.prepare_solids(&volume, masked));
                drop(volume);
                gfx.no_solids.store(made.is_err(), Ordering::Relaxed);
                gfx.making_solids.store(false, Ordering::Relaxed);
                (gfx.wake)();
            });
            if started.is_err() {
                self.no_solids.store(true, Ordering::Relaxed);
            }
        }
        false
    }

    /// Makes that shader. Waits for it.
    pub fn prepare_solids(&self, volume: &GpuVolume, masked: bool) -> Result<(), RenderError> {
        let (device, queue) = (&self.device, &self.queue);
        let made = self
            .caster
            .prepare_with_solids(device, queue, volume, masked)?;
        self.learn(made, WITHIN);
        Ok(())
    }

    fn learn(&self, made: Vec<Preparation>, kind: usize) {
        let mut shaders = lock(&self.shaders);
        for p in &made {
            let took = format!("{} {:.0?} + {:.0?}", p.what, p.shader, p.first_use);
            // One that was there already comes again with every volume.
            if !shaders.contains(&took) && shaders.len() < 32 {
                shaders.push(took);
            }
        }
        drop(shaders);
        for speed in made.iter().filter_map(|p| p.speed) {
            lock(&self.trials)[kind] = Some(speed);
            lock(&self.speeds)[kind].measured(speed, &self.pace);
        }
    }

    /// Whether both eyes can have their colours. The first question has them made.
    pub fn glasses(self: &Arc<Self>) -> Option<&Result<[Renderer; 2], RenderError>> {
        if self.glasses.get().is_none() && !self.glasses_wanted.swap(true, Ordering::Relaxed) {
            let gfx = Arc::clone(self);
            let thread = std::thread::Builder::new().name("3d-glasses".into());
            let started = thread.spawn(move || {
                let one = |g| Renderer::for_glass(&gfx.device, &gfx.queue, gfx.target, g);
                let made = caught(|| Ok([one(Glass::Red)?, one(Glass::Cyan)?]));
                let _ = gfx.glasses.set(made);
                (gfx.wake)();
            });
            if let Err(e) = started {
                let _ = self.glasses.set(Err(RenderError::Gpu(e.to_string())));
            }
        }
        self.glasses.get()
    }

    /// The processor does the work of the adapter.
    pub fn is_software(&self) -> bool {
        self.pace.piece == Pace::SOFTWARE.piece
    }

    /// Into [`CLUTS`].
    pub fn clut(&self, i: usize, opacity: Opacity) -> GpuClut {
        let mut cluts = lock(&self.cluts);
        let made = || GpuClut::upload(&self.device, &self.queue, &CLUTS[i].table(opacity));
        cluts.entry((i, opacity)).or_insert_with(made).clone()
    }

    /// What pixels beside the volume get: black, whatever the window.
    pub fn outside(&self, volume: &SeriesVolume, invert: bool) -> f32 {
        let white = invert ^ volume.inverted();
        if white { 1e30 } else { -1e30 }
    }

    /// For the output of `--flow`: how much work a frame gets, and what the trial said.
    fn state(&self) -> String {
        let (speeds, trials) = (lock(&self.speeds).map(|s| s.now), lock(&self.trials));
        let each: Vec<_> = self
            .caster
            .trials()
            .iter()
            .map(|t| format!("{t:.1?}"))
            .collect();
        format!(
            "shaders made in and first used in: {}; speeds {speeds:.2?}, trials {trials:.0?}, {:?}, \
             each {}",
            lock(&self.shaders).join(", "),
            self.pace,
            each.join(" ")
        )
    }

    pub fn wake(&self) {
        (self.wake)();
    }

    /// For [`super::resting`]: what the picture before has taught.
    pub(super) fn speed(&self, kind: usize) -> Speed {
        lock(&self.resting)[kind].unwrap_or(lock(&self.speeds)[kind])
    }

    /// Nothing more is handed out of a picture.
    pub(super) fn learned(&self, kind: usize, mut speed: Speed) {
        speed.finish(&self.pace);
        lock(&self.resting)[kind] = Some(speed);
    }

    /// Samples that take so long, and how many of them a submission may have.
    pub(super) fn chunk(
        &self,
        kind: usize,
        speed: &mut Speed,
        long: Duration,
        parts: &[Part],
    ) -> (u64, u64) {
        for tried in parts.iter().filter_map(|p| p.passes.speed()) {
            speed.tried(tried, &self.pace);
            lock(&self.speeds)[kind].tried(tried, &self.pace);
            lock(&self.trials)[kind] = Some(tried);
        }
        let part = long.as_secs_f64() / self.pace.work.as_secs_f64().max(1e-3);
        let budget = self.pace.frame as f64 * speed.now * part;
        ((budget as u64).max(1), speed.piece(&self.pace))
    }

    /// Samples for one frame.
    fn budget(&self, wanted: &Wanted, draft: bool) -> u64 {
        let speed = lock(&self.speeds)[wanted.kind()].now;
        let part = if draft { self.pace.draft } else { 1.0 };
        (self.pace.frame as f64 * speed * part) as u64
    }
}

// Volumes

/// How exact the volume on the GPU is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Detail {
    #[default]
    Full,
    /// Every second voxel in each direction, after smoothing: an eighth of the memory.
    Coarser,
    /// All voxels, with less grain.
    #[serde(skip)]
    Smooth,
}

pub struct Sent {
    pub volume: GpuVolume,
    /// How often values occur, from the smallest to the largest: 0 to 1, by the logarithm.
    pub histogram: Vec<f32>,
}

/// A volume on its way to the GPU, or there.
pub struct OnGpu {
    pub number: u64,
    pub detail: Detail,
    gfx: Arc<Gfx>,
    shared: Arc<UploadState>,
}

#[derive(Default)]
struct UploadState {
    given_up: AtomicBool,
    percent: AtomicU32,
    done: OnceLock<Result<Sent, RenderError>>,
    /// The shaders are made after the upload.
    prepared: OnceLock<Result<(), RenderError>>,
}

impl Drop for OnGpu {
    fn drop(&mut self) {
        self.shared.given_up.store(true, Ordering::Relaxed);
    }
}

pub(super) fn caught<T>(work: impl FnOnce() -> Result<T, RenderError>) -> Result<T, RenderError> {
    catch_unwind(AssertUnwindSafe(work))
        .unwrap_or(Err(RenderError::Gpu("it failed unexpectedly".into())))
}

impl OnGpu {
    /// `there` is the same volume when another window has sent it already.
    pub fn start(
        gfx: &Arc<Gfx>,
        volume: &Arc<SeriesVolume>,
        detail: Detail,
        there: Option<GpuVolume>,
    ) -> Self {
        let shared = Arc::<UploadState>::default();
        let ours = Arc::clone(gfx);
        let (state, gfx, volume) = (Arc::clone(&shared), Arc::clone(gfx), Arc::clone(volume));
        let result = std::thread::Builder::new()
            .name("3d-upload".into())
            .spawn(move || {
                let sent = caught(|| {
                    Ok(Sent {
                        volume: match there {
                            Some(there) => there,
                            None => upload(&gfx, volume.volume(), detail, &state)?,
                        },
                        histogram: histogram(&volume),
                    })
                });
                // The memory of a volume that nobody waits for goes back at once.
                drop(volume);
                let there = sent.as_ref().ok().map(|s| s.volume.clone());
                let _ = state.done.set(sent);
                (gfx.wake)();
                if let Some(there) = there.filter(|_| !state.given_up.load(Ordering::Relaxed)) {
                    let made = caught(|| prepare(&gfx, &there));
                    drop(there);
                    let _ = state.prepared.set(made);
                    (gfx.wake)();
                }
            });
        if let Err(e) = result {
            let _ = shared.done.set(Err(RenderError::Gpu(e.to_string())));
        }
        Self {
            number: number(),
            detail,
            gfx: ours,
            shared,
        }
    }

    pub fn gfx(&self) -> &Arc<Gfx> {
        &self.gfx
    }

    fn result(&self) -> Option<&Result<Sent, RenderError>> {
        self.shared.done.get()
    }

    pub fn sent(&self) -> Option<&Sent> {
        self.result()?.as_ref().ok()
    }

    pub fn is_on_its_way(&self) -> bool {
        self.result().is_none()
    }

    pub fn error(&self) -> Option<&RenderError> {
        let upload = self.result().and_then(|r| r.as_ref().err());
        upload.or_else(|| self.shared.prepared.get()?.as_ref().err())
    }

    /// For the output of `--flow`.
    pub fn state(&self) -> String {
        let made = self.shared.prepared.get().is_some();
        let sent = self
            .result()
            .map(|r| r.as_ref().map(|s| s.volume.shape().dims));
        format!("sent {sent:?}, shaders tried {made}, {}", self.gfx.state())
    }

    /// 0 to 1.
    pub fn progress(&self) -> f32 {
        self.shared.percent.load(Ordering::Relaxed) as f32 / 100.0
    }
}

/// Makes the shaders and learns how fast they are.
pub(super) fn prepare(gfx: &Gfx, volume: &GpuVolume) -> Result<(), RenderError> {
    let (caster, device, queue) = (&gfx.caster, &gfx.device, &gfx.queue);
    let pictures = || gfx.pictures.load(Ordering::Relaxed);
    let before = pictures();
    let made = caster.prepare_projection(device, queue, volume, false)?;
    gfx.learn(made, PROJECTION);
    (gfx.wake)();
    // A window begins with a projection. Its first picture goes before the next shader.
    let begun = Instant::now();
    while pictures() == before
        && !gfx.rendering_wanted.load(Ordering::Relaxed)
        && begun.elapsed() < FIRST_PICTURE
    {
        std::thread::sleep(Duration::from_millis(2));
    }
    let made = caster.prepare_rendering(device, queue, volume, false)?;
    gfx.learn(made, RENDERING);
    Ok(())
}

fn upload(
    gfx: &Gfx,
    volume: &Volume,
    detail: Detail,
    state: &UploadState,
) -> Result<GpuVolume, RenderError> {
    let less;
    let volume = match detail {
        Detail::Full | Detail::Smooth => volume,
        Detail::Coarser => {
            less = coarser(volume);
            &less
        }
    };
    let options = VolumeOptions {
        format: ScalarFormat::R32Float,
        ..Default::default()
    };
    let shape = VolumeShape::from(volume);
    // A few slices at a time, so that a closed window ends it soon.
    let slice = volume.dims[0] as usize * volume.dims[1] as usize;
    let width = volume.dims[0] as usize;
    let pieces = volume.voxels.chunks(slice.max(1) * 16);
    let pieces = pieces.map(|slices| match detail {
        Detail::Smooth => {
            let slices = slices.chunks(slice.max(1));
            Cow::Owned(slices.flat_map(|s| smooth(s, width)).collect())
        }
        Detail::Full | Detail::Coarser => Cow::Borrowed(slices),
    });
    GpuVolume::from_slices(&gfx.device, &gfx.queue, &shape, options, pieces, |p| {
        let percent = u64::from(p.slices) * 100 / u64::from(p.total.max(1));
        state.percent.store(percent as u32, Ordering::Relaxed);
        if state.given_up.load(Ordering::Relaxed) {
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(())
        }
    })
}

/// A slice with less grain: the filter "Basic Smooth 5x5" of the presets in Horos, whose
/// weights are 1 in 5 x 5 pixels, 4 in 3 x 3 of them and 12 in the middle. Beyond the edge
/// the values go on.
pub fn smooth(slice: &[f32], width: usize) -> Vec<f32> {
    let height = slice.len() / width.max(1);
    // The sum of so many neighbours to both sides, along one axis.
    let sums = |from: &[f32], reach: isize, down: bool| -> Vec<f32> {
        let (count, step) = if down { (height, width) } else { (width, 1) };
        let mut sums = Vec::with_capacity(from.len());
        for y in 0..height {
            for x in 0..width {
                let at = if down { y } else { x };
                let begin = x + y * width - at * step;
                let near = (-reach..=reach).map(|by| {
                    let i = at.saturating_add_signed(by).min(count - 1);
                    from[begin + i * step]
                });
                sums.push(near.sum());
            }
        }
        sums
    };
    let square = |reach| sums(&sums(slice, reach, false), reach, true);
    let (small, large) = (square(1), square(2));
    let all = small.iter().zip(&large).zip(slice);
    all.map(|((small, large), v)| (large + 3.0 * small + 8.0 * v) / 60.0)
        .collect()
}

/// Of some millions of values at most, which is enough for a picture of it.
fn histogram(volume: &SeriesVolume) -> Vec<f32> {
    let voxels = &volume.volume().voxels;
    let [min, max] = volume.range();
    let scale = BARS as f32 / (max - min).max(f32::MIN_POSITIVE);
    let mut counts = [0u32; BARS];
    // Not a multiple of any usual width, so that no column is taken alone.
    let step = (voxels.len() / 4_000_003).max(1) | 1;
    for v in voxels.iter().step_by(step) {
        counts[(((v - min) * scale) as usize).min(BARS - 1)] += 1;
    }
    let logs = counts.map(|n| (n as f32 + 1.0).ln());
    let most = logs.iter().copied().fold(f32::MIN_POSITIVE, f32::max);
    logs.iter().map(|n| n / most).collect()
}

// Pictures

/// Everything that decides about a picture. Also says whether two are the same.
#[derive(Clone)]
pub struct Wanted {
    pub volume: GpuVolume,
    pub number: u64,
    pub camera: Camera,
    pub mode: RayMode,
    pub crop: Option<CropBox>,
    /// What is not hidden, and a number that tells it from others.
    pub mask: Option<(VolumeMask, u64)>,
    /// Another series.
    pub top: Option<OnTop>,
    /// ROIs as bodies, and surfaces. Never beside a series on top.
    pub within: Option<Within>,
    pub size: [u32; 2],
    pub efforts: Efforts,
}

/// The series on top, at its own place in the patient.
#[derive(Clone)]
pub struct OnTop {
    pub volume: GpuVolume,
    pub number: u64,
    pub how: How,
}

/// Bodies on the graphics device, and what they were made of. The number tells them from others.
#[derive(Clone)]
pub struct SentBodies {
    pub bodies: viewer_render::Bodies,
    pub shape: Arc<viewer_roi::Bodies>,
    pub number: u64,
}

/// Bodies and surfaces in a volume rendering.
#[derive(Clone)]
pub struct Within {
    pub sent: Option<SentBodies>,
    pub paints: [viewer_render::Paint; MOST_BODIES],
    pub surfaces: [Option<Isosurface>; MOST_SURFACES],
    pub light: Shading,
    /// Without the volume around them.
    pub alone: bool,
}

impl PartialEq for Within {
    fn eq(&self, other: &Self) -> bool {
        let number = |w: &Self| w.sent.as_ref().map(|s| s.number);
        number(self) == number(other)
            && self.paints == other.paints
            && self.surfaces == other.surfaces
            && self.light == other.light
            && self.alone == other.alone
    }
}

impl Within {
    pub fn solids(&self) -> Solids<'_> {
        Solids {
            bodies: self.sent.as_ref().map(|s| &s.bodies),
            paints: self.paints,
            surfaces: self.surfaces,
            light: self.light,
            alone: self.alone,
        }
    }

    /// How deep a place is inside of each body.
    pub fn depth(&self, at: Vec3) -> [f64; MOST_BODIES] {
        let sent = self.sent.as_ref();
        sent.map_or([-0.5; MOST_BODIES], |s| s.shape.at(at))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum How {
    /// In a volume rendering: both are in the same space, and a ray goes through both.
    Within(TransferFunction),
    /// A projection of its own, laid over that of the volume. `outside` is its value where a
    /// ray meets nothing.
    Over { outside: f32 },
}

impl PartialEq for OnTop {
    fn eq(&self, other: &Self) -> bool {
        self.number == other.number && self.how == other.how
    }
}

impl PartialEq for Wanted {
    fn eq(&self, other: &Self) -> bool {
        self.number == other.number
            && self.camera == other.camera
            && self.mode == other.mode
            && self.crop == other.crop
            && self.cuts() == other.cuts()
            && self.top == other.top
            && self.within == other.within
            && self.size == other.size
    }
}

impl Wanted {
    /// Two pictures with the same number here hide the same voxels.
    pub fn cuts(&self) -> Option<u64> {
        self.mask.as_ref().map(|m| m.1)
    }

    /// The same view of what may be another volume with the same grid.
    pub fn is_alike(&self, other: &Self) -> bool {
        let number = self.number;
        let other = Self {
            number,
            ..other.clone()
        };
        *self == other
    }

    fn kind(&self) -> usize {
        match (&self.mode, &self.top) {
            _ if self.within.is_some() => WITHIN,
            (RayMode::Projection { .. }, _) => PROJECTION,
            (RayMode::Volume(_), None) => RENDERING,
            (RayMode::Volume(_), Some(_)) => TOGETHER,
        }
    }

    /// The camera as it is, but fewer pixels: a draft shows exactly the same part.
    pub fn job(&self, quality: Quality) -> RaycastJob<'_> {
        let job = RaycastJob {
            crop: self.crop,
            mask: self.mask.as_ref().map(|m| &m.0),
            solids: self.within.as_ref().map(Within::solids),
            ..RaycastJob::new(&self.volume, self.camera, self.mode.clone(), quality)
        };
        match &self.top {
            Some(OnTop {
                volume,
                how: How::Within(transfer),
                ..
            }) => {
                let transfer = transfer.clone();
                job.with_top(Top { volume, transfer }, quality)
            }
            _ => job,
        }
    }

    /// The projection that is laid over that of [`Self::job`]. What is hidden of the volume is
    /// not hidden of the other one.
    pub fn job_on_top(&self, quality: Quality) -> Option<RaycastJob<'_>> {
        let top = self.top.as_ref()?;
        let (How::Over { outside }, RayMode::Projection { mode, .. }) = (&top.how, &self.mode)
        else {
            return None;
        };
        let mode = RayMode::Projection {
            mode: *mode,
            outside: *outside,
        };
        Some(RaycastJob {
            crop: self.crop,
            ..RaycastJob::new(&top.volume, self.camera, mode, quality)
        })
    }

    /// With how much work each part of them is. That is the same for every quality.
    fn jobs(&self, quality: Quality) -> impl Iterator<Item = RaycastJob<'_>> {
        let of = |quality| [Some(self.job(quality)), self.job_on_top(quality)];
        let known = self.efforts.0.get_or_init(|| {
            // An error also comes to the picture, which reports it.
            of(FULL).map(|job| job.and_then(|j| j.effort().ok()))
        });
        let jobs = of(quality).into_iter().zip(known.clone());
        jobs.filter_map(|(job, effort)| Some(RaycastJob { effort, ..job? }))
    }

    /// Samples for the whole picture, as `viewer-render` counts them.
    pub(super) fn cost(&self, quality: Quality) -> u64 {
        let size = quality.size(self.size);
        let of = |j: RaycastJob| j.effort.as_ref().map_or(1, |e| j.samples(size, e));
        self.jobs(quality).map(of).sum()
    }
}

/// See [`Wanted::jobs`]. Worked out when it is first needed; [`Picture::update`] forgets it.
#[derive(Clone, Default)]
pub struct Efforts(Arc<OnceLock<[Option<Effort>; 2]>>);

/// One of the pictures that make the one on the screen.
pub(super) struct Part {
    target: RaycastTarget,
    pub passes: RaycastPasses,
}

/// Samples that the next draft may have while something moves, when it was `before` for the last
/// one.
fn in_steps(budget: u64, before: Option<u64>) -> u64 {
    before.map_or(budget, |n| budget.min(n.saturating_mul(STEP)))
}

/// Whether a frame has all that it may have. A small rest does not count, as every submission
/// costs time of its own. Nor does one that is less than the next `row` of pixels, when that is
/// handed out as a whole.
fn is_enough(handed: u64, row: Option<u64>, budget: u64) -> bool {
    handed + budget / 16 >= budget || row.is_some_and(|r| r <= budget && handed + r > budget)
}

impl Part {
    /// Samples that were handed out.
    pub fn done(&self) -> u64 {
        self.passes.samples().0
    }

    pub fn all(&self) -> u64 {
        self.passes.samples().1
    }

    /// The one after the last pixel says that there is no more.
    pub fn is_done(&self) -> bool {
        let (done, all) = self.passes.progress();
        done == all
    }
}

/// A picture that is being computed.
struct Work {
    wanted: Wanted,
    quality: Quality,
    /// With that of the series on top, if it has its own.
    parts: Vec<Part>,
    /// A draft that is handed out in one go.
    at_once: bool,
    /// Has the parts while it hands them out.
    resting: Option<Resting>,
    /// Made because nothing moved, so it is of no use when something does.
    finer: bool,
    began: Instant,
    /// Of [`Pace::filled`].
    filled: f64,
}

impl Work {
    /// 0 to 1.
    fn progress(&self) -> f64 {
        if let Some(resting) = &self.resting {
            return resting.progress();
        }
        let all: u64 = self.parts.iter().map(Part::all).sum();
        self.parts.iter().map(Part::done).sum::<u64>() as f64 / all.max(1) as f64
    }

    fn targets(self) -> Vec<RaycastTarget> {
        let given = self.resting.iter().flat_map(Resting::parts);
        given.chain(self.parts).map(|p| p.target).collect()
    }
}

pub struct Shown {
    pub wanted: Wanted,
    pub quality: Quality,
    /// One, or a second one of the series on top.
    targets: Vec<RaycastTarget>,
    number: u64,
    /// Others have it too as long as they read the picture.
    held: Arc<()>,
}

impl Shown {
    pub fn is_full(&self) -> bool {
        self.quality == FULL
    }

    pub fn images(&self) -> Vec<GpuImage> {
        self.targets.iter().map(|t| t.image().clone()).collect()
    }

    /// Nothing else is drawn over the picture as long as this is there.
    pub fn hold(&self) -> Arc<()> {
        Arc::clone(&self.held)
    }

    /// What the next picture can be drawn over.
    fn free(self) -> Vec<RaycastTarget> {
        match Arc::strong_count(&self.held) {
            1 => self.targets,
            _ => Vec::new(),
        }
    }
}

/// Work that the adapter has.
#[derive(Default)]
struct Waiting {
    /// Frames whose work is not finished.
    frames: u32,
    /// When the adapter came to the work that it is doing.
    began: Option<Instant>,
    /// Finished work, when it is news.
    done: Option<Done>,
    /// Samples and time of the draft that is being computed, of its frames until now ...
    part: (u64, Duration),
    /// ... and of one that is finished, with its kind.
    draft: Option<(usize, u64, Duration)>,
    /// Asks for a frame as soon as something is finished.
    wanted: bool,
}

/// The work of a frame.
#[derive(Clone, Copy)]
struct Done {
    samples: u64,
    took: Duration,
    kind: usize,
    /// All that a frame may have.
    whole: bool,
}

/// `wgpu` says that work is finished only when it is asked, and between two frames nobody asks.
#[derive(Default)]
struct Watch(Arc<AtomicBool>);

impl Watch {
    const EVERY: Duration = Duration::from_millis(2);
    /// Then something is wrong, and the next frame finds out what.
    const LONGEST: Duration = Duration::from_secs(20);

    /// Asks from a thread until `waiting` has no work any more.
    fn begin(&self, device: &wgpu::Device, waiting: &Arc<Mutex<Waiting>>) {
        if self.0.swap(true, Ordering::AcqRel) {
            return;
        }
        let (on, device, waiting) = (Arc::clone(&self.0), device.clone(), Arc::clone(waiting));
        let thread = std::thread::Builder::new().name("3d-watch".into());
        let begun = Instant::now();
        let started = thread.spawn(move || {
            loop {
                let busy = || lock(&waiting).frames > 0 && begun.elapsed() < Self::LONGEST;
                while busy() {
                    let poll = || device.poll(wgpu::PollType::Poll).is_ok();
                    if !catch_unwind(AssertUnwindSafe(poll)).unwrap_or(false) {
                        on.store(false, Ordering::Release);
                        return;
                    }
                    std::thread::sleep(Self::EVERY);
                }
                on.store(false, Ordering::Release);
                // Work that came in between has found this thread, and no other one was begun.
                if !busy() || on.swap(true, Ordering::AcqRel) {
                    return;
                }
            }
        });
        if started.is_err() {
            self.0.store(false, Ordering::Release);
        }
    }
}

/// What was done for the pictures of a view, to see why one takes long.
#[derive(Clone, Copy, Debug, Default)]
struct Counts {
    /// How often something else was wanted than before.
    asked: u32,
    drafts: u32,
    fulls: u32,
    /// Full pictures that were begun and became outdated.
    dropped: u32,
    /// Frames that handed out work, and those that did not because the adapter was behind.
    frames: u32,
    held: u32,
    pieces: u32,
    /// The work of a frame as it was seen last.
    took: Duration,
}

#[derive(Default)]
pub struct Picture {
    counts: Counts,
    shown: Option<Shown>,
    /// For one of two eyes: done, but not on the screen before the other one is.
    ready: Option<Shown>,
    /// It is for one of two eyes.
    pub paired: bool,
    /// Frames of a usual screen from one picture to the next: more than one while a flight is
    /// played that has no more pictures. Then each has more time.
    pub frames: u32,
    work: Option<Work>,
    /// Used again when they have the right size and format.
    spare: Vec<RaycastTarget>,
    /// What was wanted last, and since when.
    asked: Option<(Wanted, Instant)>,
    /// The mouse was let go since then, or nothing was there before: nobody waits for more to come.
    let_go: bool,
    /// Samples that the last draft could have, while something moves.
    moving: Option<u64>,
    trial: Trial,
    waiting: Arc<Mutex<Waiting>>,
    watch: Watch,
    error: Option<RenderError>,
    gpu: Arc<Mutex<ViewGpu>>,
    /// Milliseconds from the start of the last full picture to its last piece.
    pub full_ms: Option<u32>,
    /// The pictures of what is wanted now: pixels of the screen for one of theirs, and when
    /// the last work for them was handed out, in milliseconds.
    pub steps: Vec<(u32, u32)>,
}

impl Picture {
    /// Brings the picture closer to what is wanted now. Never waits.
    pub fn update(&mut self, gfx: &Arc<Gfx>, wanted: Wanted, ctx: &egui::Context) {
        if self.asked.as_ref().is_none_or(|a| a.0 != wanted) {
            // It may be a changed copy of another one.
            let efforts = Efforts::default();
            let wanted = Wanted { efforts, ..wanted };
            self.let_go = self.latest().is_none();
            self.asked = Some((wanted, Instant::now()));
            self.counts.asked += 1;
            self.steps.clear();
            self.error = None;
        }
        self.let_go |= ctx.input(|i| i.pointer.any_released());
        if self.error.is_some() {
            return;
        }
        // The first one that was the same: it knows how much work it is.
        let Some((wanted, _)) = self.asked.clone() else {
            return;
        };
        let result = timing::timed("3d picture", || self.follow(gfx, &wanted, ctx));
        if let Err(e) = result {
            // The picture before would be taken for this one.
            (self.shown, self.ready, self.work) = (None, None, None);
            self.error = Some(e);
        }
    }

    fn follow(
        &mut self,
        gfx: &Arc<Gfx>,
        wanted: &Wanted,
        ctx: &egui::Context,
    ) -> Result<(), RenderError> {
        // A full picture of something else is of no use. The first draft is finished, as
        // otherwise a slow adapter would show nothing during a long movement.
        let outdated = |w: &Work| w.wanted != *wanted && w.finer;
        if self.work.as_ref().is_some_and(outdated)
            && let Some(work) = self.work.take()
        {
            self.spare = work.targets();
            self.counts.dropped += 1;
        }
        if self.work.is_none() {
            let Some(quality) = self.next(gfx, wanted, ctx) else {
                return Ok(());
            };
            let at_once = self.is_at_once(gfx, wanted, quality);
            if at_once && !self.is_time(gfx, ctx)? {
                return Ok(());
            }
            self.start(gfx, wanted, quality)?;
            if let Some(work) = &mut self.work {
                work.at_once = at_once;
            }
        }
        let go_on = self.advance(gfx)?;
        // Until the next piece, or for what is wanted now.
        let done = |s: &Shown| s.is_full() && s.wanted == *wanted;
        if !self.latest().is_some_and(done) {
            let rests = self.work.as_ref().is_some_and(|w| w.resting.is_some());
            if rests {
                // For the words that say how far it is.
                ctx.request_repaint_after_for(TOLD, ViewportId::ROOT);
            } else if go_on {
                ctx.request_repaint_of(ViewportId::ROOT);
            } else {
                // The adapter asks for one before that. This is for a lost device.
                ctx.request_repaint_after_for(LOST, ViewportId::ROOT);
            }
        }
        Ok(())
    }

    /// For how long nothing has moved.
    fn quiet(&self) -> Duration {
        match &self.asked {
            Some((_, since)) if !self.let_go => since.elapsed(),
            _ => QUIET,
        }
    }

    /// Which picture is due, if any.
    fn next(&self, gfx: &Gfx, wanted: &Wanted, ctx: &egui::Context) -> Option<Quality> {
        let shown = self.latest().filter(|s| s.wanted == *wanted);
        let Some(shown) = shown else {
            let shown_before = self.latest().map(|s| s.quality);
            let limited = |budget| in_steps(budget, self.moving);
            if wanted.cost(FULL) <= limited(gfx.budget(wanted, false)) {
                return Some(FULL);
            }
            if let Some(budget) = self.timed(gfx, wanted) {
                let before = self.moving.and(shown_before);
                let found = moving::choose(
                    |q| wanted.cost(q),
                    limited(budget),
                    before,
                    &self.trial,
                    (self.frames > 1).then(Instant::now),
                );
                return Some(found.unwrap_or(DRAFTS[DRAFTS.len() - 1]));
            }
            let budget = limited(gfx.budget(wanted, true));
            let fits = |q: &&Quality| wanted.cost(**q) <= budget;
            return Some(
                *DRAFTS
                    .iter()
                    .find(fits)
                    .unwrap_or(&DRAFTS[DRAFTS.len() - 1]),
            );
        };
        if shown.is_full() {
            return None;
        }
        let quiet = self.quiet();
        if quiet < QUIET {
            ctx.request_repaint_after_for(QUIET - quiet, ViewportId::ROOT);
            return None;
        }
        // On a slow adapter the picture gets better in steps, each of which is worth waiting for.
        let budget = gfx.budget(wanted, false).max(1);
        let soon = (SOON * budget).max(FINER * wanted.cost(shown.quality));
        if wanted.cost(FULL) <= soon {
            return Some(FULL);
        }
        let finer =
            |q: &&Quality| (wanted.cost(shown.quality) + 1..=soon).contains(&wanted.cost(**q));
        Some(*DRAFTS.iter().find(finer).unwrap_or(&FULL))
    }

    /// Samples of a draft that takes as long as it may. None as long as nothing is known, and
    /// where drafts are not timed.
    fn timed(&self, gfx: &Gfx, wanted: &Wanted) -> Option<u64> {
        // Projections are so little work that their times are mostly those of the clock. A hand
        // that goes on after a rest then waited twice as long.
        if self.frames <= 1 && wanted.kind() == PROJECTION {
            return None;
        }
        // Both eyes together have the time of one picture.
        let eyes = if self.paired { 2 } else { 1 };
        let time = gfx.pace.moving * self.frames.clamp(1, 2) / eyes;
        let seen = lock(&gfx.seen)[wanted.kind()];
        (!time.is_zero()).then(|| seen.budget(time)).flatten()
    }

    /// A draft that is known to be done soon is not handed out in parts.
    fn is_at_once(&self, gfx: &Gfx, wanted: &Wanted, quality: Quality) -> bool {
        let cost = wanted.cost(quality);
        let first = self.latest().is_none_or(|s| s.wanted != *wanted);
        // One that is kept or tried has a bit more than the budget.
        let timed = || self.timed(gfx, wanted);
        quality != FULL && first && timed().is_some_and(|b| cost as f64 <= moving::TRY * b as f64)
    }

    /// Whether such a draft can begin. With one of its images in the queue an adapter that has
    /// little time for each never waits for the window: without, some in sixty are lost. Those of
    /// a flight have time to spare, and begin when it is free. False also has a frame come when it
    /// can.
    fn is_time(&mut self, gfx: &Gfx, ctx: &egui::Context) -> Result<bool, RenderError> {
        self.poll(gfx)?;
        let mut waiting = lock(&self.waiting);
        let most = if self.frames > 1 { 1 } else { WAITING };
        if waiting.frames >= most {
            waiting.wanted = true;
            self.counts.held += 1;
            ctx.request_repaint_after_for(LOST, ViewportId::ROOT);
            return Ok(false);
        }
        Ok(true)
    }

    fn start(
        &mut self,
        gfx: &Arc<Gfx>,
        wanted: &Wanted,
        quality: Quality,
    ) -> Result<(), RenderError> {
        let size = quality.size(wanted.size);
        let format = gfx.caster.format_of(&wanted.mode)?;
        let fits = |t: &RaycastTarget| t.image().size() == size && t.texture().format() == format;
        let mut spare = std::mem::take(&mut self.spare).into_iter().filter(fits);
        let mut parts = Vec::new();
        for job in wanted.jobs(quality) {
            let target = match spare.next() {
                Some(target) => target,
                None => gfx.caster.target(&gfx.device, &wanted.mode, size)?,
            };
            parts.push(Part {
                passes: gfx.caster.start(&gfx.device, &gfx.queue, &job, &target)?,
                target,
            });
        }
        let is_first = self.latest().is_none_or(|s| s.wanted != *wanted);
        let budget = self.timed(gfx, wanted);
        let budget = budget.unwrap_or_else(|| gfx.budget(wanted, true));
        let before = self.moving.and(self.latest().map(|s| s.quality));
        self.moving = is_first.then(|| in_steps(budget, self.moving).max(1));
        if is_first && quality != FULL {
            let now = Instant::now();
            let over = wanted.cost(quality) > budget;
            self.trial.follow(quality, before, over, now);
        }
        if quality == FULL {
            self.counts.fulls += 1;
        } else {
            self.counts.drafts += 1;
        }
        let shown = self.latest().is_some_and(|s| s.wanted == *wanted);
        // One eye after the other has its turn in each frame. Without a graphics card the frames
        // wait for the work, whoever hands it out.
        let rests = shown && quality == FULL && !self.paired && gfx.pace.quiet > 1.0;
        let mut resting = None;
        if rests {
            match Resting::start(gfx, wanted.kind(), parts) {
                Ok(started) => (resting, parts) = (Some(started), Vec::new()),
                Err(back) => parts = back,
            }
        }
        self.work = Some(Work {
            at_once: false,
            resting,
            finer: shown || quality == FULL,
            wanted: wanted.clone(),
            quality,
            parts,
            began: Instant::now(),
            // Little is lost if it is too much, and a slow beginning is seen.
            filled: gfx.pace.quiet.min(1.5),
        });
        Ok(())
    }

    /// Learns what is finished. Only a call does. It panics when the driver reports a loss.
    fn poll(&mut self, gfx: &Gfx) -> Result<(), RenderError> {
        let poll = || gfx.device.poll(wgpu::PollType::Poll);
        if catch_unwind(AssertUnwindSafe(poll)).is_err() {
            return Err(RenderError::DeviceLost);
        }
        let mut waiting = lock(&self.waiting);
        if let Some(done) = waiting.done.take() {
            let mut speeds = lock(&gfx.speeds);
            speeds[done.kind].learn(done.samples, done.took, done.whole, &gfx.pace);
            self.counts.took = done.took;
        }
        if let Some((kind, samples, took)) = waiting.draft.take() {
            lock(&gfx.seen)[kind].learn(samples, took);
        }
        Ok(())
    }

    /// Hands out the work for one frame.
    /// False when the adapter has enough to do. Then no frame is needed before it has done
    /// some of that: each would only make its queue longer.
    fn advance(&mut self, gfx: &Gfx) -> Result<bool, RenderError> {
        let quiet = self.quiet();
        let resting = self.work.as_ref().and_then(|w| w.resting.as_ref());
        if let Some(resting) = resting {
            let Some(done) = resting.done() else {
                // It asks for a frame when it is done.
                return Ok(false);
            };
            done.clone()?;
            self.finish(gfx);
            return Ok(true);
        }
        self.poll(gfx)?;
        let Some(work) = &mut self.work else {
            return Ok(true);
        };
        let idle;
        {
            let mut waiting = lock(&self.waiting);
            idle = waiting.frames == 0;
            waiting.wanted = waiting.frames >= WAITING;
            if waiting.wanted {
                self.counts.held += 1;
                return Ok(false);
            }
        }
        // There can be another trial during a picture.
        let kind = work.wanted.kind();
        for speed in work.parts.iter().filter_map(|p| p.passes.speed()) {
            lock(&gfx.speeds)[kind].tried(speed, &gfx.pace);
            lock(&gfx.trials)[kind] = Some(speed);
        }
        let is_draft = work.quality != FULL;
        let is_quiet = quiet >= QUIET && self.asked.as_ref().is_some_and(|a| a.0 == work.wanted);
        let mut budget = gfx.budget(&work.wanted, is_draft);
        if is_quiet && !is_draft {
            work.filled = gfx.pace.filled(work.filled, idle, self.counts.took);
            budget = (budget as f64 * work.filled) as u64;
        }
        if work.at_once {
            // More than all, so that no rest is left.
            budget = budget.max(work.wanted.cost(work.quality) * 2);
        }
        let piece = lock(&gfx.speeds)[kind].piece(&gfx.pace);
        let waiting = Arc::clone(&self.waiting);
        gfx.queue.on_submitted_work_done(move || {
            lock(&waiting).began = Some(Instant::now());
        });
        // By their samples and not by their number: `viewer-render` makes them as small as it
        // thinks is right for the adapter.
        let samples = |parts: &[Part]| parts.iter().map(Part::done).sum::<u64>();
        let before = samples(&work.parts);
        let is_begin = before == 0;
        let mut handed = 0;
        let mut whole = false;
        for _ in 0..PIECES {
            let Some(part) = work.parts.iter_mut().find(|p| !p.is_done()) else {
                break;
            };
            // As much at once as is left, because every submission costs time of its own.
            let left = budget.saturating_sub(handed).max(1);
            if part
                .passes
                .submit_part(&gfx.device, &gfx.queue, left, piece)?
                .is_none()
            {
                break;
            }
            self.counts.pieces += 1;
            let row = part.passes.next_row(piece);
            handed = samples(&work.parts) - before;
            whole = is_enough(handed, row, budget);
            if whole {
                break;
            }
        }
        let finished = work.parts.iter().all(Part::is_done);
        lock(&self.waiting).frames += 1;
        self.counts.frames += 1;
        let (waiting, wake) = (Arc::clone(&self.waiting), Arc::clone(&gfx.wake));
        gfx.queue.on_submitted_work_done(move || {
            let mut waiting = lock(&waiting);
            waiting.frames -= 1;
            waiting.done = waiting.began.take().map(|began| Done {
                samples: handed,
                took: began.elapsed(),
                kind,
                whole,
            });
            if let Some(done) = waiting.done.filter(|_| is_draft) {
                let (samples, took) = if is_begin {
                    Default::default()
                } else {
                    waiting.part
                };
                waiting.part = (samples + done.samples, took + done.took);
                if finished {
                    waiting.draft = Some((kind, waiting.part.0, waiting.part.1));
                }
            }
            if std::mem::take(&mut waiting.wanted) {
                wake();
            }
        });
        self.watch.begin(&gfx.device, &self.waiting);
        if finished {
            self.finish(gfx);
        }
        Ok(true)
    }

    /// All work of the picture is handed out.
    fn finish(&mut self, gfx: &Gfx) {
        if let Some(work) = self.work.take() {
            lock(&gfx.speeds)[work.wanted.kind()].finish(&gfx.pace);
            if work.quality == FULL {
                let ms = work.began.elapsed().as_millis();
                self.full_ms = Some(ms.min(u32::MAX.into()) as u32);
            }
            if let Some((_, since)) = self.asked.as_ref().filter(|a| a.0 == work.wanted) {
                let ms = since.elapsed().as_millis().min(u32::MAX.into()) as u32;
                self.steps.push((work.quality.pixels, ms));
            }
            gfx.pictures.fetch_add(1, Ordering::Relaxed);
            // The adapter works in the order of submissions, so it is done before it is drawn.
            let place = match self.paired {
                true => &mut self.ready,
                false => &mut self.shown,
            };
            let before = place.replace(Shown {
                wanted: work.wanted.clone(),
                quality: work.quality,
                targets: work.targets(),
                number: number(),
                held: Arc::default(),
            });
            self.spare = before.map(Shown::free).unwrap_or_default();
        }
    }

    /// What was finished last, whether it is on the screen or waits for the other eye.
    fn latest(&self) -> Option<&Shown> {
        self.ready.as_ref().or(self.shown.as_ref())
    }

    /// The quality of what is done for `wanted`.
    pub fn done_for(&self, wanted: &Wanted) -> Option<Quality> {
        let done = self.latest().filter(|s| s.wanted == *wanted);
        done.map(|s| s.quality)
    }

    /// Puts what is ready on the screen.
    pub fn show_ready(&mut self) {
        if let Some(ready) = self.ready.take() {
            let before = self.shown.replace(ready);
            self.spare = before.map(Shown::free).unwrap_or_default();
        }
    }

    /// A thread hands out the full picture.
    #[cfg(test)]
    pub fn rests(&self) -> bool {
        self.work.as_ref().is_some_and(|w| w.resting.is_some())
    }

    /// A picture is on its way.
    pub fn is_working(&self) -> bool {
        self.work.is_some()
    }

    /// For the output of `--flow`.
    pub fn state(&self) -> String {
        let shown = self.shown.as_ref().map(|s| (s.wanted.size, s.quality));
        let work = self.work.as_ref().map(|w| {
            let done = w.progress() * 100.0;
            let cost = w.wanted.cost(w.quality) as f64 / 1e6;
            let (size, since) = (w.quality.size(w.wanted.size), w.began.elapsed());
            format!(
                "{size:?} {:?}, {done:.0} % of {cost:.0} M samples in {since:.1?}",
                w.quality
            )
        });
        let waiting = lock(&self.waiting).frames;
        format!(
            "shown {shown:?}, work {work:?}, {:?}, frames at the adapter {waiting}, error {:?}",
            self.counts,
            self.error()
        )
    }

    /// Nothing can be shown at the moment.
    pub fn clear(&mut self) {
        (self.shown, self.ready, self.work) = (None, None, None);
        self.spare = Vec::new();
        (self.asked, self.error) = (None, None);
    }

    /// What is on the screen. It can be from another side than wanted for some frames, and of
    /// another size after the window has changed.
    pub fn shown(&self) -> Option<&Shown> {
        self.shown.as_ref()
    }

    pub fn error(&self) -> Option<RenderError> {
        self.error.clone().or_else(|| lock(&self.gpu).error.clone())
    }

    /// The full picture of what was wanted last is on the screen.
    pub fn is_settled(&self) -> bool {
        let shown = self.shown.as_ref().filter(|s| s.is_full());
        shown.is_some_and(|s| self.asked.as_ref().is_some_and(|a| a.0 == s.wanted))
    }

    /// How much of the full picture is there, 0 to 1.
    pub fn progress(&self) -> Option<f32> {
        let work = self.work.as_ref().filter(|w| w.quality == FULL)?;
        Some(work.progress() as f32)
    }

    /// Fills `rect`, which must have the shape of the picture that is shown. `looks` has the
    /// series on top only if it is the one of that picture.
    pub fn paint(&self, gfx: &Arc<Gfx>, rect: Rect, looks: Looks) -> Option<Paint> {
        let shown = self.shown()?;
        // Volume rendering already has its colours.
        let colours = matches!(shown.wanted.mode, RayMode::Volume(_));
        Some(Paint {
            gfx: Arc::clone(gfx),
            gpu: Arc::clone(&self.gpu),
            rect,
            images: shown.images(),
            number: shown.number,
            looks: if colours { plain() } else { looks },
            glass: None,
        })
    }
}

/// For a picture that has its colours.
pub fn plain() -> Looks {
    Looks {
        base: Look::default(),
        base_inverted: false,
        over: None,
    }
}

/// A point of the volume that is looked for on the GPU.
pub struct Picking(Arc<OnceLock<Result<Option<Pick>, RenderError>>>);

impl Picking {
    /// What a picture shows at a pixel. The adapter has to answer, so another thread waits.
    pub fn start(gfx: &Arc<Gfx>, picture: Wanted, pixel: [f64; 2]) -> Self {
        let found = Arc::<OnceLock<_>>::default();
        let (answer, gfx) = (Arc::clone(&found), Arc::clone(gfx));
        let result = std::thread::Builder::new()
            .name("3d-pick".into())
            .spawn(move || {
                let job = picture.job(FULL);
                let size = picture.size;
                let caster = &gfx.caster;
                let pick = || caster.pick(&gfx.device, &gfx.queue, &job, size, pixel);
                let _ = answer.set(caught(pick));
                (gfx.wake)();
            });
        if let Err(e) = result {
            let _ = found.set(Err(RenderError::Gpu(e.to_string())));
        }
        Self(found)
    }

    pub fn result(&self) -> Option<&Result<Option<Pick>, RenderError>> {
        self.0.get()
    }
}

/// The same description for the GPU and for the reference on the CPU. The picture fills the
/// viewport, whatever its number of pixels. The looks are for projections only.
pub fn display<'a, I, C>(
    images: &'a [I],
    size: [u32; 2],
    viewport: [f64; 2],
    looks: &Looks,
    clut: impl Fn(usize, Opacity) -> &'a C,
) -> Option<DisplayParams<'a, I, C>> {
    let zoom: [f64; 2] = std::array::from_fn(|i| viewport[i] / f64::from(size[i].max(1)));
    let interpolation = match size.map(f64::from) == viewport {
        true => Interpolation::Nearest,
        false => Interpolation::Linear,
    };
    let layer = |image, look: &Look, inverted: bool, clut| Layer {
        image,
        window: look.window,
        voi: look.voi,
        invert: look.invert ^ inverted,
        clut,
        interpolation,
    };
    let base = &looks.base;
    let colours = (base.clut > 0).then(|| clut(base.clut, Opacity::Solid));
    Some(DisplayParams {
        base: layer(images.first()?, base, looks.base_inverted, colours),
        overlay: looks.over.as_ref().zip(images.get(1)).map(|(over, image)| {
            let (look, inverted, opacity) = over;
            let colours = clut(look.clut, look.opacity(*inverted));
            Overlay {
                layer: layer(image, look, *inverted, Some(colours)),
                // Both have the same camera.
                pixel_from_base: Affine2::IDENTITY,
                opacity: *opacity,
            }
        }),
        view: ViewTransform {
            center: size.map(|n| (f64::from(n) - 1.0) / 2.0),
            zoom: zoom[0],
            rotation: 0.0,
            flip_h: false,
            flip_v: false,
            pixel_aspect: zoom[1] / zoom[0],
        },
        background: [0.0; 3],
    })
}

/// GPU objects of one view, touched only while painting.
#[derive(Default)]
struct ViewGpu {
    slot: Option<ViewSlot>,
    prepared: Option<(u64, Looks, [i32; 4])>,
    /// The slot is for this one.
    glass: Option<Glass>,
    /// Of what is prepared: no other picture has it.
    number: u64,
    error: Option<RenderError>,
}

impl ViewGpu {
    /// While it can be drawn.
    fn picture(&self) -> Option<u64> {
        (self.prepared.is_some() && self.error.is_none()).then_some(self.number)
    }
}

pub struct Paint {
    gfx: Arc<Gfx>,
    gpu: Arc<Mutex<ViewGpu>>,
    rect: Rect,
    /// With that of the series on top, if it has its own.
    images: Vec<GpuImage>,
    number: u64,
    looks: Looks,
    /// Drawn only in the colours of one eye.
    glass: Option<Glass>,
}

impl Paint {
    pub fn behind(self, glass: Glass) -> Self {
        Self {
            glass: Some(glass),
            ..self
        }
    }

    /// `None` while the one for its glass is not there.
    fn renderer(&self) -> Option<&Renderer> {
        let Some(glass) = self.glass else {
            return Some(&self.gfx.renderer);
        };
        let [red, cyan] = self.gfx.glasses()?.as_ref().ok()?;
        Some(match glass {
            Glass::Red => red,
            Glass::Cyan => cyan,
        })
    }

    /// What [`Self::display`] needs.
    fn tables(&self) -> Tables<GpuClut> {
        self.looks.tables(|i, opacity| self.gfx.clut(i, opacity))
    }

    fn display<'a>(
        &'a self,
        viewport: [f64; 2],
        tables: &'a Tables<GpuClut>,
    ) -> Result<DisplayParams<'a>, RenderError> {
        let size = self.images.first().map_or([1; 2], GpuImage::size);
        let clut = |i, opacity| tables.get(i, opacity);
        let params = display(&self.images, size, viewport, &self.looks, clut);
        params.ok_or(RenderError::Gpu("there is no picture".into()))
    }

    /// The picture without a window. Waits for the adapter.
    pub fn pixels(
        &self,
        size: [u32; 2],
        format: wgpu::TextureFormat,
    ) -> Result<Vec<u8>, RenderError> {
        let gfx = &self.gfx;
        let viewport = size.map(f64::from);
        let tables = self.tables();
        let params = self.display(viewport, &tables)?;
        headless::render(&gfx.device, &gfx.queue, &params, size, format)
    }

    fn encode(&self, gpu: &mut ViewGpu, screen: &ScreenDescriptor) -> Result<(), RenderError> {
        // The same rounding egui applies when it sets the viewport for `paint`.
        let px = egui::PaintCallbackInfo {
            viewport: self.rect,
            clip_rect: self.rect,
            pixels_per_point: screen.pixels_per_point,
            screen_size_px: screen.size_in_pixels,
        }
        .viewport_in_pixels();
        let place = [px.left_px, px.top_px, px.width_px, px.height_px];
        let wanted = (self.number, self.looks.clone(), place);
        if gpu.glass != self.glass {
            (gpu.glass, gpu.slot, gpu.prepared) = (self.glass, None, None);
        }
        if gpu.prepared.as_ref() == Some(&wanted) && gpu.error.is_none() {
            return Ok(());
        }
        gpu.prepared = None;
        gpu.number = timing::note_new_picture();
        let gfx = &self.gfx;
        let Some(renderer) = self.renderer() else {
            return Ok(());
        };
        let viewport = [px.width_px, px.height_px].map(f64::from);
        let tables = self.tables();
        let params = self.display(viewport, &tables)?;
        let slot = gpu
            .slot
            .get_or_insert_with(|| renderer.new_slot(&gfx.device));
        renderer.prepare(
            &gfx.device,
            &gfx.queue,
            slot,
            &params,
            [px.left_px as f32, px.top_px as f32],
            viewport,
        )?;
        gpu.prepared = Some(wanted);
        Ok(())
    }
}

impl egui_wgpu::CallbackTrait for Paint {
    fn prepare(
        &self,
        _: &wgpu::Device,
        _: &wgpu::Queue,
        screen: &ScreenDescriptor,
        _: &mut wgpu::CommandEncoder,
        _: &mut CallbackResources,
    ) -> Vec<wgpu::CommandBuffer> {
        let mut gpu = lock(&self.gpu);
        gpu.error = self.encode(&mut gpu, screen).err();
        Vec::new()
    }

    fn picture(&self) -> Option<u64> {
        lock(&self.gpu).picture()
    }

    fn paint(
        &self,
        _: egui::PaintCallbackInfo,
        pass: &mut wgpu::RenderPass<'static>,
        _: &CallbackResources,
    ) {
        let gpu = lock(&self.gpu);
        // After an error the slot may still hold the previous picture.
        if gpu.error.is_none()
            && let Some(slot) = &gpu.slot
            && let Some(renderer) = self.renderer()
        {
            renderer.draw(pass, slot);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Frames until `work` samples are done, their time, and the longest one. The adapter needs
    /// `rest` for everything else in a frame and does so many samples in a second.
    fn run(
        pace: Pace,
        trial: f64,
        real: f64,
        rest: Duration,
        mut work: f64,
    ) -> (Duration, Duration) {
        let mut speed = Speed::START;
        speed.measured(trial, &pace);
        let (mut all, mut longest) = (Duration::ZERO, Duration::ZERO);
        while work > 0.0 {
            let now = (pace.frame as f64 * speed.now).min(work);
            let took = Duration::from_secs_f64(now / real);
            work -= now;
            all += rest + took;
            longest = longest.max(rest + took);
            speed.learn(now as u64, took, true, &pace);
            assert!(all < Duration::from_secs(1000), "it does not end");
        }
        (all, longest)
    }

    /// Windows resets a graphics card that is busy with one submission for two seconds.
    #[test]
    fn no_submission_takes_long_on_an_adapter_that_is_fifty_times_slower() {
        let pace = Pace::HARDWARE;
        // Not even a trial.
        assert!(Speed::START.piece(&pace) <= 1 << 20);
        // Of samples in a second: from weak to the best.
        for trial in [30e6, 100e6, 1.2e9, 30e9] {
            let slow = trial / 50.0;
            let one = |speed: &Speed, part: f64| {
                let budget = (pace.frame as f64 * speed.now * part) as u64;
                budget.min(speed.piece(&pace))
            };
            let mut speed = Speed::START;
            speed.measured(trial, &pace);
            // The first draft, on one that has never been as fast as its trial.
            let first = one(&speed, pace.draft);
            let took = first as f64 / slow;
            assert!(took < 1.3, "{trial}: {took}");
            // Empty rows let a frame have much, and then the adapter becomes slow.
            for _ in 0..200 {
                let samples = pace.frame as f64 * speed.now;
                speed.learn(samples as u64, Duration::from_micros(100), true, &pace);
            }
            assert!(speed.now > 3.0 * speed.trial, "{trial}: {}", speed.now);
            let took = one(&speed, 1.0) as f64 / slow;
            assert!(took < 1.3, "after empty rows: {trial}: {took}");
        }
    }

    /// It does so many times the usual work in 12 ms as its clock lets it, and the clock follows
    /// how busy it was: with nothing more than the usual work it would stay slow.
    #[test]
    fn an_adapter_that_waits_gets_more_until_it_is_busy() {
        let pace = Pace::HARDWARE;
        let ms = |t: f64| Duration::from_secs_f64(t / 1e3);
        let frame = 1000.0 / 60.0;
        let (mut clock, mut filled, mut took) = (0.4, 1.0, 12.0);
        let mut speed = Speed::START;
        // The drafts before it.
        speed.learn(pace.frame, ms(took / clock), true, &pace);
        let mut samples = 0.0;
        for i in 0..200 {
            filled = pace.filled(filled, took < frame, ms(took));
            let work = pace.frame as f64 * speed.now * filled;
            took = work / pace.frame as f64 / clock * 12.0;
            speed.learn(work as u64, ms(took), true, &pace);
            let busy = (took / frame).min(1.0);
            clock += 0.1 * ((0.2 + 0.8 * busy).powi(2) - clock);
            // Never so much that a hand which comes back would wait for it.
            assert!(took < 36.0, "{took}");
            if i >= 150 {
                samples += busy / 50.0;
            }
        }
        assert!(samples > 0.95, "busy for {samples} of the time");
        // Without it, and what is slow for another reason.
        assert_eq!(pace.filled(1.0, false, ms(12.0)), 1.0);
        assert_eq!(pace.filled(1.25, true, ms(30.0)), 1.0);
        assert_eq!(Pace::SOFTWARE.filled(1.0, true, ms(12.0)), 1.0);
    }

    /// The signs that a frame began and ended can come together, and then it took no time.
    #[test]
    fn a_time_that_is_far_too_short_does_not_make_the_next_draft_large() {
        for pace in [Pace::HARDWARE, Pace::SOFTWARE] {
            let mut speed = Speed::START;
            speed.measured(pace.frame as f64 / pace.work.as_secs_f64(), &pace);
            let usual = (pace.frame as f64 * 0.2) as u64;
            for _ in 0..20 {
                speed.learn(usual, pace.work, true, &pace);
                speed.learn(usual / 2, pace.work, true, &pace);
                speed.finish(&pace);
            }
            let before = speed.now;
            // A draft of two frames, whose second one is what is left of it.
            speed.learn(usual, Duration::from_micros(5), true, &pace);
            speed.learn(usual / 20, pace.work / 4, false, &pace);
            speed.finish(&pace);
            let now = speed.now;
            assert!(now <= 1.6 * before, "{before} then {now}");
        }
    }

    /// The speed is far too high for one draft. And from a view with nearly nothing to a full one
    /// and back, which is known before.
    #[test]
    fn one_wrong_speed_does_not_make_the_next_draft_the_finest() {
        // Samples of a full picture, and of the drafts.
        let of = |full: f64, q: &Quality| {
            (full * 0.5 / q.gap / f64::from(q.pixels).powi(2)).ceil() as u64
        };
        let mut before = None;
        let mut next = |full: f64, budget: u64| {
            let budget = in_steps(budget, before);
            before = Some(budget);
            let quality = DRAFTS.iter().find(|q| of(full, q) <= budget);
            of(full, quality.unwrap_or(&DRAFTS[DRAFTS.len() - 1]))
        };
        let (usual, empty, full) = (40_000_000, 10e6, 3600e6);
        let drafts = |all: f64| DRAFTS.map(|q| of(all, &q));
        let right = next(full, usual);
        assert!(right <= usual);
        // It was the finest one, with ten times the work of a frame and more.
        assert!(drafts(full)[0] > 10 * usual);
        assert!(next(full, 1 << 40) <= 2 * usual);
        assert_eq!(next(full, usual), right);
        for _ in 0..3 {
            assert_eq!(next(empty, usual), drafts(empty)[0]);
            assert_eq!(next(full, usual), right);
        }
        // An adapter that has become faster is believed after some pictures.
        let mut last = right;
        for _ in 0..6 {
            last = next(full, 500_000_000);
        }
        assert_eq!(last, drafts(full)[0]);
        // The first one after a rest is as large as the speed allows.
        assert_eq!(in_steps(usual, None), usual);
    }

    #[test]
    fn a_frame_ends_with_a_whole_row() {
        // Ten rows fit, and a bit more.
        assert!(!is_enough(90, Some(10), 105));
        assert!(is_enough(100, Some(10), 105));
        assert!(is_enough(80, Some(30), 105));
        // Not one row fits: parts of it, as many as may be.
        assert!(!is_enough(50, Some(200), 105));
        assert!(is_enough(105, Some(200), 105));
        // The same where a row needs several submissions anyway. The last one is not tiny.
        assert!(!is_enough(80, None, 105));
        assert!(is_enough(100, None, 105));
    }

    /// Numbers of a run on Windows without a graphics card. A row had 0.6 million samples and
    /// needed three submissions, and what the window needed took most of the time.
    #[test]
    fn a_picture_does_not_get_slow_because_the_window_needs_time_as_well() {
        let pace = Pace::SOFTWARE;
        let (all, row, part) = (411_000_000u64, 611_000u64, 210_000u64);
        // Before it the computer was busy with opening the window.
        let mut speed = Speed {
            now: 0.72,
            known: Some(0.72),
            trial: 0.67,
            ..Speed::START
        };
        for _ in 0..3 {
            let (mut done, mut frames) = (0, 0);
            let (mut seconds, mut longest) = (0.0, 0.0f64);
            while done < all {
                let budget = (pace.frame as f64 * speed.now) as u64;
                let mut handed = 0;
                let mut whole = false;
                while done < all && !whole {
                    let next = part.min(row - done % row).min(budget - handed);
                    let next = next.min(all - done);
                    (handed, done) = (handed + next, done + next);
                    // The next row is never handed out as a whole.
                    whole = is_enough(handed, None, budget);
                }
                let window = [0.01, 0.08, 0.03, 0.085][frames % 4];
                let took = window + handed as f64 / 33e6;
                speed.learn(handed, Duration::from_secs_f64(took), whole, &pace);
                longest = longest.max(took);
                seconds += took + 0.1;
                frames += 1;
            }
            // With 0.4 million in each frame it took 145 s.
            assert!(seconds < 45.0 && longest < 0.2, "{seconds} s, {longest}");
            // The last draft of another view: little work beside the window.
            speed.learn(100_000, Duration::from_millis(95), false, &pace);
            speed.finish(&pace);
        }
    }

    /// Numbers of a run on Windows without a graphics card: the trial said 138 574 samples in a
    /// second, there were 26 million, and a full projection had 149 million.
    #[test]
    fn a_wrong_measurement_does_not_starve_the_picture() {
        let ms = Duration::from_millis;
        let (all, longest) = run(Pace::SOFTWARE, 138_574.0, 26e6, ms(92), 149e6);
        assert!(all < ms(13_000), "{all:?}");
        assert!(longest < ms(400), "{longest:?}");
        // The same with a right one.
        let (all, longest) = run(Pace::SOFTWARE, 26e6, 26e6, ms(92), 149e6);
        assert!(all < ms(12_000) && longest < ms(400), "{all:?} {longest:?}");
        // A window of its own, where hardly any time of a frame is left.
        let (all, longest) = run(Pace::SOFTWARE, 138_574.0, 26e6, ms(205), 50e6);
        assert!(all < ms(7_000) && longest < ms(500), "{all:?} {longest:?}");
        // A computer on which everything else is slow already.
        let (all, _) = run(Pace::SOFTWARE, 1e5, 10e6, ms(600), 149e6);
        assert!(all < ms(120_000), "{all:?}");
    }

    /// A rendering with a veil of soft tissue takes a quarter more than one of bone alone. It
    /// must not lose pixels for that.
    #[test]
    fn a_draft_that_costs_a_little_more_keeps_its_pixels() {
        let cost = |q: &Quality| 1.0 / (q.gap * f64::from(q.pixels).powi(2));
        for pair in DRAFTS.windows(2) {
            assert!(cost(&pair[0]) > cost(&pair[1]), "{pair:?}");
        }
        // On a computer where this one just fits for bone alone.
        let usual = Quality {
            gap: 1.5,
            pixels: 4,
        };
        let budget = cost(&usual) / 1.26;
        let found = DRAFTS.iter().find(|q| cost(q) <= budget).unwrap();
        assert_eq!(found.pixels, usual.pixels);
    }

    /// Pictures whose outer rows cost a tenth of those in the middle: how long the longest work
    /// of each was, and all of it.
    fn pictures(size: f64, count: usize, disturbed: usize) -> Vec<(Duration, Duration)> {
        let (pace, mut speed) = (Pace::SOFTWARE, Speed::START);
        let picture = |n| {
            let mut done = 0.0;
            let (mut all, mut longest) = (Duration::ZERO, Duration::ZERO);
            let mut frames = 0;
            while done < size {
                let now = (pace.frame as f64 * speed.now).min(size - done);
                let middle = (0.3..0.7).contains(&(done / size));
                let mut took = now / if middle { 100e6 } else { 1000e6 };
                frames += 1;
                // Another program needed the processor.
                if n == disturbed && frames == 9 {
                    took += 2.0;
                }
                done += now;
                let took = Duration::from_secs_f64(took);
                (all, longest) = (all + took, longest.max(took));
                speed.learn(now as u64, took, done < size, &pace);
            }
            speed.finish(&pace);
            (longest, all)
        };
        (0..count).map(picture).collect()
    }

    #[test]
    fn empty_rows_do_not_promise_that_the_next_are_empty() {
        let ms = Duration::from_millis;
        // With many frames of empty rows as well.
        for size in [600e6, 6000e6] {
            for (longest, all) in &pictures(size, 6, 99)[1..] {
                assert!(*longest < ms(250), "{longest:?}");
                assert!(all.as_secs_f64() < size / 170e6, "{all:?}");
            }
            let after = &pictures(size, 6, 2)[3..];
            assert!(after.iter().all(|p| p.0 < ms(250)), "{after:?}");
        }
    }

    /// A graphics card gets much work, and frames stay fluent also when it does less than was
    /// promised.
    #[test]
    fn work_follows_the_adapter() {
        let ms = Duration::from_millis;
        for (trial, real) in [(3e9, 30e9), (3e9, 1.5e9), (1e6, 3e9), (3e9, 3e9)] {
            let (all, longest) = run(Pace::HARDWARE, trial, real, ms(8), 1.2e9);
            let pure = Duration::from_secs_f64(1.2e9 / real);
            assert!(all < pure * 4 + ms(400), "{trial} {real}: {all:?}");
            assert!(longest < ms(60), "{trial} {real}: {longest:?}");
        }
    }

    /// The computer was busy during a picture, so that the adapter seemed to do hardly anything.
    /// Then there is as much work in a frame as before, or as much as is safe for the heaviest
    /// rays, within this many frames.
    #[test]
    fn a_busy_time_is_forgotten() {
        let ms = Duration::from_millis;
        for (pace, trial, real, frames) in [
            // Through a virtual machine: numbers of a run, where rays end early.
            (Pace::HARDWARE, 1.0e9, 7e9, 45),
            (Pace::HARDWARE, 3e9, 3e9, 10),
            (Pace::SOFTWARE, 26e6, 26e6, 12),
            (Pace::SOFTWARE, 6e6, 9e6, 5),
        ] {
            let mut speed = Speed::START;
            speed.measured(trial, &pace);
            let frame = |speed: &mut Speed, real: f64, n: u32| {
                let samples = pace.frame as f64 * speed.now;
                // Times are never quite the same.
                let noise = [1.0, 1.1, 0.95, 1.05][n as usize % 4];
                let took = Duration::from_secs_f64(samples / real * noise);
                speed.learn(samples as u64, took, true, &pace);
                took
            };
            for n in 0..60 {
                frame(&mut speed, real, n);
            }
            speed.finish(&pace);
            let before = speed.now;
            for n in 0..40 {
                frame(&mut speed, real / 100.0, n);
            }
            speed.finish(&pace);
            assert_eq!(speed.now, pace.least, "it is slow at once");
            let what = format!("{pace:?} {trial}: {before}");
            // Then the next picture goes on from there.
            let enough = (before * 0.7).min(speed.trial * pace.beyond * 0.95);
            let mut needed = 0;
            while speed.now < enough {
                let took = frame(&mut speed, real, needed);
                assert!(took < pace.work * 2 + ms(1), "{took:?} {what}");
                needed += 1;
                assert!(needed <= frames, "{} {what}", speed.now);
            }
        }
    }

    /// A trial that was much too low, and then another one during the picture.
    #[test]
    fn a_better_trial_helps_the_picture_on_its_way() {
        let pace = Pace::SOFTWARE;
        let mut speed = Speed {
            now: pace.least,
            known: Some(pace.least),
            ..Speed::START
        };
        speed.tried(0.13e6, &pace);
        assert!(speed.trial < 0.02 && speed.now == pace.least);
        speed.tried(26e6, &pace);
        // A lower one later changes nothing.
        speed.tried(1e6, &pace);
        let mut frames = 0;
        while speed.now < 2.5 {
            let samples = pace.frame as f64 * speed.now;
            let took = Duration::from_secs_f64(samples / 26e6);
            speed.learn(samples as u64, took, true, &pace);
            frames += 1;
            assert!(frames <= 10, "{}", speed.now);
        }
    }

    #[test]
    fn the_filter_has_the_weights_of_horos() {
        // 60 in the middle of 7 x 6 pixels gives the weights themselves.
        let mut slice = vec![0.0; 42];
        slice[3 + 7 * 2] = 60.0;
        #[rustfmt::skip]
        let wanted = [
            0.0, 1.0, 1.0,  1.0, 1.0, 1.0, 0.0,
            0.0, 1.0, 4.0,  4.0, 4.0, 1.0, 0.0,
            0.0, 1.0, 4.0, 12.0, 4.0, 1.0, 0.0,
            0.0, 1.0, 4.0,  4.0, 4.0, 1.0, 0.0,
            0.0, 1.0, 1.0,  1.0, 1.0, 1.0, 0.0,
            0.0, 0.0, 0.0,  0.0, 0.0, 0.0, 0.0,
        ];
        let made = smooth(&slice, 7);
        let near = |(a, b): (&f32, &f32)| (a - b).abs() < 1e-5;
        assert!(made.iter().zip(&wanted).all(near), "{made:?}");
        // At the edges too, nothing gets brighter or darker.
        assert!(
            smooth(&[-1000.0; 42], 7)
                .iter()
                .all(|v| (v + 1000.0).abs() < 1e-3)
        );
        assert!(smooth(&[7.0; 2], 1).iter().all(|v| (v - 7.0).abs() < 1e-6));
    }
}
