//! What an MPR window shows once its series is there: the volumes, the planes, and how they
//! are drawn. No widgets.

use super::draw::Drag;
use super::gpu::{Detail, Gfx, LayerJob, Looks, OnGpu, Pictures, Wanted, slab};
use super::look::{
    Look, SavedLook, Unit, first_opacity, notes, opacity_text, short_notes, unit_of,
};
use super::measure::Measures;
use super::save::Saving;
use super::turns::{Planes, SavedPlanes};
use eframe::egui;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};
use viewer_library::SeriesId;
use viewer_mpr::{
    Command, Fusion, PhaseStatus, PhaseStore, PointPair, SeriesVolume, SlabMode, Start, View,
    ViewOutput, slab_samples,
};
use viewer_render::{RenderError, ReslicePlane};
use viewer_types::{PlaneGeometry, Vec3, dot};

/// A volume with its colours.
pub struct Layer {
    pub series: SeriesId,
    /// Modality and description, without the patient.
    pub name: String,
    pub look: Look,
    /// None while the phase that is wanted is not there.
    pub volume: Option<Arc<SeriesVolume>>,
    pub on_gpu: Option<OnGpu>,
}

impl Layer {
    pub fn unit(&self) -> Option<Unit> {
        self.volume.as_deref().map(unit_of)
    }
}

/// The modality, which nobody has typed.
pub fn plain_name(layer: &Layer) -> String {
    let modality = layer.volume.as_ref().and_then(|v| v.modality());
    format!("{} series", modality.unwrap_or("Other"))
}

/// The series over the base.
pub struct Over {
    pub layer: Layer,
    pub fusion: Fusion,
    pub opacity: f32,
    pub pairs: Vec<PointPair>,
    /// Points of a pair that is not complete.
    pub mark_base: Option<Vec3>,
    pub mark_over: Option<Vec3>,
    pub align_error: Option<String>,
}

impl Over {
    pub fn new(layer: Layer, fusion: Fusion) -> Self {
        Self {
            opacity: first_opacity(layer.look.by_value),
            layer,
            fusion,
            pairs: Vec::new(),
            mark_base: None,
            mark_over: None,
            align_error: None,
        }
    }

    /// Notes the crosshair as a landmark in one of the volumes.
    pub fn mark(&mut self, crosshair: Vec3, in_base: bool) {
        if in_base {
            self.mark_base = Some(crosshair);
        } else {
            // What is on screen there, in the coordinates of its own files.
            self.mark_over = Some(self.fusion.base_to_overlay().point(crosshair));
        }
        if let (Some(base), Some(overlay)) = (self.mark_base, self.mark_over) {
            self.pairs.push(PointPair { base, overlay });
            (self.mark_base, self.mark_over) = (None, None);
        }
    }

    pub fn align(&mut self) {
        let result = self.fusion.register(&self.pairs).map(|_| ());
        self.align_error = result.err().map(|e| format!("Not aligned: {e}."));
    }
}

/// Which of two fused volumes is drawn.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Show {
    #[default]
    Both,
    Base,
    Over,
}

/// A series in time.
pub struct Time {
    pub store: PhaseStore,
    /// Of phases that the store has. All show the same voxels, so they share a look.
    gpu: BTreeMap<usize, (Arc<SeriesVolume>, OnGpu)>,
    pub playing: bool,
    pub per_second: f64,
    shown_since: Instant,
    /// Graphics memory is used up: no phases in advance.
    full: bool,
}

/// What the wanted phase is doing.
#[derive(Clone, Debug, PartialEq)]
pub enum PhaseState {
    Shown,
    /// 0 to 1.
    Loading(f32),
    Failed(String),
}

impl Time {
    pub fn new(store: PhaseStore) -> Self {
        Self {
            store,
            gpu: BTreeMap::new(),
            playing: false,
            per_second: 4.0,
            shown_since: Instant::now(),
            full: false,
        }
    }

