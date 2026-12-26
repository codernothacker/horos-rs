//! Volumes and planes on the GPU: uploads, drafts, full pictures, and the paint callback.
//!
//! A plane that costs little is computed at once, before the frame that shows it. A thick
//! slab that costs more is first shown as a draft with fewer samples. The full result comes
//! from another thread when nothing moves any more. On a software adapter it is computed in
//! strips, because a frame has to wait for whatever the adapter has begun.

use crate::tasks::lock;
use crate::timing;
use eframe::egui::{self, Rect};
use eframe::egui_wgpu::{self, CallbackResources, ScreenDescriptor};
use std::collections::BTreeMap;
use std::ops::ControlFlow;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use viewer_mpr::{SeriesVolume, SlabMode as MprMode};
use viewer_render::headless::read_values;
use viewer_render::wgpu;
use viewer_render::{
    Affine2, DisplayParams, GpuClut, GpuImage, GpuVolume, Interpolation, Layer, Overlay,
    RenderError, Renderer, ResliceJob, ReslicePlane, ResliceTarget, Reslicer, ScalarFormat, Slab,
    SlabMode, UploadOptions, ViewSlot, ViewTransform, VolumeOptions, VolumeShape, is_lost,
};
use viewer_types::{Frame, Pixels, PlaneGeometry, VoiFunction, Volume};

use super::coarse::coarser;
use super::look::{CLUTS, Look, Opacity};

/// How much work the adapter gets in one piece, in samples of a volume.
#[derive(Clone, Copy, Debug)]
pub struct Pace {
    /// Of all views together, within a frame.
    pub at_once: u64,
    /// Of a full picture that is made in the background.
    pub piece: u64,
}

impl Pace {
    /// An integrated graphics chip of 2024 needs about 10 ms for the first number.
    pub const HARDWARE: Self = Self {
        at_once: 32 << 20,
        piece: 64 << 20,
    };
    /// About 50 ms for a million samples.
    pub const SOFTWARE: Self = Self {
        at_once: 3 << 19,
        piece: 1 << 20,
    };
}

/// Nothing has moved for this long: time for the full picture.
const QUIET: Duration = Duration::from_millis(150);

pub struct Gfx {
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    renderer: Renderer,
    reslicer: Reslicer,
    /// Of [`CLUTS`], those that were needed until now.
    cluts: Mutex<BTreeMap<(usize, Opacity), GpuClut>>,
    pace: Pace,
    jobs: Sender<Arc<FullJob>>,
    wake: Arc<dyn Fn() + Send + Sync>,
}

/// Volumes cannot be compared, so each gets a number.
static NUMBERS: AtomicU64 = AtomicU64::new(1);

pub fn next_number() -> u64 {
    NUMBERS.fetch_add(1, Ordering::Relaxed)
}

