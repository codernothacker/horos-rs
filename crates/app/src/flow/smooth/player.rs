//! Gives inputs to the window at their times, as the system would, and notes when the adapter
//! has finished the frames.

use super::numbers::{Frame, Input};
use super::refresh::{Found, Refreshes};
use crate::tasks::lock;
use crate::timing;
use eframe::egui::{self, Event, Rect, ViewportId, pos2, vec2};
use eframe::egui_wgpu::{self, CallbackResources, ScreenDescriptor, wgpu};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Frames are asked for so often when there are no inputs, to see that all is done.
const HEARTBEAT: Duration = Duration::from_millis(50);
/// With no delay at all egui draws two frames. An event of the system asks for one.
const AT_ONCE: Duration = Duration::from_nanos(1);
/// How often the adapter is asked whether it has finished a frame.
const ASK: Duration = Duration::from_micros(200);

/// As when an event of the system arrives.
pub fn wake(ctx: &egui::Context) {
    ctx.request_repaint_after_for(AT_ONCE, ViewportId::ROOT);
}

/// Something for the window, and whether it is one of the inputs that are measured.
struct Planned {
    due: Instant,
    events: Vec<Event>,
    counts: bool,
}

#[derive(Default)]
struct State {
    planned: VecDeque<Planned>,
    /// Those that the window has taken.
    inputs: Vec<Input>,
    frames: Vec<Frame>,
    /// When the work on the next frame began.
    began: f64,
    /// How late the window was woken for each input, by the fault of the clock and not of the
    /// window.
    woken_late: Vec<f64>,
    /// Events of the real mouse and keyboard that were kept away.
    others: usize,
    refreshes: Option<Refreshes>,
    /// So long the UI thread sleeps in one frame, in the middle of the inputs.
    slow: Option<Duration>,
}

pub struct Player {
    start: Instant,
    state: Mutex<State>,
    ended: AtomicBool,
    /// Frames that the adapter has not finished.
    unfinished: AtomicU64,
}

fn player_id() -> egui::Id {
    egui::Id::unique("inputs of the flow")
}

fn kept_away(event: &Event) -> bool {
    matches!(
        event,
        Event::PointerMoved(_)
            | Event::MouseMoved(_)
            | Event::PointerButton { .. }
            | Event::PointerGone
            | Event::MouseWheel { .. }
            | Event::Zoom(_)
            | Event::Key { .. }
            | Event::Text(_)
            | Event::ModifiersChanged(_)
    )
}

/// Adds what is due to the input of the next frame. Until [`Player::end`], the real mouse and
/// keyboard are kept away from the window.
pub fn add_events(ctx: &egui::Context, input: &mut egui::RawInput) {
    let player = ctx.data(|d| d.get_temp::<Arc<Player>>(player_id()));
    if let Some(player) = player
        && !player.ended.load(Ordering::Acquire)
    {
        player.add_events(input);
    }
}

impl Player {
    /// From now on the window belongs to it.
    pub fn begin(ctx: &egui::Context, device: &wgpu::Device) -> Result<Arc<Self>, String> {
        let refreshes = Refreshes::begin();
        let player = Arc::new(Self {
            start: Instant::now(),
            state: Mutex::default(),
            ended: AtomicBool::new(false),
            unfinished: AtomicU64::new(0),
        });
        lock(&player.state).refreshes = Some(refreshes);
        ctx.data_mut(|d| d.insert_temp(player_id(), Arc::clone(&player)));
        timing::take_new_pictures();
        // wgpu only calls back when it is asked, and the next frame may be far away.
        let (asking, device) = (Arc::clone(&player), device.clone());
        let thread = std::thread::Builder::new().name("flow-pictures".into());
        let started = thread.spawn(move || {
            wake_in_time();
            while !asking.ended.load(Ordering::Acquire) {
                if asking.unfinished.load(Ordering::Acquire) > 0 {
                    let _ = device.poll(wgpu::PollType::Poll);
                }
                std::thread::sleep(ASK);
            }
        });
        started.map_err(|e| e.to_string())?;
        Ok(player)
    }