    pub fn len(&self) -> usize {
        self.store.plan().len()
    }

    pub fn go(&mut self, phase: usize) {
        self.store.set_current(phase);
        self.shown_since = Instant::now();
    }

    pub fn label(&self, phase: usize) -> String {
        let number = format!("{} of {}", phase + 1, self.len());
        let value = self.store.plan().dimension().label(phase);
        format!("Phase {number}: {value}")
    }

    /// The present phase first, then those that come next, as in a loop.
    fn nearest(&self) -> impl Iterator<Item = usize> + use<> {
        let (n, at) = (self.len(), self.store.current());
        (0..n).map(move |i| (at + i) % n)
    }

    fn follow(&mut self, gfx: Option<&Arc<Gfx>>, detail: Detail) {
        self.store.poll();
        let has = |v: &Arc<SeriesVolume>, status: PhaseStatus| matches!(status, PhaseStatus::Ready(now) if Arc::ptr_eq(&now, v));
        self.gpu
            .retain(|p, (v, on)| on.detail == detail && has(v, self.store.get(*p)));
        let Some(gfx) = gfx else {
            return;
        };
        let current = self.store.current();
        let refused = |on: &OnGpu| matches!(on.error(), Some(RenderError::OverBudget { .. }));
        // Those in advance give way to the present one.
        if self.gpu.get(&current).is_some_and(|g| refused(&g.1)) && self.gpu.len() > 1 {
            self.gpu.clear();
            self.full = true;
        }
        self.full |= self.gpu.iter().any(|(p, g)| *p != current && refused(&g.1));
        if self.full {
            self.gpu.retain(|p, _| *p == current);
        }
        // One after the other.
        if self.gpu.values().any(|g| g.1.result().is_none()) {
            return;
        }
        for phase in self.nearest().take(if self.full { 1 } else { usize::MAX }) {
            if !self.gpu.contains_key(&phase)
                && let PhaseStatus::Ready(volume) = self.store.get(phase)
            {
                let on = OnGpu::start(gfx, &volume, detail);
                self.gpu.insert(phase, (volume, on));
                return;
            }
        }
    }

    fn on_gpu(&self, phase: usize) -> Option<&OnGpu> {
        self.gpu.get(&phase).map(|g| &g.1)
    }

    pub fn state(&self, needs_gpu: bool) -> PhaseState {
        let phase = self.store.current();
        match self.store.get(phase) {
            PhaseStatus::Ready(_) if !needs_gpu => PhaseState::Shown,
            PhaseStatus::Ready(_) => match self.on_gpu(phase) {
                Some(on) => match on.result() {
                    Some(Ok(_)) => PhaseState::Shown,
                    Some(Err(e)) => PhaseState::Failed(e.to_string()),
                    None => PhaseState::Loading(0.5 + on.progress() / 2.0),
                },
                None => PhaseState::Loading(0.5),
            },
            PhaseStatus::Loading(p) => {
                PhaseState::Loading(p.done as f32 / p.total.max(1) as f32 / 2.0)
            }
            PhaseStatus::Failed(e) => PhaseState::Failed(e.to_string()),
            _ => PhaseState::Loading(0.0),
        }
    }

    /// Whether going to this phase shows it without a wait.
    fn at_hand(&self, phase: usize) -> bool {
        self.on_gpu(phase).is_some_and(|on| on.volume().is_some())
    }

    fn play(&mut self, needs_gpu: bool, ctx: &egui::Context) {
        if !self.playing || self.state(needs_gpu) != PhaseState::Shown {
            return;
        }
        let each = Duration::from_secs_f64(1.0 / self.per_second.clamp(0.5, 30.0));
        let left = each.saturating_sub(self.shown_since.elapsed());
        if !left.is_zero() {
            ctx.request_repaint_after(left);
            return;
        }
        let next = (self.store.current() + 1) % self.len();
        // The present one stays, with its own label, while the next is on its way. Without
        // room for it there is no other way than to leave the present one.
        let coming = matches!(
            self.store.get(next),
            PhaseStatus::Ready(_) | PhaseStatus::Loading(_) | PhaseStatus::Waiting
        );
        if self.at_hand(next) || !needs_gpu || !coming || self.full {
            self.go(next);
            ctx.request_repaint();
        } else {
            ctx.request_repaint_after(Duration::from_millis(30));
        }
    }
}

