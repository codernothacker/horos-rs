//! A series in 3D: projections of the largest, smallest or mean value, and volume rendering.
//!
//! All pictures are made by `viewer-render`. Here is what connects them with a window:
//!
//! - `window.rs`: from the library to a volume, with all refusals,
//! - `eye.rs`, `crop.rs`, `curve.rs`, `scene.rs`: what is shown and how, without widgets,
//! - `endo.rs`, `fly.rs`, `stereo.rs`: the eye inside the volume, flights, and two eyes,
//! - `key_pictures.rs`: small pictures of the key positions of a flight,
//! - `fusion.rs`: another series on top,
//! - `bodies.rs`: ROIs over several images, with their volumes,
//! - `appearance.rs`: the light, the background, a slab and surfaces,
//! - `phases.rs`: a series in time,
//! - `measure.rs`: lengths and named points, which MPR has too,
//! - `cuts.rs`: hiding parts of the volume, on a thread,
//! - `gpu.rs`: uploads, drafts and full pictures,
//! - `bar.rs`, `ui.rs`, `editor.rs`, `draw.rs`, `icons.rs`, `planes.rs`, `fly_ui.rs`:
//!   widgets, the picture and the mouse,
//! - `check.rs`: comparisons with a reference on the CPU, for `--flow` and tests.
//!
//! Loading, windows and colours, the coarser volume and some icons are those of `mpr`.

mod appearance;
#[cfg(test)]
mod appearance_tests;
pub mod bar;
mod bodies;
#[cfg(test)]
mod bodies_tests;
mod check;
#[cfg(test)]
mod corpus;
mod crop;
mod curve;
mod cuts;
mod draw;
mod editor;
mod endo;
pub mod eye;
mod fly;
#[cfg(test)]
mod fly_tests;
mod fly_ui;
mod fusion;
#[cfg(test)]
mod fusion_tests;
mod gpu;
mod icons;
mod kept;
mod key_pictures;
mod measure;
#[cfg(test)]
mod measure_tests;
mod moving;
mod phases;
#[cfg(test)]
mod phases_tests;
mod planes;
mod presets;
mod resting;
pub mod save;
mod scene;
mod stereo;
mod surface;
#[cfg(test)]
mod tests;
mod turning;
mod ui;
mod window;

pub use bar::NAME as DOCK;
pub use bar::show_fusion;
pub use crop::Side;
pub use curve::Light;
pub use cuts::{Action, Cut};
#[cfg(test)]
pub use fusion::Adding;
pub use gpu::Wanted;
pub use save::{Pixels, with_extension, write_beside, write_png};
pub use scene::{Chosen, Mode, Outline, Panel, Scene, Tool};
pub use stereo::How;
pub use turning::{Goal, Route, ask_file};
pub use viewer_render::FULL;
pub use window::{Stage, Window};

use crate::adapter;
use crate::feature::{Command, Feature, FeatureContext, FeatureTab, Kind, Request};
use crate::mpr::load::Answer;
use crate::mpr::{Loaded, Mpr};
use crate::roi::Rois;
use crate::tasks::Post;
use crate::theme;
use curve::OwnPreset;
use eframe::egui::{Ui, ViewportId};
use gpu::{Gfx, Pace};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::mpsc::Receiver;
use viewer_library::{SeriesId, StudyId};
use viewer_render::RenderError;
// Here already, because this folder's package does not change `Cargo.toml`.
use window::{Env, First, SavedWindow};

/// Text on images and memory for volumes are those of MPR.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Of the user, for volume rendering.
    pub presets: Vec<OwnPreset>,
    pub wheel: Wheel,
    /// Beside the endoscope.
    pub planes: planes::Shares,
}

/// What the wheel does with a volume that is seen from outside. With Ctrl it always zooms.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Wheel {
    /// As in Horos.
    #[default]
    Turn,
    Zoom,
}

type Made = Result<Arc<Gfx>, RenderError>;

