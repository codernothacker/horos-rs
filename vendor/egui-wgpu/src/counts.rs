//! Added for the viewer, see `vendor/README.md`.

use std::collections::BTreeMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};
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
    /// Milliseconds until the graphics card had finished everything up to a drawn frame, and
    /// up to one that was not drawn. The longest.
    pub drawn_ms: f64,
    pub skipped_ms: f64,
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
        self.skipped_ms = self.skipped_ms.max(later.skipped_ms);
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

/// Call after the work of a frame was given to the graphics card.
pub(crate) fn follow(queue: &wgpu::Queue, windows: usize, drawn: bool) {
    let begun = Instant::now();
    count(|c| c.windows = c.windows.max(windows));
    if drawn {
        let now = UNDER_WAY.fetch_add(1, Ordering::Relaxed) + 1;
        count(|c| {
            c.drawn += 1;
            c.most_under_way = c.most_under_way.max(now);
        });
    } else {
        count(|c| c.skipped += 1);
    }
    queue.on_submitted_work_done(move || {
        if drawn {
            UNDER_WAY.fetch_sub(1, Ordering::Relaxed);
        }
        let ms = begun.elapsed().as_secs_f64() * 1e3;
        count(|c| {
            let longest = if drawn {
                &mut c.drawn_ms
            } else {
                &mut c.skipped_ms
            };
            *longest = longest.max(ms);
        });
    });
}
