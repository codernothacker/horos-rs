//! A series in time: every phase is a volume of its own, and one of them is shown.
//!
//! The phases that fit are held in main memory and those that come next also on the graphics
//! device, so that they can follow each other. Another phase takes the place of the present one
//! only when it is there as a whole. Everything the picture says about its phase is taken from
//! the volume that the picture was made of, and not from the one that is wanted.

use super::gpu::{Detail, Gfx, OnGpu};
use super::scene::{Marked, Scene};
use super::ui::Frame;
use super::window::{Env, Parts, Stage, Window};
use crate::theme;
use crate::toolbar;
use eframe::egui::{self, Button, Checkbox, RichText, Slider, Ui, vec2};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};
use viewer_mpr::{PhaseStatus, PhaseStore, SeriesVolume, TimePlan};
use viewer_render::RenderError;

/// Graphics memory for phases that are not shown yet. One of them may always be there.
const IN_ADVANCE: u64 = 1 << 30;

/// The phases of a series, and which one is shown.
pub struct Phases {
    /// Its present phase is the one that is wanted.
    pub store: PhaseStore,
    /// Those that are not shown, on the graphics device or on their way.
    gpu: BTreeMap<usize, (Arc<SeriesVolume>, OnGpu)>,
    /// The phase of the volume of the scene.
    shown: usize,
    /// Which phase each volume on the graphics device is.
    numbers: BTreeMap<u64, usize>,
    pub playing: bool,
    pub per_second: f64,
    since: Instant,
    /// Graphics memory is used up: one phase after the other, and none in advance.
    full: bool,
}

/// Main memory for a store, of what there is. When not all phases fit, the one on the screen
/// stays until the next is loaded, so it is held twice.
fn share(plan: &TimePlan, room: u64) -> Result<u64, String> {
    let stacks = || (0..plan.len()).filter_map(|p| plan.stack(p));
    let each = stacks().map(|s| s.volume_bytes()).max().unwrap_or(0);
    let peak = stacks().map(|s| s.peak_bytes()).max().unwrap_or(0);
    if room >= each * plan.len() as u64 + (peak - each) {
        return Ok(room);
    }
    let least = each + peak;
    if room < least {
        return Err(format!(
            "Phases can only follow each other when two of them fit in memory. That needs {} MB, \
             and {} MB are left for volumes.",
            least.div_ceil(1 << 20),
            room >> 20
        ));
    }
    Ok(room - each)
}

