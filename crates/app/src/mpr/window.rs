//! One MPR window: its series on the way from the library to the screen, and the series that
//! is laid over it.

use super::Loaded;
use super::gpu::{Detail, Gfx};
use super::load::{Answer, Found, Loading, Opened, Study, find, load};
use super::look::{Look, SavedLook, is_pet_over_ct};
use super::measure::Store;
use super::scene::{Layer, Over, PhaseState, SavedScene, Scene, Time};
use super::turns::Planes;
use crate::browser::date;
use crate::feature::Planes as FirstPlanes;
use crate::roi::AsOf;
use crate::tasks::{Post, Services};
use crate::viewer::fusion::{PATIENTS, other_patient};
use crate::viewer::pet::PetDefaults;
use eframe::egui::ViewportId;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use viewer_engine::Refusal;
use viewer_engine::person_name;
use viewer_library::{SeriesId, SeriesRow};
use viewer_mpr::{
    BuildError, BuildOptions, Frames, Fusion, Job, PhaseStore, PointPair, Selection, SeriesVolume,
    Split, Start, TimePlan,
};
use viewer_types::Vec3;
use viewer_types::VoiFunction;

/// The look that the series has in the window from which this one was opened.
fn begin_on_top(
    over: &mut Over,
    series: SeriesId,
    look: &mut Option<(SeriesId, (SavedLook, f32))>,
) {
    if let Some((_, (look, opacity))) = look.take_if(|l| l.0 == series) {
        over.layer.look.restore(&look);
        over.opacity = opacity.clamp(0.0, 1.0);
    }
}

/// What a window needs from outside in each frame.
pub struct Env<'a> {
    pub services: Services<'a>,
    pub gfx: Option<&'a Arc<Gfx>>,
    /// False only in tests without a GPU.
    pub needs_gpu: bool,
    /// Main memory left for this window, bytes.
    pub room: u64,
    pub start: Start,
    pub pet: &'a PetDefaults,
    pub post: &'a Post<Answer>,
}

impl Env<'_> {
    fn options(&self) -> BuildOptions {
        BuildOptions {
            max_bytes: self.room,
            ..Default::default()
        }
    }

    /// The main window draws all others.
    fn wake(&self) -> impl Fn() + Send + Sync + use<> + 'static {
        let ctx = self.services.tasks.bus.ctx().clone();
        move || ctx.request_repaint_of(ViewportId::ROOT)
    }
}

pub enum Stage {
    Finding,
    Loading(Loading),
    /// The user picks one.
    Stacks(Box<Split>, Arc<dyn Frames>),
    /// Why there is nothing to show, and whether another try can help.
    Failed(String, bool),
    Ready(Box<Scene>),
}

/// The series to be laid over the base.
pub enum Adding {
    Nothing,
    Finding(SeriesId, u64),
    Loading(SeriesId, Loading),
    /// It fits only when the user says so.
    Refused(Box<Layer>, Refusal),
    Failed(String),
}

pub struct Window {
    pub tab: u32,
    pub series: SeriesId,
    pub study: Option<Study>,
    pub stage: Stage,
    pub adding: Adding,
    /// To be laid over the base when that is there.
    next_over: Option<SeriesId>,
    /// The stack that was picked.
    stack: Option<usize>,
    saved: Option<SavedScene>,
    /// How it is to begin.
    begin: Option<FirstPlanes>,
    /// For the first series on top.
    look_on_top: Option<(SeriesId, (SavedLook, f32))>,
    /// A place in the series that waits for the volume.
    place: Option<(SeriesId, Vec3)>,
    measures: Option<Arc<Store>>,
    requests: u64,
    /// When its volume was asked for.
    as_of: AsOf,
    pub drawn: bool,
    /// In the frame before.
    pub was_drawn: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SavedWindow {
    pub tab: u32,
    series: i64,
    #[serde(default)]
    stack: Option<usize>,
    #[serde(default)]
    scene: Option<SavedScene>,
}

/// `PT 4  Whole body`
pub fn series_name(row: &SeriesRow) -> String {
    let number = row.series_number.map(|n| n.to_string());
    let parts = [
        row.modality.clone(),
        number.unwrap_or_default(),
        row.description.clone(),
        row.split_label.clone(),
    ];
    let parts: Vec<String> = parts.into_iter().filter(|p| !p.is_empty()).collect();
    parts.join(" ")
}

impl Window {
    pub fn open(tab: u32, series: SeriesId, over: Option<SeriesId>, env: &Env) -> Self {
        let mut window = Self {
            tab,
            series,
            study: None,
            stage: Stage::Finding,
            adding: Adding::Nothing,
            next_over: over,
            stack: None,
            saved: None,
            begin: None,
            look_on_top: None,
            place: None,
            measures: None,
            requests: 0,
            as_of: AsOf::now(env.services.library.root()),
            drawn: false,
            was_drawn: false,
        };
        window.reload(env);
        window
    }

