//! `--flow`: goes through the program without a person, saves a picture of every step and
//! says in `flow.json` what was shown. It calls the same commands as the buttons do.
//!
//! The report and the names of the pictures hold no patient data. The pictures do, when the
//! images do.

mod arrange;
mod base;
mod beat3d;
pub(crate) mod browser;
mod combine;
mod compare;
mod contours;
mod cpr;
mod data;
mod databases;
mod documents;
mod fly;
mod formats;
mod fused3d;
mod grow;
mod guest;
mod guide;
mod hand;
mod handout;
mod handover;
mod hands3d;
mod home;
mod images;
mod measure;
mod media;
mod metadata;
mod migrate;
mod movie;
mod mpr;
mod network;
mod output;
mod pacs;
mod persons;
mod pet;
mod phases;
mod plugins;
mod print;
mod regions;
mod report;
mod restart;
mod roi;
mod script;
mod serve;
mod settings;
mod share;
mod shutter;
mod smooth;
mod space3d;
mod tools;
mod video;
mod viewer;
mod volume3d;
mod writer;

use crate::app::{App, viewport_id};
use crate::args::{Args, FlowPart};
use crate::feature::{FeatureTab, Request};
use crate::tasks::lock;
use crate::timing::{self, Action, Limits, Summary};
use crate::viewer::{StudyView, TileRecord, ViewId};
use eframe::egui::{self, ColorImage, ViewportCommand, ViewportId};
use eframe::egui_wgpu::counts::Counts;
use serde::Serialize;
use std::collections::{BTreeMap, VecDeque};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use viewer_engine::ViewState;
use writer::Writer;

/// Passes drawn after a step before its picture is taken.
const SETTLE: u64 = 4;
const STEP_LIMIT: Duration = Duration::from_secs(60);
const IMPORT_LIMIT: Duration = Duration::from_secs(600);
/// For the program that takes pictures of the screen.
/// Until Windows has put the last frame on the screen.
const SCREEN_DELAY: Duration = Duration::from_millis(300);
/// For a last picture after an error.
const LAST_PICTURE: Duration = Duration::from_secs(5);
/// A step that waits says so often what it waits for.
const SAY_STATE: Duration = Duration::from_secs(10);
/// After this the UI thread counts as frozen.
const FROZEN: Duration = Duration::from_secs(60);

fn events_id() -> egui::Id {
    egui::Id::unique("events of the flow")
}

/// As if the user did it, in the next frame. This also works for the mouse.
fn send_events(ctx: &egui::Context, events: Vec<egui::Event>) {
    ctx.data_mut(|d| d.insert_temp(events_id(), events));
    ctx.request_repaint();
}

pub fn add_events(ctx: &egui::Context, input: &mut egui::RawInput) {
    let events = ctx.data_mut(|d| d.remove_temp::<Vec<egui::Event>>(events_id()));
    input.events.extend(events.unwrap_or_default());
    smooth::add_events(ctx, input);
}

/// One thing that the flow does. The first four functions are called in this order.
pub trait Step {
    /// For the report and the names of the pictures. Must not hold patient data.
    fn name(&self) -> String;

    fn begin(&mut self, _: &mut Stage, _: &mut App, _: &egui::Context) -> Result<(), String> {
        Ok(())
    }

    /// Whether everything is on screen. Asked in every frame, from the second one after
    /// `begin`.
    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        ctx: &egui::Context,
    ) -> Result<bool, String>;

    /// All widgets of a frame are done, and nothing is sent to the adapter yet.
    fn drawn(&mut self, _: &mut Stage, _: &App, _: &egui::Context) {}

    /// Looks at the result and its pictures.
    fn check(&mut self, _: &mut Stage, _: &mut App, _: &[Picture]) -> Result<(), String> {
        Ok(())
    }

    /// Set when a user waits for the picture. `begin` then counts as an input.
    fn action(&self) -> Option<Action> {
        None
    }

    /// The step has many inputs and calls [`Stage::input`] for each; `begin` is none.
    fn counts_inputs(&self) -> bool {
        false
    }

    fn limit(&self) -> Duration {
        STEP_LIMIT
    }

    /// The main window is minimised at the end, so there is no picture.
    fn hidden(&self) -> bool {
        false
    }

    /// The window gets another size: one frame waits until the system has made it.
    fn resizes(&self) -> bool {
        false
    }

    /// Frames are slow by nature, for example those of thick slabs on a software adapter. The
    /// gaps between them are printed and not judged.
    fn slow_by_nature(&self) -> bool {
        false
    }
}

pub type Picture = (ViewportId, Arc<ColorImage>);

