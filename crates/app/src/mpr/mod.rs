//! Reformatted planes of a series, a series over another one, and series in time.
//!
//! All geometry is computed by `viewer-mpr` and all pictures by `viewer-render`. Here is
//! what connects them with a window:
//!
//! - `load.rs`, `window.rs`: from the library to volumes, with all refusals,
//! - `scene.rs`, `turns.rs`, `look.rs`: what is shown and how,
//! - `save.rs`: planes as derived images in the study,
//! - `measure.rs`: points, lengths and angles in the patient,
//! - `gpu.rs`, `coarse.rs`: uploads, drafts and full pictures,
//! - `bar.rs`, `ui.rs`, `draw.rs`, `icons.rs`: the toolbar, widgets, the views and the mouse,
//! - `check.rs`: comparisons with the reference on the CPU, for `--flow` and tests.

pub mod bar;
mod check;
pub mod coarse;
#[cfg(test)]
mod corpus;
pub mod draw;
pub mod film;
pub mod gpu;
pub mod icons;
pub mod load;
pub mod look;
pub mod measure;
pub mod save;
pub mod scene;
pub mod shapes;
#[cfg(test)]
pub mod tests;
mod turns;
pub mod ui;
pub mod window;

pub use draw::Drag;
pub use scene::{PhaseState, Scene, Show, position};
pub use window::{Adding, Stage, Window};

use crate::adapter;
use crate::feature::{Command, Feature, FeatureContext, FeatureTab, Kind, Request};
use crate::tasks::{Post, Services};
use crate::theme;
use eframe::egui::{Ui, ViewportId};
use gpu::{Gfx, Pace};
use load::{Answer, Found};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::mpsc::Receiver;
use viewer_library::{SeriesId, StudyId};
use viewer_mpr::{SeriesVolume, Start};
use viewer_render::{GpuVolume, RenderError};
use window::{Env, SavedWindow};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Text in the corners of the images. Letters, warnings and drafts are always marked.
    pub text: bool,
    /// Start with the axes of the patient, not with those of the images.
    pub patient_axes: bool,
    /// Main memory for the volumes of all windows.
    pub memory_mb: u64,
    pub arrangement: bar::Arrangement,
    /// The place under the pointer is shown in the other views.
    pub mouse_position: bool,
    /// All planes have the same magnification.
    pub sync_zoom: bool,
    pub toolbar: crate::toolbar::Look,
    /// Of the window for curved reformation.
    pub curved_toolbar: crate::toolbar::Look,
    /// Of the 3D window.
    pub volume_toolbar: crate::toolbar::Look,
    /// The CLUT editor of the 3D window is in the panel at the side, and not below the picture.
    pub editor_at_side: bool,
    /// Of the editor below the picture, in points.
    pub editor_height: f32,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            text: true,
            patient_axes: false,
            memory_mb: 3072,
            arrangement: Default::default(),
            mouse_position: false,
            sync_zoom: false,
            toolbar: Default::default(),
            curved_toolbar: Default::default(),
            volume_toolbar: Default::default(),
            editor_at_side: false,
            editor_height: 210.0,
        }
    }
}

/// A whole series in memory, for other windows that need the same.
#[derive(Clone)]
#[allow(dead_code)] // For the 3D window.
pub struct Loaded {
    pub series: SeriesId,
    pub volume: Arc<SeriesVolume>,
    /// With all voxels.
    pub on_gpu: Option<GpuVolume>,
}

type Made = Result<Arc<Gfx>, RenderError>;

#[derive(Default)]
pub struct Mpr {
    /// Number of the newest tab.
    pub(crate) last: u32,
    windows: BTreeMap<u32, Window>,
    mail: Option<(Post<Answer>, Receiver<Answer>)>,
    pub gfx: Option<Arc<Gfx>>,
    /// The shaders are being compiled.
    making: Option<Receiver<Made>>,
    gfx_error: Option<String>,
    pub(crate) has_gpu: bool,
    /// Of the studies that its windows show, or that are still being written.
    measures: BTreeMap<StudyId, Arc<measure::Store>>,
}

impl Mpr {
    /// Number of the newest tab.
    pub fn last(&self) -> u32 {
        self.last
    }

    pub fn window(&self, tab: u32) -> Option<&Window> {
        self.windows.get(&tab)
    }

    pub fn window_mut(&mut self, tab: u32) -> Option<&mut Window> {
        self.windows.get_mut(&tab)
    }

    /// The series that its windows show. Not those of which only a phase or a stack is there.
    #[allow(dead_code)] // For the 3D window.
    pub fn loaded(&self) -> Vec<Loaded> {
        self.windows.values().filter_map(Window::loaded).collect()
    }

    /// Main memory of all its volumes.
    pub fn bytes(&self) -> u64 {
        self.windows.values().map(Window::bytes).sum()
    }

