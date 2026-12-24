//! The volume and its picture on the GPU: upload, shaders, drafts, full pictures, and the
//! paint callback.
//!
//! A picture is computed in pieces between the frames. While something moves there are drafts
//! with fewer pixels and samples, chosen so that each fits into a frame if possible. The full
//! picture follows when nothing moves any more, and is dropped at the next change. What is on
//! the screen is always one whole picture, never a mixture; [`Picture::shown`] says from where
//! it was made, and everything drawn over it has to follow that.

use crate::mpr::coarse::coarser;
use crate::mpr::look::{CLUTS, Look};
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
    Camera, CropBox, DisplayParams, FULL, GpuClut, GpuImage, GpuVolume, Interpolation, Layer, Pick,
    Quality, RayMode, RaycastJob, RaycastPasses, RaycastTarget, Raycaster, RenderError, Renderer,
    ScalarFormat, ViewSlot, ViewTransform, VolumeMask, VolumeOptions, VolumeShape,
};
use viewer_types::{Volume, dot};

/// How much work the adapter gets, in samples as `viewer-render` counts them.
#[derive(Clone, Copy, Debug)]
pub struct Pace {
    /// In one submission.
    pub piece: u64,
    /// In a frame, until the speed is known.
    pub frame: u64,
    /// In a frame, once it is known: for a full picture, and for a draft.
    pub full: Duration,
    pub draft: Duration,
}

impl Pace {
    pub const HARDWARE: Self = Self {
        piece: 8 << 20,
        frame: 32 << 20,
        full: Duration::from_millis(12),
        draft: Duration::from_millis(16),
    };
    /// About 50 ms for a million samples.
    pub const SOFTWARE: Self = Self {
        piece: 1 << 20,
        frame: 1 << 20,
        full: Duration::from_millis(50),
        draft: Duration::from_millis(150),
    };
}

/// Nothing has moved for this long: time for the full picture.
const QUIET: Duration = Duration::from_millis(150);
/// The adapter has not done the work of so many frames before: it gets no more.
const WAITING: u32 = 2;
/// Longer than frames take while a picture is made.
const PAUSE: Duration = Duration::from_millis(500);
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
    pub caster: Raycaster,
    cluts: Vec<GpuClut>,
    /// Projections have only half precision, see [`viewer_render::HALF_TOLERANCE`].
    half: bool,
    pace: Pace,
    /// For projections and for volume rendering.
    speeds: Mutex<[Speed; 2]>,
    wake: Arc<dyn Fn() + Send + Sync>,
}

#[derive(Clone, Copy)]
struct Speed {
    /// Samples in a second, of rays that end nowhere early. `None` until the shaders are made.
    least: Option<f64>,
    /// How many times faster real pictures are. Learned while they are made: rays miss the
    /// volume, end early and pass over empty parts.
    better: f64,
}

impl Default for Speed {
    fn default() -> Self {
        Self {
            least: None,
            better: 1.0,
        }
    }
}

impl Speed {
    /// The work of a frame was done after `took`, and frames come every `frame`. That is only
    /// learned once in a frame, so nothing is known to be faster than one.
    fn learn(&mut self, took: Duration, frame: Duration, wanted: Duration) {
        if took <= wanted.max(frame * 5 / 4) {
            self.better = (self.better * 1.4).min(64.0);
        } else if took > 2 * wanted.max(frame) {
            self.better = (self.better * 0.6).max(0.125);
        }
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
        let projection = RayMode::Projection {
            mode: viewer_render::SlabMode::Max,
            outside: 0.0,
        };
        let half = match caster.target(device, &projection, [1, 1]) {
            Ok(probe) => probe.texture().format() != wgpu::TextureFormat::R32Float,
            Err(RenderError::DeviceLost) => return Err(RenderError::DeviceLost),
            // Then there is only volume rendering, and a projection says why.
            Err(_) => false,
        };
        let tables = CLUTS.iter().map(|c| c.table(false));
        Ok(Arc::new(Self {
            renderer: Renderer::new(device, queue, target)?,
            caster,
            cluts: tables.map(|t| GpuClut::upload(device, queue, &t)).collect(),
            half,
            pace,
            speeds: Mutex::default(),
            device: device.clone(),
            queue: queue.clone(),
            wake,
        }))
    }

