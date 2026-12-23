//! `--flow`: goes through the program without a person, saves a picture of every step and
//! says in `flow.json` what was shown. It calls the same commands as the buttons do.
//!
//! The report and the names of the pictures hold no patient data. The pictures do, when the
//! images do.

use crate::app::{App, viewport_id};
use crate::args::Args;
use crate::prototype::save_png;
use crate::tasks::lock;
use crate::timing::{self, Summary, stalls};
use crate::viewer::{State, ViewId, display, without_gaps};
use eframe::egui::{self, ColorImage, ViewportCommand, ViewportId, pos2, vec2};
use serde::Serialize;
use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use viewer_engine::{Command, Zoom};
use viewer_library::{StudyId, StudySort};
use viewer_types::Frame;

/// Passes drawn after a step before its picture is taken.
const SETTLE: u64 = 4;
const ROUNDS: u32 = 10;
/// Studies that are opened one after the other.
const STUDIES: u32 = 8;
const STEP_LIMIT: Duration = Duration::from_secs(60);
const IMPORT_LIMIT: Duration = Duration::from_secs(600);
/// For the program that takes pictures of the screen.
const SCREEN_LIMIT: Duration = Duration::from_secs(20);
/// After this the UI thread counts as frozen.
const FROZEN: Duration = Duration::from_secs(60);
/// Difference between a captured pixel and the reference, of 255.
const PIXEL_TOLERANCE: u8 = 1;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Step {
    Library,
    Import,
    List,
    Search,
    ClearSearch,
    /// The study with the most images.
    OpenLargest,
    GoTo(usize),
    /// One image after the other to the end.
    Walk,
    Window,
    Turn,
    Zoom,
    Reset,
    Layout(u32, u32),
    TearOff,
    Dock,
    Minimise,
    Restore,
    Maximise,
    Unmaximise,
    /// Study at this place in the list, in four tiles.
    Study(u32),
    /// Compares the screen with the CPU reference at one screen pixel per image pixel.
    Pixels,
    /// The third image of each series. In the made-up data one of them is damaged.
    Third,
    CloseStudy,
}

#[derive(Clone, Debug, Default, Serialize)]
struct TileRecord {
    images: usize,
    /// From 1, as on screen.
    image: usize,
    shown: Option<usize>,
    window: Option<[f64; 2]>,
    state: String,
}

#[derive(Clone, Debug, Default, Serialize)]
struct StepRecord {
    name: String,
    seconds: f64,
    /// Longest pieces of work on the UI thread in this step, milliseconds. "frame" is all of
    /// one frame with drawing, the others are parts of it.
    longest_ms: BTreeMap<&'static str, f64>,
    studies: Option<u32>,
    tiles: Vec<TileRecord>,
    own_windows: usize,
    /// Milliseconds between frames, all of them, without the time spent on saving pictures.
    gaps_ms: Vec<f64>,
    pictures: Vec<String>,
    /// Largest difference from the CPU reference per tile, of 255.
    pixel_difference: Vec<u8>,
    note: Option<String>,
}

#[derive(Debug, Default, Serialize)]
struct Report {
    passed: bool,
    error: Option<String>,
    seconds: f64,
    adapter: String,
    software: bool,
    scale: f32,
    longest_gap_ms: f64,
    /// The longest frame of the whole run, and the step it was in.
    longest_frame_ms: f64,
    longest_frame_step: String,
    imported: u64,
    import_failed: u64,
    not_dicom: u64,
    images_checked: usize,
    images_that_failed: usize,
    steps: Vec<StepRecord>,
}

/// Shared with the watchdog.
struct Shared {
    dir: PathBuf,
    started: Instant,
    report: Mutex<Report>,
    step: Mutex<String>,
    /// Milliseconds after the start.
    alive: AtomicU64,
    finished: Mutex<bool>,
}

