//! One 3D window: its series on the way from the library to the screen.

use super::cuts::Cuts;
use super::fusion::{Adding, SavedOver};
use super::gpu::{Detail, Gfx};
use super::kept::Place;
use super::phases::Phases;
use super::scene::{Mode, SavedScene, Scene};
use crate::browser::date;
use crate::feature::{Command, Kind, Request};
use crate::mpr::Loaded;
use crate::mpr::Mpr;
use crate::mpr::load::{Answer, Found, Loading, Opened, Study, find, load, phases_with};
use crate::mpr::measure::Store;
use crate::roi::AsOf;
use crate::tasks::{Post, Services};
use eframe::egui::ViewportId;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use viewer_engine::person_name;
use viewer_library::{SeriesId, SeriesRow, StudyId};
use viewer_mpr::{BuildError, BuildOptions, Frames, Job, Selection, SeriesVolume, Split, TimePlan};
use viewer_render::GpuVolume;

/// What a window needs from outside in each frame.
pub struct Env<'a> {
    pub services: Services<'a>,
    pub gfx: Option<&'a Arc<Gfx>>,
    /// False only in tests without a GPU.
    pub needs_gpu: bool,
    /// Main memory left for this window, bytes.
    pub room: u64,
    pub post: &'a Post<Answer>,
    /// Volumes that other windows have loaded.
    pub known: &'a [Loaded],
}

impl Env<'_> {
    pub fn options(&self) -> BuildOptions {
        BuildOptions {
            max_bytes: self.room,
            ..Default::default()
        }
    }

    /// The main window draws all others.
    pub fn wake(&self) -> impl Fn() + Send + Sync + use<> + 'static {
        let ctx = self.services.tasks.bus.ctx().clone();
        move || ctx.request_repaint_of(ViewportId::ROOT)
    }
}

/// A series that is more than one volume. The user picks a part of it.
pub enum Parts {
    /// They differ in something that is not time, such as echoes.
    Stacks(Box<Split>, Arc<dyn Frames>),
    Time(Arc<TimePlan>),
}

impl Parts {
    /// What the parts differ in.
    pub fn attribute(&self) -> &str {
        match self {
            Self::Stacks(split, _) => split.dimension.attribute,
            Self::Time(plan) => plan.dimension().attribute,
        }
    }

    pub fn count(&self) -> usize {
        match self {
            Self::Stacks(split, _) => split.stacks.len(),
            Self::Time(plan) => plan.len(),
        }
    }

    pub fn label(&self, part: usize) -> String {
        match self {
            Self::Stacks(split, _) => split.dimension.label(part),
            Self::Time(plan) => plan.dimension().label(part),
        }
    }
}

pub enum Stage {
    Finding,
    Loading(Loading),
    Parts(Parts),
    /// All of them, one after the other. The first one is on its way.
    Phases(Box<Phases>),
    /// Why there is nothing to show, and whether another try can help.
    Failed(String, bool),
    Ready(Box<Scene>),
}