    pub fn clut(&self, i: usize) -> &GpuClut {
        &self.cluts[i]
    }

    /// What pixels beside the volume get: black, whatever the window.
    pub fn outside(&self, volume: &SeriesVolume, invert: bool) -> f32 {
        let [min, max] = volume.range();
        match (self.half, invert ^ volume.inverted()) {
            (true, false) => min,
            (true, true) => max,
            (false, false) => -1e30,
            (false, true) => 1e30,
        }
    }

    /// For the output of `--flow`: samples in a second, and how much faster pictures are.
    fn state(&self) -> String {
        let speeds = lock(&self.speeds).map(|s| (s.least.map(|l| l.round()), s.better));
        format!("speeds {speeds:?}, half {}, {:?}", self.half, self.pace)
    }

    /// Samples for one frame.
    fn budget(&self, mode: &RayMode, draft: bool) -> u64 {
        let speed = lock(&self.speeds)[kind(mode)];
        let time = if draft {
            self.pace.draft
        } else {
            self.pace.full
        };
        let least = speed.least.map(|s| s * time.as_secs_f64());
        (least.unwrap_or(self.pace.frame as f64) * speed.better) as u64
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
    for made in gfx.caster.prepare(&gfx.device, &gfx.queue, volume, false)? {
        let kind = usize::from(made.what == "volume rendering");
        if made.speed.is_some() {
            lock(&gfx.speeds)[kind].least = made.speed;
        }
    }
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
    /// How long that of a frame took, when it is news.
    took: Option<Duration>,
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
    work: Option<Work>,
    /// Used again when it has the right size and format.
    spare: Option<RaycastTarget>,
    /// What was wanted last, and since when.
    asked: Option<(Wanted, Instant)>,
    waiting: Arc<Mutex<Waiting>>,
    /// When work was handed out last.
    last: Option<Instant>,
    error: Option<RenderError>,
    gpu: Arc<Mutex<ViewGpu>>,
    /// Milliseconds from the start of the last full picture to its last piece.
    pub full_ms: Option<u32>,
}

impl Picture {
    /// Brings the picture closer to what is wanted now. Never waits.
    pub fn update(&mut self, gfx: &Arc<Gfx>, wanted: Wanted, ctx: &egui::Context) {
        if self.asked.as_ref().is_none_or(|a| a.0 != wanted) {
            self.asked = Some((wanted.clone(), Instant::now()));
            self.counts.asked += 1;
            self.error = None;
        }
        if self.error.is_some() {
            return;
        }
        let result = timing::timed("3d picture", || self.follow(gfx, &wanted, ctx));
        if let Err(e) = result {
            // The picture before would be taken for this one.
            (self.shown, self.work) = (None, None);
            self.error = Some(e);
        }
    }

    fn follow(
        &mut self,
        gfx: &Arc<Gfx>,
        wanted: &Wanted,
        ctx: &egui::Context,
    ) -> Result<(), RenderError> {
        // A full picture of something else is of no use. A draft is finished, as otherwise a
        // slow adapter would show nothing during a long movement.
        let outdated = |w: &Work| w.wanted != *wanted && w.quality == FULL;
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
        self.advance(gfx)?;
        // Until the next piece, or for what is wanted now.
        let done = |s: &Shown| s.is_full() && s.wanted == *wanted;
        if !self.shown.as_ref().is_some_and(done) {
            ctx.request_repaint_of(ViewportId::ROOT);
        }
        Ok(())
    }

    /// Which picture is due, if any.
    fn next(&self, gfx: &Gfx, wanted: &Wanted, ctx: &egui::Context) -> Option<Quality> {
        let shown = self.shown.as_ref().filter(|s| s.wanted == *wanted);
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
        Some(FULL)
    }

    fn start(&mut self, gfx: &Gfx, wanted: &Wanted, quality: Quality) -> Result<(), RenderError> {
        let size = quality.size(wanted.size);
        let volume = matches!(wanted.mode, RayMode::Volume(_));
        let fits = |t: &RaycastTarget| {
            let colour = t.texture().format() == wgpu::TextureFormat::Rgba8Unorm;
            t.image().size() == size && colour == volume
        };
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
        self.work = Some(Work {
            wanted: wanted.clone(),
            quality,
            target,
            passes,
            began: Instant::now(),
        });
        Ok(())
    }

