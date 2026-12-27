//! How smooth the program is with any studies: `--flow-part smooth --flow-script FILE`.
//!
//! Each step does one thing as a user does it, several times, and writes one JSON file with
//! all times. The mouse and the keyboard are events at given moments, which take the way of
//! real ones. Between them the window is drawn when the program wants it, as in normal use.
//!
//! Nothing is judged here, and nothing is left out. What the numbers hold is in [`HOW`], and
//! what they do not in [`NOT_CONTAINED`]. The files hold no UIDs and no patient data.

mod look;
mod numbers;
mod player;
mod refresh;
mod script;

pub use player::add_events;

use super::script::{find_series, find_study, leave};
use super::{IMPORT_LIMIT, Picture, Stage, Step};
use crate::app::App;
use crate::feature::{Command as Ask, FeatureTab, Kind, Request};
use crate::viewer::Tile;
use crate::viewer::slab::Slab;
use crate::{mpr, timing};
use eframe::egui::{
    self, Event, Modifiers, PointerButton, Pos2, ViewportCommand, WindowLevel, vec2,
};
use look::{Key, look};
use numbers::{Frame, Input, Repeat, evaluate, evaluate_playing};
use player::Player;
use refresh::Found;
use script::{Along, Button, Drag, Drawing, Entry, From, Play, Scene, directions};
use serde_json::{Value, json};
use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};
use viewer_engine::{Command, SlabKind};
use viewer_mpr::{Command as Move, SlabMode};
use viewer_roi_tools::Tool;

const HOW: &str = "Mouse and keyboard are events given to the window at their times on the way of \
real ones; opening is the command of the button. A picture counts when the program prepared \
another one for the adapter, or when lines and text over it changed. Its time is when the \
adapter had finished the frame; refresh_ms in the raw file are the refreshes of the screen, counted from 400 ms before to 400 ms \
after it in which nothing is drawn, and refresh_told_ms what the system told meanwhile. Latency \
begins when the input was due, not when it was taken.";
const NOT_CONTAINED: &str = "The compositor of the system and the screen, which add up to about \
one refresh each and drop pictures that come faster than the refresh. The way of a real input \
through the system. The file cache of the system is not emptied.";

/// A draft of a curved view has this many pixels of the screen for one.
const DRAFT_OF_CURVE: f64 = 2.0;
/// After this time without a new picture an input is over.
const QUIET: Duration = Duration::from_millis(400);
/// Before each time.
const REST: Duration = Duration::from_millis(400);
/// The mouse is there before it is pressed, and pressed before it moves.
const PRESS: Duration = Duration::from_millis(60);
const LEAD: Duration = Duration::from_millis(120);
const LIMIT: Duration = Duration::from_secs(120);
/// Before that, so that the other steps can still be done.
const GIVE_UP: Duration = Duration::from_secs(90);
const COVERED: Duration = Duration::from_secs(2);
/// Slowest frames that a result tells about.
const SLOWEST: usize = 5;

type Steps = Vec<Box<dyn Step>>;

pub fn steps(file: Option<&Path>) -> Result<Steps, String> {
    let script = script::read(file.ok_or("--flow-part smooth needs --flow-script")?)?;
    let open = Rc::new(RefCell::new(None));
    let mut steps: Steps = vec![Box::new(Size(script.size))];
    for entry in script.steps {
        steps.push(Box::new(Work {
            entry,
            run: script.run.clone(),
            repeats: script.repeats,
            open: Rc::clone(&open),
            phase: Phase::Close,
            since: Instant::now(),
            times: Vec::new(),
            raw: Vec::new(),
            size: [0; 2],
            rate: None,
            others: 0,
            woken_late: Vec::new(),
            memory: None,
            failed: None,
            covered: None,
        }));
    }
    Ok(steps)
}

struct Size([f32; 2]);

impl Step for Size {
    fn name(&self) -> String {
        "window".into()
    }

    fn resizes(&self) -> bool {
        true
    }

    fn begin(&mut self, _: &mut Stage, _: &mut App, ctx: &egui::Context) -> Result<(), String> {
        let command = ViewportCommand::InnerSize(self.0.into());
        ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, command);
        Ok(())
    }

    fn done(&mut self, _: &mut Stage, _: &mut App, _: &egui::Context) -> Result<bool, String> {
        Ok(true)
    }
}

/// What a step does now.
enum Phase {
    /// The scene of before goes.
    Close,
    /// The study that the scene belongs to is being opened, for windows of a series.
    Study,
    /// The scene is being opened.
    Open,
    Prepare,
    /// Nothing happens for a moment.
    Rest,
    Playing(Playing),
    End,
}

/// One time that something is done.
struct Playing {
    player: Arc<Player>,
    /// What the frame of before showed, and what was asked for.
    asked: Option<Key>,
    shown: Key,
    /// Inputs up to here were looked at.
    seen: usize,
    /// Number of inputs, and what was asked for with them.
    pending: Vec<(usize, Key)>,
    holds: usize,
    /// Steps of the wheel to come, each after the picture of the one before.
    through: usize,
    /// The scene opens.
    opens: bool,
    /// When all was ready.
    ready: Option<f64>,
    /// Something that plays ends then.
    until: Option<Instant>,
}