pub struct Window {
    pub tab: u32,
    pub series: SeriesId,
    pub study: Option<Study>,
    pub stage: Stage,
    /// Another series on top, on its way.
    pub adding: Adding,
    /// To be there again when the volume is.
    pub(super) saved_over: Option<SavedOver>,
    /// The one that was picked.
    part: Option<usize>,
    /// All phases are to be shown, beginning with this one.
    pub(super) in_time: Option<usize>,
    /// Why they cannot be.
    pub no_phases: Option<String>,
    saved: Option<SavedScene>,
    /// Without anything saved.
    pub first: First,
    /// The images it was opened from, whose window and colours it takes.
    pub begin: Option<crate::feature::Planes>,
    /// The name of the ROIs that it was opened for.
    pub body: Option<String>,
    /// When the volume shows only a part of the series.
    note: Option<String>,
    /// Which one of a series in time that is, from 0.
    pub(super) phase: Option<u32>,
    /// The measurements of the study, and whether they are those of all windows already.
    measures: Option<(StudyId, Arc<Store>, bool)>,
    pub(super) requests: u64,
    /// When its volume was asked for.
    as_of: AsOf,
    /// What is hidden, for a new start of the program. It goes with the window.
    pub cuts_file: PathBuf,
    /// The folder of the library.
    library: PathBuf,
    wake: Arc<dyn Fn() + Send + Sync>,
    /// There is no graphics card.
    on_processor: bool,
    pub drawn: bool,
    /// In the frame before.
    pub was_drawn: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SavedWindow {
    pub tab: u32,
    series: i64,
    #[serde(default)]
    part: Option<usize>,
    /// Of a series whose phases follow each other.
    #[serde(default)]
    phase: Option<usize>,
    #[serde(default)]
    scene: Option<SavedScene>,
    #[serde(default)]
    inside: bool,
}

/// What a window begins with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum First {
    Mode(Mode),
    /// 3D Endoscopy.
    Inside,
}

/// `CT 4`
pub fn short_name(row: &SeriesRow) -> String {
    let number = row.series_number.map(|n| format!(" {n}"));
    match &*row.modality {
        "" => format!("Series{}", number.unwrap_or_default()),
        modality => format!("{modality}{}", number.unwrap_or_default()),
    }
}

/// `CT 4 Bone`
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

const CUTS: [&str; 2] = ["3d-cuts-", ".bin"];

fn cuts_file(library: &Path, tab: u32) -> PathBuf {
    library.join(format!("{}{tab}{}", CUTS[0], CUTS[1]))
}

/// Takes away what windows of earlier runs of the program have left. For the first window.
pub fn forget_old_cuts(library: &Path) {
    let files = std::fs::read_dir(library).into_iter().flatten().flatten();
    for file in files {
        let name = file.file_name();
        let ours = |n: &str| n.starts_with(CUTS[0]) && n.ends_with(CUTS[1]);
        if name.to_str().is_some_and(ours) {
            let _ = std::fs::remove_file(file.path());
        }
    }
}

impl Window {
    pub fn open(tab: u32, series: SeriesId, env: &Env) -> Self {
        let mut window = Self {
            tab,
            series,
            study: None,
            stage: Stage::Finding,
            adding: Adding::Nothing,
            saved_over: None,
            part: None,
            in_time: None,
            no_phases: None,
            saved: None,
            first: First::Mode(Mode::default()),
            begin: None,
            body: None,
            note: None,
            phase: None,
            measures: None,
            requests: 0,
            as_of: AsOf::now(env.services.library.root()),
            cuts_file: cuts_file(env.services.library.root(), tab),
            library: env.services.library.root().to_path_buf(),
            wake: Arc::new(env.wake()),
            on_processor: crate::look::is_software(env.services.tasks.bus.ctx()),
            drawn: false,
            was_drawn: false,
        };
        window.reload(env);
        window
    }

    pub fn again(saved: SavedWindow, env: &Env) -> Self {
        let mut window = Self::open(saved.tab, SeriesId(saved.series), env);
        (window.part, window.in_time) = (saved.part, saved.phase);
        window.saved_over = saved.scene.as_ref().and_then(|s| s.over.clone());
        window.saved = saved.scene;
        if saved.inside {
            window.first = First::Inside;
        }
        window
    }

    pub fn save(&self) -> SavedWindow {
        SavedWindow {
            tab: self.tab,
            series: self.series.0,
            part: self.part,
            phase: self.phases().map_or(self.in_time, |p| Some(p.shown())),
            inside: self.first == First::Inside,
            scene: match &self.stage {
                Stage::Ready(scene) => {
                    let mut saved = scene.save();
                    saved.over = saved.over.or_else(|| self.saved_over.clone());
                    Some(saved)
                }
                // Not there yet, but not forgotten either.
                _ => self.saved.clone(),
            },
        }
    }