    pub fn again(saved: SavedWindow, env: &Env) -> Self {
        let mut window = Self::open(saved.tab, SeriesId(saved.series), None, env);
        window.stack = saved.stack;
        window.next_over = saved
            .scene
            .as_ref()
            .and_then(|s| s.over.as_ref())
            .map(|o| SeriesId(o.series));
        window.saved = saved.scene;
        window
    }

    /// As another window wants it. For one that was just opened.
    pub fn begin_with(&mut self, planes: FirstPlanes) {
        self.place = planes.at.map(|at| (planes.series, at));
        let look = planes.look_on_top.clone();
        self.look_on_top = planes.over.zip(look);
        self.begin = Some(planes);
    }

    pub fn save(&self) -> SavedWindow {
        SavedWindow {
            tab: self.tab,
            series: self.series.0,
            stack: self.stack,
            scene: match &self.stage {
                Stage::Ready(scene) => Some(scene.save()),
                // Not there yet, but not forgotten either.
                _ => self.saved.clone(),
            },
        }
    }

    pub fn reload(&mut self, env: &Env) {
        self.requests += 1;
        self.stage = Stage::Finding;
        self.as_of = AsOf::now(env.services.library.root());
        find(
            env.services,
            self.series,
            self.tab,
            self.requests,
            env.post.clone(),
        );
    }

    /// Names the patient, so it is for the tab and not for the title of a window.
    pub fn title(&self) -> String {
        let Some(study) = &self.study else {
            return "MPR".into();
        };
        let name = person_name(&study.row.patient_name);
        let parts = ["MPR", name.trim(), &date(&study.row.study_date)].map(str::to_owned);
        let parts: Vec<String> = parts.into_iter().filter(|p| !p.is_empty()).collect();
        parts.join("  ")
    }

    pub fn scene(&self) -> Option<&Scene> {
        match &self.stage {
            Stage::Ready(scene) => Some(scene),
            _ => None,
        }
    }

    pub fn scene_mut(&mut self) -> Option<&mut Scene> {
        match &mut self.stage {
            Stage::Ready(scene) => Some(scene),
            _ => None,
        }
    }

    /// Moves the crosshair to a place in the patient coordinates of this series, as soon as it
    /// is there. Nothing happens when this window has another series.
    pub fn show_position(&mut self, series: SeriesId, at: Vec3) {
        if at.iter().all(|x| x.is_finite()) {
            self.place = Some((series, at));
            self.go_to_place();
        }
    }

    fn go_to_place(&mut self) {
        let Some((series, at)) = self.place else {
            return;
        };
        let over = match self.adding {
            Adding::Finding(s, _) | Adding::Loading(s, _) => Some(s),
            _ => self.next_over,
        };
        let done = match &mut self.stage {
            Stage::Ready(scene) => scene.show_position(series, at) || over != Some(series),
            Stage::Failed(..) => true,
            _ => series != self.series && over != Some(series),
        };
        if done {
            self.place = None;
        }
    }

    /// The base, when it is the whole series, and as the images are now.
    pub fn loaded(&self) -> Option<Loaded> {
        let scene = self.scene().filter(|_| self.as_of.is_current())?;
        if scene.time.is_some() || scene.note.is_some() {
            return None;
        }
        let on_gpu = scene.base.on_gpu.as_ref();
        let on_gpu = on_gpu.filter(|g| g.detail == Detail::Full);
        Some(Loaded {
            series: self.series,
            volume: Arc::clone(scene.base.volume.as_ref()?),
            on_gpu: on_gpu.and_then(|g| g.volume().cloned()),
        })
    }

