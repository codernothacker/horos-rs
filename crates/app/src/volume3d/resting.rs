//! The full picture when nothing moves: a thread hands it to the adapter.
//!
//! Between the frames of a window it took twice as long as the adapter needs for it, because each
//! of them draws the window again, and the adapter had half of its time for the picture.

use super::gpu::{Gfx, Part, caught};
use crate::tasks::lock;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};
use viewer_render::RenderError;

/// Work of the adapter that is handed out at once ...
const CHUNK: Duration = Duration::from_millis(8);
/// ... and how many of these it has. So it never waits, and a draft after an input waits for no
/// more than them.
const AHEAD: usize = 2;

/// A picture that is on its way. It ends when this is dropped.
pub(super) struct Resting(Arc<Shared>);

#[derive(Default)]
struct Shared {
    stop: AtomicBool,
    thousandths: AtomicU32,
    /// When all of its work is handed out.
    done: OnceLock<Result<(), RenderError>>,
    parts: std::sync::Mutex<Vec<Part>>,
}

impl Drop for Resting {
    fn drop(&mut self) {
        self.0.stop.store(true, Ordering::Relaxed);
    }
}

impl Resting {
    /// `kind` is that of the speed. Gives the parts back when there is no thread for them.
    pub fn start(gfx: &Arc<Gfx>, kind: usize, parts: Vec<Part>) -> Result<Self, Vec<Part>> {
        let shared = Arc::new(Shared::default());
        *lock(&shared.parts) = parts;
        let (state, ours) = (Arc::clone(&shared), Arc::clone(gfx));
        let thread = std::thread::Builder::new().name("3d-full".into());
        let started = thread.spawn(move || {
            let mut parts = std::mem::take(&mut *lock(&state.parts));
            let handed = caught(|| hand_out(&ours, kind, &mut parts, &state));
            *lock(&state.parts) = parts;
            if !state.stop.load(Ordering::Relaxed) {
                let _ = state.done.set(handed);
                ours.wake();
            }
        });
        match started {
            Ok(_) => Ok(Self(shared)),
            Err(_) => Err(std::mem::take(&mut *lock(&shared.parts))),
        }
    }

    pub fn done(&self) -> Option<&Result<(), RenderError>> {
        self.0.done.get()
    }

    /// 0 to 1.
    pub fn progress(&self) -> f64 {
        f64::from(self.0.thousandths.load(Ordering::Relaxed)) / 1e3
    }

    /// Those that the thread does not need any more.
    pub fn parts(&self) -> Vec<Part> {
        std::mem::take(&mut *lock(&self.0.parts))
    }
}

fn hand_out(gfx: &Gfx, kind: usize, parts: &mut [Part], state: &Shared) -> Result<(), RenderError> {
    // The last submission of each chunk, its samples, and when it was handed out.
    let mut waiting = VecDeque::new();
    let mut speed = gfx.speed(kind);
    let mut finished = Instant::now();
    loop {
        let (budget, piece) = gfx.chunk(kind, &mut speed, CHUNK, parts);
        let (mut handed, mut last) = (0, None);
        let begun = Instant::now();
        while handed < budget && !state.stop.load(Ordering::Relaxed) {
            let Some(part) = parts.iter_mut().find(|p| !p.is_done()) else {
                break;
            };
            let before = part.done();
            let left = budget - handed;
            let index = part
                .passes
                .submit_part(&gfx.device, &gfx.queue, left, piece)?;
            // A piece of a clear part has next to nothing.
            handed += (part.done() - before).max(1);
            last = index.or(last);
        }
        let of = |f: fn(&Part) -> u64| parts.iter().map(f).sum::<u64>();
        let part = of(Part::done) as f64 / of(Part::all).max(1) as f64;
        state
            .thousandths
            .store((part * 1e3) as u32, Ordering::Relaxed);
        if state.stop.load(Ordering::Relaxed) || parts.iter().all(Part::is_done) {
            gfx.learned(kind, speed);
            return Ok(());
        }
        waiting.extend(last.map(|index| (index, handed, begun)));
        if waiting.len() < AHEAD {
            continue;
        }
        if let Some((index, samples, begun)) = waiting.pop_front() {
            viewer_render::wait(&gfx.device, Some(index))?;
            let now = Instant::now();
            // Without the work before it.
            speed.learn(samples, now - finished.max(begun), true, &gfx.pace);
            finished = now;
        }
    }
}