/// What the steps share.
pub struct Stage {
    /// For the pictures and the report.
    pub dir: PathBuf,
    /// Destroys the graphics device in the middle of the next frame.
    pub lose_while_drawing: bool,
    pub view: Option<ViewId>,
    /// The tab of a feature that the steps are about, instead of a study.
    pub tab: Option<FeatureTab>,
    /// For the report.
    pub note: Option<String>,
    pub pixels: Vec<PixelCheck>,
    /// Images imported, files that failed, and files that are not DICOM.
    pub imported: Option<[u64; 3]>,
    /// Steps to add at the end.
    pub more: Vec<Box<dyn Step>>,
    /// Frames are only drawn when the program wants them, as without the flow.
    pub measuring: bool,
    /// For the steps in `smooth`: what was put back as it was, and for which time.
    pub reset_for: Option<(String, usize)>,
    began: Instant,
    /// Passes of the own windows when the step began.
    window_passes: u64,
    inputs: Inputs,
}

impl Stage {
    fn new(dir: &Path) -> Self {
        Self {
            dir: dir.to_owned(),
            lose_while_drawing: false,
            view: None,
            tab: None,
            note: None,
            pixels: Vec::new(),
            imported: None,
            more: Vec::new(),
            measuring: false,
            reset_for: None,
            began: Instant::now(),
            window_passes: 0,
            inputs: Inputs::default(),
        }
    }

    pub fn view<'a>(&self, app: &'a App) -> Option<&'a StudyView> {
        app.view(self.view?)
    }

    pub fn view_mut<'a>(&self, app: &'a mut App) -> Result<&'a mut StudyView, String> {
        let view = self.view.and_then(|v| app.view_mut(v));
        view.ok_or_else(|| "no open study".into())
    }

    /// Since the step began.
    pub fn elapsed(&self) -> Duration {
        self.began.elapsed()
    }

    /// The open study, or the tab of the feature, shows what it should.
    pub fn settled(&self, app: &App) -> bool {
        let feature = self.tab.map(|t| app.features.get(t.0).settled());
        self.view(app).is_none_or(StudyView::settled) && feature.unwrap_or(true)
    }

    /// It shows the result of the last input, perhaps not in its best quality yet, or with values
    /// of an ROI that are still said to come. A step ends when they are there.
    fn answered(&self, app: &App) -> bool {
        let feature = self.tab.map(|t| app.features.get(t.0).answered());
        self.view(app).is_none_or(StudyView::answered) && feature.unwrap_or(true)
    }

    /// The native window of the open study or tab, if it has one.
    pub fn own_window(&self, app: &App) -> Option<ViewportId> {
        match self.tab {
            Some(tab) => (app.feature_window(tab) == Some(true)).then(|| tab.viewport()),
            None => self.view.filter(|v| app.is_torn_off(*v)).map(viewport_id),
        }
    }

    pub fn set_own_window(&self, app: &mut App, own: bool) -> Result<(), String> {
        match (self.tab, self.view, own) {
            (Some(tab), _, true) => app.request(Request::TearOff(tab)),
            (Some(tab), _, false) => app.request(Request::Dock(tab)),
            (None, Some(view), true) => app.tear_off(view),
            (None, Some(view), false) => app.dock(view),
            (None, None, _) => return Err("nothing is open".into()),
        }
        Ok(())
    }

    /// How the active series is shown.
    pub fn state(&self, app: &App) -> Option<ViewState> {
        Some(self.view(app)?.active()?.viewport.state().clone())
    }

    /// Images in the active series.
    pub fn images(&self, app: &App) -> usize {
        let content = self.view(app).and_then(StudyView::active);
        content.map_or(0, |c| c.viewport.frame_count())
    }

    /// How often own windows were drawn in this step.
    pub fn own_window_passes(&self, app: &App) -> u64 {
        app.window_passes - self.window_passes
    }

    /// Call right before something is done that a user would wait for.
    pub fn input(&mut self) {
        self.inputs.give();
    }

    /// The time limit of the step begins again.
    pub fn restart_clock(&mut self) {
        self.began = Instant::now();
    }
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
    /// Of each late frame: the gap, how long the thread of the windows ran on a processor in
    /// it, and how late another thread was that only sleeps. When the first ran little and the
    /// other was late too, there was no processor for them.
    late_frames: Vec<[f64; 3]>,
    /// Milliseconds from each input to the moment the adapter had finished its picture. The
    /// display adds up to one refresh.
    input_to_picture_ms: Vec<f64>,
    /// What the inputs were, which decides about the limit.
    action: Option<Action>,
    /// Milliseconds that it took to make each native window, without its first picture.
    windows_made_ms: Vec<f64>,
    pictures: Vec<String>,
    /// Every image at one screen pixel per image pixel against the CPU reference.
    pixels: Vec<PixelCheck>,
    note: Option<String>,
}

