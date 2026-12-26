//! One image on screen: from the loader to the GPU and into the picture.

use super::fusion::{Over, Slice, Wanted};
use super::gpu::{Fused, Gfx, OnTop, TileGpu, TilePaint, Upload, has_room, is_short_of_memory};
use super::made::{Maker, Recipe};
use super::text::Choice;
use super::tile::State;
use crate::tasks::lock;
use eframe::egui::{Rect, Ui};
use eframe::egui_wgpu;
use std::cell::RefCell;
use std::sync::{Arc, Mutex};
use viewer_engine::{
    Cover, Covering, FrameHeader, FrameStatus, ImageInfo, LoadedFrame, Series, Viewport,
};
use viewer_render::{Affine2, GpuImage, RenderError, plane_pixel_map};

/// Text on the image always describes this one, which can be older than the one asked for
/// while that is being loaded.
pub struct OnScreen {
    pub index: usize,
    /// That the image is of, 0 without phases. The index is the place in it.
    pub phase: usize,
    pub frame: Arc<LoadedFrame>,
    /// `None` without a GPU, in tests.
    image: Option<GpuImage>,
    /// Counts images, because they cannot be compared.
    id: u64,
}

/// The overlays of the image on screen, or none that are not empty.
struct OverlayImage {
    of: Arc<LoadedFrame>,
    /// Pixels of the image in one of these.
    reduce: u32,
    image: Option<GpuImage>,
    id: u64,
}

/// The shutter of the image on screen.
struct Covered {
    of: Arc<FrameHeader>,
    covering: Covering,
    cover: Option<Cover>,
    drawn: RefCell<Vec<super::shutter::Drawn>>,
}

/// Another series in the plane of the image on screen.
struct SliceImage {
    slice: Slice,
    map: Affine2,
    /// None without a GPU, or when there is nothing to draw.
    image: Option<GpuImage>,
    error: Option<RenderError>,
    id: u64,
}

/// Overlays keep their thin lines when the image is shown small, see
/// [`LoadedFrame::overlay_image`].
pub fn overlay_scale(viewport: &Viewport) -> u32 {
    let zoom = viewport.view().map_or(1.0, |v| v.zoom);
    let pixels = (1.0 / zoom.max(1e-3)).ceil() as u32;
    pixels.max(1).next_power_of_two()
}

/// Where a cell gets its images from.
pub struct Images<'a> {
    pub series: &'a Series,
    /// The one that is taken off the others.
    pub mask: Option<&'a Series>,
    /// That the series is of.
    pub phase: usize,
}

/// A tile has one, or several with images of the series side by side.
#[derive(Default)]
pub struct Cell {
    on_screen: Option<OnScreen>,
    upload: Option<Upload>,
    maker: Maker,
    gpu: Arc<Mutex<TileGpu>>,
    /// For the magnifying glass.
    pub(super) lens: Arc<Mutex<TileGpu>>,
    images: u64,
    overlay: Option<OverlayImage>,
    /// Its successor, while it is on its way.
    next_overlay: Option<(u32, Upload)>,
    slice: Option<SliceImage>,
    covered: Option<Covered>,
    pub(super) preview: Option<Arc<super::preview::Preview>>,
    /// Left, top, width and height in screen pixels, when it was last drawn.
    pub place: [u32; 4],
    /// Top and bottom, in points from the top, of a warning that stays without annotations too.
    pub notice: Option<[f32; 2]>,
    /// Texts and their places.
    pub written: Vec<(String, Rect)>,
    /// Those that something can be chosen with.
    pub choices: Vec<(Choice, Rect)>,
}

impl Cell {
    pub fn on_screen(&self) -> Option<&OnScreen> {
        self.on_screen.as_ref()
    }

    /// Gives the memory on the graphics card back.
    pub fn clear(&mut self) {
        self.upload = None;
        self.maker.clear();
        self.overlay = None;
        self.next_overlay = None;
        self.slice = None;
        self.covered = None;
        // It holds the texture that it drew last.
        self.gpu = Arc::default();
        self.lens = Arc::default();
        self.on_screen = None;
    }

    /// Images were added to the series, so that the one shown has another number.
    pub fn renumber(&mut self, place: impl Fn(usize) -> usize) {
        if let Some(shown) = &mut self.on_screen {
            shown.index = place(shown.index);
        }
        if let Some(upload) = &mut self.upload {
            upload.index = place(upload.index);
        }
    }