#[derive(Default)]
pub struct Volume3d {
    /// Number of the newest tab.
    last: u32,
    windows: BTreeMap<u32, Window>,
    mail: Option<(Post<Answer>, Receiver<Answer>)>,
    pub gfx: Option<Arc<Gfx>>,
    polite: Polite,
    /// The shaders are being compiled.
    making: Option<Receiver<Made>>,
    gfx_error: Option<String>,
    has_gpu: bool,
    /// Only between [`Self::know`] and the end of [`Feature::logic`], so that a volume is not
    /// kept when its window is closed.
    known: Vec<Loaded>,
    /// Main memory of all volumes, also those of MPR.
    used: u64,
}

/// Lets other programs go first while the processor makes pictures, which takes all of it for
/// seconds.
#[derive(Default)]
struct Polite(bool);

impl Polite {
    fn set(&mut self, polite: bool) {
        if std::mem::replace(&mut self.0, polite) != polite {
            #[cfg(windows)]
            set_priority(polite);
        }
    }
}

impl Drop for Polite {
    fn drop(&mut self) {
        self.set(false);
    }
}

#[cfg(windows)]
fn set_priority(polite: bool) {
    use windows_sys::Win32::System::Threading::{
        BELOW_NORMAL_PRIORITY_CLASS, GetCurrentProcess, NORMAL_PRIORITY_CLASS, SetPriorityClass,
    };
    let class = match polite {
        true => BELOW_NORMAL_PRIORITY_CLASS,
        false => NORMAL_PRIORITY_CLASS,
    };
    // SAFETY: the handle of this process is always valid and is not closed. When it is refused,
    // the priority stays as it was, which is no harm.
    unsafe { SetPriorityClass(GetCurrentProcess(), class) };
}

impl Volume3d {
    /// Number of the newest tab.
    pub fn last(&self) -> u32 {
        self.last
    }

    pub fn window(&self, tab: u32) -> Option<&Window> {
        self.windows.get(&tab)
    }