    /// Milliseconds since the start.
    pub fn now(&self) -> f64 {
        self.ms(Instant::now())
    }

    fn ms(&self, at: Instant) -> f64 {
        let ms = |d: Duration| d.as_secs_f64() * 1e3;
        match at.checked_duration_since(self.start) {
            Some(after) => ms(after),
            None => -ms(self.start - at),
        }
    }

    /// `after` the start. Those that do not count prepare something, or end it.
    pub fn plan(&self, after: Duration, events: Vec<Event>, counts: bool) {
        lock(&self.state).planned.push_back(Planned {
            due: self.start + after,
            events,
            counts,
        });
    }

    /// As soon as the window can.
    pub fn plan_now(&self, events: Vec<Event>) {
        self.plan(self.start.elapsed(), events, true);
    }

    /// The frame with the middle one of the inputs that are planned will take so much longer.
    /// This has to show in the numbers.
    pub fn slow_down(&self, ms: u64) {
        lock(&self.state).slow = Some(Duration::from_millis(ms));
    }

    /// Wakes the window for every input that is planned now, and later from time to time if it
    /// is to go `on`.
    pub fn run(self: &Arc<Self>, ctx: &egui::Context, on: bool) -> Result<(), String> {
        let times: Vec<Instant> = lock(&self.state).planned.iter().map(|p| p.due).collect();
        let (player, ctx) = (Arc::clone(self), ctx.clone());
        let thread = std::thread::Builder::new().name("flow-inputs".into());
        let started = thread.spawn(move || {
            wake_in_time();
            for due in times {
                sleep_until(due);
                let late = due.elapsed().as_secs_f64() * 1e3;
                lock(&player.state).woken_late.push(late);
                wake(&ctx);
            }
            while on && !player.ended.load(Ordering::Acquire) {
                std::thread::sleep(HEARTBEAT);
                wake(&ctx);
            }
        });
        started.map(drop).map_err(|e| e.to_string())
    }

    fn add_events(&self, input: &mut egui::RawInput) {
        let now = Instant::now();
        let mut state = lock(&self.state);
        state.began = self.ms(now);
        let before = input.events.len();
        input.events.retain(|e| !kept_away(e));
        state.others += before - input.events.len();
        while state.planned.front().is_some_and(|p| p.due <= now) {
            let Some(planned) = state.planned.pop_front() else {
                break;
            };
            input.events.extend(planned.events);
            if planned.counts {
                let due = self.ms(planned.due);
                // Whether it does is known when its frame is drawn.
                state.inputs.push(Input { due, counts: false });
            }
        }
        let half = state.inputs.len() > state.planned.len();
        if let Some(by) = state.slow.take_if(|_| half) {
            drop(state);
            std::thread::sleep(by);
        }
    }

    /// How many inputs the window has.
    pub fn given(&self) -> usize {
        lock(&self.state).inputs.len()
    }

    pub fn is_empty(&self) -> bool {
        lock(&self.state).planned.is_empty()
    }

    /// The last ones from here on asked for another picture.
    pub fn count_from(&self, first: usize) {
        for input in &mut lock(&self.state).inputs[first..] {
            input.counts = true;
        }
    }

    /// Notes a frame whose widgets are done. `look` says what it shows. When a tile or window
    /// has made a new picture for it, it is new as well.
    pub fn drawn(self: &Arc<Self>, ctx: &egui::Context, look: Frame) {
        let frame = {
            let mut state = lock(&self.state);
            let began = state.began;
            state.frames.push(Frame {
                began,
                done: f64::NAN,
                parts: timing::take_longest(),
                ..look
            });
            self.unfinished.fetch_add(1, Ordering::AcqRel);
            state.frames.len() - 1
        };
        let stamp = Stamp {
            player: Arc::clone(self),
            frame,
        };
        // The last one of the frame, so that all others are prepared before it.
        let layer = egui::LayerId::new(egui::Order::Debug, player_id());
        let place = Rect::from_min_size(pos2(0.0, 0.0), vec2(1.0, 1.0));
        ctx.layer_painter(layer)
            .add(egui_wgpu::Callback::new_paint_callback(place, stamp));
    }

