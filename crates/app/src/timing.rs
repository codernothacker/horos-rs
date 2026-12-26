use std::collections::VecDeque;
use std::io::Write;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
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

/// For how long this thread has really run on a processor, in milliseconds. Windows counts in
/// steps of 16 ms.
#[cfg(windows)]
fn ran() -> Option<f64> {
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::Threading::{GetCurrentThread, GetThreadTimes};
    let mut times = [FILETIME::default(); 4];
    let [made, ended, system, user] = &mut times;
    // SAFETY: the handle is always that of this thread, and the four places outlive the call.
    let known = unsafe { GetThreadTimes(GetCurrentThread(), made, ended, system, user) };
    let ms = |t: FILETIME| {
        ((u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime)) as f64 / 1e4
    };
    (known != 0).then(|| ms(times[2]) + ms(times[3]))
}

#[cfg(target_os = "macos")]
fn ran() -> Option<f64> {
    #[repr(C)]
    #[derive(Default)]
    struct Time {
        seconds: i64,
        nanoseconds: i64,
    }
    unsafe extern "C" {
        fn clock_gettime(clock: i32, time: *mut Time) -> i32;
    }
    /// `CLOCK_THREAD_CPUTIME_ID`
    const OF_THREAD: i32 = 16;
    let mut time = Time::default();
    // SAFETY: a call of the C library with its own type, which outlives it.
    let known = unsafe { clock_gettime(OF_THREAD, &raw mut time) };
    (known == 0).then(|| time.seconds as f64 * 1e3 + time.nanoseconds as f64 / 1e6)
}

#[cfg(not(any(windows, target_os = "macos")))]
fn ran() -> Option<f64> {
    None
}

/// Finds out what a late frame waited for.
pub struct Witness {
    /// The longest time that a thread that only sleeps was late, in microseconds, since the
    /// last frame.
    late: Arc<AtomicU64>,
    ran: Option<f64>,
}

impl Witness {
    /// Of the calling thread. The other one ends with it.
    pub fn begin() -> Self {
        let late = Arc::new(AtomicU64::new(0));
        let shared = Arc::downgrade(&late);
        let sleeping = std::thread::Builder::new().name("flow-witness".into());
        // Without it there is nothing to say about the machine.
        let _ = sleeping.spawn(move || {
            const NAP: Duration = Duration::from_millis(5);
            loop {
                let began = Instant::now();
                std::thread::sleep(NAP);
                let late = began.elapsed().saturating_sub(NAP).as_micros() as u64;
                let Some(shared) = shared.upgrade() else {
                    return;
                };
                shared.fetch_max(late, Ordering::Relaxed);
            }
        });
        Self { late, ran: ran() }
    }

    /// Call once for each frame. How long this thread ran since the last call, and how late
    /// the sleeping thread was, in milliseconds.
    pub fn frame(&mut self) -> (Option<f64>, f64) {
        let now = ran();
        let before = std::mem::replace(&mut self.ran, now);
        let late = self.late.swap(0, Ordering::Relaxed) as f64 / 1e3;
        (now.zip(before).map(|(now, before)| now - before), late)
    }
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

    /// `plain_area_ms` as in [`crate::bench::plain_area`].
    pub fn of(software: bool, plain_area_ms: f64) -> Self {
        if !software {
            return Self::HARDWARE;
        }
        let by = Self::allowance(plain_area_ms);
        Self {
            image_ms: Self::SOFTWARE.image_ms * by,
            open_ms: Self::SOFTWARE.open_ms * by,
            gap_ms: Self::SOFTWARE.gap_ms * by,
        }
    }

    /// How much more or less time than usual an adapter that is a program may take. The computers
    /// of GitHub are not equally fast. A real fault still has to be found on a slow one.
    pub fn allowance(plain_area_ms: f64) -> f64 {
        /// What [`Self::SOFTWARE`] is made for. Of 14 jobs on GitHub, 11 took 70 to 100 ms and the
        /// others 5 to 6 ms.
        const USUAL_MS: f64 = 75.0;
        (plain_area_ms / USUAL_MS).clamp(0.7, 1.5)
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

    /// A frame that computes and one that waits for something are told apart.
    #[test]
    #[cfg(any(windows, target_os = "macos"))]
    fn a_thread_that_runs_differs_from_one_that_waits() {
        let mut witness = Witness::begin();
        std::thread::sleep(Duration::from_millis(200));
        let waited = witness.frame().0.unwrap();
        while witness.ran.zip(ran()).is_some_and(|(a, b)| b - a < 200.0) {
            std::hint::black_box(0);
        }
        let worked = witness.frame().0.unwrap();
        assert!(waited < 100.0 && worked >= 200.0, "{waited} {worked}");
    }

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
        // A slow computer may take longer, but a window that stands still is found on all.
        let slow = Limits::of(true, 95.0);
        assert_eq!(
            slow.check(&[(Action::Open, 4500.0); 9], &[1100.0; 9]),
            Ok(())
        );
        assert!(Limits::of(true, 75.0).check(&[], &[1100.0; 9]).is_err());
        for plain_area_ms in [0.0, 6.0, 75.0, 95.0, 1000.0, f64::INFINITY] {
            let limits = Limits::of(true, plain_area_ms);
            assert_eq!(limits.check(&[], &[600.0; 9]), Ok(()));
            assert!(limits.check(&[], &[1400.0; 3]).is_err());
            assert!(limits.check(&[(Action::Open, 8000.0); 3], &[]).is_err());
            assert!(limits.check(&[(Action::Image, 2300.0); 3], &[]).is_err());
        }
        // The speed of a real graphics card changes nothing.
        assert!(Limits::of(false, 95.0).check(&[], &[300.0; 3]).is_err());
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