#[derive(Clone, Copy, Debug, Serialize)]
pub struct PixelCheck {
    /// From 1, as are the images.
    pub tile: usize,
    pub image: usize,
    pub size: [u32; 2],
    pub compared: usize,
    /// Of 255.
    pub largest_difference: u8,
}

#[derive(Debug, Default, Serialize)]
struct Report {
    passed: bool,
    error: Option<String>,
    seconds: f64,
    adapter: String,
    software: bool,
    /// How fast the adapter is. The limits follow from it.
    plain_area_ms: f64,
    scale: f32,
    limits: Option<Limits>,
    image_input_to_picture: Summary,
    open_input_to_picture: Summary,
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
    /// The UI thread answers, or waits for something that goes on.
    fn live(&self) {
        let now = self.started.elapsed().as_millis() as u64;
        self.alive.store(now, Ordering::Relaxed);
    }

    /// To the output, and to `flow.txt` beside the pictures.
    fn say(&self, line: &str) {
        println!("{line}");
        let mut log = std::fs::File::options();
        let log = log
            .create(true)
            .append(true)
            .open(self.dir.join("flow.txt"));
        let _ = log.and_then(|mut f| writeln!(f, "{line}"));
    }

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

/// Frames that come later than this after the one before are looked at.
const LATE_MS: f64 = 250.0;
/// The longest time without a picture when the window gets another size. As for opening one.
const RESIZED_MS: f64 = 1000.0;
/// With an adapter that is a program one frame can take half a second, and this one is as long as
/// two or three: one of the size before is still to be finished.
const RESIZED_IN_SOFTWARE_MS: f64 = 1500.0;

/// In `flow.txt`, when the program noticed the loss itself and no panic did.
const HANDED_OVER: &str = "the device is lost, noticed between two frames";

type Captures = Arc<Mutex<Vec<Picture>>>;

pub struct Flow {
    shared: Arc<Shared>,
    writer: Writer,
    screens: bool,
    steps: VecDeque<Box<dyn Step>>,
    stage: Stage,
    phase: Phase,
    record: StepRecord,
    number: u32,
    /// Passes of the main window, and how many there were when the step began.
    passes: u64,
    begin_passes: u64,
    captures: Captures,
    wanted: Vec<(ViewportId, String)>,
    last_tick: Option<Instant>,
    /// Since the last frame, in milliseconds.
    gap: f64,
    witness: timing::Witness,
    drawn: bool,
    /// Of the whole run, for the limits.
    gaps: Vec<f64>,
    times: Vec<(Action, f64)>,
    windows_made: usize,
    /// What went wrong and when. The end waits for a picture of it.
    failed: Option<(String, Instant)>,
    said_state: Duration,
    finished: bool,
    /// What became of the frames of this step.
    counts: Counts,
    /// Since when nothing changes, and how many frames of the step were drawn before.
    still: Option<(Instant, u32)>,
    /// Frames that were drawn in that time, and its seconds.
    quiet: Option<(u32, f64)>,
    /// Nothing moves by itself in this part.
    is_still: bool,
}

/// Adds what happened since the last call. Gives the frames drawn in all.
fn take_counts(counts: &mut Counts) -> u32 {
    counts.add(eframe::egui_wgpu::counts::take());
    counts.drawn
}

/// Follows inputs to their pictures.
#[derive(Default)]
struct Inputs {
    /// Not in a picture yet.
    given: Vec<Instant>,
    /// In the frame that is being sent to the adapter.
    drawn: Vec<Instant>,
    /// Sent, but the adapter has not finished.
    sent: Arc<AtomicU64>,
    done: Arc<Mutex<Vec<f64>>>,
}

impl Inputs {
    fn give(&mut self) {
        self.given.push(Instant::now());
    }

    /// The main window and all own ones were drawn. `shown` says whether they showed the
    /// result of all inputs, and not still the state before.
    fn drawn(&mut self, shown: bool) {
        if shown {
            self.drawn.append(&mut self.given);
        }
    }