    fn finished(&self, frame: usize) {
        let now = self.ms(Instant::now());
        let mut state = lock(&self.state);
        if let Some(frame) = state.frames.get_mut(frame) {
            frame.done = now;
        }
        // Frames before this one that did not end were never sent: the window was covered.
        let after = state.frames.len().saturating_sub(frame + 1);
        self.unfinished.store(after as u64, Ordering::Release);
    }

    /// All frames are finished, and since when there was no new picture.
    pub fn quiet_for(&self) -> Option<Duration> {
        if self.unfinished.load(Ordering::Acquire) > 0 {
            return None;
        }
        let state = lock(&self.state);
        let last = state.frames.iter().rev().find(|f| f.new);
        let since = last.map_or(0.0, |f| f.done);
        let ms = self.ms(Instant::now()) - since;
        Some(Duration::from_secs_f64(ms.max(0.0) / 1e3))
    }

    pub fn woken_late(&self) -> Vec<f64> {
        lock(&self.state).woken_late.clone()
    }

    /// Gives the window back, and says what happened.
    pub fn end(&self) -> (Vec<Input>, Vec<Frame>, Found, usize) {
        self.ended.store(true, Ordering::Release);
        let mut state = lock(&self.state);
        let mut frames = std::mem::take(&mut state.frames);
        // Frames that were never sent, for example while the window was covered.
        frames.retain(|f| f.done.is_finite());
        let refreshes = state.refreshes.take().map(|r| r.end(self.start));
        let inputs = std::mem::take(&mut state.inputs);
        (inputs, frames, refreshes.unwrap_or_default(), state.others)
    }
}

/// macOS lets most threads sleep longer than they asked for, to save power, but not those that
/// serve the user directly.
#[cfg(target_os = "macos")]
fn wake_in_time() {
    /// `QOS_CLASS_USER_INTERACTIVE`
    const CLASS: u32 = 0x21;
    unsafe extern "C" {
        fn pthread_set_qos_class_self_np(class: u32, relative: i32) -> i32;
    }
    // SAFETY: it only changes how the system treats this thread. When it fails, `woken_late`
    // shows it.
    unsafe { pthread_set_qos_class_self_np(CLASS, 0) };
}

#[cfg(not(target_os = "macos"))]
fn wake_in_time() {}

/// The system wakes a thread up to some milliseconds late.
fn sleep_until(due: Instant) {
    const EARLY: Duration = Duration::from_micros(1500);
    let left = due.saturating_duration_since(Instant::now());
    if left > EARLY {
        std::thread::sleep(left - EARLY);
    }
    while Instant::now() < due {
        std::hint::spin_loop();
    }
}

/// Draws nothing, and learns when the frame that it is in is finished.
struct Stamp {
    player: Arc<Player>,
    frame: usize,
}

impl egui_wgpu::CallbackTrait for Stamp {
    fn prepare(
        &self,
        _: &wgpu::Device,
        _: &wgpu::Queue,
        _: &ScreenDescriptor,
        encoder: &mut wgpu::CommandEncoder,
        _: &mut CallbackResources,
    ) -> Vec<wgpu::CommandBuffer> {
        let made = timing::take_new_pictures() > 0;
        if let Some(frame) = lock(&self.player.state).frames.get_mut(self.frame) {
            frame.new |= made;
        }
        let (player, frame) = (Arc::clone(&self.player), self.frame);
        encoder.on_submitted_work_done(move || player.finished(frame));
        Vec::new()
    }

    fn picture(&self) -> Option<u64> {
        Some(0)
    }

    fn paint(
        &self,
        _: egui::PaintCallbackInfo,
        _: &mut wgpu::RenderPass<'static>,
        _: &CallbackResources,
    ) {
    }
}
