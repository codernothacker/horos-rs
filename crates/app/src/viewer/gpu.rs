//! Images on the GPU and the paint callback of a tile.

use crate::tasks::lock;
use crate::timing;
use eframe::egui::{self, Rect, ViewportId};
use eframe::egui_wgpu::{self, CallbackResources, RenderState, ScreenDescriptor};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use viewer_engine::{LoadedFrame, ViewState, Viewport};
use viewer_render::wgpu;
use viewer_render::{
    Clut, DisplayParams, GpuImage, Interpolation, Layer, RenderError, Renderer, UploadOptions,
    ViewSlot, ViewTransform, memory,
};
use viewer_types::{Frame, Pixels, VoiFunction, Window};

/// Larger images are sent to the GPU by another thread, which delays them by a moment but
/// holds nothing up. This size takes about a millisecond.
const INLINE_BYTES: usize = 5 << 20;

/// `None` for overlays that are empty.
type Uploaded = Result<Option<GpuImage>, RenderError>;

/// Shared by all tiles and windows.
pub struct Gfx {
    device: wgpu::Device,
    queue: wgpu::Queue,
    renderer: Renderer,
    uploads: Sender<(Wanted, Weak<OnceLock<Uploaded>>)>,
    /// The device is lost and nothing can be drawn any more.
    lost: AtomicBool,
    ctx: egui::Context,
}

/// Something of a frame that belongs on the GPU.
#[derive(Clone)]
struct Wanted {
    frame: Arc<LoadedFrame>,
}

/// An image on its way to the GPU.
pub struct Upload {
    wanted: Wanted,
    /// Place in the series.
    pub index: usize,
    done: Arc<OnceLock<Uploaded>>,
}

impl Upload {
    pub fn is_of(&self, frame: &Arc<LoadedFrame>) -> bool {
        Arc::ptr_eq(&self.wanted.frame, frame)
    }

    pub fn frame(&self) -> &Arc<LoadedFrame> {
        &self.wanted.frame
    }

    pub fn result(&self) -> Option<Uploaded> {
        self.done.get().cloned()
    }
}

impl Gfx {
    pub fn new(state: &RenderState, ctx: &egui::Context) -> std::io::Result<Self> {
        let (uploads, jobs) = channel::<(Wanted, Weak<OnceLock<Uploaded>>)>();
        let (device, queue, repaint) = (state.device.clone(), state.queue.clone(), ctx.clone());
        std::thread::Builder::new()
            .name("image-upload".into())
            .spawn(move || {
                for (wanted, done) in jobs {
                    // Nobody waits for images that were scrolled past.
                    if let Some(done) = done.upgrade() {
                        let _ = done.set(upload(&device, &queue, &wanted));
                        repaint.request_repaint_of(ViewportId::ROOT);
                    }
                }
            })?;
        Ok(Self {
            renderer: Renderer::new(&state.device, &state.queue, state.target_format)
                .map_err(std::io::Error::other)?,
            device: state.device.clone(),
            queue: state.queue.clone(),
            uploads,
            lost: AtomicBool::new(false),
            ctx: ctx.clone(),
        })
    }

    /// The device is lost. Uploads and paint callbacks have stopped; only the application can
    /// go on from here, with a new device.
    pub fn is_lost(&self) -> bool {
        self.lost.load(Ordering::Relaxed)
    }

    /// Call with every error of the renderer.
    pub fn note(&self, error: &RenderError) {
        if *error == RenderError::DeviceLost && !self.lost.swap(true, Ordering::Relaxed) {
            self.ctx.request_repaint_of(ViewportId::ROOT);
        }
    }

    /// Calls back when the adapter has drawn everything that was sent to it until now.
    pub fn when_drawn(&self, done: impl FnOnce() + Send + 'static) {
        self.queue.on_submitted_work_done(done);
    }

