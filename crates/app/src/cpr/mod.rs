//! Curved reformation: a path through a volume, and the tissue along it as a flat picture.
//!
//! The path, the geometry of its pictures and their values come from `viewer-cpr`; loading,
//! the three planes and the colours are those of the MPR window. Here is what connects them:
//!
//! - `window.rs`: the series and the path of a window,
//! - `curve.rs`: the path, the position on it, measuring, and saving,
//! - `work.rs`, `curved.rs`: pictures and the search for a vessel on other threads,
//! - `bar.rs`, `ui.rs`, `draw.rs`, `icons.rs`: the toolbar, widgets, the views and the mouse,
//! - `files.rs`: a path in a file of its own,
//! - `save.rs`: the picture and cross sections as derived images in the study,
//! - `check.rs`: comparisons with the reference on the CPU, for `--flow` and tests.

mod bar;
mod check;
#[cfg(test)]
mod corpus;
mod curve;
mod curved;
mod draw;
mod files;
mod icons;
mod save;
#[cfg(test)]
mod tests;
mod ui;
mod window;
mod work;

pub use check::between_edges;
pub use curve::{Layout, Measure, Tool};
pub use files::Said;
pub use window::Window;
pub use work::{Kind, Order};

use crate::adapter;
use crate::feature::{Command, Feature, FeatureContext, FeatureTab, Kind as FeatureKind, Request};
use crate::mpr::gpu::{Gfx, Pace};
use crate::mpr::load::Answer;
use crate::mpr::ui::{Frame, Wish};
use crate::mpr::window::Env;
use crate::mpr::{self, Loaded, Mpr};
use crate::tasks::Post;
use crate::theme;
use eframe::egui::{Ui, ViewportId};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::mpsc::Receiver;
use viewer_library::SeriesId;
use viewer_render::RenderError;
use window::SavedWindow;

pub const NAME: &str = "Curved MPR";

/// It uses those of the MPR window: text, planes at the start, and memory for all volumes.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {}

type Made = Result<Arc<Gfx>, RenderError>;

#[derive(Default)]
pub struct Cpr {
    /// Number of the newest tab.
    pub(crate) last: u32,
    windows: BTreeMap<u32, Window>,
    mail: Option<(Post<Answer>, Receiver<Answer>)>,
    gfx: Option<Arc<Gfx>>,
    /// The shaders are being compiled.
    making: Option<Receiver<Made>>,
    gfx_error: Option<String>,
    has_gpu: bool,
    /// What the MPR windows have in memory, and how much.
    loaded: Vec<Loaded>,
    taken: u64,
}

impl Cpr {
    pub fn window(&self, tab: u32) -> Option<&Window> {
        self.windows.get(&tab)
    }

    pub fn window_mut(&mut self, tab: u32) -> Option<&mut Window> {
        self.windows.get_mut(&tab)
    }

    /// Before each frame. The memory for volumes is shared with the MPR windows.
    pub fn know(&mut self, mpr: &Mpr) {
        self.taken = mpr.bytes();
        self.loaded = if self.windows.is_empty() {
            Vec::new()
        } else {
            mpr.loaded()
        };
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
        let started = cx.services.tasks.detached("cpr-shaders", move |_| {
            let gfx = Gfx::new(&device, &queue, format, pace, Arc::clone(&wake));
            let _ = sender.send(gfx);
            wake();
        });
        match started {
            Ok(()) => self.making = Some(made),
            Err(e) => self.gfx_error = Some(e),
        }
    }

    /// Calls `work` with all windows and what they need.
    fn with_env<R>(
        &mut self,
        cx: &FeatureContext,
        work: impl FnOnce(&mut BTreeMap<u32, Window>, &Env, &[Loaded]) -> R,
    ) -> Option<R> {
        let own = self.windows.values().map(|w| w.bytes(&self.loaded));
        let used = self.taken + own.sum::<u64>();
        let env = Env {
            services: cx.services,
            gfx: self.gfx.as_ref(),
            needs_gpu: self.has_gpu,
            room: (cx.settings.mpr.memory_mb << 20).saturating_sub(used),
            start: mpr::start(&cx.settings.mpr),
            pet: &cx.settings.viewer.pet,
            post: &self.mail.as_ref()?.0,
        };
        Some(work(&mut self.windows, &env, &self.loaded))
    }