    #[cfg(test)]
    pub fn newest(&self) -> Option<&Window> {
        self.windows.get(&self.last)
    }

    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.windows.is_empty()
    }

    pub fn window_mut(&mut self, tab: u32) -> Option<&mut Window> {
        self.windows.get_mut(&tab)
    }

    /// Opens a part of a series that has several volumes.
    pub fn pick(&mut self, tab: u32, part: usize, cx: &FeatureContext) {
        self.with_windows(cx, |windows, env| {
            if let Some(window) = windows.get_mut(&tab) {
                window.pick(part, env);
            }
        });
    }

    /// Shows all phases of a series in time, one after the other.
    pub fn all_phases(&mut self, tab: u32, cx: &FeatureContext) {
        self.with_windows(cx, |windows, env| {
            if let Some(window) = windows.get_mut(&tab) {
                window.all_phases(env);
            }
        });
    }

    /// Lays another series over the volume of a window.
    pub fn fuse(&mut self, tab: u32, series: SeriesId, cx: &FeatureContext) {
        self.with_windows(cx, |windows, env| {
            if let Some(window) = windows.get_mut(&tab) {
                window.fuse(series, env);
            }
        });
    }

    /// The ROIs of a name as a body: in the newest window of the series, or in a new one.
    fn show_body(&mut self, series: SeriesId, name: String, cx: &FeatureContext) {
        let open = self.windows.iter_mut().rev();
        let mut open = open.filter(|(_, w)| w.series == series && w.note_is_none());
        if let Some((tab, scene)) = open.find_map(|(t, w)| Some((*t, w.scene_mut()?)))
            && scene.endo.is_none()
        {
            scene.show_bodies(Some(name));
            cx.services
                .ask(Request::Show(FeatureTab(Kind::Volume3d, tab)));
            return;
        }
        self.open(series, First::Mode(Mode::Volume), cx);
        if let Some(window) = self.windows.get_mut(&self.last) {
            window.body = Some(name);
        }
    }

    /// Before each frame: the ROIs of the studies that are open, also when they are not saved.
    pub fn look_at_rois<'a>(&mut self, rois: impl Fn(StudyId) -> Option<&'a Rois>) {
        for window in self.windows.values_mut() {
            if let Some(scene) = window.scene_mut()
                && let Some((study, _)) = scene.ids
            {
                scene.bodies.look_at(rois(study));
            }
        }
    }

    /// Learns which volumes MPR has, and which measurements. Before the logic of each frame.
    pub fn know(&mut self, mpr: &mut Mpr) {
        for window in self.windows.values_mut() {
            window.share_measures(mpr);
        }
        self.known.clear();
        self.used = 0;
        if self.windows.is_empty() {
            return;
        }
        self.known = mpr.loaded();
        self.used = mpr.bytes();
        let known = self.known.iter();
        let mut counted: Vec<_> = known.map(|k| Arc::as_ptr(&k.volume)).collect();
        for window in self.windows.values() {
            // The phases fill what they were given, and the one that is shown is one of them.
            self.used += window.phases().map_or(0, |p| p.bytes());
            let own = window.scene().filter(|s| s.phases.is_none());
            let own = own.map(|s| &s.volume);
            for volume in own.into_iter().chain(window.volumes_on_top()) {
                if !counted.contains(&Arc::as_ptr(volume)) {
                    counted.push(Arc::as_ptr(volume));
                    self.used += size_of_val(&*volume.volume().voxels) as u64;
                }
            }
            self.known.extend(window.loaded());
        }
        // The volumes are only needed when a window looks for one.
        let finds = |w: &Window| matches!(w.adding, fusion::Adding::Finding(..));
        let looks = |w: &Window| matches!(w.stage, Stage::Finding) || finds(w);
        if !self.windows.values().any(looks) {
            self.known.clear();
        }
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
        let started = cx.services.tasks.detached("3d-shaders", move |_| {
            let gfx = Gfx::new(&device, &queue, format, pace, Arc::clone(&wake));
            let _ = sender.send(gfx);
            wake();
        });
        match started {
            Ok(()) => self.making = Some(made),
            Err(e) => self.gfx_error = Some(e),
        }
    }

    /// Calls `work` with the windows and what each of them needs.
    fn with_windows<R>(
        &mut self,
        cx: &FeatureContext,
        work: impl FnOnce(&mut BTreeMap<u32, Window>, &Env) -> R,
    ) -> Option<R> {
        let env = Env {
            services: cx.services,
            gfx: self.gfx.as_ref(),
            needs_gpu: self.has_gpu,
            room: (cx.settings.mpr.memory_mb << 20).saturating_sub(self.used),
            post: &self.mail.as_ref()?.0,
            known: &self.known,
        };
        Some(work(&mut self.windows, &env))
    }

    fn open(&mut self, series: SeriesId, first: First, cx: &FeatureContext) {
        if self.windows.is_empty() {
            window::forget_old_cuts(cx.services.library.root());
        }
        self.make_gfx(cx);
        self.last += 1;
        let tab = self.last;
        let opened = self.with_windows(cx, |windows, env| {
            let mut window = Window::open(tab, series, env);
            window.first = first;
            windows.insert(tab, window);
        });
        if opened.is_some() {
            let tab = FeatureTab(Kind::Volume3d, tab);
            cx.services.ask(Request::Show(tab));
        }
    }
}

