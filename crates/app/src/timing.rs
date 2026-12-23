use std::collections::VecDeque;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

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
            // egui sleeps when nothing changes; that is not a slow frame.
            if gap < Duration::from_millis(500) {
                if self.recent.len() == KEEP {
                    self.recent.pop_front();
                }
                self.recent.push_back(gap.as_secs_f64() * 1e3);
            }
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

/// Milliseconds.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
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