    /// Call when what was drawn has been sent to the adapter.
    fn sent(&mut self, app: &App) {
        let Some(gfx) = app.gfx.as_ref().filter(|_| !self.drawn.is_empty()) else {
            return;
        };
        let inputs = std::mem::take(&mut self.drawn);
        self.sent.fetch_add(1, Ordering::AcqRel);
        let (sent, done) = (Arc::clone(&self.sent), Arc::clone(&self.done));
        gfx.when_drawn(move || {
            let ms = |i: &Instant| (i.elapsed().as_secs_f64() * 1e4).round() / 10.0;
            lock(&done).extend(inputs.iter().map(ms));
            sent.fetch_sub(1, Ordering::AcqRel);
        });
        // wgpu only calls back when it is asked, and the next frame may be far away.
        let (gfx, sent) = (Arc::clone(gfx), Arc::clone(&self.sent));
        let asking = std::thread::Builder::new().name("flow-pictures".into());
        let _ = asking.spawn(move || {
            while sent.load(Ordering::Acquire) > 0 {
                gfx.poll();
                std::thread::sleep(Duration::from_micros(500));
            }
        });
    }

    fn settled(&self) -> bool {
        self.given.is_empty() && self.drawn.is_empty() && self.sent.load(Ordering::Acquire) == 0
    }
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
        let restarts = args.restarted.len();
        if restarts == 0 {
            let _ = std::fs::remove_file(dir.join("flow.txt"));
        }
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
        let mut steps = match args.flow_part {
            // Its program has begun with something else than the list.
            FlowPart::Guide => Vec::new(),
            _ => base::start(!args.import.is_empty(), restarts > 0),
        };
        steps.extend(match args.flow_part {
            FlowPart::Base => base::steps(),
            FlowPart::Viewer => viewer::steps(),
            FlowPart::Video => video::steps(),
            FlowPart::Browser => browser::steps(),
            FlowPart::Compare => compare::steps(),
            FlowPart::Pacs => pacs::steps(),
            FlowPart::Network => network::steps(),
            FlowPart::Share => share::steps(),
            FlowPart::Serve => serve::steps(),
            FlowPart::Mpr => mpr::steps(),
            FlowPart::Volume3d => volume3d::steps(),
            FlowPart::Fly => fly::steps(),
            FlowPart::Fused3d => fused3d::steps(),
            FlowPart::Space3d => space3d::steps(),
            FlowPart::Bodies3d => space3d::bodies(),
            FlowPart::Beat3d => beat3d::steps(),
            FlowPart::Appearance3d => space3d::appearance(),
            FlowPart::Hands3d => hands3d::steps(),
            FlowPart::Cpr => cpr::steps(),
            FlowPart::Print => print::steps(),
            FlowPart::Media => media::steps(),
            FlowPart::Report => report::steps(),
            FlowPart::Migrate => migrate::steps(),
            FlowPart::Metadata => metadata::steps(),
            FlowPart::Movie => movie::steps(),
            FlowPart::Handout => handout::steps(),
            FlowPart::Restart => restart::steps(restarts),
            FlowPart::Roi => roi::steps(restarts),
            FlowPart::Measure => measure::steps(restarts),
            FlowPart::Regions => regions::steps(),
            FlowPart::Contours => contours::steps(),
            FlowPart::Shutter => shutter::steps(),
            FlowPart::Pet => pet::steps(),
            FlowPart::Documents => documents::steps(),
            FlowPart::Grow => grow::steps(),
            FlowPart::Smooth => smooth::steps(args.flow_script.as_deref())?,
            FlowPart::Script => script::steps(args.flow_script.as_deref())?,
            FlowPart::Combine => combine::steps(),
            FlowPart::Tools => tools::steps(),
            FlowPart::Images => images::steps(),
            FlowPart::Home => home::steps(),
            FlowPart::Data => data::steps(),
            FlowPart::Formats => formats::steps(),
            FlowPart::Databases => databases::steps(),
            FlowPart::Settings => settings::steps(),
            FlowPart::Persons => persons::steps(),
            FlowPart::Plugins => plugins::steps(),
            FlowPart::Output => output::steps(),
            FlowPart::Arrange => arrange::steps(),
            FlowPart::Phases => phases::steps(),
            FlowPart::Hand => hand::steps(),
            FlowPart::Guide => guide::steps(),
        });
        let writer = Writer::start(dir.to_owned()).map_err(|e| e.to_string())?;
        Ok(Self {
            shared,
            writer,
            screens: args.flow_screens,
            steps: steps.into(),
            stage: Stage::new(dir),
            phase: Phase::Begin,
            record: StepRecord::default(),
            // The pictures of the program before stay.
            number: 100 * restarts as u32,
            passes: 0,
            begin_passes: 0,
            captures: Captures::default(),
            wanted: Vec::new(),
            last_tick: None,
            gap: 0.0,
            witness: timing::Witness::begin(),
            drawn: false,
            gaps: Vec::new(),
            times: Vec::new(),
            windows_made: 0,
            failed: None,
            said_state: Duration::ZERO,
            finished: false,
            counts: Counts::default(),
            still: None,
            quiet: None,
            is_still: args.flow_part == FlowPart::Base,
        })
    }