    /// The same for the phases.
    pub fn set_phase(&mut self, of: impl Fn(usize, usize) -> usize) {
        if let Some(shown) = &mut self.on_screen {
            shown.phase = of(shown.index, shown.phase);
        }
        if let Some(upload) = &mut self.upload {
            upload.phase = of(upload.index, upload.phase);
        }
    }

    /// Puts an image on screen once it is decoded and on the GPU. While a series is `playing`,
    /// an image that is on its way there is shown even when its time is over. Otherwise large
    /// ones would never be seen on a slow computer.
    pub fn update(
        &mut self,
        images: &Images,
        index: usize,
        recipe: &Recipe,
        gfx: Option<&Arc<Gfx>>,
        playing: bool,
        ui: &Ui,
    ) {
        if let Some(upload) = self.upload.as_ref().filter(|_| playing) {
            match upload.result() {
                None if !gfx.is_some_and(|g| g.is_lost()) => return,
                Some(Ok(image)) => {
                    let at = (upload.index, upload.phase);
                    let frame = Arc::clone(upload.frame());
                    self.show(at, &frame, image);
                }
                _ => {}
            }
        }
        let mut at = (index, images.phase);
        let (new, status) = if recipe.is_empty() {
            self.maker.clear();
            (at, images.series.get(index))
        } else {
            let Images { series, mask, .. } = images;
            self.maker.get(series, *mask, at, recipe, playing, ui.ctx())
        };
        at = new;
        let Some(frame) = status.ready() else {
            if matches!(status, FrameStatus::Failed(_)) {
                self.on_screen = None;
            }
            return;
        };
        let frame = &super::preview::instead(&self.preview, frame);
        if let Some(o) = &mut self.on_screen
            && Arc::ptr_eq(&o.frame, frame)
        {
            // Can be at two places in a series.
            (o.index, o.phase) = at;
            self.upload = None;
            return;
        }
        let Some(gfx) = gfx else {
            self.show(at, frame, None);
            return;
        };
        let refused = |u: &Upload| matches!(u.result(), Some(Err(e)) if has_room(&e));
        if self
            .upload
            .as_ref()
            .is_none_or(|u| !u.is_of(frame) || refused(u))
        {
            self.upload = Some(gfx.upload(frame, at));
        }
        let mut result = self.upload.as_ref().and_then(Upload::result);
        if let Some(Err(e)) = &result
            && is_short_of_memory(e)
            && self.on_screen.is_some()
        {
            self.clear();
            // The image shown until now may have taken the room.
            self.upload = Some(gfx.upload(frame, at));
            result = self.upload.as_ref().and_then(Upload::result);
            // Views that were hidden just now give theirs back at the end of this frame.
            ui.ctx().request_repaint();
        }
        match result {
            None => {}
            Some(Err(e)) => {
                gfx.note(&e);
                if e != RenderError::DeviceLost {
                    self.on_screen = None;
                }
            }
            Some(Ok(image)) => self.show(at, frame, image),
        }
    }

    fn show(
        &mut self,
        (index, phase): (usize, usize),
        frame: &Arc<LoadedFrame>,
        image: Option<GpuImage>,
    ) {
        self.upload = None;
        self.images += 1;
        self.on_screen = Some(OnScreen {
            index,
            phase,
            frame: Arc::clone(frame),
            image,
            id: self.images,
        });
    }

    /// `at` is the image and its phase.
    pub fn state(&self, series: &Series, at: (usize, usize), recipe: &Recipe) -> State {
        let index = at.0;
        if let Some(e) = lock(&self.gpu).error() {
            return failed(e);
        }
        let status = if recipe.is_empty() {
            series.get(index)
        } else {
            self.maker.status(at, recipe)
        };
        // While something is switched on or off, the image from before is still there.
        let is_it = |o: &OnScreen, now: &Arc<LoadedFrame>| {
            let is_made = |f: &LoadedFrame| {
                f.header.slab.is_some() || f.header.edits.is_some() || f.before.is_some()
            };
            let same = Arc::ptr_eq(&o.frame, now) || !is_made(&o.frame) && !is_made(now);
            (o.index, o.phase) == at && same
        };
        match &status {
            FrameStatus::Ready(now) => match (&self.on_screen, &self.upload) {
                (Some(o), _) if is_it(o, &super::preview::instead(&self.preview, now)) => {
                    State::Shown
                }
                (_, Some(u)) => match u.result() {
                    Some(Err(e)) => failed(&e),
                    _ => State::Loading,
                },
                _ => State::Loading,
            },
            FrameStatus::Failed(e) => State::Failed(e.to_string()),
            FrameStatus::OutOfRange => State::Failed("the series has no images".into()),
            FrameStatus::Stalled => State::Stalled,
            FrameStatus::Loading | FrameStatus::NotScheduled => State::Loading,
        }
    }