impl Phases {
    /// Begins to load. The error is for the user.
    pub fn new(
        plan: Arc<TimePlan>,
        first: usize,
        room: u64,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Result<Self, String> {
        let bytes = share(&plan, room)?;
        let first = first.min(plan.len() - 1);
        let mut store = PhaseStore::new(plan, bytes, wake).map_err(|e| e.to_string())?;
        store.set_current(first);
        Ok(Self {
            store,
            gpu: BTreeMap::new(),
            shown: first,
            numbers: BTreeMap::new(),
            playing: false,
            per_second: 4.0,
            since: Instant::now(),
            full: false,
        })
    }

    pub fn len(&self) -> usize {
        self.store.plan().len()
    }

    /// Of one volume.
    fn each(&self) -> u64 {
        let stack = self.store.plan().stack(0);
        stack.map_or(0, |s| s.volume_bytes())
    }

    /// Main memory that the phases take when all that fit are there.
    pub fn bytes(&self) -> u64 {
        let twice = self.store.capacity() < self.len();
        self.each() * (self.store.capacity() as u64 + u64::from(twice))
    }

    pub fn shown(&self) -> usize {
        self.shown
    }

    pub fn go(&mut self, phase: usize) {
        self.store.set_current(phase);
    }

    pub fn label(&self, phase: usize) -> String {
        let value = self.store.plan().dimension().label(phase);
        format!("Phase {} of {}: {value}", phase + 1, self.len())
    }

    /// Why the phase that is wanted cannot be shown.
    pub fn error(&self) -> Option<String> {
        let phase = self.store.current();
        let sent = || Some(self.gpu.get(&phase)?.1.error()?.to_string());
        match self.store.get(phase) {
            PhaseStatus::Failed(e) => Some(e.to_string()),
            _ => sent(),
        }
    }

    /// 0 to 1, of the phase that is wanted.
    pub fn progress(&self) -> f32 {
        let phase = self.store.current();
        match self.store.get(phase) {
            PhaseStatus::Loading(p) => p.done as f32 / p.total.max(1) as f32,
            PhaseStatus::Ready(_) => 1.0,
            _ => 0.0,
        }
    }

    /// The wanted phase is the one of the scene, or cannot be.
    pub fn is_settled(&self) -> bool {
        self.playing || self.shown == self.store.current() || self.error().is_some()
    }

    /// Those that are to be on the graphics device beside the shown one, the next first.
    fn in_advance(&self) -> Vec<usize> {
        if self.full {
            return Vec::new();
        }
        let most = (IN_ADVANCE / self.each().max(1)).max(1) as usize;
        let (n, at) = (self.len(), self.store.current());
        let next = (0..n).map(|i| (at + i) % n).filter(|p| *p != self.shown);
        next.take(most).collect()
    }

    /// Sends what comes next, one after the other, and forgets what is far away.
    fn look_after(&mut self, gfx: Option<&Arc<Gfx>>, detail: Detail) {
        self.store.poll();
        let refused = |on: &OnGpu| matches!(on.error(), Some(RenderError::OverBudget { .. }));
        self.full |= self.gpu.values().any(|g| refused(&g.1));
        let wanted = self.in_advance();
        let store = &self.store;
        let has = |phase, volume: &Arc<SeriesVolume>| matches!(store.get(phase), PhaseStatus::Ready(now) if Arc::ptr_eq(&now, volume));
        self.gpu
            .retain(|p, (volume, on)| on.detail == detail && wanted.contains(p) && has(*p, volume));
        let Some(gfx) = gfx else {
            return;
        };
        if self.gpu.values().any(|g| g.1.is_on_its_way()) {
            return;
        }
        for phase in wanted {
            if !self.gpu.contains_key(&phase)
                && let PhaseStatus::Ready(volume) = self.store.get(phase)
            {
                let on = OnGpu::start(gfx, &volume, detail, None);
                self.gpu.insert(phase, (volume, on));
                return;
            }
        }
    }

    /// The wanted phase, as soon as it can be shown.
    fn ready(&mut self, needs_gpu: bool) -> Option<(Arc<SeriesVolume>, Option<OnGpu>)> {
        let phase = self.store.current();
        let PhaseStatus::Ready(volume) = self.store.get(phase) else {
            return None;
        };
        if !needs_gpu || self.full {
            return Some((volume, None));
        }
        self.gpu.get(&phase)?.1.sent()?;
        let (volume, on) = self.gpu.remove(&phase)?;
        Some((volume, Some(on)))
    }
}

impl Scene {
    /// Before each frame. Shows the phase that is wanted when it is there.
    pub(super) fn phases_logic(&mut self, gfx: Option<&Arc<Gfx>>) {
        let Some(mut phases) = self.phases.take() else {
            return;
        };
        phases.look_after(gfx, self.sent_as());
        // A thread that changes the cuts has the volume of now.
        if phases.shown != phases.store.current()
            && !self.cuts.is_busy()
            && let Some((volume, on_gpu)) = phases.ready(gfx.is_some())
        {
            let before = std::mem::replace(&mut self.volume, volume);
            let on_before = std::mem::replace(&mut self.on_gpu, on_gpu);
            if let Some(on) = on_before.filter(|on| on.sent().is_some() && !phases.full) {
                phases.gpu.insert(phases.shown, (before, on));
            }
            phases.shown = phases.store.current();
            phases.since = Instant::now();
            self.measures.phase = Some(phases.shown as u32);
            self.forget_click();
        }
        if let Some(on) = &self.on_gpu {
            phases.numbers.insert(on.number, phases.shown);
        }
        // Of the pictures on the screen too.
        let pictures = [self.picture.shown(), self.right.picture.shown()];
        let seen: Vec<u64> = pictures.iter().flatten().map(|s| s.wanted.number).collect();
        let now = self.on_gpu.as_ref().map(|on| on.number);
        phases.numbers.retain(|number, _| {
            Some(*number) == now
                || seen.contains(number)
                || phases.gpu.values().any(|g| g.1.number == *number)
        });
        self.phases = Some(phases);
    }

