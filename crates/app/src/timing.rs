use std::collections::VecDeque;
use std::io::Write;
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::Instant;

/// Time between consecutive frames of one window.
#[derive(Default)]
pub struct FrameTimes {
    last: Option<Instant>,
    recent: VecDeque<f64>,
}

const KEEP: usize = 600;

impl FrameTimes {
    pub fn tick(&mut self) {
        let now = Instant::now();
        if let Some(last) = self.last.replace(now) {
            let gap = now - last;
            // egui sleeps when nothing changes, so a long gap need not be a slow frame. It is
            // kept all the same, because hiding it once hid windows that drew once a second.
            if self.recent.len() == KEEP {
                self.recent.pop_front();
            }
            self.recent.push_back(gap.as_secs_f64() * 1e3);
        }
    }

    pub fn latest(&self) -> Option<f64> {
        self.recent.back().copied()
    }

    pub fn summary(&self) -> Summary {
        Summary::of(self.recent.iter().copied())
    }
}

/// The longest single pieces of work on the UI thread, in milliseconds.
static LONGEST: Mutex<Vec<(&'static str, f64)>> = Mutex::new(Vec::new());

/// Remembers how long a piece of work held up the UI thread.
pub fn record(what: &'static str, ms: f64) {
    let mut longest = LONGEST.lock().unwrap_or_else(PoisonError::into_inner);
    match longest.iter_mut().find(|(name, _)| *name == what) {
        Some((_, worst)) => *worst = worst.max(ms),
        None => longest.push((what, ms)),
    }
}

pub fn timed<T>(what: &'static str, work: impl FnOnce() -> T) -> T {
    let started = Instant::now();
    let result = work();
    record(what, started.elapsed().as_secs_f64() * 1e3);
    result
}

/// What was recorded since the last call.
pub fn take_longest() -> Vec<(&'static str, f64)> {
    std::mem::take(&mut *LONGEST.lock().unwrap_or_else(PoisonError::into_inner))
}

/// Since the user closed the program.
static CLOSING: OnceLock<Instant> = OnceLock::new();

/// Says what of the end of the program is done, for whoever wonders what it waits for.
pub fn closing(what: &str) {
    let ms = CLOSING.get_or_init(Instant::now).elapsed().as_millis();
    // Nobody may read it.
    let _ = writeln!(std::io::stdout(), "closing: {what} after {ms} ms");
}

/// What a user expects of the picture after an input.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub enum Action {
    /// Another image, window, zoom or turn in an open series.
    Image,
    /// Opens or rearranges something: a study, a layout, a window, a search.
    Open,
}

/// Longest times in milliseconds that pass as undisturbed work.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize)]
pub struct Limits {
    image_ms: f64,
    open_ms: f64,
    gap_ms: f64,
}

/// More of these in one run are no accident.
const ACCIDENTS: usize = 2;

impl Limits {
    pub const HARDWARE: Self = Self {
        image_ms: 200.0,
        open_ms: 1000.0,
        gap_ms: 250.0,
    };

    /// An allowance for adapters that are programs. On GitHub's Windows machine one frame
    /// without a slab takes 200 to 300 ms (run 51460875445). An input waits for the two
    /// frames that the swap chain holds at most, and then for its own. Making a window and
    /// its first frame takes about a second there. Frames that pile up are still found:
    /// they add 300 ms with each input.
    pub const SOFTWARE: Self = Self {
        image_ms: 1500.0,
        open_ms: 4000.0,
        gap_ms: 900.0,
    };

    pub fn of(software: bool) -> Self {
        if software {
            Self::SOFTWARE
        } else {
            Self::HARDWARE
        }
    }