    /// The viewport as it is for the image on screen.
    pub fn viewport(&self, of_tile: &Viewport, size: [f64; 2]) -> Option<Viewport> {
        let o = self.on_screen.as_ref()?;
        let mut viewport = of_tile.showing(o.index, ImageInfo::of(&o.frame));
        viewport.resize(size);
        Some(viewport)
    }

    /// Sees to it that the overlays of the image are on the GPU in the right size. Until then
    /// those of another size are shown.
    pub fn update_overlay(&mut self, on: bool, viewport: &Viewport, gfx: Option<&Arc<Gfx>>) {
        let frame = self.on_screen.as_ref().map(|o| &o.frame);
        let frame = frame.filter(|f| on && !f.overlays.is_empty()).cloned();
        let (Some(frame), Some(gfx)) = (frame, gfx) else {
            self.overlay = None;
            self.next_overlay = None;
            return;
        };
        let reduce = overlay_scale(viewport);
        let fits = |o: &OverlayImage| Arc::ptr_eq(&o.of, &frame) && o.reduce == reduce;
        if self.overlay.as_ref().is_some_and(fits) {
            self.next_overlay = None;
            return;
        }
        // Those of another image must not be seen on this one.
        self.overlay.take_if(|o| !Arc::ptr_eq(&o.of, &frame));
        let coming = |n: &(u32, Upload)| n.0 == reduce && n.1.is_of(&frame);
        if !self.next_overlay.as_ref().is_some_and(coming) {
            self.next_overlay = Some((reduce, gfx.upload_overlay(&frame, reduce)));
        }
        let result = self.next_overlay.as_ref().and_then(|n| n.1.result());
        let Some(result) = result else {
            return;
        };
        if let Err(e) = &result {
            gfx.note(e);
        }
        self.images += 1;
        self.overlay = Some(OverlayImage {
            of: frame,
            reduce,
            // Without it, `overlay_problem` says so.
            image: result.unwrap_or_default(),
            id: self.images,
        });
    }

    /// Puts another series over the image on screen, or takes it away.
    pub fn update_slice(&mut self, wanted: Option<&Wanted>, gfx: Option<&Arc<Gfx>>) {
        let header = self.on_screen.as_ref().map(|o| &o.frame.header);
        let Some((header, wanted)) = header.zip(wanted) else {
            self.slice = None;
            return;
        };
        if let Some(s) = &self.slice
            && s.slice.is_of(header, wanted)
            && !s.error.as_ref().is_some_and(has_room)
        {
            return;
        }
        let slice = Slice::new(header, wanted);
        let mut made = SliceImage {
            map: Affine2::IDENTITY,
            image: None,
            error: None,
            id: 0,
            slice,
        };
        if let Some(frame) = &made.slice.frame {
            if let Some((base, over)) = made.slice.plane().zip(frame.geometry.as_ref()) {
                made.map = plane_pixel_map(base, over);
            }
            match gfx.filter(|g| !g.is_lost()).map(|g| g.upload_slice(frame)) {
                Some(Ok(image)) => made.image = Some(image),
                Some(Err(e)) => {
                    if let Some(gfx) = gfx {
                        gfx.note(&e);
                    }
                    made.error = Some(e);
                }
                None => {}
            }
        }
        self.images += 1;
        made.id = self.images;
        self.slice = Some(made);
    }

    /// Puts a shutter over the image on screen, or takes it away.
    pub fn update_cover(&mut self, choose: impl Fn(&FrameHeader) -> Option<Covering>) {
        let header = self.on_screen.as_ref().map(|o| &o.frame.header);
        let wanted = header.and_then(|h| Some((h, choose(h)?)));
        let Some((header, covering)) = wanted else {
            self.covered = None;
            return;
        };
        let same = |c: &Covered| {
            let one = Arc::ptr_eq(&c.covering.shutter, &covering.shutter);
            Arc::ptr_eq(&c.of, header) && (one || c.covering.by_hand && c.covering == covering)
        };
        if !self.covered.as_ref().is_some_and(same) {
            self.covered = Some(Covered {
                of: Arc::clone(header),
                cover: covering.cover(header),
                covering,
                drawn: RefCell::default(),
            });
        }
    }