    /// Lets calls of [`Self::when_drawn`] that are due happen now, on this thread.
    pub fn poll(&self) {
        // A lost device shows itself in the images.
        let _ = self.device.poll(wgpu::PollType::Poll);
    }

    pub fn upload(&self, frame: &Arc<LoadedFrame>, index: usize) -> Upload {
        let wanted = Wanted {
            frame: Arc::clone(frame),
        };
        let done = Arc::new(OnceLock::new());
        if self.is_lost() {
            // Never finished.
        } else if frame.bytes() <= INLINE_BYTES {
            let _ = done.set(timing::timed("image upload", || {
                upload(&self.device, &self.queue, &wanted)
            }));
        } else {
            let _ = self.uploads.send((wanted.clone(), Arc::downgrade(&done)));
        }
        Upload {
            wanted,
            index,
            done,
        }
    }
}

fn upload(device: &wgpu::Device, queue: &wgpu::Queue, wanted: &Wanted) -> Uploaded {
    let loaded = &wanted.frame;
    let options = UploadOptions::default();
    match GpuImage::upload(device, queue, &loaded.frame, options) {
        Err(RenderError::NonFinite { .. }) => {
            GpuImage::upload(device, queue, &without_gaps(loaded), options)
        }
        result => result,
    }
    .map(Some)
}

/// Whether the error goes away when other images are given back.
pub fn is_short_of_memory(error: &RenderError) -> bool {
    matches!(
        error,
        RenderError::OverBudget { .. } | RenderError::OutOfMemory(_)
    )
}

/// An image that did not fit would fit now.
pub fn has_room(error: &RenderError) -> bool {
    match error {
        RenderError::OverBudget { needed, .. } => {
            memory::budget().is_none_or(|budget| memory::used().saturating_add(*needed) <= budget)
        }
        _ => false,
    }
}

/// Values that are not numbers are drawn like the smallest one. The value shown under the
/// pointer comes from the image itself and stays "NaN".
pub fn without_gaps(loaded: &LoadedFrame) -> Frame {
    let mut frame = loaded.frame.clone();
    if let Pixels::Gray(values) = &frame.pixels {
        let low = loaded.range.map_or(0.0, |r| r[0]);
        let fill = |v: &f32| if v.is_finite() { *v } else { low };
        frame.pixels = Pixels::Gray(values.iter().map(fill).collect());
    }
    frame
}

/// How the viewport shows an image. `I` is [`GpuImage`], or [`Frame`] for the reference on
/// the CPU, so that a check of the pixels uses the same settings.
pub fn display<'a, I>(viewport: &Viewport, image: &'a I) -> Option<DisplayParams<'a, I, NoClut<I>>>
where
    I: Shown,
{
    let state: &ViewState = viewport.state();
    let v = viewport.view()?;
    // Colour images have no window.
    let (window, voi) = match viewport.windowing() {
        Some(w) => (w.window, w.function),
        None => (
            Window {
                center: 0.5,
                width: 1.0,
            },
            VoiFunction::LinearExact,
        ),
    };
    Some(DisplayParams {
        base: Layer {
            image,
            window,
            voi,
            // The renderer adds the inversion of MONOCHROME1.
            invert: state.invert,
            clut: None,
            interpolation: match state.interpolation {
                viewer_engine::Interpolation::Nearest => Interpolation::Nearest,
                viewer_engine::Interpolation::Linear => Interpolation::Linear,
            },
        },
        overlay: None,
        view: ViewTransform {
            center: v.center,
            zoom: v.zoom,
            rotation: v.rotation,
            flip_h: v.flip_h,
            flip_v: v.flip_v,
            pixel_aspect: v.pixel_aspect,
        },
        background: [0.0; 3],
    })
}

/// The kind of colour table that belongs to a kind of image.
pub trait Shown {
    type Clut;
}
impl Shown for GpuImage {
    type Clut = viewer_render::GpuClut;
}
impl Shown for Frame {
    type Clut = Clut;
}
type NoClut<I> = <I as Shown>::Clut;