    /// Main memory of its volumes, including one that waits for an answer of the user.
    pub fn bytes(&self) -> u64 {
        let refused = match &self.adding {
            Adding::Refused(layer, _) => layer.volume.as_ref(),
            _ => None,
        };
        let size = |v: &Arc<SeriesVolume>| size_of_val(&*v.volume().voxels) as u64;
        self.scene().map_or(0, Scene::bytes) + refused.map_or(0, size)
    }

    fn name_of(&self, series: SeriesId) -> String {
        let row = self.study.as_ref().and_then(|s| s.series(series));
        row.map(series_name).unwrap_or_else(|| "Series".into())
    }

    // The base

    pub fn found(&mut self, request: u64, found: Result<Box<Found>, String>, env: &Env) {
        if request == self.requests {
            match found {
                Ok(mut found) => {
                    self.study = found.study.take();
                    self.measures = found.measures.take();
                    let work = load(env.services, &mut found, env.options(), env.wake());
                    self.stage = Stage::Loading(work);
                }
                Err(e) => self.stage = Stage::Failed(e, true),
            }
            return;
        }
        if let Adding::Finding(series, wanted) = self.adding
            && wanted == request
        {
            let patient = |s: &Option<Study>| s.as_ref().map(|s| s.row.patient_in_files);
            self.adding = match found {
                Ok(found) if patient(&found.study) != patient(&self.study) => {
                    Adding::Failed(PATIENTS.into())
                }
                Ok(mut found) => {
                    // One phase cannot stand for all, and a film over a still base is not
                    // offered.
                    found.phases.clear();
                    let work = load(env.services, &mut found, env.options(), env.wake());
                    Adding::Loading(series, work)
                }
                Err(e) => Adding::Failed(e),
            };
        }
    }

    /// Opens one of several stacks of a series.
    pub fn pick(&mut self, stack: usize, env: &Env) {
        let Stage::Stacks(split, frames) = &self.stage else {
            return;
        };
        let Some(chosen) = split.stacks.get(stack) else {
            return;
        };
        let note = format!("Only {} of this series.", split.dimension.label(stack));
        let part = Selection::new(Arc::clone(frames), chosen.clone());
        let options = env.options();
        self.stack = Some(stack);
        self.stage = Stage::Loading(Job::spawn(
            move |cancel, progress| {
                let volume = viewer_mpr::build_volume(&part, &options, cancel, progress)?;
                Ok(Opened::Volume(Box::new(volume), Some(note)))
            },
            env.wake(),
        ));
    }

    pub fn logic(&mut self, env: &Env) {
        if let Stage::Loading(job) = &self.stage
            && let Some(result) = job.poll()
        {
            self.stage = match result {
                Ok(opened) => self.opened(opened, env),
                Err(e) => failed(&e),
            };
            if let (Stage::Stacks(..), Some(stack)) = (&self.stage, self.stack) {
                self.pick(stack, env);
            }
            if matches!(self.stage, Stage::Ready(_))
                && let Some(over) = self.next_over.take()
            {
                self.fuse(over, env);
            }
        }
        if let Adding::Loading(series, job) = &self.adding
            && let Some(result) = job.poll()
        {
            let series = *series;
            self.add(series, result, env);
        }
        let ctx = env.services.tasks.bus.ctx();
        self.go_to_place();
        if let Stage::Ready(scene) = &mut self.stage {
            scene.logic(env.gfx, env.needs_gpu, ctx);
        }
    }