    /// Hands out the work for one frame.
    fn advance(&mut self, gfx: &Gfx) -> Result<(), RenderError> {
        let Some(work) = &mut self.work else {
            return Ok(());
        };
        // Only a call learns what is finished. It panics when the driver reports a loss.
        let poll = || gfx.device.poll(wgpu::PollType::Poll);
        if catch_unwind(AssertUnwindSafe(poll)).is_err() {
            return Err(RenderError::DeviceLost);
        }
        let (frames, took) = {
            let mut waiting = lock(&self.waiting);
            (waiting.frames, waiting.took.take())
        };
        let last = self.last.map(|l| l.elapsed());
        // After a pause it is not known when the work was done.
        if let (Some(took), Some(frame)) = (took, last.filter(|l| *l < PAUSE)) {
            let mut speeds = lock(&gfx.speeds);
            speeds[kind(&work.wanted.mode)].learn(took, frame, gfx.pace.full);
        }
        self.counts.took = took.unwrap_or(self.counts.took);
        if frames >= WAITING {
            self.counts.held += 1;
            return Ok(());
        }
        let budget = gfx.budget(&work.wanted.mode, work.quality != FULL);
        // Pieces can be smaller than allowed at the end of a row, so a few more.
        let pieces = (budget / gfx.pace.piece.max(1)).clamp(1, 4096) + 1;
        let mut finished = false;
        for _ in 0..pieces {
            if work.passes.submit_next(&gfx.device, &gfx.queue)?.is_none() {
                finished = true;
                break;
            }
            self.counts.pieces += 1;
        }
        // The one after the last pixel says that there is no more.
        let (done, all) = work.passes.progress();
        finished |= done == all;
        lock(&self.waiting).frames += 1;
        self.counts.frames += 1;
        let (waiting, begun) = (Arc::clone(&self.waiting), Instant::now());
        self.last = Some(begun);
        gfx.queue.on_submitted_work_done(move || {
            let mut waiting = lock(&waiting);
            waiting.frames -= 1;
            waiting.took = Some(begun.elapsed());
        });
        if finished && let Some(work) = self.work.take() {
            if work.quality == FULL {
                let ms = work.began.elapsed().as_millis();
                self.full_ms = Some(ms.min(u32::MAX.into()) as u32);
            }
            // The adapter works in the order of submissions, so it is done before it is drawn.
            let before = self.shown.replace(Shown {
                wanted: work.wanted,
                quality: work.quality,
                target: work.target,
                number: number(),
            });
            self.spare = before.map(|s| s.target);
        }
        Ok(())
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
}

impl Paint {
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
        if gpu.prepared.as_ref() == Some(&wanted) && gpu.error.is_none() {
            return Ok(());
        }
        gpu.prepared = None;
        let gfx = &self.gfx;
        let viewport = [px.width_px, px.height_px].map(f64::from);
        let size = self.image.size();
        let clut = |i| gfx.clut(i);
        let params = display(&self.image, size, viewport, &self.look, self.inverted, clut);
        let slot = gpu
            .slot
            .get_or_insert_with(|| gfx.renderer.new_slot(&gfx.device));
        gfx.renderer.prepare(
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
        {
            self.gfx.renderer.draw(pass, slot);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An adapter that does ten times what was promised gets about that much, and one that
    /// does half as much is not flooded.
    #[test]
    fn work_follows_the_adapter() {
        let wanted = Pace::HARDWARE.full;
        for (real, range) in [(10.0, 5.0..25.0), (0.5, 0.2..1.3)] {
            for frame in [4, 16].map(Duration::from_millis) {
                let mut speed = Speed::default();
                for _ in 0..60 {
                    let took = wanted.mul_f64(speed.better / real);
                    // Seen at the next frame after it was done.
                    let frames = (took.as_secs_f64() / frame.as_secs_f64()).ceil();
                    speed.learn(frame.mul_f64(frames.max(1.0)), frame, wanted);
                }
                assert!(
                    range.contains(&speed.better),
                    "{real} {frame:?} {}",
                    speed.better
                );
            }
        }
    }
}