    fn open(&mut self, series: SeriesId, cx: &FeatureContext) {
        self.make_gfx(cx);
        self.last += 1;
        let tab = self.last;
        self.with_env(cx, |windows, env, _| {
            windows.insert(tab, Window::open(tab, series, env));
        });
        cx.services
            .ask(Request::Show(FeatureTab(FeatureKind::Cpr, tab)));
    }
}

impl Feature for Cpr {
    fn name(&self) -> &'static str {
        NAME
    }

    fn title(&self, tab: u32) -> String {
        self.windows.get(&tab).map_or(NAME.into(), Window::title)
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
        for (tab, request, found) in answers {
            // Each volume can take room from the next.
            self.with_env(cx, |windows, env, loaded| {
                if let Some(window) = windows.get_mut(&tab) {
                    window.found(request, found, env, loaded);
                }
            });
        }
        self.with_env(cx, |windows, env, _| {
            windows.values_mut().for_each(|w| w.logic(env));
        });
        if self.windows.values().any(Window::lost_device) {
            cx.services.ask(Request::DeviceLost);
        }
    }

    fn command(&mut self, command: Command, cx: &mut FeatureContext) {
        match command {
            Command::OpenSeries(series) => self.open(series, cx),
            Command::HandOn(tab, to) => {
                if let Some(window) = self.windows.get_mut(&tab) {
                    window.hand_on(to, cx.services);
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
            let title = "Curved MPR does not work with this graphics device";
            theme::notice(ui, ui.max_rect(), title, error, theme::ERROR);
            return;
        }
        // The settings are lent to the frame.
        let mut settings = cx.settings.mpr.clone();
        let hide_identity = cx.settings.viewer.hide_identity;
        let notes = std::mem::take(&mut cx.notes);
        let wishes = self.with_env(cx, |windows, env, _| {
            let window = windows.get_mut(&tab)?;
            let mut frame = Frame {
                env: Env { ..*env },
                hide_identity,
                settings: &mut settings,
                own_window: cx.own_window,
                full_screen: cx.full_screen,
                controls_hidden: cx.settings.viewer.controls_hidden,
                notes,
                keys: cx.keys,
                // The words for this are those of the MPR window.
                others: 0,
                wishes: Vec::new(),
            };
            ui::window(ui, window, &mut frame);
            Some(frame.wishes)
        });
        cx.settings.mpr = settings;
        let Some(wishes) = wishes.flatten() else {
            theme::notice(ui, ui.max_rect(), "Nothing to show", "", theme::DIM);
            return;
        };
        let this = FeatureTab(FeatureKind::Cpr, tab);
        for wish in wishes {
            cx.services.ask(match wish {
                Wish::TearOff => Request::TearOff(this),
                Wish::Dock => Request::Dock(this),
                Wish::Close => Request::Close(this),
                Wish::LeaveFullScreen => Request::FullScreen(this, false),
                Wish::SaveSettings => Request::SaveSettings,
                Wish::Studies => Request::ShowStudies,
                Wish::Controls => {
                    let hidden = &mut cx.settings.viewer.controls_hidden;
                    *hidden = !*hidden;
                    continue;
                }
                Wish::CloseOtherWindows => continue,
            });
        }
    }

    /// Dropping the window ends its work and frees its volume.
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
        self.loaded.clear();
    }

    /// The path is in here, too: places in the patient, but nothing that names anybody.
    fn save(&self) -> Value {
        let windows: Vec<SavedWindow> = self.windows.values().map(Window::save).collect();
        serde_json::to_value(windows).unwrap_or_default()
    }

    fn restore(&mut self, saved: &Value, cx: &mut FeatureContext) {
        let Ok(saved) = Vec::<SavedWindow>::deserialize(saved) else {
            return;
        };
        self.make_gfx(cx);
        self.last = saved.iter().map(SavedWindow::tab).fold(self.last, u32::max);
        self.with_env(cx, |windows, env, _| {
            for window in saved {
                windows.insert(window.tab(), Window::again(window, env));
            }
        });
    }
}