struct Work {
    entry: Entry,
    run: String,
    repeats: usize,
    /// The scene that is open, of all steps.
    open: Rc<RefCell<Option<Scene>>>,
    phase: Phase,
    since: Instant,
    /// The first one is apart.
    times: Vec<Repeat>,
    /// With the refreshes of the screen.
    raw: Vec<(Vec<Input>, Vec<Frame>, Found)>,
    /// Of the picture, in pixels of the screen.
    size: [u32; 2],
    /// For what plays.
    rate: Option<f64>,
    others: usize,
    /// By how much the inputs came later than planned, before the window knew of them.
    woken_late: Vec<f64>,
    memory: Option<f64>,
    /// Why it was given up. The next steps go on.
    failed: Option<String>,
    /// Since when other windows cover this one.
    covered: Option<Instant>,
}

impl Step for Work {
    fn name(&self) -> String {
        self.entry.id.clone()
    }

    fn limit(&self) -> Duration {
        match self.entry.play {
            Play::Import { .. } => IMPORT_LIMIT,
            _ => LIMIT,
        }
    }

    fn slow_by_nature(&self) -> bool {
        true
    }

    fn begin(&mut self, _: &mut Stage, app: &mut App, ctx: &egui::Context) -> Result<(), String> {
        self.since = Instant::now();
        // To the front, but the keyboard stays with the program that the user works with.
        for level in [WindowLevel::AlwaysOnTop, WindowLevel::Normal] {
            let command = ViewportCommand::WindowLevel(level);
            ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, command);
        }
        if let Play::Import { folders } = &self.entry.play {
            app.report = None;
            app.import(folders.clone());
        }
        Ok(())
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        ctx: &egui::Context,
    ) -> Result<bool, String> {
        if let Play::Import { .. } = self.entry.play {
            return self.imported(stage, app);
        }
        // The system draws nothing of a window that others cover, so that nothing can be said.
        let covered = ctx.input(|i| i.viewport().occluded) == Some(true);
        let since = self
            .covered
            .filter(|_| covered)
            .or(covered.then(Instant::now));
        self.covered = since;
        let limit = match &self.phase {
            Phase::Playing(_) => Duration::ZERO,
            // It is brought to the front first.
            _ => COVERED,
        };
        let covered = since.is_some_and(|s| s.elapsed() > limit);
        if (covered || stage.elapsed() > GIVE_UP) && !matches!(self.phase, Phase::End) {
            self.give_up(stage, app, covered);
        }
        let scene = self.entry.scene.clone();
        let opens = opens_only(&self.entry.play);
        // Everything but the pictures of the study in the background is done.
        let settled = look::settled(app, stage);
        let next = match &mut self.phase {
            Phase::Close => {
                if self.since.elapsed() < REST {
                    return Ok(false);
                }
                let fresh = opens || self.entry.at_once;
                if !fresh && self.open.borrow().as_ref() == Some(&scene) {
                    Phase::Rest
                } else {
                    let within = self.is_open_study(app, stage, &scene);
                    if within {
                        close_tab(stage, app);
                    } else {
                        leave(stage, app);
                        app.forget_images();
                    }
                    *self.open.borrow_mut() = None;
                    match &scene {
                        Scene::Tiles { .. } | Scene::List { .. } => Phase::Open,
                        _ if within => Phase::Open,
                        _ => {
                            let (study, series) = study_of(&scene).ok_or("no study")?;
                            open_study(stage, app, study, series)?;
                            Phase::Study
                        }
                    }
                }
            }
            Phase::Study => {
                if !settled || !look::all_ready(app, stage) {
                    return Ok(false);
                }
                Phase::Open
            }
            Phase::Open => {
                if self.since.elapsed() < REST || !app.pictures_ready() {
                    return Ok(false);
                }
                *self.open.borrow_mut() = Some(scene.clone());
                if opens {
                    let mut playing = Playing::begin(app, ctx)?;
                    (playing.opens, playing.asked) = (true, Some(Key::Opens(false)));
                    playing.player.plan_now(Vec::new());
                    playing.player.run(ctx, true)?;
                    stage.measuring = true;
                    open(stage, app, &scene)?;
                    Phase::Playing(playing)
                } else {
                    open(stage, app, &scene)?;
                    Phase::Prepare
                }
            }
            Phase::Prepare => {
                if !fill(stage, app, &scene)? || !look::has_begun(app, stage, &scene) {
                    return Ok(false);
                }
                let first = self.entry.at_once && self.times.is_empty();
                if !first && (!settled || !look::all_ready(app, stage)) {
                    return Ok(false);
                }
                if !prepare(stage, app, &scene)? {
                    return Ok(false);
                }
                match first {
                    true => Phase::Playing(self.play(stage, app, ctx)?),
                    false => Phase::Rest,
                }
            }
            Phase::Rest => {
                // Later than the frame that shows what was prepared.
                if !settled || !look::all_ready(app, stage) || self.since.elapsed() < REST {
                    return Ok(false);
                }
                if self.reset(stage, app)? {
                    // The state of before was still there.
                    self.since = Instant::now();
                    return Ok(false);
                }
                Phase::Playing(self.play(stage, app, ctx)?)
            }
            Phase::Playing(playing) => {
                if !playing.is_over(app, stage, &scene, settled) {
                    return Ok(false);
                }
                self.finish(stage, app, ctx);
                if self.times.len() > self.repeats {
                    self.memory = memory_mb();
                    Phase::End
                } else {
                    stage.restart_clock();
                    match opens {
                        true => Phase::Close,
                        false => Phase::Rest,
                    }
                }
            }
            Phase::End => return Ok(true),
        };
        self.phase = next;
        self.since = Instant::now();
        Ok(false)
    }

    fn drawn(&mut self, stage: &mut Stage, app: &App, ctx: &egui::Context) {
        if let Phase::Playing(playing) = &mut self.phase {
            playing.drawn(stage, app, ctx, &self.entry.scene);
        }
    }

    fn check(&mut self, stage: &mut Stage, _: &mut App, _: &[Picture]) -> Result<(), String> {
        let id = &self.entry.id;
        if let Play::Import { .. } = self.entry.play {
            return Ok(());
        }
        let cold = self.times.first();
        let warm = self.times.get(1..).unwrap_or_default();
        let sum = |f: fn(&Repeat) -> usize| warm.iter().map(f).sum::<usize>();
        let numbers = format!(
            "between pictures {}; input to picture {}; {} left out",
            timing::Summary::of(warm.iter().flat_map(|r| r.present_ms.clone())),
            timing::Summary::of(warm.iter().flat_map(|r| r.latency_ms.clone())),
            sum(|r| r.left_out),
        );
        stage.note = Some(match &self.failed {
            Some(why) => format!("GIVEN UP: {why}. {numbers}"),
            None => numbers,
        });
        let result = json!({
            "id": id,
            "run": self.run,
            "program": concat!("viewer-app ", env!("CARGO_PKG_VERSION")),
            "size_px": self.size,
            "repeats": warm,
            "cold": cold,
            "cold_is": match self.entry.at_once {
                true => "begun when the first image was there, while the others were decoded",
                false => "the first time in this scene, with all images decoded",
            },
            "failed": self.failed,
            "rate_wanted": self.rate,
            "memory_mb": self.memory,
            "slowest_frames": self.slowest(),
            "slowed_on_purpose_ms": self.entry.slow_ms,
            "events_of_others": self.others,
            "inputs_late_by_the_clock": timing::Summary::of(self.woken_late.iter().copied()).to_string(),
            "present_mode": crate::adapter::present_mode_name(),
            "how": HOW,
            "not_contained": NOT_CONTAINED,
        });
        write(stage, &format!("{id}.json"), &result)?;
        let raw = self.raw.iter().map(|(inputs, frames, refreshes)| {
            let new: Vec<&Frame> = frames.iter().filter(|f| f.new).collect();
            let holds: Vec<_> = new.iter().map(|f| f.holds as i64 - 1).collect();
            json!({
                "input_due_ms": inputs.iter().map(|i| i.due).collect::<Vec<_>>(),
                "input_counts": inputs.iter().map(|i| i.counts).collect::<Vec<_>>(),
                "picture_ms": new.iter().map(|f| f.done).collect::<Vec<_>>(),
                // The newest one, -1 when there is none.
                "picture_contains_input": holds,
                "refresh_ms": refreshes.refreshes,
                "refresh_told_ms": refreshes.told,
                "frames": frames,
            })
        });
        write(stage, &format!("{id}.raw.json"), &raw.collect())
    }
}