/// What the mouse holds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Grab {
    Crosshair,
    /// Turns the line of a plane. The angle is where the pointer was last.
    Line(View, f64),
    Window,
    Pan,
    /// About this pixel.
    Zoom([f64; 2]),
    /// Turns the image. The angle is where the pointer was last, about the middle.
    Turn(Option<f64>),
    Next,
    /// Makes a length, an angle or a point.
    Measure,
    /// Moves an end of one.
    End,
}

pub struct Scene {
    pub base: Layer,
    pub time: Option<Time>,
    pub over: Option<Over>,
    pub show: Show,
    pub planes: Planes,
    pub start: Start,
    pub detail: Detail,
    pub pictures: [Pictures; 3],
    /// Left, top, width and height of each view in screen pixels, when it was last drawn.
    pub places: Vec<(View, [u32; 4])>,
    pub active: View,
    pub enlarged: Option<View>,
    /// The large one of the three.
    pub main: View,
    /// A slab for one view, or for all.
    pub slab_one: bool,
    /// Turning a line leaves the other plane where it is.
    pub turn_one: bool,
    /// The mouse changes the window of the volume on top.
    pub window_of_over: bool,
    pub grab: Option<(View, Grab)>,
    /// What a drag beside the lines does.
    pub tool: Drag,
    pub measures: Measures,
    pub saving: Saving,
    pub filming: super::film::Filming,
    /// Whether a view shows the lines of the other planes.
    pub axis: [bool; 3],
    /// See [`super::Settings::sync_zoom`].
    sync_zoom: bool,
    /// The view and the place under the pointer.
    pub pointer: Option<(View, Vec3)>,
    pub wheel: f32,
    /// Pictures without anything on them, for a comparison with the reference.
    pub bare: bool,
    /// The controls at the bottom, which cover no picture that fits.
    pub dock: Option<crate::toolbar::floating::Stage>,
    /// A note about how the series was opened.
    pub note: Option<String>,
    /// The window of a time series is that of the first phase that was read.
    look_known: bool,
    saved_look: Option<SavedLook>,
}

impl Scene {
    pub fn new(base: Layer, time: Option<Time>, planes: Planes, start: Start) -> Self {
        Self {
            look_known: time.is_none(),
            saved_look: None,
            base,
            time,
            over: None,
            show: Show::Both,
            planes,
            start,
            detail: Detail::Full,
            pictures: Default::default(),
            places: Vec::new(),
            active: View::Axial,
            enlarged: None,
            main: View::Axial,
            slab_one: false,
            turn_one: false,
            window_of_over: false,
            grab: None,
            tool: Drag::Levels,
            measures: Measures::default(),
            saving: Saving::default(),
            filming: super::film::Filming::default(),
            axis: [true; 3],
            sync_zoom: false,
            pointer: None,
            wheel: 0.0,
            bare: false,
            dock: None,
            note: None,
        }
    }

    pub fn views(&self) -> Vec<View> {
        self.enlarged.map_or(View::ALL.to_vec(), |v| vec![v])
    }

    pub fn apply(&mut self, command: Command) -> bool {
        match command {
            Command::Zoom { view, .. } if self.sync_zoom => {
                self.one_step(view, |planes| planes.apply(command))
            }
            _ => self.planes.apply(command),
        }
    }