impl Shared {
    fn write(&self, error: Option<String>) {
        let mut report = lock(&self.report);
        report.passed = error.is_none();
        report.error = error;
        report.seconds = self.started.elapsed().as_secs_f64();
        let text = serde_json::to_string_pretty(&*report).unwrap_or_default();
        if let Err(e) = std::fs::write(self.dir.join("flow.json"), text) {
            eprintln!("flow.json: {e}");
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Phase {
    Begin,
    Wait,
    Settle(u64),
    Capture,
    Screen(Instant),
}

type Captures = Arc<Mutex<Vec<(ViewportId, Arc<ColorImage>)>>>;

pub struct Flow {
    shared: Arc<Shared>,
    screens: bool,
    steps: VecDeque<Step>,
    phase: Phase,
    record: StepRecord,
    began: Instant,
    number: u32,
    /// Passes of the main window, and of its own windows when the step began.
    passes: u64,
    begin_passes: u64,
    begin_window_passes: u64,
    captures: Captures,
    wanted: Vec<(ViewportId, String)>,
    view: Option<ViewId>,
    before: Option<viewer_engine::ViewState>,
    round: u32,
    last_tick: Option<Instant>,
    gaps: Vec<f64>,
    studied: bool,
    finished: bool,
}

/// The outcome, for the exit code.
#[derive(Clone)]
pub struct Outcome(Arc<Shared>);

impl Outcome {
    pub fn result(&self) -> Result<(), String> {
        let report = lock(&self.0.report);
        match (&report.error, report.passed) {
            (None, true) => Ok(()),
            (Some(e), _) => Err(e.clone()),
            (None, false) => Err("the flow was stopped".into()),
        }
    }
}

impl Flow {
    pub fn new(args: &Args, dir: &Path) -> Result<Self, String> {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let shared = Arc::new(Shared {
            dir: dir.to_owned(),
            started: Instant::now(),
            report: Mutex::default(),
            step: Mutex::default(),
            alive: AtomicU64::new(0),
            finished: Mutex::new(false),
        });
        let (watched, limit) = (Arc::clone(&shared), args.flow_limit);
        std::thread::Builder::new()
            .name("flow-watchdog".into())
            .spawn(move || watch(&watched, limit))
            .map_err(|e| e.to_string())?;
        let mut steps = VecDeque::from([Step::Library]);
        if !args.import.is_empty() {
            steps.push_back(Step::Import);
        }
        steps.extend([
            Step::List,
            Step::Search,
            Step::ClearSearch,
            Step::OpenLargest,
            Step::GoTo(usize::MAX / 2),
            Step::GoTo(usize::MAX),
            Step::GoTo(0),
            Step::Walk,
            Step::GoTo(usize::MAX / 2),
            Step::Window,
            Step::Turn,
            Step::Reset,
            Step::Zoom,
            Step::Reset,
            Step::Layout(1, 2),
            Step::Layout(2, 2),
        ]);
        for _ in 0..ROUNDS {
            steps.extend([Step::TearOff, Step::Dock]);
        }
        steps.extend([
            Step::Minimise,
            Step::Restore,
            Step::Maximise,
            Step::Unmaximise,
            // The own window goes on while the main one is away.
            Step::TearOff,
            Step::Minimise,
            Step::Restore,
            Step::Dock,
            Step::CloseStudy,
        ]);
        Ok(Self {
            shared,
            screens: args.flow_screens,
            steps,
            phase: Phase::Begin,
            record: StepRecord::default(),
            began: Instant::now(),
            number: 0,
            passes: 0,
            begin_passes: 0,
            begin_window_passes: 0,
            captures: Captures::default(),
            wanted: Vec::new(),
            view: None,
            before: None,
            round: 0,
            last_tick: None,
            gaps: Vec::new(),
            studied: false,
            finished: false,
        })
    }

    pub fn outcome(&self) -> Outcome {
        Outcome(Arc::clone(&self.shared))
    }

    pub fn set_adapter(&self, name: String, software: bool) {
        let mut report = lock(&self.shared.report);
        (report.adapter, report.software) = (name, software);
    }

    /// The main window was drawn.
    pub fn drawn(&mut self) {
        self.passes += 1;
    }

    /// Call after the logic of the application, also while its windows are hidden.
    pub fn tick(&mut self, app: &mut App, ctx: &egui::Context) {
        if self.finished {
            return;
        }
        let now = self.shared.started.elapsed().as_millis() as u64;
        self.shared.alive.store(now, Ordering::Relaxed);
        ctx.request_repaint_of(ViewportId::ROOT);
        if let Some(last) = self.last_tick.take() {
            let ms = last.elapsed().as_secs_f64() * 1e3;
            self.record.gaps_ms.push((ms * 10.0).round() / 10.0);
        }
        let result = self.advance(app, ctx);
        self.last_tick = Some(Instant::now());
        match result {
            Ok(false) => {}
            Ok(true) => self.finish(ctx, None),
            Err(e) => {
                let step = lock(&self.shared.step).clone();
                self.finish(ctx, Some(format!("{step}: {e}")));
            }
        }
    }

    fn finish(&mut self, ctx: &egui::Context, error: Option<String>) {
        self.finished = true;
        *lock(&self.shared.finished) = true;
        self.shared.write(error);
        ctx.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::Close);
    }

    /// Returns whether all steps are done.
    fn advance(&mut self, app: &mut App, ctx: &egui::Context) -> Result<bool, String> {
        let Some(step) = self.steps.front().copied() else {
            return Ok(true);
        };
        if step != Step::Minimise {
            // Another window may cover this one, and pictures are wanted all the same.
            ctx.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::RequestPaintWhileHidden);
        }
        match self.phase {
            Phase::Begin => {
                self.number += 1;
                if step == Step::TearOff {
                    self.round += 1;
                }
                let name = format!("{:02}-{}", self.number, self.name(step));
                println!("{name}");
                *lock(&self.shared.step) = name.clone();
                self.record = StepRecord {
                    name,
                    gaps_ms: std::mem::take(&mut self.record.gaps_ms),
                    ..Default::default()
                };
                self.began = Instant::now();
                self.begin_passes = self.passes;
                self.begin_window_passes = app.window_passes;
                timing::take_longest();
                self.begin(step, app, ctx)?;
                self.phase = Phase::Wait;
            }
            Phase::Wait => {
                if self.done(step, app, ctx)? {
                    self.phase = Phase::Settle(self.passes);
                } else {
                    let limit = if step == Step::Import {
                        IMPORT_LIMIT
                    } else {
                        STEP_LIMIT
                    };
                    if self.began.elapsed() > limit {
                        return Err(format!("not done after {} s", limit.as_secs()));
                    }
                }
            }
            Phase::Settle(since) => {
                // A minimised window has no picture.
                let hidden = step == Step::Minimise;
                if hidden || (self.passes >= since + SETTLE && app.pictures_ready()) {
                    self.finish_step(step, app, ctx);
                    if hidden {
                        self.next(step)?;
                    } else {
                        self.request_pictures(app, ctx);
                        self.phase = Phase::Capture;
                    }
                }
            }
            Phase::Capture => {
                if lock(&self.captures).len() == self.wanted.len() {
                    self.save_pictures(step, app)?;
                    if self.screens {
                        self.touch_ready()?;
                        self.phase = Phase::Screen(Instant::now());
                    } else {
                        self.next(step)?;
                    }
                } else if self.began.elapsed() > IMPORT_LIMIT + STEP_LIMIT {
                    return Err("no picture was made".into());
                }
            }
            Phase::Screen(since) => {
                let picture = format!("{}.screen.png", self.record.name);
                if self.shared.dir.join(&picture).exists() {
                    self.record.pictures.push(picture);
                    self.next(step)?;
                } else if since.elapsed() > SCREEN_LIMIT {
                    return Err("no picture of the screen arrived".into());
                }
            }
        }
        Ok(self.steps.is_empty())
    }

    fn name(&self, step: Step) -> String {
        match step {
            Step::Library => "library".into(),
            Step::Import => "import".into(),
            Step::List => "list".into(),
            Step::Search => "search".into(),
            Step::ClearSearch => "clear-search".into(),
            Step::OpenLargest => "open".into(),
            Step::GoTo(0) => "first-image".into(),
            Step::GoTo(usize::MAX) => "last-image".into(),
            Step::GoTo(_) => "middle-image".into(),
            Step::Walk => "all-images".into(),
            Step::Window => "window-level".into(),
            Step::Turn => "invert-flip-rotate".into(),
            Step::Zoom => "zoom-pan".into(),
            Step::Reset => "reset".into(),
            Step::Layout(r, c) => format!("layout-{r}x{c}"),
            Step::TearOff => format!("own-window-{}", self.round),
            Step::Dock => format!("docked-{}", self.round),
            Step::Minimise => "minimised".into(),
            Step::Restore => "restored".into(),
            Step::Maximise => "maximised".into(),
            Step::Unmaximise => "normal-size".into(),
            Step::Study(n) => format!("study-{}", n + 1),
            Step::Pixels => "pixels".into(),
            Step::Third => "third-images".into(),
            Step::CloseStudy => "close".into(),
        }
    }

    /// Room for windows on this screen, in points.
    fn room(ctx: &egui::Context) -> egui::Vec2 {
        let screen = ctx.input(|i| i.viewport().monitor_size);
        let screen = screen.unwrap_or(vec2(1024.0, 768.0));
        vec2(screen.x.clamp(800.0, 1400.0), screen.y.clamp(600.0, 900.0)) - vec2(24.0, 100.0)
    }

    fn main_size(ctx: &egui::Context, size: egui::Vec2) {
        for command in [
            ViewportCommand::OuterPosition(pos2(0.0, 0.0)),
            ViewportCommand::InnerSize(size),
        ] {
            ctx.send_viewport_cmd_to(ViewportId::ROOT, command);
        }
    }

    fn begin(&mut self, step: Step, app: &mut App, ctx: &egui::Context) -> Result<(), String> {
        let view = self.view;
        let apply = |app: &mut App, commands: &[Command]| -> Result<(), String> {
            let view = view.and_then(|v| app.view_mut(v)).ok_or("no open study")?;
            for command in commands {
                view.apply(command.clone());
            }
            Ok(())
        };
        self.before = self.state(app);
        match step {
            Step::Library => Self::main_size(ctx, Self::room(ctx)),
            // Started by the application from the command line.
            Step::Import => {}
            Step::List => {
                app.report = None;
                app.browser.refresh();
            }
            Step::Search => {
                let row = app.browser.row(0).ok_or("the library is empty")?;
                let text = [&row.patient_id, &row.patient_name, &row.description]
                    .into_iter()
                    .find(|t| !t.is_empty())
                    .cloned();
                let text = text.unwrap_or_default();
                app.browser.search(&text);
            }
            Step::ClearSearch => {
                app.browser.search("");
                if !app.browser.sorted_by(StudySort::ImageCount) {
                    app.browser.sort(StudySort::ImageCount);
                }
            }
            Step::OpenLargest => self.open(app, 0)?,
            Step::Study(n) => {
                app.show_studies();
                self.open(app, n)?;
                if let Some(view) = self.view {
                    app.set_layout(view, 2, 2);
                }
            }
            Step::GoTo(place) => {
                let count = self.active_count(app);
                let index = match place {
                    0 => 0,
                    usize::MAX => usize::MAX,
                    _ => count / 2,
                };
                apply(app, &[Command::GoTo(index)])?;
            }
            Step::Walk => {}
            Step::Window => apply(
                app,
                &[Command::DragWindow {
                    dx: 60.0,
                    dy: -40.0,
                }],
            )?,
            Step::Turn => apply(
                app,
                &[
                    Command::ToggleInvert,
                    Command::FlipHorizontal,
                    Command::Rotate(std::f64::consts::FRAC_PI_2),
                ],
            )?,
            Step::Zoom => apply(
                app,
                &[
                    Command::ZoomAbout {
                        factor: 2.5,
                        anchor: [100.0, 100.0],
                    },
                    Command::Pan { dx: 40.0, dy: 25.0 },
                ],
            )?,
            Step::Reset => apply(app, &[Command::Reset])?,
            Step::Layout(rows, columns) => {
                app.set_layout(view.ok_or("no open study")?, rows, columns);
            }
            Step::TearOff => {
                let view = view.ok_or("no open study")?;
                app.tear_off(view);
                let half = Self::room(ctx) * vec2(0.5, 1.0) - vec2(8.0, 0.0);
                Self::main_size(ctx, half);
            }
            Step::Dock => {
                app.dock(view.ok_or("no open study")?);
                Self::main_size(ctx, Self::room(ctx));
            }
            Step::Minimise => Self::to_main(ctx, ViewportCommand::Minimized(true)),
            Step::Restore => {
                Self::to_main(ctx, ViewportCommand::Minimized(false));
                Self::to_main(ctx, ViewportCommand::Focus);
            }
            Step::Maximise => Self::to_main(ctx, ViewportCommand::Maximized(true)),
            Step::Unmaximise => Self::to_main(ctx, ViewportCommand::Maximized(false)),
            Step::Pixels => {
                app.settings_mut().annotations = false;
                let view = view.and_then(|v| app.view_mut(v)).ok_or("no open study")?;
                view.apply_to_all(&Command::SetZoom(Zoom::Scale(1.0)));
            }
            Step::Third => {
                app.settings_mut().annotations = true;
                let view = view.and_then(|v| app.view_mut(v)).ok_or("no open study")?;
                view.apply_to_all(&Command::SetZoom(Zoom::Fit));
                view.apply_to_all(&Command::GoTo(2));
            }
            Step::CloseStudy => {
                app.settings_mut().annotations = true;
                if let Some(view) = self.view.take() {
                    app.close_view(view);
                }
                app.show_studies();
            }
        }
        Ok(())
    }

    fn to_main(ctx: &egui::Context, command: ViewportCommand) {
        ctx.send_viewport_cmd_to(ViewportId::ROOT, command);
    }

    fn open(&mut self, app: &mut App, index: u32) -> Result<(), String> {
        let study: StudyId = app.browser.row(index).ok_or("no such study")?.id;
        app.browser.select(index, study);
        self.view = Some(app.open(study, None).ok_or("the study did not open")?);
        Ok(())
    }

    fn state(&self, app: &App) -> Option<viewer_engine::ViewState> {
        let content = app.view(self.view?)?.active()?;
        Some(content.viewport.state().clone())
    }

    fn active_count(&self, app: &App) -> usize {
        let content = self.view.and_then(|v| app.view(v)?.active());
        content.map_or(0, |c| c.viewport.frame_count())
    }

    fn done(&mut self, step: Step, app: &mut App, ctx: &egui::Context) -> Result<bool, String> {
        if let Some(e) = app.library_error() {
            return Err(e.to_owned());
        }
        if let Some(e) = app.trouble.as_deref().or(app.browser.error()) {
            return Err(e.to_owned());
        }
        if self.passes < self.begin_passes + 2 && step != Step::Minimise {
            return Ok(false);
        }
        let settled = self
            .view
            .and_then(|v| app.view(v))
            .is_none_or(|v| v.settled());
        if let Some(e) = self.view.and_then(|v| app.view(v)?.error()) {
            return Err(e.to_owned());
        }
        let window = ctx.input(|i| i.viewport().clone());
        Ok(match step {
            Step::Library => app.library_open() && app.browser.settled(),
            Step::Import => {
                if let Some(report) = &app.report {
                    let s = &report.summary;
                    if let Some(reason) = &s.stopped {
                        return Err(format!("the import stopped: {reason:?}"));
                    }
                    let mut r = lock(&self.shared.report);
                    (r.imported, r.import_failed, r.not_dicom) =
                        (s.imported + s.duplicates, s.failed, s.not_dicom);
                }
                app.report.is_some() && app.browser.settled()
            }
            Step::List => {
                if !app.browser.settled() {
                    return Ok(false);
                }
                let study = app.browser.row(0).ok_or("the library is empty")?.id;
                app.browser.select(0, study);
                app.browser.preview().is_some_and(|p| !p.is_empty()) && app.pictures_ready()
            }
            Step::Search => {
                if app.browser.settled() && app.browser.total() == Some(0) {
                    return Err("the search does not find a study that is there".into());
                }
                app.browser.settled()
            }
            Step::ClearSearch | Step::CloseStudy => app.browser.settled(),
            Step::OpenLargest | Step::Study(_) | Step::Layout(..) => {
                settled && app.pictures_ready()
            }
            Step::Walk => {
                if !settled {
                    return Ok(false);
                }
                let count = self.active_count(app);
                let at = self.state(app).map_or(0, |s| s.frame);
                if at + 1 < count
                    && let Some(view) = self.view.and_then(|v| app.view_mut(v))
                {
                    view.apply(Command::Scroll(1));
                    // The time limit is for one image, not for all.
                    self.began = Instant::now();
                    return Ok(false);
                }
                self.record.note = Some(format!("{count} images one by one"));
                true
            }
            Step::Window => {
                let now = self.state(app);
                if settled && now == self.before && self.has_window(app) {
                    return Err("the window did not change".into());
                }
                settled
            }
            Step::GoTo(_) | Step::Turn | Step::Zoom | Step::Reset | Step::Pixels | Step::Third => {
                settled
            }
            Step::TearOff => {
                let torn = self.view.is_some_and(|v| app.is_torn_off(v));
                if !torn {
                    return Err("the study is not in its own window".into());
                }
                let passes = app.window_passes - self.begin_window_passes;
                if passes == 1
                    && let Some(view) = self.view
                {
                    // The window exists now. Beside the main one, so that pictures of the
                    // screen show both.
                    let room = Self::room(ctx);
                    let half = room * vec2(0.5, 1.0) - vec2(8.0, 0.0);
                    for command in [
                        ViewportCommand::OuterPosition(pos2(room.x * 0.5 + 8.0, 0.0)),
                        ViewportCommand::InnerSize(half),
                    ] {
                        ctx.send_viewport_cmd_to(viewport_id(view), command);
                    }
                }
                settled && passes >= 6
            }
            Step::Dock => {
                if self.view.is_some_and(|v| app.is_torn_off(v)) {
                    return Err("the study is still in its own window".into());
                }
                settled
            }
            Step::Minimise => {
                if window.minimized != Some(true) {
                    return Ok(false);
                }
                let own = app.window_passes - self.begin_window_passes;
                let has_own = self.view.is_some_and(|v| app.is_torn_off(v));
                if has_own {
                    self.record.note = Some("the own window is still drawn".into());
                }
                !has_own || own >= 5
            }
            Step::Restore => window.minimized != Some(true) && settled,
            Step::Maximise => window.maximized == Some(true) && settled,
            Step::Unmaximise => window.maximized != Some(true) && settled,
        })
    }

    fn has_window(&self, app: &App) -> bool {
        let content = self.view.and_then(|v| app.view(v)?.active());
        content.is_some_and(|c| c.viewport.windowing().is_some())
    }

    /// Records what is shown, and adds steps that depend on it.
    fn finish_step(&mut self, step: Step, app: &App, ctx: &egui::Context) {
        let mut shared = lock(&self.shared.report);
        shared.scale = ctx.pixels_per_point();
        let r = &mut self.record;
        r.seconds = self.began.elapsed().as_secs_f64();
        r.longest_ms = timing::take_longest().into_iter().collect();
        let frame = r.longest_ms.get("frame").copied().unwrap_or(0.0);
        if frame > shared.longest_frame_ms {
            shared.longest_frame_ms = frame;
            shared.longest_frame_step = r.name.clone();
        }
        r.studies = app.browser.total();
        r.own_windows = app.own_windows();
        if let Some(view) = self.view.and_then(|v| app.view(v)) {
            r.tiles = view
                .tiles()
                .iter()
                .filter_map(|t| t.content())
                .map(|c| {
                    let w = c.viewport.windowing();
                    TileRecord {
                        images: c.viewport.frame_count(),
                        image: c.viewport.state().frame + 1,
                        shown: c.shown().map(|(i, _)| i + 1),
                        window: w.map(|w| [w.window.center, w.window.width]),
                        state: match c.state() {
                            // Reasons do not name patients, see `LoadError`.
                            State::Failed(reason) => {
                                shared.images_that_failed += 1;
                                format!("failed: {reason}")
                            }
                            state => format!("{state:?}"),
                        },
                    }
                })
                .collect();
        }
        if step == Step::CloseStudy && self.steps.len() == 1 && self.view.is_none() {
            // All studies in turn, once.
            let count = app.browser.total().unwrap_or(0).min(STUDIES);
            if !self.studied {
                self.studied = true;
                for n in 0..count {
                    self.steps.extend([
                        Step::Study(n),
                        Step::Pixels,
                        Step::Third,
                        Step::CloseStudy,
                    ]);
                }
            }
        }
    }

    fn request_pictures(&mut self, app: &App, ctx: &egui::Context) {
        lock(&self.captures).clear();
        let name = &self.record.name;
        self.wanted = vec![(ViewportId::ROOT, format!("{name}.png"))];
        if let Some(view) = self.view.filter(|v| app.is_torn_off(*v)) {
            self.wanted
                .push((viewport_id(view), format!("{name}.own-window.png")));
        }
        for (id, _) in &self.wanted {
            let (captures, id) = (Arc::clone(&self.captures), *id);
            let done = egui::ScreenshotCallback::new(move |image: Arc<ColorImage>| {
                lock(&captures).push((id, image));
            });
            ctx.send_viewport_cmd_to(id, ViewportCommand::Screenshot(done));
        }
    }

    fn save_pictures(&mut self, step: Step, app: &App) -> Result<(), String> {
        let captures = std::mem::take(&mut *lock(&self.captures));
        for (id, image) in &captures {
            let name = self.wanted.iter().find(|w| w.0 == *id).map(|w| &w.1);
            let name = name.ok_or("a picture of an unknown window")?;
            save_png(&self.shared.dir.join(name), image).map_err(|e| format!("{name}: {e}"))?;
            self.record.pictures.push(name.clone());
            if step == Step::Pixels && *id == ViewportId::ROOT {
                self.compare(app, image)?;
            }
        }
        Ok(())
    }

    /// Every tile of the picture against the CPU.
    fn compare(&mut self, app: &App, picture: &ColorImage) -> Result<(), String> {
        let view = self.view.and_then(|v| app.view(v)).ok_or("no open study")?;
        let scale = picture.width() as f64 / f64::from(app.width_in_points().max(1.0));
        // Along the edges are the marks for the active tile and the position.
        let border = (5.0 * scale).ceil() as usize;
        for (tile, place) in view.tiles().iter().zip(view.places()) {
            let Some(content) = tile.content() else {
                continue;
            };
            let (State::Shown, Some((_, loaded))) = (content.state(), content.shown()) else {
                continue;
            };
            let frame: Frame = without_gaps(loaded);
            let params = display(&content.viewport, &frame).ok_or("nothing to compare")?;
            let [left, top, width, height] = place.map(|v| v as usize);
            let expected = viewer_render::reference::render(&params, [width as u32, height as u32])
                .map_err(|e| e.to_string())?;
            let mut worst = 0;
            for y in border..height.saturating_sub(border) {
                for x in border..width.saturating_sub(border) {
                    let shown = picture.pixels()[(top + y) * picture.width() + left + x];
                    let wanted = expected[y * width + x];
                    for (s, w) in shown.to_array().iter().zip(wanted) {
                        worst = worst.max(s.abs_diff((w * 255.0).round() as u8));
                    }
                }
            }
            self.record.pixel_difference.push(worst);
        }
        let mut report = lock(&self.shared.report);
        report.images_checked += self.record.pixel_difference.len();
        match self.record.pixel_difference.iter().max() {
            Some(worst) if *worst > PIXEL_TOLERANCE => Err(format!(
                "pixels on screen differ from the reference by up to {worst} of 255"
            )),
            _ => Ok(()),
        }
    }

    fn touch_ready(&self) -> Result<(), String> {
        let name = format!("{}.ready", self.record.name);
        std::fs::write(self.shared.dir.join(&name), "").map_err(|e| format!("{name}: {e}"))
    }

    fn next(&mut self, step: Step) -> Result<(), String> {
        let record = std::mem::take(&mut self.record);
        let gaps = &record.gaps_ms;
        let long: Vec<f64> = gaps.iter().copied().filter(|g| *g >= 100.0).collect();
        println!("   {}", Summary::of(gaps.iter().copied()));
        if !long.is_empty() {
            println!("   gaps of 100 ms and more: {long:.0?}");
        }
        // The system itself slows down a program whose window is hidden.
        if step != Step::Minimise {
            self.gaps.extend(gaps);
        }
        let mut report = lock(&self.shared.report);
        let longest = gaps.iter().copied().fold(0.0, f64::max);
        report.longest_gap_ms = report.longest_gap_ms.max(longest);
        report.steps.push(record);
        drop(report);
        if let Some(n) = stalls(&self.gaps) {
            return Err(format!(
                "{n} frames came about 1000 ms after the one before"
            ));
        }
        self.steps.pop_front();
        self.phase = Phase::Begin;
        Ok(())
    }
}

/// Ends the program when it hangs, because nobody is there to do so.
fn watch(shared: &Shared, limit: Duration) {
    loop {
        std::thread::sleep(Duration::from_millis(500));
        if *lock(&shared.finished) {
            return;
        }
        let now = shared.started.elapsed();
        let alive = Duration::from_millis(shared.alive.load(Ordering::Relaxed));
        let step = lock(&shared.step).clone();
        let error = if now > limit {
            format!("{step}: the time limit of {} s is over", limit.as_secs())
        } else if now.saturating_sub(alive) > FROZEN {
            format!(
                "{step}: the UI thread has not answered for {} s",
                FROZEN.as_secs()
            )
        } else {
            continue;
        };
        eprintln!("error: {error}");
        shared.write(Some(error));
        std::process::exit(3);
    }
}