fn write(stage: &Stage, name: &str, what: &Value) -> Result<(), String> {
    let text = serde_json::to_vec(what).map_err(|e| e.to_string())?;
    let file = stage.dir.join(name);
    std::fs::write(&file, text).map_err(|e| format!("{}: {e}", file.display()))
}

impl Playing {
    fn begin(app: &App, ctx: &egui::Context) -> Result<Self, String> {
        let device = &app.gpu().ok_or("no graphics")?.device;
        timing::take_longest();
        Ok(Self {
            player: Player::begin(ctx, device)?,
            asked: None,
            shown: Key::Nothing,
            seen: 0,
            pending: Vec::new(),
            holds: 0,
            through: 0,
            opens: false,
            ready: None,
            until: None,
        })
    }

    fn drawn(&mut self, stage: &Stage, app: &App, ctx: &egui::Context, scene: &Scene) {
        let mut now = look(app, stage, ctx, &self.shown);
        if self.opens {
            now.asked = Key::Opens(true);
            now.shown = Key::Opens(look::has_begun(app, stage, scene));
        }
        let given = self.player.given();
        let before = self.asked.replace(now.asked.clone());
        // The command that opens a scene always asks for something.
        let differs = self.opens || before.is_some_and(|before| before != now.asked);
        if differs && given > self.seen {
            self.player.count_from(self.seen);
            self.pending.push((given, now.asked.clone()));
        }
        self.seen = given;
        if now.shown == now.asked {
            self.holds = given;
        } else if let Some((holds, _)) = self
            .pending
            .iter()
            .find(|p| p.0 > self.holds && p.1 == now.shown)
        {
            // The oldest that it can be.
            self.holds = *holds;
        }
        self.pending.retain(|p| p.0 > self.holds);
        let new = self.shown != now.shown && self.shown != Key::Nothing;
        self.player.drawn(
            ctx,
            Frame {
                holds: self.holds,
                new,
                image: now.image,
                step: now.step,
                gap: now.gap,
                waits: now.waits,
                ..Default::default()
            },
        );
        let answered = now.shown == now.asked;
        self.shown = now.shown;
        if answered && self.through > 0 && self.player.is_empty() {
            self.through -= 1;
            self.player.plan_now(vec![wheel(1.0)]);
            player::wake(ctx);
        }
    }