    /// `work` on a view and the same magnification for the others are one step for undo, or
    /// part of the drag that goes on.
    fn one_step<R>(&mut self, view: View, work: impl FnOnce(&mut Planes) -> R) -> R {
        let dragged = self.grab.is_some();
        self.planes.begin_drag();
        let result = work(&mut self.planes);
        if self.sync_zoom {
            self.planes.same_zoom(view);
        }
        if !dragged {
            self.planes.end_drag();
        }
        result
    }

    pub fn set_sync_zoom(&mut self, on: bool) {
        self.sync_zoom = on;
        self.one_step(self.active, |_| ());
    }

    /// Before the mouse is asked in a new frame.
    pub fn begin_frame(&mut self, settings: &super::Settings) {
        self.sync_zoom = settings.sync_zoom;
        self.pointer = None;
    }

    /// The whole volume in a view.
    pub fn fit(&mut self, view: View) {
        self.one_step(view, |planes| planes.fit(view));
    }

    pub fn reset(&mut self) {
        self.one_step(self.active, |planes| planes.apply(Command::Reset));
    }

    /// False when neither the base nor the one over it is this series. The crosshair stays when
    /// the position is not in the voxels of the base, or when nobody knows where it is there,
    /// because the series over it has another frame of reference and was not registered: the
    /// nearest point would be a wrong one.
    pub fn show_position(&mut self, series: SeriesId, at: Vec3) -> bool {
        let to = if self.base.series == series {
            at
        } else if let Some(over) = self.over.as_ref().filter(|o| o.layer.series == series) {
            if over.fusion.chosen_despite().is_some() && over.fusion.residuals().is_none() {
                return true;
            }
            // The way back: how far it is along each axis of the base.
            let there = over.fusion.base_to_overlay();
            let origin = there.point([0.0; 3]);
            let moved = [0, 1, 2].map(|i| at[i] - origin[i]);
            [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]
                .map(|axis| dot(there.direction(axis), moved))
        } else {
            return false;
        };
        let grid = self.planes.get().grid();
        let (voxel, dims) = (grid.to_voxel(to), grid.dims());
        // Up to the faces of the outermost voxels.
        let half = 0.5 + 1e-6;
        let inside = |i: usize| (-half..=f64::from(dims[i]) - 1.0 + half).contains(&voxel[i]);
        if (0..3).all(inside) {
            // The crosshair stops at the centres of these. Left to itself it would go there on
            // the way to its old place, and so to the side.
            let near = |i: usize| voxel[i].clamp(0.0, f64::from(dims[i]) - 1.0);
            let to = match (0..3).all(|i| near(i) == voxel[i]) {
                true => to,
                false => grid.to_patient([near(0), near(1), near(2)]),
            };
            self.apply(Command::MoveCrosshair { to });
        }
        true
    }

    pub fn set_slab(&mut self, thickness: f64, mode: SlabMode) {
        self.apply(Command::SetSlab {
            view: self.slab_one.then_some(self.active),
            thickness,
            mode,
        });
    }

    /// Begins again with other planes. The rest stays.
    pub fn set_start(&mut self, start: Start) {
        self.start = start;
        self.planes = Planes::new(*self.planes.get().grid(), start);
    }

    /// The layer whose window the mouse changes.
    pub fn windowed(&mut self) -> &mut Layer {
        let over = match self.show {
            Show::Both => self.window_of_over,
            show => show == Show::Over,
        };
        match &mut self.over {
            Some(o) if over => &mut o.layer,
            _ => &mut self.base,
        }
    }

    pub fn remove_over(&mut self) {
        self.over = None;
        self.show = Show::Both;
        self.window_of_over = false;
    }