    /// The device is lost, and the program started again goes on with the steps.
    pub fn hand_over(&mut self) {
        self.shared.say(HANDED_OVER);
        if let Err(e) = self.writer.finish(|| self.shared.live()) {
            self.shared.say(&e);
        }
        self.finished = true;
        *lock(&self.shared.finished) = true;
    }

    pub fn outcome(&self) -> Outcome {
        Outcome(Arc::clone(&self.shared))
    }

    pub fn set_adapter(&self, name: String, software: bool, plain_area_ms: f64) {
        self.shared.say(&format!(
            "adapter: {name}, software: {software}, one plain area over a window: \
             {plain_area_ms:.1} ms"
        ));
        let mut report = lock(&self.shared.report);
        (report.adapter, report.software) = (name, software);
        report.plain_area_ms = plain_area_ms;
        report.limits = Some(Limits::of(software, plain_area_ms));
    }

    /// All windows were drawn, but not sent to the adapter yet.
    pub fn drawn(&mut self, app: &App, ctx: &egui::Context) {
        self.passes += 1;
        self.drawn = true;
        if let Some(step) = self.steps.front_mut() {
            step.drawn(&mut self.stage, app, ctx);
        }
        let shown = self.stage.answered(app) && app.browser.settled();
        self.stage.inputs.drawn(shown);
        if self.stage.lose_while_drawing
            && let Some(gpu) = app.gpu()
        {
            gpu.device.destroy();
            panic!("made by the flow: wgpu may panic like this when the device is lost");
        }
    }

    /// Call after the logic of the application, also while its windows are hidden.
    pub fn tick(&mut self, app: &mut App, ctx: &egui::Context) {
        if self.finished {
            return;
        }
        self.shared.live();
        if !self.stage.measuring {
            ctx.request_repaint_of(ViewportId::ROOT);
        }
        if let Some(last) = self.last_tick.take() {
            self.gap += last.elapsed().as_secs_f64() * 1e3;
        }
        // The logic also runs without a frame, for example while the window is covered.
        if std::mem::take(&mut self.drawn) {
            let ms = std::mem::take(&mut self.gap);
            self.record.gaps_ms.push((ms * 10.0).round() / 10.0);
            let (ran, late) = self.witness.frame();
            if ms >= LATE_MS
                && let Some(ran) = ran
            {
                self.record
                    .late_frames
                    .push([ms, ran, late].map(f64::round));
            }
            self.stage.inputs.sent(app);
        }
        if self.failed.is_some() {
            self.end_failed(ctx);
            self.last_tick = Some(Instant::now());
            return;
        }
        let saved = self.writer.check();
        let result = saved.and_then(|()| self.advance(app, ctx));
        self.last_tick = Some(Instant::now());
        match result {
            Ok(false) => {}
            Ok(true) => self.finish(ctx, None),
            Err(e) => {
                let step = lock(&self.shared.step).clone();
                // At once, because nobody knows whether the end is reached.
                self.shared.say(&format!("   failed: {e}"));
                self.shared.say(&format!("   after {}", self.state(app)));
                self.failed = Some((format!("{step}: {e}"), Instant::now()));
                self.record.name = format!("{step}.failed");
                self.request_pictures(app, ctx);
            }
        }
    }

    /// Of the step and of what it waits for.
    fn state(&self, app: &App) -> String {
        let feature = self.stage.tab.map(|t| app.features.get(t.0).state());
        format!(
            "{:.0} s: {:?}, {} frames, gaps: {}. {}",
            self.stage.began.elapsed().as_secs_f64(),
            self.phase,
            self.passes.saturating_sub(self.begin_passes),
            Summary::of(self.record.gaps_ms.iter().copied()),
            feature.unwrap_or_default(),
        )
    }

    /// Saves what is on the screen, if there still is something, and ends the flow.
    fn end_failed(&mut self, ctx: &egui::Context) {
        let late = self
            .failed
            .as_ref()
            .is_none_or(|f| f.1.elapsed() > LAST_PICTURE);
        if lock(&self.captures).len() < self.wanted.len() && !late {
            return;
        }
        let Some((error, _)) = self.failed.take() else {
            return;
        };
        let mut saved = self.save_pictures().map(drop);
        if self.screens {
            saved = saved.and(self.save_screen());
        }
        if let Err(e) = saved {
            self.shared.say(&format!("   {e}"));
        }
        self.finish(ctx, Some(error));
    }