impl Gfx {
    /// Compiles shaders, so not on the UI thread.
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        target: wgpu::TextureFormat,
        pace: Pace,
        wake: Arc<dyn Fn() + Send + Sync>,
    ) -> Result<Arc<Self>, RenderError> {
        let (jobs, queue_of_jobs) = channel::<Arc<FullJob>>();
        let gfx = Arc::new(Self {
            renderer: Renderer::new(device, queue, target)?,
            reslicer: Reslicer::new(device)?,
            cluts: Mutex::default(),
            pace,
            device: device.clone(),
            queue: queue.clone(),
            jobs,
            wake,
        });
        // Without a strong reference, so that the thread ends with the last window.
        let weak = Arc::downgrade(&gfx);
        std::thread::Builder::new()
            .name("mpr-planes".into())
            .spawn(move || {
                for job in queue_of_jobs {
                    let Some(gfx) = weak.upgrade() else {
                        return;
                    };
                    if !job.given_up() {
                        let result = catch_unwind(AssertUnwindSafe(|| gfx.full(&job)));
                        let result = result.unwrap_or(Err(RenderError::Gpu("unexpected".into())));
                        let _ = job.done.set(result);
                        (gfx.wake)();
                    }
                }
            })
            .map_err(|e| RenderError::Gpu(e.to_string()))?;
        Ok(gfx)
    }

    /// Into [`CLUTS`].
    pub fn clut(&self, i: usize, opacity: Opacity) -> GpuClut {
        let mut cluts = lock(&self.cluts);
        let made = || GpuClut::upload(&self.device, &self.queue, &CLUTS[i].table(opacity));
        cluts.entry((i, opacity)).or_insert_with(made).clone()
    }

    /// What pixels outside the volume get: black, whatever the window.
    pub fn outside(&self, volume: &SeriesVolume, invert: bool) -> f32 {
        let white = invert ^ volume.inverted();
        if white { 1e30 } else { -1e30 }
    }

    /// How many samples to leave out so that this many of all views fit into a frame.
    fn every(&self, wanted: &Wanted, changing: u64) -> u32 {
        let budget = self.pace.at_once / changing.max(1);
        let most = wanted.layers.iter().map(|l| l.slab.samples.count()).max();
        let most = most.unwrap_or(1).max(1);
        let mut every = 1;
        while every < most && wanted.samples(every) > budget {
            every += 1;
        }
        every
    }

    fn reslice_into(
        &self,
        layer: &LayerJob,
        every: u32,
        target: &ResliceTarget,
    ) -> Result<(), RenderError> {
        let job = ResliceJob {
            volume: &layer.volume,
            plane: layer.plane,
            slab: layer.slab,
            outside: layer.outside,
            every,
        };
        self.reslicer
            .submit_job(&self.device, &self.queue, &job, target)
    }

    /// The full picture, on the thread for that.
    fn full(&self, job: &FullJob) -> Result<Vec<GpuImage>, RenderError> {
        let started = Instant::now();
        let layers = job.wanted.layers.iter();
        let images = layers.map(|layer| self.full_layer(layer, job)).collect();
        job.took.store(
            started.elapsed().as_millis().min(u32::MAX.into()) as u32,
            Ordering::Relaxed,
        );
        images
    }

    fn full_layer(&self, layer: &LayerJob, job: &FullJob) -> Result<GpuImage, RenderError> {
        let [width, height] = layer.plane.size;
        let per_row = u64::from(width) * u64::from(layer.slab.samples.count());
        let rows = (self.pace.piece / per_row.max(1)).clamp(1, height.into()) as u32;
        if rows >= height {
            let target = ResliceTarget::new(&self.device, layer.plane.size)?;
            self.reslice_into(layer, 1, &target)?;
            self.finish(job)?;
            return Ok(target.image().clone());
        }
        let mut values: Vec<f32> = Vec::with_capacity(width as usize * height as usize);
        for top in (0..height).step_by(rows as usize) {
            let geometry = PlaneGeometry {
                origin: layer.plane.geometry.pixel_to_patient(0.0, top.into()),
                ..layer.plane.geometry
            };
            let size = [width, rows.min(height - top)];
            let strip = LayerJob {
                plane: ReslicePlane { geometry, size },
                ..layer.clone()
            };
            let target = ResliceTarget::new(&self.device, size)?;
            self.reslice_into(&strip, 1, &target)?;
            self.finish(job)?;
            values.extend(read_values(&self.device, &self.queue, target.texture())?);
        }
        let frame = plain_frame(layer.plane.size, values);
        GpuImage::upload(&self.device, &self.queue, &frame, UploadOptions::default())
    }

    /// Waits until the adapter has done everything, and gives up when nobody wants it.
    fn finish(&self, job: &FullJob) -> Result<(), RenderError> {
        let done = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&done);
        self.queue
            .on_submitted_work_done(move || flag.store(true, Ordering::Release));
        let mut asked = Instant::now();
        while !done.load(Ordering::Acquire) {
            // Panics when the driver reports a loss.
            let poll = || self.device.poll(wgpu::PollType::Poll);
            if catch_unwind(AssertUnwindSafe(poll)).is_err() {
                return Err(RenderError::DeviceLost);
            }
            if asked.elapsed() > Duration::from_secs(2) {
                if is_lost(&self.device) {
                    return Err(RenderError::DeviceLost);
                }
                asked = Instant::now();
            }
            std::thread::sleep(Duration::from_micros(500));
        }
        if job.given_up() {
            return Err(RenderError::Cancelled);
        }
        Ok(())
    }
}