/// What the last `prepare` was for; nothing is sent when it is the same.
#[derive(Clone, Copy, PartialEq)]
struct Prepared {
    /// Counts images, because they cannot be compared.
    image: u64,
    window: Window,
    voi: VoiFunction,
    invert: bool,
    nearest: bool,
    view: ViewTransform,
    place: [i32; 4],
}

/// GPU objects of one tile, touched only while painting.
#[derive(Default)]
pub struct TileGpu {
    slot: Option<ViewSlot>,
    prepared: Option<Prepared>,
    error: Option<RenderError>,
}

impl TileGpu {
    pub fn error(&self) -> Option<&RenderError> {
        self.error.as_ref()
    }
}

/// Draws one image in a tile.
pub struct TilePaint {
    pub gfx: Arc<Gfx>,
    pub gpu: Arc<Mutex<TileGpu>>,
    pub rect: Rect,
    pub image: GpuImage,
    pub image_id: u64,
    pub viewport: Viewport,
}

impl TilePaint {
    fn encode(&self, gpu: &mut TileGpu, screen: &ScreenDescriptor) -> Result<(), RenderError> {
        let Some(params) = display(&self.viewport, &self.image) else {
            return Ok(());
        };
        // The same rounding egui applies when it sets the viewport for `paint`.
        let px = egui::PaintCallbackInfo {
            viewport: self.rect,
            clip_rect: self.rect,
            pixels_per_point: screen.pixels_per_point,
            screen_size_px: screen.size_in_pixels,
        }
        .viewport_in_pixels();
        let wanted = Prepared {
            image: self.image_id,
            window: params.base.window,
            voi: params.base.voi,
            invert: params.base.invert,
            nearest: params.base.interpolation == Interpolation::Nearest,
            view: params.view,
            place: [px.left_px, px.top_px, px.width_px, px.height_px],
        };
        if gpu.prepared == Some(wanted) && gpu.error.is_none() {
            return Ok(());
        }
        gpu.prepared = None;
        let gfx = &self.gfx;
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

impl egui_wgpu::CallbackTrait for TilePaint {
    fn prepare(
        &self,
        _: &wgpu::Device,
        _: &wgpu::Queue,
        screen: &ScreenDescriptor,
        _: &mut wgpu::CommandEncoder,
        _: &mut CallbackResources,
    ) -> Vec<wgpu::CommandBuffer> {
        if self.gfx.is_lost() {
            return Vec::new();
        }
        let mut gpu = lock(&self.gpu);
        gpu.error = self.encode(&mut gpu, screen).err();
        if let Some(e) = &gpu.error {
            self.gfx.note(e);
        }
        Vec::new()
    }

    fn paint(
        &self,
        _: egui::PaintCallbackInfo,
        pass: &mut wgpu::RenderPass<'static>,
        _: &CallbackResources,
    ) {
        let gpu = lock(&self.gpu);
        // After an error the slot may still hold the previous image, which must not be shown
        // as if it were current.
        if gpu.error.is_none()
            && !self.gfx.is_lost()
            && let Some(slot) = &gpu.slot
        {
            self.gfx.renderer.draw(pass, slot);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use viewer_engine::FrameHeader;

    #[test]
    fn values_that_are_not_numbers_become_the_smallest() {
        let frame = Frame {
            width: 2,
            height: 2,
            pixels: Pixels::Gray([f32::NAN, -5.0, 7.0, f32::INFINITY].into()),
            inverted: false,
            geometry: None,
            pixel_spacing: None,
            default_window: None,
            voi_function: VoiFunction::Linear,
            voi_lut: None,
        };
        let loaded = LoadedFrame::new(frame, Arc::new(FrameHeader::default()));
        let Pixels::Gray(values) = without_gaps(&loaded).pixels else {
            panic!("grey stays grey");
        };
        assert_eq!(*values, [-5.0, -5.0, 7.0, -5.0]);
    }
}