    fn is_over(&mut self, app: &App, stage: &Stage, scene: &Scene, settled: bool) -> bool {
        if let Some(until) = self.until {
            let fly = match stage.tab {
                Some(FeatureTab(Kind::Volume3d, tab)) => {
                    let window = app.features.volume3d.window(tab);
                    window.and_then(|w| w.scene())
                }
                _ => None,
            };
            return match fly {
                Some(scene) => !scene.fly.is_playing(),
                None => Instant::now() >= until,
            };
        }
        if self.opens
            && self.ready.is_none()
            && settled
            && look::has_begun(app, stage, scene)
            && look::all_ready(app, stage)
        {
            self.ready = Some(self.player.now());
        }
        let done = self.player.is_empty() && self.through == 0 && self.seen > 0;
        done && settled
            && (!self.opens || self.ready.is_some())
            && self.player.quiet_for().is_some_and(|q| q >= QUIET)
    }
}

/// Down by one step, which is the next image.
fn wheel(by: f32) -> Event {
    Event::MouseWheel {
        unit: egui::MouseWheelUnit::Line,
        delta: vec2(0.0, -by),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Wheel,
        modifiers: Modifiers::NONE,
    }
}

impl Work {
    /// The tab of the scene goes away, and the study under it stays.
    fn is_open_study(&self, app: &App, stage: &Stage, scene: &Scene) -> bool {
        let open = self.open.borrow();
        let same = open.as_ref().and_then(study_of) == study_of(scene);
        let is_tab = !matches!(scene, Scene::Tiles { .. } | Scene::List { .. });
        is_tab && same && stage.tab.is_some() && stage.view(app).is_some()
    }

    fn play(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        ctx: &egui::Context,
    ) -> Result<Playing, String> {
        let place = look::place(app, stage, ctx).ok_or("nothing is shown")?;
        self.size = in_pixels(place, ctx);
        let middle = place.center();
        let mut playing = Playing::begin(app, ctx)?;
        let player = Arc::clone(&playing.player);
        let moved = |at| vec![Event::PointerMoved(at)];
        let each = |seconds: f64, steps: usize, i: usize| {
            LEAD + Duration::from_secs_f64(seconds * i as f64 / steps.max(1) as f64)
        };
        match &self.entry.play {
            Play::Open | Play::Import { .. } => {}
            Play::Wheel {
                steps,
                seconds,
                back,
            } => {
                player.plan(Duration::ZERO, moved(middle), false);
                for (i, by) in directions(*steps, *back).enumerate() {
                    player.plan(each(*seconds, *steps, i), vec![wheel(by)], true);
                }
            }
            Play::Through => {
                player.plan(Duration::ZERO, moved(middle), false);
                playing.through = stage.images(app).saturating_sub(1);
            }
            Play::Drag(drag) => {
                let button = match drag.button {
                    Button::Left => PointerButton::Primary,
                    Button::Right => PointerButton::Secondary,
                    Button::Middle => PointerButton::Middle,
                };
                let keys = modifiers(drag);
                let press = |pos, pressed| Event::PointerButton {
                    pos,
                    button,
                    pressed,
                    modifiers: keys,
                };
                let (from, around) = self.from(app, stage, ctx, drag)?;
                let held = Event::ModifiersChanged(keys);
                player.plan(Duration::ZERO, vec![held, Event::PointerMoved(from)], false);
                player.plan(PRESS, vec![press(from, true)], false);
                let mut last = from;
                let due = |i| {
                    let rests = drag.rests.as_ref().map_or(0.0, |r| r.before(i));
                    each(drag.seconds, drag.steps, i) + Duration::from_secs_f64(rests)
                };
                for (i, at) in way(drag, from, around).into_iter().enumerate() {
                    player.plan(due(i), moved(at), true);
                    last = at;
                }
                let end = due(drag.steps);
                let free = Event::ModifiersChanged(Modifiers::NONE);
                player.plan(end, vec![press(last, false), free], false);
            }
            Play::Cine { seconds } => {
                let usual = app.settings_mut().viewer.cine_rate;
                let view = stage.view_mut(app)?;
                view.toggle_cine(ctx, usual);
                let content = view.active_mut().ok_or("no series")?;
                self.rate = Some(content.player(usual).cine.rate());
                playing.until = Some(Instant::now() + Duration::from_secs_f64(*seconds));
            }
            Play::Fly { images, rate } => {
                let scene = volume_mut(stage, app)?;
                scene.fly.flight.keys.clear();
                scene.fly.chosen = None;
                for _ in 0..4 {
                    scene.add_key();
                    scene.turn([0.9, 0.1]);
                }
                scene.fly.flight.frames = *images;
                scene.fly.rate = *rate;
                scene.go_to_frame(0);
                scene.play();
                self.rate = Some(*rate);
                playing.until = Some(Instant::now());
            }
            Play::Search { text, seconds } => {
                app.browser.begin_search();
                let typed = text.chars().map(|c| vec![Event::Text(c.into())]);
                let erase = |pressed| Event::Key {
                    key: egui::Key::Backspace,
                    physical_key: None,
                    pressed,
                    repeat: false,
                    modifiers: Modifiers::NONE,
                };
                let erased = text.chars().map(|_| vec![erase(true), erase(false)]);
                let all: Vec<_> = typed.chain(erased).collect();
                let count = all.len();
                for (i, events) in all.into_iter().enumerate() {
                    player.plan(each(*seconds, count, i), events, true);
                }
            }
        }
        if let Some(ms) = self.entry.slow_ms {
            player.slow_down(ms);
        }
        // Frames for nothing but the end would come between those of a film.
        player.run(ctx, playing.until.is_none())?;
        stage.measuring = true;
        ctx.request_repaint();
        Ok(playing)
    }