    pub fn reload(&mut self, env: &Env) {
        self.requests += 1;
        self.stage = Stage::Finding;
        self.as_of = AsOf::now(env.services.library.root());
        (self.note, self.phase, self.measures) = (None, None, None);
        find(
            env.services,
            self.series,
            self.tab,
            self.requests,
            env.post.clone(),
        );
    }

    fn kind(&self) -> &'static str {
        match self.first {
            First::Inside => "Endoscopy",
            First::Mode(_) => "3D",
        }
    }

    /// Names the patient, so it is for the tab and not for the title of a window.
    pub fn title(&self) -> String {
        let Some(study) = &self.study else {
            return self.kind().into();
        };
        let name = person_name(&study.row.patient_name);
        let parts = [self.kind(), name.trim(), &date(&study.row.study_date)].map(str::to_owned);
        let parts: Vec<String> = parts.into_iter().filter(|p| !p.is_empty()).collect();
        parts.join("  ")
    }

    /// It shows the whole series as one volume.
    pub fn note_is_none(&self) -> bool {
        self.note.is_none() && self.phases().is_none()
    }

    /// For another start of the same window.
    pub(super) fn keep_view(&mut self) {
        if let Stage::Ready(scene) = &self.stage {
            self.saved = Some(scene.save());
        }
    }

    /// The series has several phases, whether they are all here or not.
    pub fn is_in_time(&self) -> bool {
        self.phase.is_some()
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

    /// For other windows, when it is the whole series, and as the images are now.
    pub fn loaded(&self) -> Option<Loaded> {
        let scene = self.scene().filter(|_| self.note_is_none())?;
        if !self.as_of.is_current() {
            return None;
        }
        let on_gpu = scene.on_gpu.as_ref();
        let on_gpu = on_gpu.filter(|g| g.detail == Detail::Full);
        Some(Loaded {
            series: self.series,
            volume: Arc::clone(&scene.volume),
            on_gpu: on_gpu.and_then(|g| Some(g.sent()?.volume.clone())),
        })
    }

    pub fn found(&mut self, request: u64, found: Result<Box<Found>, String>, env: &Env) {
        let mut found = Some(found);
        if self.found_on_top(request, &mut found, env) || request != self.requests {
            return;
        }
        let Some(found) = found else {
            return;
        };
        let mut found = match found {
            Ok(found) => found,
            Err(e) => {
                self.stage = Stage::Failed(e, true);
                return;
            }
        };
        self.study = found.study.take();
        if let (Some(study), Some(store)) = (&self.study, found.measures.take()) {
            self.measures = Some((study.row.id, store, false));
        }
        // The library shows each phase as a series, and this one was chosen.
        if !found.phases.is_empty() && self.in_time.is_none() {
            found.phases.clear();
            let phases = self
                .study
                .as_ref()
                .map(|s| phases_with(&s.series, self.series));
            let at = phases.and_then(|p| p.iter().position(|id| *id == self.series));
            self.phase = at.map(|at| at as u32);
            let row = self.study.as_ref().and_then(|s| s.series(self.series));
            let label = row.map(|r| r.split_label.clone()).unwrap_or_default();
            self.note = Some(only(&label));
        }
        let known = env.known.iter().find(|k| k.series == self.series);
        if let (Some(known), None) = (known, &self.note) {
            let known = known.clone();
            self.stage = self.ready(known.volume, known.on_gpu);
            return;
        }
        let work = load(env.services, &mut found, env.options(), env.wake());
        self.stage = Stage::Loading(work);
    }

    /// All windows of a study have the same measurements, also those of MPR.
    pub fn share_measures(&mut self, mpr: &mut Mpr) {
        if let Some((study, store, shared @ false)) = &mut self.measures {
            *store = mpr.shared(*study, store);
            *shared = true;
            let kept = Some((*study, Arc::clone(store)));
            if let Stage::Ready(scene) = &mut self.stage {
                scene.measures.store = kept;
            }
        }
    }

    /// Before the window can be closed, so that nothing gets lost.
    pub fn write_measures(&mut self, services: Services) {
        let Stage::Ready(scene) = &mut self.stage else {
            return;
        };
        let changes = std::mem::take(&mut scene.measures.changes);
        if let Some((study, store)) = &scene.measures.store {
            for change in changes {
                store.write(*study, change, services);
            }
        }
    }

    /// Opens a part of a series that has several.
    pub fn pick(&mut self, part: usize, env: &Env) {
        let Stage::Parts(parts) = &self.stage else {
            return;
        };
        if part >= parts.count() {
            return;
        }
        let note = only(&parts.label(part));
        let job = match parts {
            Parts::Stacks(split, frames) => {
                let chosen = split.stacks[part].clone();
                let chosen = Selection::new(Arc::clone(frames), chosen);
                let options = env.options();
                Job::spawn(
                    move |cancel, progress| {
                        let volume = viewer_mpr::build_volume(&chosen, &options, cancel, progress)?;
                        Ok(Opened::Volume(Box::new(volume), None))
                    },
                    env.wake(),
                )
            }
            Parts::Time(plan) => {
                let plan = Arc::clone(plan);
                Job::spawn(
                    move |cancel, progress| {
                        let volume = plan.load(part, cancel, progress)?;
                        Ok(Opened::Volume(Box::new(volume), None))
                    },
                    env.wake(),
                )
            }
        };
        self.phase = matches!(parts, Parts::Time(_)).then_some(part as u32);
        self.note = Some(note);
        (self.part, self.in_time) = (Some(part), None);
        self.stage = Stage::Loading(job);
    }

    pub fn logic(&mut self, env: &Env) {
        self.phases_logic();
        if let Stage::Loading(job) = &self.stage
            && let Some(result) = job.poll()
        {
            self.stage = match result {
                Ok(Opened::Volume(volume, note)) => {
                    self.note = self.note.take().or(note);
                    self.ready(Arc::from(volume), None)
                }
                Ok(Opened::Time(plan)) => Stage::Parts(Parts::Time(Arc::from(plan))),
                Ok(Opened::Stacks(split, frames)) => Stage::Parts(Parts::Stacks(split, frames)),
                Ok(Opened::Refused(reason)) => Stage::Failed(reason, false),
                Err(e) => failed(&e),
            };
            if let (Stage::Parts(Parts::Time(plan)), Some(first)) = (&self.stage, self.in_time) {
                self.begin_phases(Arc::clone(plan), first, env);
            } else if let (Stage::Parts(_), Some(part)) = (&self.stage, self.part) {
                self.pick(part, env);
            }
        }
        if let (Stage::Ready(scene), Adding::Nothing) = (&self.stage, &self.adding)
            && scene.over.is_none()
            && scene.phases.is_none()
            && let Some(over) = &self.saved_over
        {
            self.fuse(over.series(), env);
        }
        self.adding_logic(env);
        if let Stage::Ready(scene) = &mut self.stage {
            scene.logic(env.gfx);
            scene.bodies_logic(env.gfx, env.services.library);
            if let Some(position) = scene.picked() {
                let show = Command::ShowPosition(self.series, position);
                env.services.ask(Request::To(Kind::Mpr, show));
                env.services.ask(Request::ShowPoint(self.series, position));
            }
        }
    }

    pub(super) fn ready(&mut self, volume: Arc<SeriesVolume>, on_gpu: Option<GpuVolume>) -> Stage {
        let row = self.study.as_ref().and_then(|s| s.series(self.series));
        let name = row.map(series_name).unwrap_or_else(|| "Series".into());
        let mut scene = match Scene::new(name, volume, on_gpu) {
            Ok(scene) => scene,
            Err(e) => return Stage::Failed(e.to_string(), false),
        };
        if self.on_processor {
            scene.begin_cheaply();
        }
        scene.short = row.map(short_name).unwrap_or_else(|| "Series".into());
        scene.note = self.note.clone();
        scene.ids = self.study.as_ref().map(|s| (s.row.id, self.series));
        scene.measures.phase = self.phase;
        let shared = self.measures.as_ref().filter(|m| m.2);
        scene.measures.store = shared.map(|m| (m.0, Arc::clone(&m.1)));
        scene.wake = Arc::clone(&self.wake);
        scene.cuts = Cuts::new(Some(self.cuts_file.clone()));
        let named = self.body.is_some();
        if let Some(name) = self.body.take() {
            scene.show_bodies(Some(name));
        }
        match self.first {
            First::Mode(mode) => scene.mode = mode,
            First::Inside => scene.go_inside(viewer_flight::Fill::Air),
        }
        if let Some(begin) = self.begin.take() {
            scene.begin_with(&begin);
        }
        scene.is_fresh();
        let place = self.kept_place();
        let kept = place.and_then(|p| p.read(scene.kept_as(), scene.volume.grid()));
        if let Some(saved) = self.saved.take() {
            scene.restore(&saved);
        } else if let Some((kept, cuts)) = kept.filter(|_| !named) {
            scene.go_on(&kept, cuts);
        }
        Stage::Ready(Box::new(scene))
    }

    fn kept_place(&self) -> Option<Place> {
        let row = self.study.as_ref()?.series(self.series)?;
        Place::of(&self.library, row)
    }

    /// When it is closed: how it is, for the next time.
    pub fn keep(&self) {
        // While cuts are on their way, the file does not belong to what is shown.
        let scene = self.scene().filter(|s| !s.cuts.is_busy());
        if let Some((scene, place)) = scene.zip(self.kept_place()) {
            place.write(scene, &self.cuts_file);
        }
    }

    /// Everything that can be shown is on screen. A tab behind another one shows nothing.
    pub fn settled(&self, needs_gpu: bool) -> bool {
        if matches!(self.adding, Adding::Finding(..) | Adding::Loading(..)) {
            return false;
        }
        match &self.stage {
            Stage::Finding | Stage::Loading(_) | Stage::Phases(_) => false,
            Stage::Parts(_) | Stage::Failed(..) => true,
            Stage::Ready(scene) => !(self.drawn || self.was_drawn) || scene.settled(needs_gpu),
        }
    }

    /// Like `settled`, but a draft is enough.
    pub fn answered(&self, needs_gpu: bool) -> bool {
        match &self.stage {
            Stage::Ready(scene) if self.drawn || self.was_drawn => scene.answered(needs_gpu),
            _ => self.settled(needs_gpu),
        }
    }

    /// For the output of `--flow`.
    pub fn state(&self) -> String {
        let stage = match &self.stage {
            Stage::Finding => "finding".into(),
            Stage::Loading(_) => "loading".into(),
            Stage::Parts(_) => "asking for a part".into(),
            Stage::Phases(_) => "loading the first phase".into(),
            Stage::Failed(..) => "failed".into(),
            Stage::Ready(scene) => scene.state(),
        };
        let drawn = self.drawn || self.was_drawn;
        let adding = match &self.adding {
            Adding::Nothing => "",
            Adding::Finding(..) | Adding::Loading(..) => "loading another series, ",
            _ => "another series is not on top, ",
        };
        format!("3D {}: drawn {drawn}, {adding}{stage}", self.tab)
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
}

fn only(label: &str) -> String {
    format!("Only {label} of this series.")
}

/// What can help.
pub fn more_room(error: &BuildError) -> &'static str {
    match error {
        BuildError::TooLarge { .. } => {
            " Close other 3D or MPR windows, or allow more memory for volumes below."
        }
        BuildError::OutOfMemory { .. } => " Close other programs, or 3D or MPR windows.",
        _ => "",
    }
}

fn failed(error: &BuildError) -> Stage {
    let more = more_room(error);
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