    /// Before each frame.
    pub fn logic(&mut self, gfx: Option<&Arc<Gfx>>, needs_gpu: bool, ctx: &egui::Context) {
        self.saving.logic();
        let detail = self.detail;
        let send = |layer: &mut Layer| {
            if layer.on_gpu.as_ref().is_some_and(|g| g.detail != detail) {
                layer.on_gpu = None;
            }
            if let (None, Some(volume), Some(gfx)) = (&layer.on_gpu, &layer.volume, gfx) {
                layer.on_gpu = Some(OnGpu::start(gfx, volume, detail));
            }
        };
        if let Some(time) = &mut self.time {
            time.play(needs_gpu, ctx);
            time.follow(gfx, detail);
            let phase = time.store.current();
            self.base.volume = match time.store.get(phase) {
                PhaseStatus::Ready(volume) if time.state(needs_gpu) == PhaseState::Shown => {
                    Some(volume)
                }
                _ => None,
            };
            if let (false, Some(volume)) = (self.look_known, &self.base.volume) {
                self.look_known = true;
                self.base.look = Look::of(volume);
                if let Some(saved) = self.saved_look.take() {
                    self.base.look.restore(&saved);
                }
            }
        } else {
            send(&mut self.base);
        }
        if let Some(over) = &mut self.over {
            send(&mut over.layer);
        }
    }

    fn base_on_gpu(&self) -> Option<&OnGpu> {
        match &self.time {
            Some(time) => time.on_gpu(time.store.current()),
            None => self.base.on_gpu.as_ref(),
        }
    }

    /// Why the volumes are not on the GPU.
    pub fn gpu_error(&self) -> Option<RenderError> {
        let over = self.over.as_ref().and_then(|o| o.layer.on_gpu.as_ref());
        let both = [self.base_on_gpu(), over].into_iter().flatten();
        both.filter_map(OnGpu::error).next().cloned()
    }

    /// Tries the upload again, perhaps with less detail.
    pub fn send_again(&mut self, detail: Detail) {
        self.detail = detail;
        self.base.on_gpu = None;
        if let Some(over) = &mut self.over {
            over.layer.on_gpu = None;
        }
        if let Some(time) = &mut self.time {
            time.gpu.clear();
            time.full = false;
        }
        self.pictures.iter_mut().for_each(Pictures::clear);
    }

    pub fn upload_progress(&self) -> Option<f32> {
        let over = self.over.as_ref().and_then(|o| o.layer.on_gpu.as_ref());
        let both = [self.base_on_gpu(), over].into_iter().flatten();
        let mut waiting = both.filter(|g| g.result().is_none());
        waiting.next().map(OnGpu::progress)
    }

    /// Settles which picture a view needs. `None` while a volume is on its way.
    pub fn wanted(&self, gfx: &Gfx, out: &ViewOutput) -> Option<Wanted> {
        let job = |on: &OnGpu, volume: &SeriesVolume, plane: PlaneGeometry, invert: bool| {
            let mut s = out.draw.slab;
            s.samples = slab_samples(volume.grid(), plane.normal(), s.thickness);
            Some(LayerJob {
                volume: on.volume()?.clone(),
                number: on.number,
                plane: ReslicePlane {
                    geometry: plane,
                    size: out.size,
                },
                slab: slab(s),
                outside: gfx.outside(volume, invert),
            })
        };
        let mut layers = Vec::new();
        if self.show != Show::Over || self.over.is_none() {
            let volume = self.base.volume.as_ref()?;
            let invert = self.base.look.invert;
            layers.push(job(self.base_on_gpu()?, volume, out.plane, invert)?);
        }
        if let Some(over) = self.over.as_ref().filter(|_| self.show != Show::Base) {
            let (volume, on) = (over.layer.volume.as_ref()?, over.layer.on_gpu.as_ref()?);
            let plane = over.fusion.overlay_plane(&out.plane);
            let look = &over.layer.look;
            // Black on its own, transparent over the other one.
            let white = match self.show {
                Show::Both => look.outside_is_high(volume.inverted()),
                _ => look.invert != volume.inverted(),
            };
            layers.push(job(on, volume, plane, white != volume.inverted())?);
        }
        Some(Wanted { layers })
    }