    fn give_up(&mut self, stage: &mut Stage, app: &App, covered: bool) {
        let what = match &self.phase {
            Phase::Close | Phase::Study | Phase::Open => "the scene did not open",
            Phase::Prepare | Phase::Rest => "the scene was never ready",
            Phase::Playing(playing) => {
                playing.player.end();
                "it did not end"
            }
            Phase::End => return,
        };
        let what = match covered {
            true => "other windows covered this one",
            false => what,
        };
        let missing = look::missing(app, stage);
        self.failed = Some(format!(
            "{what}, after {} times; {missing}",
            self.times.len()
        ));
        stage.measuring = false;
        *self.open.borrow_mut() = None;
        self.phase = Phase::End;
    }

    /// Where a drag begins, and around what it turns.
    fn from(
        &self,
        app: &mut App,
        stage: &Stage,
        ctx: &egui::Context,
        drag: &Drag,
    ) -> Result<(Pos2, Pos2), String> {
        let place = look::place(app, stage, ctx).ok_or("nothing is shown")?;
        let scale = ctx.pixels_per_point();
        let planes = |app: &App| -> Option<(Pos2, Option<Pos2>)> {
            let FeatureTab(kind, tab) = stage.tab?;
            if kind == Kind::Mpr {
                let scene = app.features.mpr.window(tab)?.scene()?;
                return Some((look::crosshair(scene, scale)?, None));
            }
            let window = app.features.cpr.window(tab)?;
            let scene = window.planes.scene()?;
            let point = match drag.from {
                From::PathPoint(i) => window.curve.points().get(i),
                _ => None,
            };
            let point = point.and_then(|p| look::in_plane(scene, *p, scale));
            Some((look::crosshair(scene, scale)?, point))
        };
        Ok(match drag.from {
            From::Part([x, y]) => (
                place.min + vec2(x * place.width(), y * place.height()),
                place.center(),
            ),
            From::Crosshair([x, y]) => {
                let (at, _) = planes(app).ok_or("no planes")?;
                (at + vec2(x, y), at)
            }
            From::PathPoint(_) => {
                let (at, point) = planes(app).ok_or("no planes")?;
                (point.ok_or("the point is not in the plane")?, at)
            }
            From::Pixel([x, y]) => {
                let rois = stage.view(app).ok_or("no open study")?.rois();
                let at = rois.to_screen(0, viewer_roi::Point::new(x, y));
                (at.ok_or("no image")?, place.center())
            }
        })
    }

    /// As it was before the last time. Tells whether something was changed.
    fn reset(&mut self, stage: &mut Stage, app: &mut App) -> Result<bool, String> {
        if self.since_reset(stage) {
            return Ok(false);
        }
        match &self.entry.scene {
            Scene::Tiles { tool, .. } => {
                let image = self.entry.image;
                for view in app.open_views() {
                    let view = app.view_mut(view).ok_or("no open study")?;
                    view.stop_all();
                    view.apply_to_all(&Command::Reset);
                    view.apply_to_all(&Command::GoTo(image));
                }
                if tool.is_some_and(|t| t != Drawing::Move) {
                    let rois = stage.view_mut(app)?.rois_mut();
                    while !rois.on_image(0).is_empty() {
                        let before = rois.on_image(0).len();
                        rois.undo(true);
                        if rois.on_image(0).len() >= before {
                            break;
                        }
                    }
                }
            }
            Scene::Planes { slab_mm, .. } => {
                let scene = planes_mut(stage, app)?;
                scene.reset();
                if let Some(mm) = slab_mm {
                    scene.set_slab(*mm, SlabMode::Max);
                }
            }
            Scene::Volume { .. } => volume_mut(stage, app)?.reset(),
            Scene::Curved { points, .. } => curve(stage, app, points)?,
            Scene::List { .. } => {
                app.browser.search("");
                app.browser.reveal(0);
            }
        }
        stage.reset_for = Some((self.entry.id.clone(), self.times.len()));
        Ok(true)
    }