    pub fn cover(&self) -> Option<&Cover> {
        self.covered.as_ref()?.cover.as_ref()
    }

    /// Whether the user has covered a part of the image. `None` when nothing is covered.
    pub fn covered_by(&self) -> Option<bool> {
        let covered = self.covered.as_ref().filter(|c| c.cover.is_some())?;
        Some(covered.covering.by_hand)
    }

    pub fn slice(&self) -> Option<&Slice> {
        self.slice.as_ref().map(|s| &s.slice)
    }

    pub fn slice_problem(&self) -> Option<String> {
        let error = self.slice.as_ref()?.error.as_ref()?;
        Some(if is_short_of_memory(error) {
            "not enough graphics memory".into()
        } else {
            error.to_string()
        })
    }

    /// How the other series is drawn.
    pub fn fused(&self, over: Option<&Over>) -> Option<Fused> {
        let (slice, over) = (self.slice.as_ref()?, over?);
        let inverted = slice.slice.frame.as_ref()?.inverted;
        let look = over.look.clone()?;
        Some(Fused {
            map: slice.map,
            table: look.opacity(inverted),
            look,
            opacity: over.opacity,
        })
    }

    pub fn shows_overlay(&self) -> bool {
        self.overlay.as_ref().is_some_and(|o| o.image.is_some())
    }

    /// Why the overlays of the image are not shown although they should be.
    pub fn overlay_problem(&self) -> Option<&'static str> {
        let frame = &self.on_screen.as_ref()?.frame;
        if self.slice.is_some() && !frame.overlays.is_empty() {
            return Some("The overlays are not shown together with a fusion");
        }
        if frame.overlay_error.is_some() {
            return Some("An overlay cannot be read");
        }
        let failed = self.next_overlay.as_ref().and_then(|n| n.1.result());
        matches!(failed, Some(Err(_))).then_some("The overlay cannot be shown")
    }

    /// Whether the image was drawn. It also draws the black around it.
    pub fn paint(
        &self,
        ui: &Ui,
        rect: Rect,
        viewport: &Viewport,
        over: Option<&Over>,
        gfx: Option<&Arc<Gfx>>,
    ) -> bool {
        self.paint_with(&self.gpu, ui, rect, viewport, over, gfx)
    }

    pub(super) fn paint_with(
        &self,
        gpu: &Arc<Mutex<TileGpu>>,
        ui: &Ui,
        rect: Rect,
        viewport: &Viewport,
        over: Option<&Over>,
        gfx: Option<&Arc<Gfx>>,
    ) -> bool {
        let image = self.on_screen.as_ref().zip(gfx);
        let Some((o, gfx, image)) = image.and_then(|(o, gfx)| Some((o, gfx, o.image.as_ref()?)))
        else {
            return false;
        };
        if gfx.is_lost() {
            return false;
        }
        ui.painter()
            .with_clip_rect(rect)
            .add(egui_wgpu::Callback::new_paint_callback(
                rect,
                TilePaint {
                    gfx: Arc::clone(gfx),
                    gpu: Arc::clone(gpu),
                    rect,
                    image: image.clone(),
                    image_id: o.id,
                    viewport: viewport.clone(),
                    above: self.above(over),
                },
            ));
        if let Some(covered) = &self.covered
            && let Some(cover) = &covered.cover
        {
            let mut drawn = covered.drawn.borrow_mut();
            super::shutter::paint(ui, rect, viewport, cover, &mut drawn);
        }
        lock(gpu).error().is_none()
    }

    /// Pixels of the image in one of its overlay that is on the screen.
    pub(super) fn overlay_reduce(&self) -> u32 {
        self.overlay.as_ref().map_or(1, |o| o.reduce)
    }
}

impl Cell {
    fn above(&self, over: Option<&Over>) -> Option<OnTop> {
        if let Some(slice) = &self.slice {
            let fused = Box::new(self.fused(over)?);
            return Some(OnTop::Fused(slice.image.clone()?, fused, slice.id));
        }
        let lines = self.overlay.as_ref()?;
        Some(OnTop::Lines(lines.image.clone()?, lines.reduce, lines.id))
    }
}

fn failed(error: &RenderError) -> State {
    match error {
        // The application starts again with another device; no text could be drawn.
        RenderError::DeviceLost => State::Loading,
        e if is_short_of_memory(e) => State::Failed("Not enough graphics memory".into()),
        e => State::Failed(e.to_string()),
    }
}