    fn opened(&mut self, opened: Opened, env: &Env) -> Stage {
        let mut layer = Layer {
            series: self.series,
            name: self.name_of(self.series),
            look: Look::default(),
            volume: None,
            on_gpu: None,
        };
        let mut scene = match opened {
            Opened::Volume(volume, note) => {
                layer.look = Look::of(&volume);
                env.pet.begin(&mut layer.look, &volume, false);
                let planes = Planes::new(*volume.grid(), env.start);
                layer.volume = Some(Arc::from(volume));
                let mut scene = Scene::new(layer, None, planes, env.start);
                scene.note = note;
                scene
            }
            Opened::Time(plan) => match self.in_time(*plan, layer, env) {
                Ok(scene) => scene,
                Err(e) => return Stage::Failed(e, true),
            },
            Opened::Stacks(split, frames) => return Stage::Stacks(split, frames),
            Opened::Refused(reason) => return Stage::Failed(reason, false),
        };
        let study = self.study.as_ref().map(|s| s.row.id);
        scene.saving.study = study;
        scene.measures.store = study.zip(self.measures.clone());
        if let Some(begin) = self.begin.take() {
            scene.enlarged = begin.view;
            scene.active = begin.view.unwrap_or(scene.active);
            // The values of a series in time come later, with their own window.
            let still = scene.base.volume.is_some();
            let window = begin
                .window
                .filter(|w| still && w.function != VoiFunction::Lut);
            if let Some(w) = window {
                (scene.base.look.window, scene.base.look.voi) = (w.window, w.function);
            }
            if let Some(colours) = &begin.colours {
                scene.base.look.take_colours(colours);
            }
        }
        if let Some(saved) = &self.saved {
            scene.restore(saved);
            // The rest waits for the volume on top.
            if saved.over.is_none() {
                self.saved = None;
            }
        }
        Stage::Ready(Box::new(scene))
    }

    fn in_time(&self, plan: TimePlan, layer: Layer, env: &Env) -> Result<Scene, String> {
        let grid = *plan.stack(0).ok_or("There are no phases.")?.grid();
        let store = PhaseStore::new(Arc::new(plan), env.room, env.wake());
        let time = Time::new(store.map_err(|e| e.to_string())?);
        let planes = Planes::new(grid, env.start);
        Ok(Scene::new(layer, Some(time), planes, env.start))
    }

    /// Everything that can be shown is on screen. A tab behind another one shows nothing.
    pub fn settled(&self, needs_gpu: bool) -> bool {
        let base = match &self.stage {
            Stage::Finding | Stage::Loading(_) => false,
            Stage::Stacks(..) | Stage::Failed(..) => true,
            Stage::Ready(scene) => !(self.drawn || self.was_drawn) || scene.settled(needs_gpu),
        };
        base && !matches!(self.adding, Adding::Finding(..) | Adding::Loading(..))
    }

    pub fn error(&self) -> Option<String> {
        match &self.stage {
            Stage::Failed(e, _) => Some(e.clone()),
            Stage::Ready(scene) => scene.error(),
            _ => None,
        }
    }

    /// The program has to start again.
    pub fn lost_device(&self) -> bool {
        self.scene().is_some_and(Scene::lost_device)
    }

    // The series over it

    /// Series that may be laid over the base.
    pub fn candidates(&self) -> Vec<(SeriesId, String)> {
        let series = self.study.iter().flat_map(|s| &s.series);
        // The base is of the patient of the study.
        let several = series
            .filter(|s| s.frame_count > 1 && s.id != self.series && other_patient(s).is_none());
        several.map(|s| (s.id, series_name(s))).collect()
    }

    pub fn fuse(&mut self, series: SeriesId, env: &Env) {
        let Stage::Ready(scene) = &mut self.stage else {
            self.next_over = Some(series);
            return;
        };
        if scene.time.is_some() {
            let text = "Another series cannot be laid over a series in time.";
            self.adding = Adding::Failed(text.into());
            return;
        }
        scene.remove_over();
        self.requests += 1;
        // The base does not wait for an answer any more, so the newest number is free.
        let request = self.requests;
        self.requests += 1;
        self.adding = Adding::Finding(series, request);
        find(env.services, series, self.tab, request, env.post.clone());
    }