    /// The volumes on screen, the lower one first.
    pub fn volumes(&self) -> Vec<&Arc<SeriesVolume>> {
        self.layers().filter_map(|l| l.volume.as_ref()).collect()
    }

    /// What is on screen, the lower one first.
    pub fn layers(&self) -> impl Iterator<Item = &Layer> {
        let over = self.over.as_ref();
        let base = (self.show != Show::Over || over.is_none()).then_some(&self.base);
        let over = over.filter(|_| self.show != Show::Base).map(|o| &o.layer);
        base.into_iter().chain(over)
    }

    /// What a picture in colours has to say besides [`Self::notices`], without a word that
    /// somebody has typed: windows, and which series is on top.
    pub fn about_colours(&self) -> Vec<String> {
        let window = |l: &Layer| Some(l.unit()?.window(l.look.window));
        let windows = self.layers().filter_map(window);
        let windows = windows.collect::<Vec<_>>().join(", ");
        let mut all = vec![windows];
        if let Some(over) = self.over.as_ref().filter(|_| self.show == Show::Both) {
            all.push(format!(
                "Two series: {} on top of {}, {}",
                plain_name(&over.layer),
                plain_name(&self.base),
                opacity_text(over.opacity, &over.layer.look)
            ));
        }
        all
    }

    pub fn looks(&self) -> Option<Looks> {
        let of = |layer: &Layer| {
            let inverted = layer.volume.as_ref()?.inverted();
            Some((layer.look.clone(), inverted))
        };
        let over = self.over.as_ref();
        if let Some(over) = over.filter(|_| self.show == Show::Over) {
            let (base, base_inverted) = of(&over.layer)?;
            return Some(Looks {
                base,
                base_inverted,
                over: None,
            });
        }
        let (base, base_inverted) = of(&self.base)?;
        let over = match over.filter(|_| self.show == Show::Both) {
            Some(o) => {
                let (look, inverted) = of(&o.layer)?;
                Some((look, inverted, o.opacity))
            }
            None => None,
        };
        Some(Looks {
            base,
            base_inverted,
            over,
        })
    }

    /// Makes the pictures for all visible views, which have their size by now.
    pub fn draw(&mut self, gfx: &Arc<Gfx>, outs: &[ViewOutput], ctx: &egui::Context) {
        let wanted: Vec<_> = outs.iter().map(|out| self.wanted(gfx, out)).collect();
        let changes = |(out, w): (&ViewOutput, &Option<Wanted>)| {
            let picture = &self.pictures[out.view as usize];
            w.as_ref().is_some_and(|w| !picture.is(w))
        };
        let changing = outs.iter().zip(&wanted).filter(|v| changes(*v)).count() as u64;
        let playing = self.time.as_ref().is_some_and(|t| t.playing);
        for (out, wanted) in outs.iter().zip(wanted) {
            let picture = &mut self.pictures[out.view as usize];
            match wanted {
                Some(wanted) => picture.update(gfx, wanted, changing, playing, ctx),
                None => picture.clear(),
            }
        }
    }

    /// Everything is there and nothing on screen is a draft.
    pub fn settled(&self, needs_gpu: bool) -> bool {
        if self.time.as_ref().is_some_and(|t| t.playing) {
            return true;
        }
        let time = self.time.as_ref().map(|t| t.state(needs_gpu));
        match time {
            Some(PhaseState::Loading(_)) => return false,
            Some(PhaseState::Failed(_)) => return true,
            _ => {}
        }
        if !needs_gpu || self.gpu_error().is_some() {
            return true;
        }
        let views = self.views();
        views.iter().all(|v| {
            let picture = &self.pictures[*v as usize];
            picture.is_full() || picture.error().is_some()
        })
    }

    pub fn error(&self) -> Option<String> {
        let views = self.views();
        let pictures = views.iter().map(|v| &self.pictures[*v as usize]);
        let error = pictures.filter_map(Pictures::error).next();
        let phase = match self.time.as_ref().map(|t| t.state(false)) {
            Some(PhaseState::Failed(e)) => Some(e),
            _ => None,
        };
        let gpu = self.gpu_error().or(error);
        gpu.map(|e| e.to_string()).or(phase)
    }