    fn finish(&mut self, ctx: &egui::Context, error: Option<String>) {
        let error = error.or(self.writer.finish(|| self.shared.live()).err());
        self.finished = true;
        *lock(&self.shared.finished) = true;
        {
            let r = lock(&self.shared.report);
            for (what, summary) in [
                ("an image", r.image_input_to_picture),
                ("a study, layout or window", r.open_input_to_picture),
            ] {
                self.shared
                    .say(&format!("input to picture of {what}: {summary}"));
            }
            self.shared.say(&match &error {
                None => format!("passed, {} images equal the reference", r.images_checked),
                Some(e) => format!("FAILED: {e}"),
            });
        }
        self.shared.write(error);
        ctx.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::Close);
    }

    /// Returns whether all steps are done.
    fn advance(&mut self, app: &mut App, ctx: &egui::Context) -> Result<bool, String> {
        let Some(mut step) = self.steps.pop_front() else {
            return Ok(true);
        };
        if self.work(step.as_mut(), app, ctx)? {
            self.steps.extend(self.stage.more.drain(..));
        } else {
            self.steps.push_front(step);
        }
        Ok(self.steps.is_empty())
    }

    /// Returns whether the step is over.
    fn work(
        &mut self,
        step: &mut dyn Step,
        app: &mut App,
        ctx: &egui::Context,
    ) -> Result<bool, String> {
        // It asks for another frame as well.
        if !step.hidden() && !self.stage.measuring {
            // Another window may cover this one, and pictures are wanted all the same.
            ctx.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::RequestPaintWhileHidden);
        }
        match self.phase {
            Phase::Begin => {
                self.number += 1;
                let name = format!("{:02}-{}", self.number, step.name());
                self.shared.say(&name);
                *lock(&self.shared.step) = name.clone();
                self.record = StepRecord {
                    name,
                    gaps_ms: std::mem::take(&mut self.record.gaps_ms),
                    action: step.action(),
                    ..Default::default()
                };
                self.windows_made = app.windows_made.len();
                self.begin_passes = self.passes;
                self.stage.restart_clock();
                self.said_state = Duration::ZERO;
                self.stage.window_passes = app.window_passes;
                timing::take_longest();
                if step.action().is_some() && !step.counts_inputs() {
                    self.stage.input();
                }
                step.begin(&mut self.stage, app, ctx)?;
                self.phase = Phase::Wait;
            }
            Phase::Wait => {
                if self.done(step, app, ctx)? {
                    self.phase = Phase::Settle(self.passes);
                } else if self.stage.began.elapsed() > step.limit() {
                    let limit = step.limit().as_secs();
                    return Err(format!("not done after {limit} s"));
                } else if self.stage.began.elapsed() > self.said_state + SAY_STATE {
                    self.said_state = self.stage.began.elapsed();
                    self.shared.say(&format!("   after {}", self.state(app)));
                }
            }
            Phase::Settle(since) => {
                let ready = app.pictures_ready() && self.stage.inputs.settled();
                if !ready && self.stage.began.elapsed() > step.limit() + STEP_LIMIT {
                    return Err("the picture was not finished".into());
                }
                if step.hidden() || (ready && self.passes >= since + SETTLE) {
                    self.finish_step(app, ctx);
                    if step.hidden() {
                        step.check(&mut self.stage, app, &[])?;
                        self.next(step)?;
                        return Ok(true);
                    }
                    self.request_pictures(app, ctx);
                    self.phase = Phase::Capture;
                }
            }
            Phase::Capture => {
                if lock(&self.captures).len() == self.wanted.len() {
                    let pictures = self.save_pictures()?;
                    let checked = step.check(&mut self.stage, app, &pictures);
                    self.record_pixels();
                    checked?;
                    if self.screens {
                        self.phase = Phase::Screen(Instant::now());
                    } else {
                        self.next(step)?;
                        return Ok(true);
                    }
                } else if self.stage.began.elapsed() > step.limit() + STEP_LIMIT {
                    return Err("no picture was made".into());
                }
            }
            Phase::Screen(since) => {
                // The frames of the pictures are over then.
                if self.still.is_none() && since.elapsed() > SCREEN_DELAY / 3 {
                    self.still = Some((Instant::now(), take_counts(&mut self.counts)));
                }
                if since.elapsed() > SCREEN_DELAY {
                    let still = self.still.take();
                    self.quiet = still.map(|(since, drawn)| {
                        let now = take_counts(&mut self.counts);
                        (now - drawn, since.elapsed().as_secs_f64())
                    });
                    self.save_screen()?;
                    self.next(step)?;
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    fn done(
        &mut self,
        step: &mut dyn Step,
        app: &mut App,
        ctx: &egui::Context,
    ) -> Result<bool, String> {
        let view_error = self.stage.view(app).and_then(StudyView::error);
        let error = app.library_error().or(app.trouble.as_deref());
        if let Some(e) = error.or(app.browser.error()).or(view_error) {
            return Err(e.to_owned());
        }
        let feature = self.stage.tab.and_then(|t| app.features.get(t.0).error());
        if let Some(e) = feature {
            return Err(e);
        }
        if self.passes < self.begin_passes + 2 && !step.hidden() {
            return Ok(false);
        }
        step.done(&mut self.stage, app, ctx)
    }

    /// Records what is shown.
    fn finish_step(&mut self, app: &App, ctx: &egui::Context) {
        let mut shared = lock(&self.shared.report);
        shared.scale = ctx.pixels_per_point();
        let r = &mut self.record;
        r.seconds = self.stage.began.elapsed().as_secs_f64();
        r.longest_ms = timing::take_longest().into_iter().collect();
        let frame = r.longest_ms.get("frame").copied().unwrap_or(0.0);
        if frame > shared.longest_frame_ms {
            shared.longest_frame_ms = frame;
            shared.longest_frame_step = r.name.clone();
        }
        r.studies = app.browser.total();
        r.own_windows = app.own_windows();
        r.windows_made_ms = app.windows_made[self.windows_made..].to_vec();
        r.input_to_picture_ms = std::mem::take(&mut *lock(&self.stage.inputs.done));
        r.note = self.stage.note.take();
        if let Some(view) = self.stage.view(app) {
            r.tiles = view.record();
            shared.images_that_failed += r.tiles.iter().filter(|t| t.failed).count();
        }
        if let Some(files) = self.stage.imported.take() {
            [shared.imported, shared.import_failed, shared.not_dicom] = files;
        }
    }

    fn request_pictures(&mut self, app: &App, ctx: &egui::Context) {
        lock(&self.captures).clear();
        let name = &self.record.name;
        self.wanted = vec![(ViewportId::ROOT, format!("{name}.png"))];
        if let Some(window) = self.stage.own_window(app) {
            self.wanted.push((window, format!("{name}.own-window.png")));
        }
        for (id, _) in &self.wanted {
            let (captures, id) = (Arc::clone(&self.captures), *id);
            let done = egui::ScreenshotCallback::new(move |image: Arc<ColorImage>| {
                lock(&captures).push((id, image));
            });
            ctx.send_viewport_cmd_to(id, ViewportCommand::Screenshot(done));
        }
    }

    fn save_pictures(&mut self) -> Result<Vec<Picture>, String> {
        let captures = std::mem::take(&mut *lock(&self.captures));
        for (id, image) in &captures {
            let name = self.wanted.iter().find(|w| w.0 == *id).map(|w| &w.1);
            let name = name.ok_or("a picture of an unknown window")?;
            self.writer.save(name.clone(), Arc::clone(image));
            self.record.pictures.push(name.clone());
        }
        Ok(captures)
    }

    fn record_pixels(&mut self) {
        let checks = std::mem::take(&mut self.stage.pixels);
        for check in &checks {
            self.shared.say(&format!("   {check:?}"));
        }
        lock(&self.shared.report).images_checked += checks.len();
        self.record.pixels = checks;
    }

    #[cfg(windows)]
    fn save_screen(&mut self) -> Result<(), String> {
        let name = format!("{}.screen.png", self.record.name);
        let failed = |e: String| format!("no picture of the screen: {e}");
        let picture = crate::desktop::picture().map_err(failed)?;
        self.writer.save(name.clone(), Arc::new(picture));
        self.record.pictures.push(name);
        Ok(())
    }

    #[cfg(not(windows))]
    fn save_screen(&mut self) -> Result<(), String> {
        Err("pictures of the screen are made on Windows only".into())
    }

    fn next(&mut self, step: &dyn Step) -> Result<(), String> {
        let mut record = std::mem::take(&mut self.record);
        // Its check may have said something as well.
        record.note = record.note.or(self.stage.note.take());
        // Those of the pictures as well.
        for (what, ms) in timing::take_longest() {
            let longest = record.longest_ms.entry(what).or_default();
            *longest = longest.max(ms);
        }
        let gaps = &record.gaps_ms;
        let long: Vec<f64> = gaps.iter().copied().filter(|g| *g >= 100.0).collect();
        let say = |line: String| self.shared.say(&line);
        say(format!("   gaps: {}", Summary::of(gaps.iter().copied())));
        if !long.is_empty() {
            say(format!("   gaps of 100 ms and more: {long:.0?}"));
        }
        for [gap, ran, late] in &record.late_frames {
            say(format!(
                "   {gap} ms: the thread ran for {ran} ms, one that sleeps woke {late} ms late"
            ));
        }
        // What is much longer than this was waiting for the adapter.
        let own = record.longest_ms.get("frame").copied();
        if own.is_some_and(|ms| ms >= 100.0) || gaps.iter().any(|g| *g >= 2000.0) {
            let own = own.unwrap_or(0.0);
            say(format!("   longest work on one frame: {own:.0} ms"));
            // Not always of the same frame.
            let parts = record
                .longest_ms
                .iter()
                .filter(|p| *p.0 != "frame" && *p.1 >= 50.0);
            for (what, ms) in parts {
                say(format!("      of it {what}: {ms:.0} ms"));
            }
        }
        let inputs = &record.input_to_picture_ms;
        if inputs.len() > 1 {
            let summary = Summary::of(inputs.iter().copied());
            say(format!("   input to picture: {summary}"));
        } else if let Some(ms) = inputs.first() {
            say(format!("   input to picture: {ms:.1} ms"));
        }
        if let Some(note) = &record.note {
            say(format!("   {note}"));
        }
        take_counts(&mut self.counts);
        let counts = std::mem::take(&mut self.counts);
        say(format!(
            "   {} frames drawn {:?}, {} not drawn, {} without a place, forgotten {:?}, most \
             under way {}, done after {:.0} ms at most, waited for {:.0} ms",
            counts.drawn,
            counts.because,
            counts.skipped,
            counts.without_place,
            counts.forgotten,
            counts.most_under_way,
            counts.drawn_ms,
            counts.waited_ms
        ));
        let quiet = self.quiet.take();
        if let Some((drawn, seconds)) = quiet {
            say(format!("   {drawn} drawn in the last {seconds:.2} s"));
        }
        for ms in &record.windows_made_ms {
            say(format!("   native window made in {ms:.0} ms"));
        }
        // The system itself slows down a program whose window is hidden. A frame that makes
        // a window is judged as part of the time until that window has its picture.
        if !step.hidden() && !step.slow_by_nature() {
            let mut gaps = gaps.clone();
            let report = lock(&self.shared.report);
            let software = report.software;
            let resized_in_software =
                RESIZED_IN_SOFTWARE_MS * Limits::allowance(report.plain_area_ms);
            drop(report);
            for _ in &record.windows_made_ms {
                without_longest(&mut gaps, f64::INFINITY);
            }
            if software {
                // The first picture of a volume in a new window makes its shaders as well.
                for _ in &record.windows_made_ms {
                    without_longest(&mut gaps, resized_in_software);
                }
            }
            if step.resizes() {
                let most = match software {
                    true => resized_in_software,
                    false => RESIZED_MS,
                };
                without_longest(&mut gaps, most);
            }
            self.gaps.extend(gaps);
        }
        if let Some(action) = record.action {
            self.times.extend(inputs.iter().map(|ms| (action, *ms)));
        }
        let mut report = lock(&self.shared.report);
        let longest = gaps.iter().copied().fold(0.0, f64::max);
        report.longest_gap_ms = report.longest_gap_ms.max(longest);
        report.steps.push(record);
        let of = |action| {
            let times = self.times.iter().filter(move |t| t.0 == action);
            Summary::of(times.map(|t| t.1))
        };
        report.image_input_to_picture = of(Action::Image);
        report.open_input_to_picture = of(Action::Open);
        let mut limits = Limits::of(report.software, report.plain_area_ms);
        // Other parts have views that need far more than this.
        if self.is_still && report.software {
            limits = limits.at_speed(report.plain_area_ms);
        }
        report.limits = Some(limits);
        drop(report);
        limits.check(&self.times, &self.gaps)?;
        timing::check_under_way(counts.most_under_way, counts.windows)?;
        // In other parts something may move all the time.
        if let Some((drawn, seconds)) = quiet.filter(|_| self.is_still) {
            timing::check_still(drawn, seconds, counts.windows)?;
        }
        self.phase = Phase::Begin;
        Ok(())
    }
}

/// Takes out the longest one, unless it is longer than `most`.
fn without_longest(gaps: &mut Vec<f64>, most: f64) {
    let longest = (0..gaps.len()).max_by(|a, b| gaps[*a].total_cmp(&gaps[*b]));
    if let Some(i) = longest.filter(|i| gaps[*i] <= most) {
        gaps.swap_remove(i);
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