/// Values as a frame, for the renderer and for the reference on the CPU.
pub fn plain_frame([width, height]: [u32; 2], values: Vec<f32>) -> Frame {
    Frame {
        width,
        height,
        pixels: Pixels::Gray(values.into()),
        inverted: false,
        geometry: None,
        pixel_spacing: None,
        default_window: None,
        voi_function: VoiFunction::Linear,
        voi_lut: None,
    }
}

// Volumes

/// How exact the volume on the GPU is. Values under the pointer always come from the full one
/// in main memory.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Detail {
    #[default]
    Full,
    /// Every second voxel in each direction, after smoothing: an eighth of the memory.
    Coarser,
}

/// A volume on its way to the GPU, or there.
pub struct OnGpu {
    pub number: u64,
    pub detail: Detail,
    shared: Arc<UploadState>,
}

#[derive(Default)]
struct UploadState {
    given_up: AtomicBool,
    percent: AtomicU32,
    done: OnceLock<Result<GpuVolume, RenderError>>,
}

impl Drop for OnGpu {
    fn drop(&mut self) {
        self.shared.given_up.store(true, Ordering::Relaxed);
    }
}

impl OnGpu {
    pub fn start(gfx: &Arc<Gfx>, volume: &Arc<SeriesVolume>, detail: Detail) -> Self {
        let shared = Arc::<UploadState>::default();
        let (state, gfx, volume) = (Arc::clone(&shared), Arc::clone(gfx), Arc::clone(volume));
        let result = std::thread::Builder::new()
            .name("mpr-upload".into())
            .spawn(move || {
                let work = || upload(&gfx, volume.volume(), detail, &state);
                let result = catch_unwind(AssertUnwindSafe(work)).unwrap_or(Err(RenderError::Gpu(
                    "the upload failed unexpectedly".into(),
                )));
                // The memory of a volume that nobody waits for goes back at once.
                drop(volume);
                let _ = state.done.set(result);
                (gfx.wake)();
            });
        if let Err(e) = result {
            let _ = shared.done.set(Err(RenderError::Gpu(e.to_string())));
        }
        Self {
            number: next_number(),
            detail,
            shared,
        }
    }

    /// One that another window has sent already.
    pub fn there(volume: GpuVolume) -> Self {
        let shared = UploadState::default();
        let _ = shared.done.set(Ok(volume));
        Self {
            number: next_number(),
            detail: Detail::Full,
            shared: Arc::new(shared),
        }
    }

    pub fn result(&self) -> Option<Result<&GpuVolume, &RenderError>> {
        self.shared.done.get().map(Result::as_ref)
    }

    pub fn volume(&self) -> Option<&GpuVolume> {
        self.result()?.ok()
    }

    pub fn error(&self) -> Option<&RenderError> {
        self.result()?.err()
    }