    /// What a user would notice: pictures that come late after an input, or a program that
    /// stops again and again. `inputs` are times from an input to the first picture of its
    /// result, which may be a draft that is marked as one. `gaps` are times between frames of
    /// views without a slab.
    pub fn check(&self, inputs: &[(Action, f64)], gaps: &[f64]) -> Result<(), String> {
        for (action, limit, what) in [
            (Action::Image, self.image_ms, "changes of an image"),
            (Action::Open, self.open_ms, "studies, layouts or windows"),
        ] {
            let times = inputs.iter().filter(|i| i.0 == action).map(|i| i.1);
            let late: Vec<f64> = times.filter(|ms| *ms > limit).collect();
            if late.len() > ACCIDENTS {
                return Err(format!(
                    "{} {what} took more than {limit} ms to appear: {late:.0?}",
                    late.len()
                ));
            }
        }
        let long: Vec<f64> = gaps.iter().copied().filter(|g| *g > self.gap_ms).collect();
        if long.len() > ACCIDENTS {
            return Err(format!(
                "{} frames came more than {} ms after the one before: {long:.0?}",
                long.len(),
                self.gap_ms
            ));
        }
        Ok(())
    }
}

/// Milliseconds.
#[derive(Clone, Copy, Debug, Default, PartialEq, serde::Serialize)]
pub struct Summary {
    pub count: usize,
    /// The least disturbed by other work on the machine.
    pub min: f64,
    pub median: f64,
    pub p95: f64,
    pub max: f64,
}

impl Summary {
    pub fn of(values: impl Iterator<Item = f64>) -> Self {
        let mut v: Vec<f64> = values.collect();
        v.sort_by(f64::total_cmp);
        let at = |q: f64| v.get((v.len() as f64 * q) as usize).copied();
        Self {
            count: v.len(),
            min: at(0.0).unwrap_or(0.0),
            median: at(0.5).unwrap_or(0.0),
            p95: at(0.95).unwrap_or(0.0),
            max: v.last().copied().unwrap_or(0.0),
        }
    }
}

impl std::fmt::Display for Summary {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(
            f,
            "min {:.2} ms, median {:.2} ms, p95 {:.2} ms, max {:.2} ms, n={}",
            self.min, self.median, self.p95, self.max, self.count
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Inputs at a steady pace, as when a wheel is turned, on an adapter that needs `frame`
    /// milliseconds for each picture, with at most `queue` pictures waiting.
    fn times_of(frame: f64, queue: usize, count: usize) -> Vec<(Action, f64)> {
        let at = |i: usize| (Action::Image, frame * i.min(queue) as f64 + frame);
        (0..count).map(at).collect()
    }

    #[test]
    fn late_pictures_are_found() {
        let (hw, sw) = (Limits::HARDWARE, Limits::SOFTWARE);
        assert_eq!(hw.check(&times_of(16.0, 2, 60), &[]), Ok(()));
        // Slow, but in step with the input.
        assert_eq!(sw.check(&times_of(300.0, 2, 60), &[]), Ok(()));
        // Not slower per frame, but without a limit for the queue.
        assert!(sw.check(&times_of(300.0, 60, 60), &[]).is_err());
        assert!(hw.check(&times_of(16.0, 60, 60), &[]).is_err());
        // The allowance is for software only.
        assert!(hw.check(&times_of(300.0, 2, 60), &[]).is_err());
        let opened = [(Action::Open, 900.0); 5];
        assert_eq!(hw.check(&opened, &[]), Ok(()));
        assert!(hw.check(&[(Action::Open, 1100.0); 3], &[]).is_err());
    }

    #[test]
    fn repeated_long_gaps_are_found() {
        let gaps = [16.0, 1001.0, 999.0, 16.0, 1500.0];
        for limits in [Limits::HARDWARE, Limits::SOFTWARE] {
            assert!(limits.check(&[], &gaps).is_err());
            assert_eq!(limits.check(&[], &gaps[..4]), Ok(()));
        }
        assert!(Limits::HARDWARE.check(&[], &[300.0; 3]).is_err());
        assert_eq!(Limits::SOFTWARE.check(&[], &[300.0; 60]), Ok(()));
    }

    #[test]
    fn summary_of_known_values() {
        let s = Summary::of((1..=100).map(f64::from));
        assert_eq!(
            (s.count, s.min, s.median, s.p95, s.max),
            (100, 1.0, 51.0, 96.0, 100.0)
        );
        assert_eq!(Summary::of(std::iter::empty()), Summary::default());
    }
}
