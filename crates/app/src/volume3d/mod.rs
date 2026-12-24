//! A series in 3D: projections of the largest, smallest or mean value, and volume rendering.
//!
//! All pictures are made by `viewer-render`. Here is what connects them with a window:
//!
//! - `window.rs`: from the library to a volume, with all refusals,
//! - `eye.rs`, `crop.rs`, `curve.rs`, `scene.rs`: what is shown and how, without widgets,
//! - `gpu.rs`: uploads, drafts and full pictures,
//! - `ui.rs`, `editor.rs`, `draw.rs`, `icons.rs`: widgets, the picture and the mouse,
//! - `check.rs`: comparisons with a reference on the CPU, for `--flow` and tests.
//!
//! `load.rs`, `look.rs`, `coarse.rs` and `icons.rs` of the MPR window are used as they are.

// Until those four files have a place of their own, for both windows.
#![allow(clippy::duplicate_mod)]

mod check;
#[path = "../mpr/coarse.rs"]
mod coarse;
#[cfg(test)]
mod corpus;
mod crop;
mod curve;
mod draw;
mod editor;
mod eye;
mod gpu;
mod icons;
#[path = "../mpr/load.rs"]
mod load;
#[path = "../mpr/look.rs"]
#[allow(dead_code)]
mod look;
#[path = "../mpr/icons.rs"]
#[allow(dead_code)]
mod mpr_icons;
mod scene;
#[cfg(test)]
mod tests;
mod ui;
mod window;

pub use crop::Side;
pub use scene::{Mode, Scene};
pub use window::{Stage, Window};

use crate::adapter;
use crate::feature::{Command, Feature, FeatureContext, FeatureTab, Kind, Request};
use crate::mpr::Mpr;
use crate::tasks::Post;
use crate::theme;
use eframe::egui::{Ui, ViewportId};
use gpu::{Gfx, Pace};
use load::Answer;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::mpsc::Receiver;
use viewer_library::SeriesId;
use viewer_render::RenderError;
// Here already, because this folder's package does not change `Cargo.toml`.
use viewer_surface as _;
use viewer_volume_edit as _;
use window::{Env, Known, SavedWindow};

/// Text on images and memory for volumes are those of MPR.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {}

type Made = Result<Arc<Gfx>, RenderError>;

/// Tabs of MPR are counted from 1. Later ones are loaded again, which is only slower.
const MPR_TABS: u32 = 512;

#[derive(Default)]
pub struct Volume3d {
    /// Number of the newest tab.
    last: u32,
    windows: BTreeMap<u32, Window>,
    mail: Option<(Post<Answer>, Receiver<Answer>)>,
    gfx: Option<Arc<Gfx>>,
    /// The shaders are being compiled.
    making: Option<Receiver<Made>>,
    gfx_error: Option<String>,
    has_gpu: bool,
    /// Only between [`Self::know`] and the end of [`Feature::logic`], so that a volume is not
    /// kept when its window is closed.
    known: Vec<Known>,
    /// Main memory of all volumes, also those of MPR.
    used: u64,
}

impl Volume3d {
    pub fn window(&self, tab: u32) -> Option<&Window> {
        self.windows.get(&tab)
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

    /// Learns which volumes MPR has. Before the logic of each frame.
    pub fn know(&mut self, mpr: &Mpr) {
        self.known.clear();
        self.used = 0;
        if self.windows.is_empty() {
            return;
        }
        for window in (1..=MPR_TABS).filter_map(|tab| mpr.window(tab)) {
            self.used += window.bytes();
            let Some(scene) = window.scene() else {
                continue;
            };
            // One phase or stack is not the series.
            if scene.time.is_some() || scene.note.is_some() {
                continue;
            }
            let Some(volume) = &scene.base.volume else {
                continue;
            };
            let on_gpu = scene.base.on_gpu.as_ref();
            // `Detail::Full` of that module, which has no name here.
            let on_gpu = on_gpu.filter(|g| g.detail == Default::default());
            self.known.push(Known {
                series: window.series,
                volume: Arc::clone(volume),
                on_gpu: on_gpu.and_then(|g| g.volume().cloned()),
            });
        }
        let known = self.known.iter();
        let mut counted: Vec<_> = known.map(|k| Arc::as_ptr(&k.volume)).collect();
        for window in self.windows.values() {
            if let Some(scene) = window.scene()
                && !counted.contains(&Arc::as_ptr(&scene.volume))
            {
                counted.push(Arc::as_ptr(&scene.volume));
                self.used += size_of_val(&*scene.volume.volume().voxels) as u64;
            }
            self.known.extend(window.known());
        }
        // The volumes are only needed when a window looks for one.
        let looks = |w: &Window| matches!(w.stage, Stage::Finding);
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

    fn open(&mut self, series: SeriesId, cx: &FeatureContext) {
        self.make_gfx(cx);
        self.last += 1;
        let tab = self.last;
        let opened = self.with_windows(cx, |windows, env| {
            windows.insert(tab, Window::open(tab, series, env));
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
                window.was_drawn = std::mem::take(&mut window.drawn);
            }
        });
        self.known.clear();
        if self.windows.values().any(Window::lost_device) {
            cx.services.ask(Request::DeviceLost);
        }
    }

    fn command(&mut self, command: Command, cx: &mut FeatureContext) {
        if let Command::OpenSeries(series) = command {
            self.open(series, cx);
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
            settings: &mut cx.settings.mpr,
            own_window: cx.own_window,
            full_screen: cx.full_screen,
            keys: cx.keys,
            others,
            wishes: Vec::new(),
        };
        ui::window(ui, window, &mut frame);
        let this = FeatureTab(Kind::Volume3d, tab);
        for wish in frame.wishes {
            let request = match wish {
                ui::Wish::TearOff => Request::TearOff(this),
                ui::Wish::Dock => Request::Dock(this),
                ui::Wish::Close => Request::Close(this),
                ui::Wish::LeaveFullScreen => Request::FullScreen(this, false),
                ui::Wish::SaveSettings => Request::SaveSettings,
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