    /// The first window makes what all share.
    fn make_gfx(&mut self, cx: &FeatureContext) {
        let Some(state) = cx.gpu else {
            return;
        };
        self.has_gpu = true;
        if self.gfx.is_some() || self.making.is_some() || self.gfx_error.is_some() {
            return;
        }
        let software = adapter::in_use(&state.adapter.get_info()).software();
        let pace = if software {
            Pace::SOFTWARE
        } else {
            Pace::HARDWARE
        };
        let (device, queue) = (state.device.clone(), state.queue.clone());
        let format = state.target_format;
        let ctx = cx.services.tasks.bus.ctx().clone();
        let wake: Arc<dyn Fn() + Send + Sync> =
            Arc::new(move || ctx.request_repaint_of(ViewportId::ROOT));
        let (sender, made) = std::sync::mpsc::channel();
        let started = cx.services.tasks.detached("mpr-shaders", move |_| {
            let gfx = Gfx::new(&device, &queue, format, pace, Arc::clone(&wake));
            let _ = sender.send(gfx);
            wake();
        });
        match started {
            Ok(()) => self.making = Some(made),
            Err(e) => self.gfx_error = Some(e),
        }
    }

    /// Windows of the same study have the same measurements.
    fn share_measures(&mut self, found: &mut Found) {
        if let (Some(study), Some(new)) = (&found.study, &mut found.measures) {
            *new = self.shared(study.row.id, new);
        }
    }

    /// Those that all windows of a study have, which are `new` when there were none.
    pub fn shared(&mut self, study: StudyId, new: &Arc<measure::Store>) -> Arc<measure::Store> {
        let known = self.measures.entry(study);
        Arc::clone(known.or_insert_with(|| Arc::clone(new)))
    }

    /// Before the window can be closed, so that nothing gets lost.
    fn write_measures(&mut self, services: Services) {
        for scene in self.windows.values_mut().filter_map(Window::scene_mut) {
            let changes = std::mem::take(&mut scene.measures.changes);
            if let Some((study, store)) = &scene.measures.store {
                for change in changes {
                    store.write(*study, change, services);
                }
            }
        }
    }

    /// What is left of the memory for volumes.
    fn room(&self, settings: &Settings) -> u64 {
        (settings.memory_mb << 20).saturating_sub(self.bytes())
    }

    /// Calls `work` with a window and what it needs.
    fn with_window<R>(
        &mut self,
        tab: u32,
        cx: &FeatureContext,
        work: impl FnOnce(&mut Window, &Env) -> R,
    ) -> Option<R> {
        let room = self.room(&cx.settings.mpr);
        let post = &self.mail.as_ref()?.0;
        let env = Env {
            services: cx.services,
            gfx: self.gfx.as_ref(),
            needs_gpu: self.has_gpu,
            room,
            start: start(&cx.settings.mpr),
            pet: &cx.settings.viewer.pet,
            post,
        };
        Some(work(self.windows.get_mut(&tab)?, &env))
    }

    fn open(&mut self, series: SeriesId, over: Option<SeriesId>, cx: &FeatureContext) {
        self.make_gfx(cx);
        self.last += 1;
        let tab = self.last;
        let room = self.room(&cx.settings.mpr);
        if let Some((post, _)) = &self.mail {
            let env = Env {
                services: cx.services,
                gfx: self.gfx.as_ref(),
                needs_gpu: self.has_gpu,
                room,
                start: start(&cx.settings.mpr),
                pet: &cx.settings.viewer.pet,
                post,
            };
            self.windows
                .insert(tab, Window::open(tab, series, over, &env));
            cx.services.ask(Request::Show(FeatureTab(Kind::Mpr, tab)));
        }
    }
}

pub fn start(settings: &Settings) -> Start {
    if settings.patient_axes {
        Start::Patient
    } else {
        Start::Acquisition
    }
}