    /// Goes on to the next phase when it is time. Before the picture is drawn.
    pub(super) fn play_on(&mut self, ctx: &egui::Context) {
        let seen = self.seen_phase();
        let has_gpu = self.on_gpu.is_some();
        let Some(phases) = self.phases.as_mut().filter(|p| p.playing) else {
            return;
        };
        if phases.error().is_some() {
            phases.playing = false;
            return;
        }
        // Whoever wakes the window when a phase or a picture is there does it anyway.
        if phases.shown != phases.store.current() || has_gpu && seen != Some(phases.shown) {
            return;
        }
        let each = Duration::from_secs_f64(1.0 / phases.per_second.clamp(0.5, 30.0));
        let left = each.saturating_sub(phases.since.elapsed());
        if left.is_zero() {
            phases.go((phases.shown + 1) % phases.len());
            ctx.request_repaint();
        } else {
            ctx.request_repaint_after(left);
        }
    }

    /// The phase that the picture on the screen was made of.
    pub fn seen_phase(&self) -> Option<usize> {
        let phases = self.phases.as_ref()?;
        match self.picture.shown() {
            Some(shown) => phases.numbers.get(&shown.wanted.number).copied(),
            None => Some(phases.shown),
        }
    }

    /// `Phase 3 of 10: 25 %`, of the picture on the screen.
    pub fn phase_text(&self) -> Option<String> {
        Some(self.phases.as_ref()?.label(self.seen_phase()?))
    }

    pub fn play_phases(&mut self, on: bool) {
        if let Some(phases) = &mut self.phases {
            phases.playing = on;
            phases.since = Instant::now();
            if !on {
                phases.go(phases.shown);
            }
        }
    }

    /// What a click has found is of the phase before.
    fn forget_click(&mut self) {
        if matches!(self.marked, Some(Marked::Point(..))) {
            self.marked = None;
        }
        self.stop_picking();
    }
}

impl Window {
    /// The series in time that it is, or is about to be.
    pub fn phases(&self) -> Option<&Phases> {
        match &self.stage {
            Stage::Phases(phases) => Some(phases),
            Stage::Ready(scene) => scene.phases.as_ref(),
            _ => None,
        }
    }

    /// Shows all phases, one after the other. Nothing else about the view changes.
    pub fn all_phases(&mut self, env: &Env) {
        let first = match &self.stage {
            Stage::Parts(Parts::Time(plan)) => {
                let plan = Arc::clone(plan);
                self.begin_phases(plan, 0, env);
                return;
            }
            Stage::Ready(scene) if scene.phases.is_none() => scene.measures.phase,
            _ => return,
        };
        self.keep_view();
        self.in_time = Some(first.unwrap_or(0) as usize);
        self.reload(env);
    }

    /// With `first`. When too few fit, the user picks one phase, and reads why.
    pub(super) fn begin_phases(&mut self, plan: Arc<TimePlan>, first: usize, env: &Env) {
        self.in_time = Some(first);
        self.stage = match Phases::new(Arc::clone(&plan), first, env.room, env.wake()) {
            Ok(phases) => Stage::Phases(Box::new(phases)),
            Err(why) => {
                self.in_time = None;
                self.no_phases = Some(why);
                Stage::Parts(Parts::Time(plan))
            }
        };
    }