    pub fn lost_device(&self) -> bool {
        let pictures = self.pictures.iter().filter_map(Pictures::error);
        let mut errors = self.gpu_error().into_iter().chain(pictures);
        errors.any(|e| e == RenderError::DeviceLost)
    }

    /// Main memory of the volumes.
    pub fn bytes(&self) -> u64 {
        let size = |v: &Arc<SeriesVolume>| size_of_val(&*v.volume().voxels) as u64;
        let over = self.over.as_ref().and_then(|o| o.layer.volume.as_ref());
        let base = match &self.time {
            // The store fills what it was given.
            Some(t) => {
                let each = t.store.plan().stack(0).map_or(0, |s| s.volume_bytes());
                each * t.store.capacity() as u64
            }
            None => self.base.volume.as_ref().map_or(0, size),
        };
        base + over.map_or(0, size)
    }

    /// What the reader has to know, in full sentences.
    pub fn notices(&self) -> Vec<String> {
        self.notices_with(|layer| layer.name.clone())
    }

    /// The same with other words for the series, whose names somebody has typed.
    pub fn notices_with(&self, name: impl Fn(&Layer) -> String) -> Vec<String> {
        let mut all = Vec::new();
        let several = self.over.is_some();
        let mut add = |layer: &Layer| {
            let Some(volume) = &layer.volume else {
                return;
            };
            for text in notes(volume).into_iter().chain(tilt(volume)) {
                all.push(if several {
                    format!("{}: {text}", name(layer))
                } else {
                    text
                });
            }
        };
        add(&self.base);
        if let Some(over) = &self.over {
            add(&over.layer);
            all.extend(over.fusion.notice());
        }
        all.extend(self.note.clone());
        if self.detail == Detail::Coarser {
            all.push(
                "The volume is drawn with half the resolution, because graphics memory is short. \
                 Small structures can be missing. Values under the pointer are exact."
                    .into(),
            );
        }
        all
    }

    /// The same in a few words, for each image.
    /// Letters are only a guess then.
    pub fn sides_unknown(&self) -> bool {
        let base = self.base.volume.as_ref();
        base.is_some_and(|v| v.sides_unknown())
    }

    pub fn marks(&self, view: View) -> Vec<String> {
        let mut marks: Vec<String> = Vec::new();
        let mut add = |text: &str| {
            if !marks.iter().any(|m| m == text) {
                marks.push(text.into());
            }
        };
        let over = self.over.as_ref();
        if let Some(notice) = over
            .filter(|_| self.show != Show::Base)
            .and_then(|o| o.fusion.notice())
        {
            add(&notice);
        }
        for volume in self.volumes() {
            short_notes(volume).into_iter().for_each(&mut add);
        }
        if self.detail == Detail::Coarser {
            add("Half resolution");
        }
        if let Some(text) = self.slab_warning(view) {
            add(&text);
        }
        if let Some(gap) = self.pictures[view as usize].draft() {
            let (thickness, mode) = self.planes.get().slab(view);
            add(&match mode {
                // It can miss a thin vessel.
                SlabMode::Max | SlabMode::Min if thickness > 0.0 => {
                    format!("Draft: may miss what is thinner than {:.1} mm", 2.0 * gap)
                }
                _ => "Draft".into(),
            });
        }
        marks
    }

    // Saving