    /// 0 to 1.
    pub fn progress(&self) -> f32 {
        self.shared.percent.load(Ordering::Relaxed) as f32 / 100.0
    }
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

// Pictures

/// One volume of a view. Also says whether two pictures are the same.
#[derive(Clone)]
pub struct LayerJob {
    pub volume: GpuVolume,
    pub number: u64,
    pub plane: ReslicePlane,
    pub slab: Slab,
    pub outside: f32,
}

impl PartialEq for LayerJob {
    fn eq(&self, other: &Self) -> bool {
        self.number == other.number
            && self.plane == other.plane
            && self.slab == other.slab
            && self.outside == other.outside
    }
}

pub fn slab(slab: viewer_mpr::Slab) -> Slab {
    Slab {
        mode: match slab.mode {
            MprMode::Mean => SlabMode::Mean,
            MprMode::Max => SlabMode::Max,
            MprMode::Min => SlabMode::Min,
        },
        thickness: slab.thickness,
        samples: slab.samples,
    }
}

/// What a view should show: the base, and perhaps a volume over it.
#[derive(Clone, PartialEq)]
pub struct Wanted {
    pub layers: Vec<LayerJob>,
}

impl Wanted {
    fn samples(&self, every: u32) -> u64 {
        let layers = self.layers.iter();
        let cost = layers.map(|l| {
            let [w, h] = l.plane.size.map(u64::from);
            w * h * u64::from(l.slab.samples.count().div_ceil(every))
        });
        cost.sum()
    }
}

struct FullJob {
    wanted: Wanted,
    given_up: AtomicBool,
    took: AtomicU32,
    done: OnceLock<Result<Vec<GpuImage>, RenderError>>,
}

impl FullJob {
    fn given_up(&self) -> bool {
        self.given_up.load(Ordering::Relaxed)
    }
}

/// Dropping it ends the work after the piece that is running.
struct Full(Arc<FullJob>);

impl Drop for Full {
    fn drop(&mut self) {
        self.0.given_up.store(true, Ordering::Relaxed);
    }
}

struct Shown {
    wanted: Wanted,
    every: u32,
    images: Vec<GpuImage>,
    /// Pictures cannot be compared, so each gets a number.
    number: u64,
}

/// The picture of one view.
#[derive(Default)]
pub struct Pictures {
    targets: Vec<ResliceTarget>,
    shown: Option<Shown>,
    full: Option<Full>,
    changed: Option<Instant>,
    error: Option<RenderError>,
    pub gpu: Arc<Mutex<ViewGpu>>,
    /// Milliseconds that the last full picture took on its thread.
    pub full_ms: Option<u32>,
}

impl Pictures {
    /// Every so many samples through the slab were taken for the picture on the screen.
    pub fn every(&self) -> Option<u32> {
        self.shown.as_ref().map(|s| s.every)
    }

    pub fn is(&self, wanted: &Wanted) -> bool {
        self.shown.as_ref().is_some_and(|s| s.wanted == *wanted)
    }

    /// Makes the picture for this frame. It always has the planes that are wanted now, so it
    /// fits to the lines and text drawn over it. `changing` views share the time of a frame.
    /// While a film is `playing`, no time is spent on full pictures.
    pub fn update(
        &mut self,
        gfx: &Arc<Gfx>,
        wanted: Wanted,
        changing: u64,
        playing: bool,
        ctx: &egui::Context,
    ) {
        if self.full.as_ref().is_some_and(|f| f.0.wanted != wanted) {
            self.full = None;
        }
        if !self.is(&wanted) {
            let every = gfx.every(&wanted, changing);
            let made = timing::timed("mpr planes", || self.at_once(gfx, &wanted, every));
            self.changed = Some(Instant::now());
            match made {
                Ok(images) => {
                    self.error = None;
                    self.shown = Some(Shown {
                        wanted: wanted.clone(),
                        every,
                        images,
                        number: next_number(),
                    });
                }
                Err(e) => {
                    self.shown = None;
                    self.error = Some(e);
                    return;
                }
            }
        }
        let is_draft = self.shown.as_ref().is_some_and(|s| s.every > 1);
        if !is_draft {
            return;
        }
        if playing {
            self.full = None;
            self.changed = Some(Instant::now());
            return;
        }
        let Some(full) = &self.full else {
            let quiet = self.changed.map_or(QUIET, |c| c.elapsed());
            if quiet < QUIET {
                ctx.request_repaint_after(QUIET - quiet);
                return;
            }
            let job = Arc::new(FullJob {
                wanted,
                given_up: AtomicBool::new(false),
                took: AtomicU32::new(0),
                done: OnceLock::new(),
            });
            if gfx.jobs.send(Arc::clone(&job)).is_err() {
                self.error = Some(RenderError::Gpu("the thread for planes has ended".into()));
            }
            self.full = Some(Full(job));
            return;
        };
        match full.0.done.get() {
            None => {}
            Some(Ok(images)) => {
                self.full_ms = Some(full.0.took.load(Ordering::Relaxed));
                self.shown = Some(Shown {
                    wanted,
                    every: 1,
                    images: images.clone(),
                    number: next_number(),
                });
                self.full = None;
            }
            Some(Err(e)) => {
                self.error = Some(e.clone());
                self.shown = None;
                self.full = None;
            }
        }
    }