    fn since_reset(&self, stage: &Stage) -> bool {
        let now = (self.entry.id.as_str(), self.times.len());
        stage
            .reset_for
            .as_ref()
            .is_some_and(|(id, n)| (id.as_str(), *n) == now)
    }

    fn finish(&mut self, stage: &mut Stage, app: &mut App, ctx: &egui::Context) {
        let phase = std::mem::replace(&mut self.phase, Phase::End);
        let Phase::Playing(playing) = phase else {
            return;
        };
        stage.measuring = false;
        ctx.request_repaint();
        self.woken_late.extend(playing.player.woken_late());
        let (inputs, frames, refreshes, others) = playing.player.end();
        self.others += others;
        if opens_only(&self.entry.play)
            && let Some(place) = look::place(app, stage, ctx)
        {
            self.size = in_pixels(place, ctx);
        }
        let mut repeat = match &self.entry.play {
            Play::Cine { .. } => evaluate_playing(&frames, stage.images(app)),
            Play::Fly { images, .. } => evaluate_playing(&frames, *images as usize),
            _ => evaluate(&inputs, &frames),
        };
        if let Some(ready) = playing.ready {
            let due = inputs.first().map_or(0.0, |i| i.due);
            repeat.settle_ms = Some(ready - due);
        }
        if let Some(view) = stage.view.and_then(|v| app.view_mut(v)) {
            view.stop_all();
        }
        self.times.push(repeat);
        self.raw.push((inputs, frames, refreshes));
    }

    /// The frames that took longest, with the pieces of work in them.
    fn slowest(&self) -> Vec<Value> {
        let all = self.raw.iter().enumerate();
        let mut all: Vec<_> = all
            .flat_map(|(time, (_, frames, _))| frames.iter().enumerate().map(move |f| (time, f)))
            .collect();
        all.sort_by(|a, b| (b.1.1.done - b.1.1.began).total_cmp(&(a.1.1.done - a.1.1.began)));
        let slowest = all.into_iter().take(SLOWEST);
        let one = |(time, (number, f)): (usize, (usize, &Frame))| {
            json!({
                "time": time, "frame": number, "ms": f.done - f.began,
                // Those of the frame before are noted with this one, when they end after it.
                "parts": f.parts,
            })
        };
        slowest.map(one).collect()
    }

    fn imported(&self, stage: &Stage, app: &App) -> Result<bool, String> {
        let Some(report) = &app.report else {
            return Ok(false);
        };
        let s = &report.summary;
        if let Some(reason) = &s.stopped {
            return Err(format!("the import stopped: {reason:?}"));
        }
        let seconds = self.since.elapsed().as_secs_f64();
        let result = json!({
            "id": self.entry.id,
            "run": self.run,
            "program": concat!("viewer-app ", env!("CARGO_PKG_VERSION")),
            "seconds": seconds,
            "files": s.imported + s.duplicates,
            "new_files": s.imported,
            "failed": s.failed,
            "files_per_second": (s.imported + s.duplicates) as f64 / seconds,
            "memory_mb": memory_mb(),
            "how": "From the command until the import has said that it is done. Files are copied \
        into the folder of the library.",
            "not_contained": "The file cache of the system is not emptied.",
        });
        write(stage, &format!("{}.json", self.entry.id), &result)?;
        Ok(true)
    }
}

fn opens_only(play: &Play) -> bool {
    matches!(play, Play::Open)
}

fn in_pixels(place: egui::Rect, ctx: &egui::Context) -> [u32; 2] {
    let scale = ctx.pixels_per_point();
    [place.width(), place.height()].map(|v| (v * scale).round() as u32)
}

fn modifiers(drag: &Drag) -> Modifiers {
    drag.keys.iter().fold(Modifiers::NONE, |all, key| {
        all | match key {
            script::Key::Alt => Modifiers::ALT,
            script::Key::Shift => Modifiers::SHIFT,
            script::Key::Command if cfg!(target_os = "macos") => Modifiers {
                mac_cmd: true,
                command: true,
                ..Modifiers::NONE
            },
            script::Key::Command => Modifiers::CTRL | Modifiers::COMMAND,
        }
    })
}

