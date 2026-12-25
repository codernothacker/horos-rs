//! The volume and its picture on the GPU: upload, shaders, drafts, full pictures, and the
//! paint callback.
//!
//! A picture is computed in pieces between the frames. While something moves there are drafts
//! with fewer pixels and samples, chosen so that each fits into a frame if possible. The full
//! picture follows when nothing moves any more, and is dropped at the next change. What is on
//! the screen is always one whole picture, never a mixture; [`Picture::shown`] says from where
//! it was made, and everything drawn over it has to follow that.

use crate::mpr::coarse::coarser;
use crate::mpr::look::{CLUTS, Look, MOST_CLUTS, Opacity};
use crate::tasks::lock;
use crate::timing;
use eframe::egui::{self, Rect, ViewportId};
use eframe::egui_wgpu::{self, CallbackResources, ScreenDescriptor};
use std::ops::ControlFlow;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use viewer_mpr::SeriesVolume;
use viewer_render::wgpu;
use viewer_render::{
    Camera, CropBox, DisplayParams, FULL, Glass, GpuClut, GpuImage, GpuVolume, Interpolation,
    Layer, Pick, Preparation, Quality, RayMode, RaycastJob, RaycastPasses, RaycastTarget,
    Raycaster, RenderError, Renderer, ScalarFormat, ViewSlot, ViewTransform, VolumeMask,
    VolumeOptions, VolumeShape, headless,
};
use viewer_types::{Volume, dot};

/// How much work the adapter gets, in samples as `viewer-render` counts them.
#[derive(Clone, Copy, Debug)]
pub struct Pace {
    /// In one submission, at most.
    pub piece: u64,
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
}