    fn at_once(
        &mut self,
        gfx: &Gfx,
        wanted: &Wanted,
        every: u32,
    ) -> Result<Vec<GpuImage>, RenderError> {
        let layers = &wanted.layers;
        let fits = self.targets.len() == layers.len()
            && self
                .targets
                .iter()
                .zip(layers)
                .all(|(t, l)| t.image().size() == l.plane.size);
        if !fits {
            self.targets.clear();
            for layer in layers {
                self.targets
                    .push(ResliceTarget::new(&gfx.device, layer.plane.size)?);
            }
        }
        for (layer, target) in layers.iter().zip(&self.targets) {
            gfx.reslice_into(layer, every, target)?;
        }
        Ok(self.targets.iter().map(|t| t.image().clone()).collect())
    }

    /// Nothing can be shown at the moment.
    pub fn clear(&mut self) {
        self.shown = None;
        self.full = None;
        self.error = None;
    }

    pub fn error(&self) -> Option<RenderError> {
        self.error.clone().or_else(|| lock(&self.gpu).error.clone())
    }

    /// The largest distance in mm between samples that were left out and used ones. `None`
    /// for a full picture.
    pub fn draft(&self) -> Option<f64> {
        let shown = self.shown.as_ref().filter(|s| s.every > 1)?;
        let gaps = shown.wanted.layers.iter();
        Some(
            gaps.map(|l| l.slab.draft_gap(shown.every))
                .fold(0.0, f64::max),
        )
    }

    pub fn is_full(&self) -> bool {
        self.shown.as_ref().is_some_and(|s| s.every == 1)
    }

    pub fn wanted(&self) -> Option<&Wanted> {
        self.shown.as_ref().map(|s| &s.wanted)
    }

    #[cfg(test)]
    pub fn images(&self) -> Option<&[GpuImage]> {
        self.shown.as_ref().map(|s| &*s.images)
    }

    /// Changes with every new picture.
    #[cfg(test)]
    pub fn number(&self) -> Option<u64> {
        self.shown.as_ref().map(|s| s.number)
    }