/// The places of the pointer, one for each step.
fn way(drag: &Drag, from: Pos2, around: Pos2) -> Vec<Pos2> {
    let turned = |middle: Pos2, degrees: f32| {
        middle + egui::emath::Rot2::from_angle(degrees.to_radians()) * (from - middle)
    };
    match drag.along {
        Along::Line { by, back } => directions(drag.steps, back)
            .scan(from, |at, way| {
                *at += vec2(by[0], by[1]) * way;
                Some(*at)
            })
            .collect(),
        Along::Circle { degrees } => (1..=drag.steps)
            .map(|i| turned(around, degrees * i as f32))
            .collect(),
        Along::Outline { radius, degrees } => (1..=drag.steps)
            .map(|i| turned(from + vec2(radius, 0.0), degrees * i as f32))
            .collect(),
    }
}

fn study_of(scene: &Scene) -> Option<(&str, &str)> {
    match scene {
        Scene::Tiles { study, series, .. } => Some((study, series.first()?)),
        Scene::Planes { study, series, .. }
        | Scene::Volume { study, series, .. }
        | Scene::Curved { study, series, .. } => Some((study, series)),
        Scene::List { .. } => None,
    }
}

fn open_study(stage: &mut Stage, app: &mut App, study: &str, series: &str) -> Result<(), String> {
    let (study, series) = (find_study(app, study)?, find_series(app, series)?.id);
    let view = app.open(study, Some(series)).ok_or("it did not open")?;
    app.set_layout(view, 1, 1);
    stage.view = Some(view);
    Ok(())
}

fn close_tab(stage: &mut Stage, app: &mut App) {
    if let Some(tab) = stage.tab.take() {
        app.request(Request::Close(tab));
    }
}

fn open(stage: &mut Stage, app: &mut App, scene: &Scene) -> Result<(), String> {
    let (kind, command) = match scene {
        Scene::Tiles {
            study,
            layout,
            series,
            ..
        } => {
            open_study(stage, app, study, series.first().ok_or("no series")?)?;
            let view = stage.view.ok_or("no open study")?;
            app.set_layout(view, layout[0], layout[1]);
            return Ok(());
        }
        Scene::List { .. } => {
            app.show_studies();
            return Ok(());
        }
        Scene::Planes { series, .. } => (Kind::Mpr, Ask::OpenSeries(find_series(app, series)?.id)),
        Scene::Curved { series, .. } => (Kind::Cpr, Ask::OpenSeries(find_series(app, series)?.id)),
        Scene::Volume {
            series, rendering, ..
        } => {
            let series = find_series(app, series)?.id;
            let command = match rendering {
                true => Ask::OpenRendering(series),
                false => Ask::OpenSeries(series),
            };
            (Kind::Volume3d, command)
        }
    };
    app.request(Request::To(kind, command));
    let tab = match kind {
        Kind::Mpr => app.features.mpr.last(),
        Kind::Cpr => app.features.cpr.last,
        _ => app.features.volume3d.last(),
    };
    stage.tab = Some(FeatureTab(kind, tab));
    Ok(())
}

/// Puts the other series into their tiles, and the other study beside this one. Tells whether
/// all of them are there.
fn fill(stage: &mut Stage, app: &mut App, scene: &Scene) -> Result<bool, String> {
    let Scene::Tiles {
        series,
        beside,
        apart,
        ..
    } = scene
    else {
        return Ok(true);
    };
    let view = stage.view.ok_or("no open study")?;
    if app.view(view).is_none_or(|v| v.series_rows().is_empty()) {
        return Ok(false);
    }
    for (tile, uid) in series.iter().enumerate().skip(1) {
        let id = find_series(app, uid)?.id;
        if app.view(view).and_then(|v| v.tile_series(tile)) != Some(id) {
            app.with_view(view, |v, services| v.show_series(tile, id, services));
        }
    }
    if series.len() > 1
        && let Some(view) = app.view_mut(view)
    {
        view.activate(0);
    }
    if let Some([study, series]) = beside {
        let Some(pair) = app.pair_of(view) else {
            let study = find_study(app, study)?;
            app.open_beside(view, study).ok_or("it did not open")?;
            return Ok(false);
        };
        let other = pair.other(view);
        if app.view(other).is_none_or(|v| v.series_rows().is_empty()) {
            return Ok(false);
        }
        let id = find_series(app, series)?.id;
        let shown = app.view(other).and_then(|v| v.tile_series(0));
        if shown != Some(id) || app.view(other).is_some_and(|v| v.tiles().len() != 1) {
            app.set_layout(other, 1, 1);
            app.with_view(other, |v, services| v.show_series(0, id, services));
            return Ok(false);
        }
        if *apart && !app.is_torn_off(other) {
            app.tear_off(other);
            return Ok(false);
        }
    }
    Ok(true)
}

