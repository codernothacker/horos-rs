//! Added for the viewer, see `vendor/README.md`.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

/// What became of the frames of all windows.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Counts {
    pub drawn: u32,
    /// Nothing in them was new.
    pub skipped: u32,
    /// The system gave no place to draw them.
    pub without_place: u32,
    /// Why a frame was drawn.
    pub because: BTreeMap<&'static str, u32>,
    /// After what nobody knew any more what a window shows.
    pub forgotten: BTreeMap<&'static str, u32>,
    /// The most at once.
    pub windows: usize,
    /// Drawn frames that the graphics card had not finished, with the new one.
    pub most_under_way: u32,
    /// Milliseconds until the graphics card had finished a drawn frame. The longest.
    pub drawn_ms: f64,
    /// Milliseconds that frames waited for the ones before.
    pub waited_ms: f64,
}

impl Counts {
    /// Of a time that follows this one.
    pub fn add(&mut self, later: Self) {
        self.drawn += later.drawn;
        self.skipped += later.skipped;
        self.without_place += later.without_place;
        for (all, more) in [
            (&mut self.because, later.because),
            (&mut self.forgotten, later.forgotten),
        ] {
            for (why, count) in more {
                *all.entry(why).or_default() += count;
            }
        }
        self.windows = self.windows.max(later.windows);
        self.most_under_way = self.most_under_way.max(later.most_under_way);
        self.drawn_ms = self.drawn_ms.max(later.drawn_ms);
        self.waited_ms += later.waited_ms;
    }
}

static COUNTS: Mutex<Option<Counts>> = Mutex::new(None);
static UNDER_WAY: AtomicU32 = AtomicU32::new(0);

pub fn count(change: impl FnOnce(&mut Counts)) {
    let mut counts = COUNTS.lock().unwrap_or_else(|e| e.into_inner());
    change(counts.get_or_insert_default());
}

/// Since the last call.
pub fn take() -> Counts {
    let mut counts = COUNTS.lock().unwrap_or_else(|e| e.into_inner());
    counts.take().unwrap_or_default()
}

/// A drawn frame, until the graphics card has finished it. The message about that comes on any
/// thread that waits for work of its own, which may be slow to pass it on.
#[derive(Clone, Debug, Default)]
pub(crate) struct Followed(Arc<AtomicBool>);

impl Followed {
    /// Counts once, whoever knows it first.
    pub fn ended(&self) {
        if !self.0.swap(true, Ordering::Relaxed) {
            UNDER_WAY.fetch_sub(1, Ordering::Relaxed);
        }
    }
}

/// Call after the work of a drawn frame was given to the graphics card.
pub(crate) fn follow(queue: &wgpu::Queue, windows: usize) -> Followed {
    let begun = Instant::now();
    let now = UNDER_WAY.fetch_add(1, Ordering::Relaxed) + 1;
    count(|c| {
        c.drawn += 1;
        c.windows = c.windows.max(windows);
        c.most_under_way = c.most_under_way.max(now);
    });
    let frame = Followed::default();
    let same = frame.clone();
    queue.on_submitted_work_done(move || {
        same.ended();
        let ms = begun.elapsed().as_secs_f64() * 1e3;
        count(|c| c.drawn_ms = c.drawn_ms.max(ms));
    });
    frame
}