    pub fn paint(&self, gfx: &Arc<Gfx>, rect: Rect, looks: Looks) -> Option<Paint> {
        let shown = self.shown.as_ref()?;
        Some(Paint {
            view: None,
            gfx: Arc::clone(gfx),
            gpu: Arc::clone(&self.gpu),
            rect,
            images: shown.images.clone(),
            number: shown.number,
            looks,
        })
    }
}

/// How the volumes of a view are coloured.
#[derive(Clone, Debug, PartialEq)]
pub struct Looks {
    pub base: Look,
    pub base_inverted: bool,
    /// With its opacity.
    pub over: Option<(Look, bool, f32)>,
}

impl Looks {
    /// The colour tables that [`display`] asks for.
    pub fn tables<C>(&self, make: impl Fn(usize, Opacity) -> C) -> Tables<C> {
        let base = Some((self.base.clut, Opacity::Solid));
        let over = self.over.as_ref();
        let over = over.map(|(look, inverted, _)| (look.clut, look.opacity(*inverted)));
        let wanted = base.into_iter().chain(over);
        Tables(wanted.map(|(i, o)| ((i, o), make(i, o))).collect())
    }
}

/// See [`Looks::tables`].
pub struct Tables<C>(Vec<((usize, Opacity), C)>);

impl<C> Tables<C> {
    pub fn get(&self, clut: usize, opacity: Opacity) -> &C {
        let wanted = self.0.iter().find(|t| t.0 == (clut, opacity));
        &wanted.unwrap_or(&self.0[0]).1
    }
}

/// The same description for the GPU and for the reference on the CPU.
pub fn display<'a, I, C>(
    images: &'a [I],
    size: [u32; 2],
    looks: &Looks,
    clut: impl Fn(usize, Opacity) -> &'a C,
) -> Option<DisplayParams<'a, I, C>> {
    let layer = |image: &'a I, look: &Look, inverted: bool, over: bool| Layer {
        image,
        window: look.window,
        voi: look.voi,
        invert: look.invert ^ inverted,
        clut: match over {
            true => Some(clut(look.clut, look.opacity(inverted))),
            false => (look.clut > 0).then(|| clut(look.clut, Opacity::Solid)),
        },
        // One pixel of the plane is one pixel of the screen.
        interpolation: Interpolation::Nearest,
    };
    Some(DisplayParams {
        base: layer(images.first()?, &looks.base, looks.base_inverted, false),
        overlay: match (&looks.over, images.get(1)) {
            (Some((look, inverted, opacity)), Some(image)) => Some(Overlay {
                layer: layer(image, look, *inverted, true),
                pixel_from_base: Affine2::IDENTITY,
                opacity: *opacity,
            }),
            _ => None,
        },
        view: ViewTransform {
            center: size.map(|n| (f64::from(n) - 1.0) / 2.0),
            zoom: 1.0,
            rotation: 0.0,
            flip_h: false,
            flip_v: false,
            pixel_aspect: 1.0,
        },
        background: [0.0; 3],
    })
}

/// GPU objects of one view, touched only while painting.
#[derive(Default)]
pub struct ViewGpu {
    slot: Option<ViewSlot>,
    prepared: Option<(u64, Looks, [i32; 4], Placed)>,
    /// Of what is prepared: no other picture has it.
    number: u64,
    pub error: Option<RenderError>,
}

impl ViewGpu {
    /// While it can be drawn.
    fn picture(&self) -> Option<u64> {
        (self.prepared.is_some() && self.error.is_none()).then_some(self.number)
    }
}

/// Where the image is in the view, when its pixels are not those of the screen.
pub type Placed = Option<(ViewTransform, Interpolation)>;

pub struct Paint {
    pub gfx: Arc<Gfx>,
    pub gpu: Arc<Mutex<ViewGpu>>,
    pub rect: Rect,
    pub images: Vec<GpuImage>,
    /// Another one for every picture.
    pub number: u64,
    pub looks: Looks,
    pub view: Placed,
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
        let wanted = (self.number, self.looks.clone(), place, self.view);
        if gpu.prepared.as_ref() == Some(&wanted) && gpu.error.is_none() {
            return Ok(());
        }
        gpu.prepared = None;
        gpu.number = timing::note_new_picture();
        let gfx = &self.gfx;
        let size = self.images.first().map_or([1, 1], GpuImage::size);
        let tables = self.looks.tables(|i, opacity| gfx.clut(i, opacity));
        let clut = |i, opacity| tables.get(i, opacity);
        let Some(mut params) = display(&self.images, size, &self.looks, clut) else {
            return Ok(());
        };
        if let Some((view, interpolation)) = self.view {
            (params.view, params.base.interpolation) = (view, interpolation);
        }
        let slot = gpu
            .slot
            .get_or_insert_with(|| gfx.renderer.new_slot(&gfx.device));
        gfx.renderer.prepare(
            &gfx.device,
            &gfx.queue,
            slot,
            &params,
            [px.left_px as f32, px.top_px as f32],
            [px.width_px, px.height_px].map(f64::from),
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
        {
            self.gfx.renderer.draw(pass, slot);
        }
    }
}