impl Pace {
    pub const HARDWARE: Self = Self {
        piece: 8 << 20,
        frame: 32 << 20,
        least: 0.125,
        work: Duration::from_millis(12),
        beyond: 4.0,
        draft: 1.3,
    };
    /// About 26 million samples in a second on a computer of GitHub, where the rest of a frame
    /// takes 90 ms.
    pub const SOFTWARE: Self = Self {
        piece: 1 << 20,
        frame: 1 << 20,
        least: 0.125,
        work: Duration::from_millis(120),
        beyond: 2.0,
        draft: 1.5,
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
/// Without a sign of the adapter for this long, the next frame looks whether it is there.
const LOST: Duration = Duration::from_secs(1);
/// So long the shader for volume rendering waits for the first projection.
const FIRST_PICTURE: Duration = Duration::from_millis(500);
/// In one frame, at most. Each takes some time of this thread.
const PIECES: u32 = 256;
/// Bars of a histogram.
pub const BARS: usize = 96;

/// From good to bad. The last one is used even when it does not fit into a frame.
const DRAFTS: [Quality; 5] = [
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
    cluts: Vec<OnceLock<GpuClut>>,
    pace: Pace,
    /// For projections and for volume rendering.
    speeds: Mutex<[Speed; 2]>,
    /// What `viewer-render` measured, samples in a second.
    trials: Mutex<[Option<f64>; 2]>,
    /// How many pictures were handed out.
    pictures: AtomicU64,
    /// Somebody waits for the shader for volume rendering.
    rendering_wanted: AtomicBool,
    /// As if the shader for volume rendering was still being made.
    #[cfg(test)]
    pub no_rendering: AtomicBool,
    wake: Arc<dyn Fn() + Send + Sync>,
}

/// How many times the work of [`Pace::frame`] fits into [`Pace::work`]. This is learned from the
/// time that the adapter spent on it alone. When it is done after its submission says nothing:
/// the queue can hold many frames of the window, and then the least work seems to take a second.
#[derive(Clone, Copy, Debug)]
struct Speed {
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

    /// The adapter did `samples` in `took`. `whole` when that was all a frame may have.
    fn learn(&mut self, samples: u64, took: Duration, whole: bool, pace: &Pace) {
        let fits = pace.work.as_secs_f64() / took.as_secs_f64().max(1e-6);
        let new = samples as f64 * fits / pace.frame as f64;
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

/// Of [`Gfx::speeds`].
fn kind(mode: &RayMode) -> usize {
    usize::from(matches!(mode, RayMode::Volume(_)))
}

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
            cluts: (0..MOST_CLUTS).map(|_| OnceLock::new()).collect(),
            pace,
            speeds: Mutex::new([Speed::START; 2]),
            trials: Mutex::default(),
            pictures: AtomicU64::new(0),
            rendering_wanted: AtomicBool::new(false),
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

    pub fn clut(&self, i: usize) -> &GpuClut {
        let made = || {
            let table = CLUTS[i].table(Opacity::Solid);
            GpuClut::upload(&self.device, &self.queue, &table)
        };
        self.cluts[i].get_or_init(made)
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
            "speeds {speeds:.2?}, trials {trials:.0?}, {:?}, each {}",
            self.pace,
            each.join(" ")
        )
    }

    /// Samples for one frame.
    fn budget(&self, mode: &RayMode, draft: bool) -> u64 {
        let speed = lock(&self.speeds)[kind(mode)].now;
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

fn caught<T>(work: impl FnOnce() -> Result<T, RenderError>) -> Result<T, RenderError> {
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
fn prepare(gfx: &Gfx, volume: &GpuVolume) -> Result<(), RenderError> {
    let (caster, device, queue) = (&gfx.caster, &gfx.device, &gfx.queue);
    let learn = |made: Vec<Preparation>, kind: usize| {
        for speed in made.iter().filter_map(|p| p.speed) {
            lock(&gfx.trials)[kind] = Some(speed);
            lock(&gfx.speeds)[kind].measured(speed, &gfx.pace);
        }
    };
    let pictures = || gfx.pictures.load(Ordering::Relaxed);
    let before = pictures();
    learn(caster.prepare_projection(device, queue, volume, false)?, 0);
    (gfx.wake)();
    // A window begins with a projection. Its first picture goes before the next shader.
    let begun = Instant::now();
    while pictures() == before
        && !gfx.rendering_wanted.load(Ordering::Relaxed)
        && begun.elapsed() < FIRST_PICTURE
    {
        std::thread::sleep(Duration::from_millis(2));
    }
    learn(caster.prepare_rendering(device, queue, volume, false)?, 1);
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
        Detail::Full => volume,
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
    let pieces = volume.voxels.chunks(slice.max(1) * 16);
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
    pub size: [u32; 2],
}

impl PartialEq for Wanted {
    fn eq(&self, other: &Self) -> bool {
        self.number == other.number
            && self.camera == other.camera
            && self.mode == other.mode
            && self.crop == other.crop
            && self.cuts() == other.cuts()
            && self.size == other.size
    }
}

impl Wanted {
    /// Two pictures with the same number here hide the same voxels.
    pub fn cuts(&self) -> Option<u64> {
        self.mask.as_ref().map(|m| m.1)
    }

    /// The camera as it is, but fewer pixels: a draft shows exactly the same part.
    pub fn job(&self, quality: Quality) -> RaycastJob<'_> {
        RaycastJob {
            crop: self.crop,
            mask: self.mask.as_ref().map(|m| &m.0),
            ..RaycastJob::new(&self.volume, self.camera, self.mode.clone(), quality)
        }
    }

    /// Samples for the whole picture, at most, as `viewer-render` counts them.
    fn cost(&self, quality: Quality) -> u64 {
        let job = self.job(quality);
        let shape = self.volume.shape();
        let part = self.crop.unwrap_or_else(|| CropBox::whole(shape));
        let [a, b, c] = part.half_axes;
        let longest = [(1.0, 1.0), (1.0, -1.0), (-1.0, 1.0), (-1.0, -1.0)]
            .map(|(m, n)| {
                let v: [f64; 3] = std::array::from_fn(|i| a[i] + m * b[i] + n * c[i]);
                2.0 * dot(v, v).sqrt()
            })
            .into_iter()
            .fold(0.0, f64::max);
        let each = match &self.mode {
            RayMode::Projection { .. } => 1,
            RayMode::Volume(look) if look.shading.is_some() => 8,
            RayMode::Volume(_) => 2,
        };
        let [w, h] = quality.size(self.size).map(u64::from);
        w * h * each * ((longest / job.gap).ceil() as u64 + 1)
    }
}

/// A picture that is being computed.
struct Work {
    wanted: Wanted,
    quality: Quality,
    target: RaycastTarget,
    passes: RaycastPasses,
    /// Samples of all of it.
    cost: u64,
    /// Made because nothing moved, so it is of no use when something does.
    finer: bool,
    began: Instant,
}

pub struct Shown {
    pub wanted: Wanted,
    pub quality: Quality,
    target: RaycastTarget,
    number: u64,
}

impl Shown {
    pub fn is_full(&self) -> bool {
        self.quality == FULL
    }

    #[cfg(test)]
    pub fn image(&self) -> &GpuImage {
        self.target.image()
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
    work: Option<Work>,
    /// Used again when it has the right size and format.
    spare: Option<RaycastTarget>,
    /// What was wanted last, and since when.
    asked: Option<(Wanted, Instant)>,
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
            self.asked = Some((wanted.clone(), Instant::now()));
            self.counts.asked += 1;
            self.steps.clear();
            self.error = None;
        }
        if self.error.is_some() {
            return;
        }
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
            self.spare = Some(work.target);
            self.counts.dropped += 1;
        }
        if self.work.is_none() {
            let Some(quality) = self.next(gfx, wanted, ctx) else {
                return Ok(());
            };
            self.start(gfx, wanted, quality)?;
        }
        let go_on = self.advance(gfx)?;
        // Until the next piece, or for what is wanted now.
        let done = |s: &Shown| s.is_full() && s.wanted == *wanted;
        if !self.latest().is_some_and(done) {
            if go_on {
                ctx.request_repaint_of(ViewportId::ROOT);
            } else {
                // The adapter asks for one before that. This is for a lost device.
                ctx.request_repaint_after_for(LOST, ViewportId::ROOT);
            }
        }
        Ok(())
    }

    /// Which picture is due, if any.
    fn next(&self, gfx: &Gfx, wanted: &Wanted, ctx: &egui::Context) -> Option<Quality> {
        let shown = self.latest().filter(|s| s.wanted == *wanted);
        let Some(shown) = shown else {
            if wanted.cost(FULL) <= gfx.budget(&wanted.mode, false) {
                return Some(FULL);
            }
            let budget = gfx.budget(&wanted.mode, true);
            let fits = |q: &&Quality| wanted.cost(**q) <= budget;
            return Some(*DRAFTS.iter().find(fits).unwrap_or(&DRAFTS[4]));
        };
        if shown.is_full() {
            return None;
        }
        let quiet = self.asked.as_ref().map_or(QUIET, |a| a.1.elapsed());
        if quiet < QUIET {
            ctx.request_repaint_after_for(QUIET - quiet, ViewportId::ROOT);
            return None;
        }
        // On a slow adapter the picture gets better in steps, each of which is worth waiting for.
        let budget = gfx.budget(&wanted.mode, false).max(1);
        let soon = (SOON * budget).max(FINER * wanted.cost(shown.quality));
        if wanted.cost(FULL) <= soon {
            return Some(FULL);
        }
        let finer =
            |q: &&Quality| (wanted.cost(shown.quality) + 1..=soon).contains(&wanted.cost(**q));
        Some(*DRAFTS.iter().find(finer).unwrap_or(&FULL))
    }

    fn start(&mut self, gfx: &Gfx, wanted: &Wanted, quality: Quality) -> Result<(), RenderError> {
        let size = quality.size(wanted.size);
        let format = gfx.caster.format_of(&wanted.mode)?;
        let fits = |t: &RaycastTarget| t.image().size() == size && t.texture().format() == format;
        let target = match self.spare.take().filter(fits) {
            Some(target) => target,
            None => gfx.caster.target(&gfx.device, &wanted.mode, size)?,
        };
        let job = wanted.job(quality);
        let passes = gfx.caster.start(&gfx.device, &gfx.queue, &job, &target)?;
        if quality == FULL {
            self.counts.fulls += 1;
        } else {
            self.counts.drafts += 1;
        }
        let shown = self.latest().is_some_and(|s| s.wanted == *wanted);
        self.work = Some(Work {
            cost: wanted.cost(quality),
            finer: shown || quality == FULL,
            wanted: wanted.clone(),
            quality,
            target,
            passes,
            began: Instant::now(),
        });
        Ok(())
    }

    /// Hands out the work for one frame.
    /// False when the adapter has enough to do. Then no frame is needed before it has done
    /// some of that: each would only make its queue longer.
    fn advance(&mut self, gfx: &Gfx) -> Result<bool, RenderError> {
        let Some(work) = &mut self.work else {
            return Ok(true);
        };
        // Only a call learns what is finished. It panics when the driver reports a loss.
        let poll = || gfx.device.poll(wgpu::PollType::Poll);
        if catch_unwind(AssertUnwindSafe(poll)).is_err() {
            return Err(RenderError::DeviceLost);
        }
        {
            let mut waiting = lock(&self.waiting);
            if let Some(done) = waiting.done.take() {
                let mut speeds = lock(&gfx.speeds);
                speeds[done.kind].learn(done.samples, done.took, done.whole, &gfx.pace);
                self.counts.took = done.took;
            }
            waiting.wanted = waiting.frames >= WAITING;
            if waiting.wanted {
                self.counts.held += 1;
                return Ok(false);
            }
        }
        // There can be another trial during a picture.
        if let Some(speed) = work.passes.speed() {
            let kind = kind(&work.wanted.mode);
            lock(&gfx.speeds)[kind].tried(speed, &gfx.pace);
            lock(&gfx.trials)[kind] = Some(speed);
        }
        let budget = gfx.budget(&work.wanted.mode, work.quality != FULL);
        // By their samples and not by their number: `viewer-render` makes them as small as it
        // thinks is right for the adapter.
        let samples = |passes: &RaycastPasses| {
            let (done, all) = passes.progress();
            (work.cost as f64 * done as f64 / all.max(1) as f64) as u64
        };
        let waiting = Arc::clone(&self.waiting);
        gfx.queue.on_submitted_work_done(move || {
            lock(&waiting).began = Some(Instant::now());
        });
        let before = samples(&work.passes);
        let (mut finished, mut handed) = (false, 0);
        for _ in 0..PIECES {
            if work.passes.submit_next(&gfx.device, &gfx.queue)?.is_none() {
                finished = true;
                break;
            }
            self.counts.pieces += 1;
            handed = samples(&work.passes) - before;
            if handed >= budget {
                break;
            }
        }
        // The one after the last pixel says that there is no more.
        let (done, all) = work.passes.progress();
        finished |= done == all;
        lock(&self.waiting).frames += 1;
        self.counts.frames += 1;
        let (waiting, wake) = (Arc::clone(&self.waiting), Arc::clone(&gfx.wake));
        let (kind, whole) = (kind(&work.wanted.mode), handed >= budget);
        gfx.queue.on_submitted_work_done(move || {
            let mut waiting = lock(&waiting);
            waiting.frames -= 1;
            waiting.done = waiting.began.take().map(|began| Done {
                samples: handed,
                took: began.elapsed(),
                kind,
                whole,
            });
            if std::mem::take(&mut waiting.wanted) {
                wake();
            }
        });
        self.watch.begin(&gfx.device, &self.waiting);
        if finished && let Some(work) = self.work.take() {
            lock(&gfx.speeds)[kind].finish(&gfx.pace);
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
                wanted: work.wanted,
                quality: work.quality,
                target: work.target,
                number: number(),
            });
            self.spare = before.map(|s| s.target);
        }
        Ok(true)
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
            self.spare = self.shown.replace(ready).map(|s| s.target);
        }
    }

    /// A picture is on its way.
    pub fn is_working(&self) -> bool {
        self.work.is_some()
    }

    /// For the output of `--flow`.
    pub fn state(&self) -> String {
        let shown = self.shown.as_ref().map(|s| (s.wanted.size, s.quality));
        let work = self.work.as_ref().map(|w| {
            let (done, all) = w.passes.progress();
            let cost = w.wanted.cost(w.quality) as f64 / 1e6;
            let (size, since) = (w.quality.size(w.wanted.size), w.began.elapsed());
            format!(
                "{size:?} {:?}, {done}/{all} of {cost:.0} M samples in {since:.1?}",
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
        (self.shown, self.work, self.spare) = (None, None, None);
        self.ready = None;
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
        let (done, all) = work.passes.progress();
        Some(done as f32 / all.max(1) as f32)
    }

    /// Fills `rect`, which must have the shape of the picture that is shown.
    pub fn paint(&self, gfx: &Arc<Gfx>, rect: Rect, look: &Look, inverted: bool) -> Option<Paint> {
        let shown = self.shown()?;
        // Volume rendering already has its colours.
        let colours = matches!(shown.wanted.mode, RayMode::Volume(_));
        let (look, inverted) = match colours {
            true => (&Look::default(), false),
            false => (look, inverted),
        };
        Some(Paint {
            gfx: Arc::clone(gfx),
            gpu: Arc::clone(&self.gpu),
            rect,
            image: shown.target.image().clone(),
            number: shown.number,
            look: look.clone(),
            inverted,
            glass: None,
        })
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
/// viewport, whatever its number of pixels. The look is for projections only.
pub fn display<'a, I, C>(
    image: &'a I,
    size: [u32; 2],
    viewport: [f64; 2],
    look: &Look,
    inverted: bool,
    clut: impl Fn(usize) -> &'a C,
) -> DisplayParams<'a, I, C> {
    let zoom: [f64; 2] = std::array::from_fn(|i| viewport[i] / f64::from(size[i].max(1)));
    let same = size.map(f64::from) == viewport;
    DisplayParams {
        base: Layer {
            image,
            window: look.window,
            voi: look.voi,
            invert: look.invert ^ inverted,
            clut: (look.clut > 0).then(|| clut(look.clut)),
            interpolation: if same {
                Interpolation::Nearest
            } else {
                Interpolation::Linear
            },
        },
        overlay: None,
        view: ViewTransform {
            center: size.map(|n| (f64::from(n) - 1.0) / 2.0),
            zoom: zoom[0],
            rotation: 0.0,
            flip_h: false,
            flip_v: false,
            pixel_aspect: zoom[1] / zoom[0],
        },
        background: [0.0; 3],
    }
}

/// GPU objects of one view, touched only while painting.
#[derive(Default)]
struct ViewGpu {
    slot: Option<ViewSlot>,
    prepared: Option<(u64, Look, bool, [i32; 4])>,
    /// The slot is for this one.
    glass: Option<Glass>,
    error: Option<RenderError>,
}

pub struct Paint {
    gfx: Arc<Gfx>,
    gpu: Arc<Mutex<ViewGpu>>,
    rect: Rect,
    image: GpuImage,
    number: u64,
    look: Look,
    inverted: bool,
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

    /// The picture without a window. Waits for the adapter.
    pub fn pixels(
        &self,
        size: [u32; 2],
        format: wgpu::TextureFormat,
    ) -> Result<Vec<u8>, RenderError> {
        let gfx = &self.gfx;
        let viewport = size.map(f64::from);
        let clut = |i| gfx.clut(i);
        let (image, inverted) = (&self.image, self.inverted);
        let params = display(image, image.size(), viewport, &self.look, inverted, clut);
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
        let wanted = (self.number, self.look.clone(), self.inverted, place);
        if gpu.glass != self.glass {
            (gpu.glass, gpu.slot, gpu.prepared) = (self.glass, None, None);
        }
        if gpu.prepared.as_ref() == Some(&wanted) && gpu.error.is_none() {
            return Ok(());
        }
        gpu.prepared = None;
        let gfx = &self.gfx;
        let Some(renderer) = self.renderer() else {
            return Ok(());
        };
        let viewport = [px.width_px, px.height_px].map(f64::from);
        let size = self.image.size();
        let clut = |i| gfx.clut(i);
        let params = display(&self.image, size, viewport, &self.look, self.inverted, clut);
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
}