    fn add(&mut self, series: SeriesId, result: Result<Opened, BuildError>, env: &Env) {
        let volume = match result {
            Ok(Opened::Volume(volume, _)) => volume,
            Ok(Opened::Time(_)) => {
                let text = "A series in time cannot be laid over another one.";
                self.adding = Adding::Failed(text.into());
                return;
            }
            Ok(Opened::Stacks(split, _)) => {
                let text = format!(
                    "It holds several stacks, which differ in {}.",
                    split.dimension.attribute
                );
                self.adding = Adding::Failed(text);
                return;
            }
            Ok(Opened::Refused(e)) => {
                self.adding = Adding::Failed(e);
                return;
            }
            Err(e) => {
                self.adding = match e {
                    BuildError::Cancelled => Adding::Nothing,
                    e => Adding::Failed(e.to_string()),
                };
                return;
            }
        };
        let name = self.name_of(series);
        let base = match &self.stage {
            Stage::Ready(scene) => scene.base.volume.as_ref(),
            _ => None,
        };
        let modality = |v: &SeriesVolume| v.modality().unwrap_or_default().to_owned();
        let base = base.map(|v| modality(v)).unwrap_or_default();
        let mut layer = Layer {
            series,
            name,
            look: Look::on_top(&volume, is_pet_over_ct(&modality(&volume), &base)),
            volume: Some(Arc::from(volume)),
            on_gpu: None,
        };
        if let Some(volume) = &layer.volume {
            env.pet.begin(&mut layer.look, volume, true);
        }
        let Stage::Ready(scene) = &mut self.stage else {
            return;
        };
        let (Some(base), Some(volume)) = (&scene.base.volume, &layer.volume) else {
            return;
        };
        let saved = self.saved.take().and_then(|s| Some((s.show, s.over?)));
        let saved = saved.filter(|(_, o)| o.series == series.0);
        let fusion = match Fusion::new(Arc::clone(base), Arc::clone(volume)) {
            Ok(fusion) => fusion,
            // Chosen before the program started again.
            Err(_) if saved.as_ref().is_some_and(|s| s.1.by_choice) => {
                Fusion::by_user_choice(Arc::clone(base), Arc::clone(volume))
            }
            Err(refusal) => {
                self.adding = Adding::Refused(Box::new(layer), refusal);
                return;
            }
        };
        if let Some((_, saved)) = &saved {
            layer.look.restore(&saved.look);
        }
        let mut over = Over::new(layer, fusion);
        begin_on_top(&mut over, series, &mut self.look_on_top);
        if let Some((show, saved)) = saved {
            over.opacity = saved.opacity.clamp(0.0, 1.0);
            let pairs = saved.pairs.into_iter();
            over.pairs = pairs
                .map(|(base, overlay)| PointPair { base, overlay })
                .collect();
            if saved.aligned {
                over.align();
            }
            scene.show = show;
        }
        scene.over = Some(over);
        self.adding = Adding::Nothing;
    }

    /// The user has read why the series do not fit, and wants them all the same.
    pub fn fuse_anyway(&mut self) {
        let Adding::Refused(layer, _) = std::mem::replace(&mut self.adding, Adding::Nothing) else {
            return;
        };
        if let Stage::Ready(scene) = &mut self.stage
            && let (Some(base), Some(volume)) = (&scene.base.volume, &layer.volume)
        {
            let fusion = Fusion::by_user_choice(Arc::clone(base), Arc::clone(volume));
            let mut over = Over::new(*layer, fusion);
            let series = over.layer.series;
            begin_on_top(&mut over, series, &mut self.look_on_top);
            scene.over = Some(over);
        }
    }

    pub fn stop_adding(&mut self) {
        self.adding = Adding::Nothing;
    }
}

fn failed(error: &BuildError) -> Stage {
    let more = match error {
        BuildError::TooLarge { .. } => {
            " Close other MPR windows, or allow more memory for volumes below."
        }
        BuildError::OutOfMemory { .. } => " Close other programs or MPR windows.",
        _ => "",
    };
    let again = matches!(
        error,
        BuildError::Cancelled
            | BuildError::TooLarge { .. }
            | BuildError::OutOfMemory { .. }
            | BuildError::Frame { .. }
            | BuildError::NoThread
    );
    Stage::Failed(format!("{error}{more}"), again)
}

/// What the wanted phase is doing, when it is not on screen.
pub fn waiting_phase(scene: &Scene, needs_gpu: bool) -> Option<(String, PhaseState)> {
    let time = scene.time.as_ref()?;
    let state = time.state(needs_gpu);
    (state != PhaseState::Shown).then(|| (time.label(time.store.current()), state))
}