/// What is chosen in an open scene. Tells whether it is there.
fn prepare(stage: &mut Stage, app: &mut App, scene: &Scene) -> Result<bool, String> {
    match scene {
        Scene::Tiles {
            over, slab, tool, ..
        } => {
            let id = stage.view.ok_or("no open study")?;
            if let Some(over) = over {
                let series = find_series(app, over)?.id;
                let first = stage.view(app).and_then(|v| v.tiles().first());
                if first
                    .and_then(Tile::content)
                    .is_some_and(|c| c.over().is_none())
                {
                    app.with_view(id, |v, services| v.fuse(0, series, services));
                    return Ok(false);
                }
            }
            let view = stage.view_mut(app)?;
            if let Some(images) = *slab
                && view.active().is_some_and(|c| c.slab().is_none())
            {
                let kind = SlabKind::Max;
                view.slab_in(0, Some(Slab { kind, images }))?;
                return Ok(false);
            }
            let Some(tool) = tool else {
                return Ok(true);
            };
            let rois = view.rois_mut();
            let wanted = match tool {
                Drawing::Line => Tool::Length,
                Drawing::Oval => Tool::Oval,
                Drawing::Pencil => Tool::Pencil,
                Drawing::Move => Tool::Select,
            };
            if rois.tool() != Some(wanted) {
                rois.set_tool(Some(wanted));
                return Ok(false);
            }
            if !rois.is_described(0) {
                return Ok(false);
            }
            if *tool == Drawing::Move && rois.on_image(0).is_empty() {
                rois.draw(0, Tool::Oval, &[[256.0, 256.0], [306.0, 286.0]], false)?;
                rois.set_tool(Some(wanted));
                return Ok(false);
            }
            Ok(true)
        }
        Scene::Curved { points, .. } => {
            let there = cpr_mut(stage, app)?.curve.points().len();
            if !points.is_empty() && there != points.len() {
                curve(stage, app, points)?;
                return Ok(false);
            }
            Ok(true)
        }
        Scene::List { open } => {
            let total = app.browser.total().unwrap_or(0);
            for i in (0..total).filter(|_| *open) {
                // The rows of all studies are on one page here.
                let Some(study) = app.browser.row(i).map(|r| r.id) else {
                    return Ok(false);
                };
                app.browser.set_open(i, study, true);
            }
            Ok(app.browser.settled())
        }
        Scene::Volume { bone, .. } => {
            let scene = volume_mut(stage, app)?;
            if *bone {
                scene.look_at(viewer_render::Preset::CtBone)?;
            }
            Ok(true)
        }
        Scene::Planes { .. } => Ok(true),
    }
}

fn planes_mut<'a>(stage: &Stage, app: &'a mut App) -> Result<&'a mut mpr::Scene, String> {
    let window = stage.tab.and_then(|t| app.features.mpr.window_mut(t.1));
    let scene = window.and_then(mpr::Window::scene_mut);
    scene.ok_or_else(|| "no volume".into())
}

fn volume_mut<'a>(
    stage: &Stage,
    app: &'a mut App,
) -> Result<&'a mut crate::volume3d::Scene, String> {
    let window = stage
        .tab
        .and_then(|t| app.features.volume3d.window_mut(t.1));
    let scene = window.and_then(|w| w.scene_mut());
    scene.ok_or_else(|| "no volume".into())
}

fn cpr_mut<'a>(stage: &Stage, app: &'a mut App) -> Result<&'a mut crate::cpr::Window, String> {
    let window = stage.tab.and_then(|t| app.features.cpr.window_mut(t.1));
    window.ok_or_else(|| "no window".into())
}

/// The path, with its middle point in all planes.
fn curve(stage: &Stage, app: &mut App, points: &[[f64; 3]]) -> Result<(), String> {
    let window = cpr_mut(stage, app)?;
    if !points.is_empty() && !window.curve.replace(points) {
        return Err("the path was refused".into());
    }
    let scene = window.planes.scene_mut().ok_or("no volume")?;
    match points.get(points.len() / 2) {
        Some(to) => {
            window.curve.select(scene, points.len() / 2);
            scene.apply(Move::MoveCrosshair { to: *to });
        }
        None => scene.reset(),
    }
    Ok(())
}

/// What the program has of the memory of the computer.
fn memory_mb() -> Option<f64> {
    timing::memory().map(|bytes| (bytes as f64 / 1e5).round() / 10.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drag(along: Along) -> Drag {
        Drag {
            steps: 4,
            seconds: 1.0,
            button: Button::Left,
            keys: vec![script::Key::Alt, script::Key::Shift],
            rests: None,
            from: From::Part([0.5, 0.5]),
            along,
        }
    }

    #[test]
    fn ways_of_the_pointer() {
        let (from, around) = (Pos2::new(10.0, 0.0), Pos2::ZERO);
        let line = drag(Along::Line {
            by: [3.0, 1.0],
            back: Some(2),
        });
        let x: Vec<f32> = way(&line, from, around).iter().map(|p| p.x).collect();
        assert_eq!(x, [13.0, 16.0, 13.0, 10.0]);
        let circle = way(&drag(Along::Circle { degrees: 90.0 }), from, around);
        assert!(circle[0].distance(Pos2::new(0.0, 10.0)) < 1e-4);
        assert!(circle[3].distance(from) < 1e-4);
        let outline = Along::Outline {
            radius: 5.0,
            degrees: 180.0,
        };
        let outline = way(&drag(outline), from, around);
        assert!(outline[0].distance(Pos2::new(20.0, 0.0)) < 1e-4);
        let keys = modifiers(&line);
        assert!(keys.alt && keys.shift && !keys.command);
    }
}