    /// Until the first phase is there.
    pub(super) fn phases_logic(&mut self) {
        let Stage::Phases(phases) = &mut self.stage else {
            return;
        };
        phases.store.poll();
        let at = phases.store.current();
        let volume = match phases.store.get(at) {
            PhaseStatus::Ready(volume) => volume,
            PhaseStatus::Failed(e) => {
                self.stage = Stage::Failed(format!("Phase {}: {e}", at + 1), true);
                return;
            }
            _ => return,
        };
        let Stage::Phases(phases) = std::mem::replace(&mut self.stage, Stage::Finding) else {
            return;
        };
        self.phase = Some(at as u32);
        self.stage = self.ready(volume, None);
        if let Stage::Ready(scene) = &mut self.stage {
            scene.phases = Some(*phases);
        }
    }
}

/// The panel at the side, with the words of MPR.
pub fn panel(ui: &mut Ui, scene: &mut Scene, f: &mut Frame) {
    super::ui::heading(ui, "4D Player");
    let seen = scene.phase_text();
    let there = scene.seen_phase();
    let Some(phases) = &mut scene.phases else {
        return;
    };
    let wanted = phases.store.current();
    let mut play = None;
    ui.spacing_mut().slider_width = 84.0;
    ui.horizontal(|ui| {
        ui.label("Rate:");
        let slider = Slider::new(&mut phases.per_second, 0.5..=30.0)
            .fixed_decimals(1)
            .suffix(" im/s");
        ui.add(slider)
            .on_hover_text("Phases per second, if the pictures are done in time");
    });
    ui.horizontal(|ui| {
        ui.label("Pos:");
        let mut phase = wanted + 1;
        let slider = Slider::new(&mut phase, 1..=phases.len()).show_value(false);
        if ui.add(slider).on_hover_text("Phase").changed() {
            phases.playing = false;
            phases.go(phase - 1);
        }
        let (text, hint) = match phases.playing {
            true => ("Stop", "Stop (space)"),
            false => ("Play", "Play (space)"),
        };
        let button = ui.add(Button::new(text).min_size(vec2(44.0, 0.0)));
        if button.on_hover_text(hint).clicked() {
            play = Some(!phases.playing);
        }
    });
    let what = phases.store.plan().dimension().attribute;
    let seen = seen.unwrap_or_default();
    ui.label(seen)
        .on_hover_text(format!("In the order of {what}"));
    if let Some(error) = phases.error() {
        let text = format!("{} cannot be shown: {error}", phases.label(wanted));
        ui.add(egui::Label::new(RichText::new(text).color(theme::ERROR)).wrap());
    } else if there != Some(wanted) && !phases.playing {
        super::ui::small(ui, &format!("On its way: {}", phases.label(wanted)));
        theme::progress(ui, 160.0, Some(phases.progress()));
    }
    let (n, fit) = (phases.len(), phases.store.capacity());
    let text = match fit < n {
        true => format!(
            "{fit} of {n} phases fit in memory. The others are read again each time they are \
             shown, so playing can be slower than the rate."
        ),
        false => format!("All {n} phases fit in memory."),
    };
    super::ui::small(ui, &text);
    if fit < n {
        super::ui::memory(ui, f);
        super::ui::small(ui, "More memory helps when the series is opened again.");
    }
    if let Some(on) = play {
        scene.play_phases(on);
    }
    super::ui::heading(ui, "Movie of the phases");
    export(ui, scene, f);
}

/// All phases once, as a film and as a series. Also in the menu of Movie Export.
pub fn export(ui: &mut Ui, scene: &mut Scene, f: &Frame) {
    use super::turning::{Goal, Route};
    let Some(count) = scene.phases.as_ref().map(Phases::len) else {
        return;
    };
    let name = Checkbox::new(&mut scene.saving.with_name, "With names on them");
    ui.add_enabled(!f.hide_identity, name)
        .on_hover_text("Those of the patient and of the series");
    let playing = scene.phases.as_ref().is_some_and(|p| p.playing);
    let ready = !playing && scene.is_full() && !scene.turning.is_busy();
    let why = match playing {
        true => "Stop the phases first",
        false => "As soon as the full picture is there",
    };
    let mut result = Ok(());
    toolbar::across(ui, |ui| {
        let save = ui.add_enabled(ready, Button::new("Save phases as movie…"));
        let save = save.on_hover_text("Each phase once, at the rate of the player");
        if save.on_disabled_hover_text(why).clicked() {
            result = scene.ask_for_film(Route::Phases, &f.env.services);
        }
    });
    let study = Button::new("Add phases to the study");
    let study = ui.add_enabled(ready && scene.ids.is_some(), study);
    let study = study.on_disabled_hover_text(why);
    let [w, h] = scene.seen_size().map(u64::from);
    let mb = (w * h * 3 * count as u64).div_ceil(1 << 20);
    let hint = format!("A new series of {count} images, about {mb} MB");
    if study.on_hover_text(hint).clicked()
        && let Some((study, series)) = scene.ids
    {
        // The name for the pictures comes later, as for a file.
        let goal = Goal::Study(study, series);
        scene.turning.give((goal, Route::Phases));
    }
    if let Err(e) = result {
        scene.turning.said = Some(Err(e));
    }
}