impl Feature for Volume3d {
    fn name(&self) -> &'static str {
        "3D"
    }

    fn title(&self, tab: u32) -> String {
        self.windows.get(&tab).map_or("3D".into(), Window::title)
    }

    fn start(&mut self, cx: &mut FeatureContext) {
        self.mail = Some(cx.services.tasks.bus.mailbox());
        save::forget_old(cx.services.library);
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
        self.with_windows(cx, |windows, env| {
            for (tab, request, found) in answers {
                if let Some(window) = windows.get_mut(&tab) {
                    window.found(request, found, env);
                }
            }
            for window in windows.values_mut() {
                window.logic(env);
                window.write_measures(env.services);
                window.was_drawn = std::mem::take(&mut window.drawn);
            }
        });
        self.known.clear();
        // A tab behind another one gives the adapter nothing to do.
        let working = |w: &Window| w.was_drawn && w.scene().is_some_and(|s| s.picture.is_working());
        let software = self.gfx.as_ref().is_some_and(|g| g.is_software());
        let polite = software && self.windows.values().any(working);
        self.polite.set(polite);
        if self.windows.values().any(Window::lost_device) {
            cx.services.ask(Request::DeviceLost);
        }
    }

    fn command(&mut self, command: Command, cx: &mut FeatureContext) {
        match command {
            Command::OpenSeries(series) => self.open(series, First::Mode(Mode::Mip), cx),
            Command::OpenRendering(series) => self.open(series, First::Mode(Mode::Volume), cx),
            Command::OpenVolume(planes, rendering) => {
                let mode = if rendering { Mode::Volume } else { Mode::Mip };
                self.open(planes.series, First::Mode(mode), cx);
                if let Some(window) = self.windows.get_mut(&self.last) {
                    window.begin = Some(planes);
                }
            }
            Command::ShowBody(series, name) => self.show_body(series, name, cx),
            Command::OpenEndoscopy(series) => self.open(series, First::Inside, cx),
            Command::HandOn(tab, to) => {
                let scale = cx.services.tasks.bus.ctx().pixels_per_point();
                if let Some(scene) = self.windows.get_mut(&tab).and_then(|w| w.scene_mut()) {
                    scene.hand_on(to, scale, self.gfx.as_ref(), cx.services);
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
            let title = "3D does not work with this graphics device";
            theme::notice(ui, ui.max_rect(), title, error, theme::ERROR);
            return;
        }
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
                room: (cx.settings.mpr.memory_mb << 20).saturating_sub(self.used),
                post,
                known: &self.known,
            },
            hide_identity: cx.settings.viewer.hide_identity,
            own: &mut cx.settings.volume3d.presets,
            wheel: &mut cx.settings.volume3d.wheel,
            planes: &mut cx.settings.volume3d.planes,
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
        window.write_measures(cx.services);
        let this = FeatureTab(Kind::Volume3d, tab);
        for wish in frame.wishes {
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
                        let other = FeatureTab(Kind::Volume3d, *other);
                        cx.services.ask(Request::Close(other));
                    }
                    continue;
                }
            };
            cx.services.ask(request);
        }
    }

    /// Dropping the window cancels its work and frees its volume.
    fn tab_closed(&mut self, tab: u32) {
        if let Some(window) = self.windows.remove(&tab) {
            window.keep();
            let _ = std::fs::remove_file(&window.cuts_file);
        }
    }

    fn settled(&self) -> bool {
        self.making.is_none() && self.windows.values().all(|w| w.settled(self.has_gpu))
    }

    fn answered(&self) -> bool {
        self.making.is_none() && self.windows.values().all(|w| w.answered(self.has_gpu))
    }

    fn state(&self) -> String {
        let windows: Vec<String> = self.windows.values().map(Window::state).collect();
        let shaders = match (&self.making, &self.gfx) {
            (Some(_), _) => "shaders for the screen are being made",
            (None, Some(_)) => "shaders for the screen are made",
            (None, None) => "no shaders",
        };
        format!("{shaders}; {}", windows.join("; "))
    }

    fn error(&self) -> Option<String> {
        let window = self.windows.values().filter_map(Window::error).next();
        self.gfx_error.clone().or(window)
    }

    fn begin_close(&mut self) {
        // Nothing has to be finished. The threads end with their windows.
        self.windows.clear();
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
        let last = saved.iter().map(|w| w.tab).max().unwrap_or(0);
        self.last = self.last.max(last);
        self.with_windows(cx, |windows, env| {
            for window in saved {
                windows.insert(window.tab, Window::again(window, env));
            }
        });
    }
}