    pub fn save(&self) -> SavedScene {
        SavedScene {
            planes: self.planes.save(),
            patient_axes: self.start == Start::Patient,
            look: Some(self.base.look.save()),
            phase: self.time.as_ref().map_or(0, |t| t.store.current()),
            detail: self.detail,
            enlarged: self.enlarged.map(|v| v as usize),
            main: self.main as usize,
            show: self.show,
            over: self.over.as_ref().map(|o| SavedOver {
                series: o.layer.series.0,
                by_choice: o.fusion.chosen_despite().is_some(),
                look: o.layer.look.save(),
                opacity: o.opacity,
                pairs: o.pairs.iter().map(|p| (p.base, p.overlay)).collect(),
                aligned: o.fusion.residuals().is_some(),
            }),
        }
    }

    /// Everything but the volume on top, which has to be loaded first.
    pub fn restore(&mut self, saved: &SavedScene) {
        self.set_start(if saved.patient_axes {
            Start::Patient
        } else {
            Start::Acquisition
        });
        self.planes.restore(&saved.planes);
        match &saved.look {
            Some(look) if self.look_known => self.base.look.restore(look),
            look => self.saved_look.clone_from(look),
        }
        if let Some(time) = &mut self.time {
            time.go(saved.phase);
        }
        self.detail = saved.detail;
        self.enlarged = saved.enlarged.and_then(|v| View::ALL.get(v)).copied();
        self.main = View::ALL.get(saved.main).copied().unwrap_or(View::Axial);
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SavedScene {
    planes: SavedPlanes,
    patient_axes: bool,
    look: Option<SavedLook>,
    phase: usize,
    detail: Detail,
    enlarged: Option<usize>,
    #[serde(default)]
    main: usize,
    pub show: Show,
    pub over: Option<SavedOver>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedOver {
    pub series: i64,
    pub by_choice: bool,
    pub look: SavedLook,
    pub opacity: f32,
    pub pairs: Vec<(Vec3, Vec3)>,
    pub aligned: bool,
}

/// Slices that are not perpendicular to the direction in which they are stacked.
fn tilt(volume: &SeriesVolume) -> Option<String> {
    let (first, step) = (volume.grid().first_slice(), volume.grid().slice_step());
    let along = dot(step, first.normal()).abs() / dot(step, step).sqrt();
    let degrees = along.min(1.0).acos().to_degrees();
    (degrees > 0.5).then(|| {
        format!(
            "Tilted acquisition: the slices lean by {degrees:.1}°. The planes are corrected for it."
        )
    })
}

/// The name of a view, which is only right as long as its plane is near that of the patient.
pub fn name(view: View, normal: Vec3) -> String {
    let (plain, axis) = match view {
        View::Axial => ("Axial", [0.0, 0.0, 1.0]),
        View::Coronal => ("Coronal", [0.0, 1.0, 0.0]),
        View::Sagittal => ("Sagittal", [-1.0, 0.0, 0.0]),
    };
    let degrees = dot(normal, axis).clamp(-1.0, 1.0).acos().to_degrees();
    if degrees < 1.0 {
        plain.into()
    } else {
        format!("Oblique, {degrees:.0}° from {}", plain.to_lowercase())
    }
}

/// `R 12.3  A 4.0  H 100.5 mm`
pub fn position(p: Vec3) -> String {
    let part = |v: f64, positive: char, negative: char| {
        let letter = if v < 0.0 { negative } else { positive };
        format!("{letter} {:.1}", v.abs())
    };
    let [x, y, z] = p;
    let (x, y, z) = (part(x, 'L', 'R'), part(y, 'P', 'A'), part(z, 'H', 'F'));
    format!("{x}  {y}  {z} mm")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_say_when_a_plane_is_oblique() {
        assert_eq!(name(View::Axial, [0.0, 0.0, 1.0]), "Axial");
        assert_eq!(name(View::Sagittal, [-1.0, 0.0, 0.0]), "Sagittal");
        let (s, c) = 30f64.to_radians().sin_cos();
        assert_eq!(
            name(View::Coronal, [0.0, c, s]),
            "Oblique, 30° from coronal"
        );
        assert_eq!(position([-12.34, 0.0, -5.0]), "R 12.3  P 0.0  F 5.0 mm");
    }
}