impl Feature for Mpr {
    fn name(&self) -> &'static str {
        "MPR"
    }

    fn title(&self, tab: u32) -> String {
        self.windows.get(&tab).map_or("MPR".into(), Window::title)
    }

    fn start(&mut self, cx: &mut FeatureContext) {
        self.mail = Some(cx.services.tasks.bus.mailbox());
        save::clean(cx.services.library);
    }

    fn logic(&mut self, cx: &mut FeatureContext) {
        if let Some(made) = self.making.as_ref().and_then(|m| m.try_recv().ok()) {
            self.making = None;
            match made {
                Ok(gfx) => self.gfx = Some(gfx),
                Err(e) => {
                    if e == RenderError::DeviceLost {
                        cx.services.ask(Request::DeviceLost);
                    }
                    self.gfx_error = Some(e.to_string());
                }
            }
        }
        let answers: Vec<Answer> = self.mail.iter().flat_map(|m| m.1.try_iter()).collect();
        self.write_measures(cx.services);
        self.measures
            .retain(|_, store| store.is_writing() || Arc::strong_count(store) > 1);
        for (tab, request, mut found) in answers {
            if let Ok(found) = &mut found {
                self.share_measures(found);
            }
            self.with_window(tab, cx, |w, env| w.found(request, found, env));
        }
        let tabs: Vec<u32> = self.windows.keys().copied().collect();
        for tab in tabs {
            self.with_window(tab, cx, |w, env| {
                w.logic(env);
                w.was_drawn = std::mem::take(&mut w.drawn);
            });
        }
        if self.windows.values().any(Window::lost_device) {
            cx.services.ask(Request::DeviceLost);
        }
    }

    fn command(&mut self, command: Command, cx: &mut FeatureContext) {
        match command {
            Command::OpenSeries(series) => self.open(series, None, cx),
            Command::Fuse(base, over) => self.open(base, Some(over), cx),
            Command::OpenPlanes(planes) => {
                self.open(planes.series, planes.over, cx);
                if let Some(window) = self.windows.get_mut(&self.last) {
                    window.begin_with(planes);
                }
            }
            Command::HandOn(tab, to) => {
                if let Some(scene) = self.windows.get_mut(&tab).and_then(|w| w.scene_mut()) {
                    let made = scene.picture_of(&[scene.active]);
                    bar::hand_on(scene, made, to, cx.services);
                }
            }
            Command::ShowPosition(series, at) => {
                for window in self.windows.values_mut() {
                    window.show_position(series, at);
                }
            }
            _ => {}
        }
    }

    fn ui(&mut self, tab: u32, ui: &mut Ui, cx: &mut FeatureContext) {
        if let Some(error) = &self.gfx_error {
            if cx.own_window {
                ui.painter().rect_filled(ui.max_rect(), 0.0, theme::PANEL);
            }
            let title = "MPR does not work with this graphics device";
            theme::notice(ui, ui.max_rect(), title, error, theme::ERROR);
            return;
        }
        let room = self.room(&cx.settings.mpr);
        let others = self.windows.len().saturating_sub(1);
        let (Some((post, _)), Some(window)) = (&self.mail, self.windows.get_mut(&tab)) else {
            theme::notice(ui, ui.max_rect(), "Nothing to show", "", theme::DIM);
            return;
        };
        let mut frame = ui::Frame {
            env: Env {
                services: cx.services,
                gfx: self.gfx.as_ref(),
                needs_gpu: self.has_gpu,
                room,
                start: start(&cx.settings.mpr),
                pet: &cx.settings.viewer.pet,
                post,
            },
            hide_identity: cx.settings.viewer.hide_identity,
            settings: &mut cx.settings.mpr,
            own_window: cx.own_window,
            full_screen: cx.full_screen,
            controls_hidden: cx.settings.viewer.controls_hidden,
            notes: std::mem::take(&mut cx.notes),
            keys: cx.keys,
            others,
            wishes: Vec::new(),
        };
        ui::window(ui, window, &mut frame);
        let wishes = frame.wishes;
        self.write_measures(cx.services);
        let this = FeatureTab(Kind::Mpr, tab);
        for wish in wishes {
            let request = match wish {
                ui::Wish::TearOff => Request::TearOff(this),
                ui::Wish::Dock => Request::Dock(this),
                ui::Wish::Close => Request::Close(this),
                ui::Wish::LeaveFullScreen => Request::FullScreen(this, false),
                ui::Wish::SaveSettings => Request::SaveSettings,
                ui::Wish::Studies => Request::ShowStudies,
                ui::Wish::Controls => {
                    let hidden = &mut cx.settings.viewer.controls_hidden;
                    *hidden = !*hidden;
                    continue;
                }
                ui::Wish::CloseOtherWindows => {
                    for other in self.windows.keys().filter(|t| **t != tab) {
                        let other = FeatureTab(Kind::Mpr, *other);
                        cx.services.ask(Request::Close(other));
                    }
                    continue;
                }
            };
            cx.services.ask(request);
        }
    }

    /// Dropping the window cancels its work and frees its volumes.
    fn tab_closed(&mut self, tab: u32) {
        self.windows.remove(&tab);
    }

    fn settled(&self) -> bool {
        self.making.is_none() && self.windows.values().all(|w| w.settled(self.has_gpu))
    }

    fn error(&self) -> Option<String> {
        let window = self.windows.values().filter_map(Window::error).next();
        self.gfx_error.clone().or(window)
    }

    fn begin_close(&mut self) {
        // The threads end with their windows.
        self.windows.clear();
    }

    fn closing(&self) -> Option<&'static str> {
        let writing = self.measures.values().any(|s| s.is_writing());
        if writing {
            return Some("measurements");
        }
        save::is_taking().then_some("derived images")
    }

    fn save(&self) -> Value {
        let windows: Vec<SavedWindow> = self.windows.values().map(Window::save).collect();
        serde_json::to_value(windows).unwrap_or_default()
    }

    fn restore(&mut self, saved: &Value, cx: &mut FeatureContext) {
        let Ok(saved) = Vec::<SavedWindow>::deserialize(saved) else {
            return;
        };
        self.make_gfx(cx);
        let room = self.room(&cx.settings.mpr);
        let Some((post, _)) = &self.mail else {
            return;
        };
        let env = Env {
            services: cx.services,
            gfx: self.gfx.as_ref(),
            needs_gpu: self.has_gpu,
            room,
            start: start(&cx.settings.mpr),
            pet: &cx.settings.viewer.pet,
            post,
        };
        for window in saved {
            self.last = self.last.max(window.tab);
            self.windows.insert(window.tab, Window::again(window, &env));
        }
    }
}
