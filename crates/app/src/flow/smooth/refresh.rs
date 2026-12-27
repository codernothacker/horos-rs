//! When the screen shows another picture. What is drawn between two of these moments is never
//! seen when more follows before the second one.
//!
//! macOS can tell wrong times while a window hands over pictures without waiting for the
//! refresh. Nothing is drawn for a moment before and after what is measured, so that the
//! refreshes between can be counted, and both are given.

use std::time::{Duration, Instant};

/// Nothing is drawn for so long.
const QUIET: Duration = Duration::from_millis(400);
/// So many refreshes in a row have to be even, at the end of a quiet moment.
#[cfg(any(target_os = "macos", test))]
const EVEN: usize = 12;
/// By how many milliseconds a time between two can differ from the others.
#[cfg(any(target_os = "macos", test))]
const UNEVEN: f64 = 0.1;
/// By how many the refreshes after what is measured can differ from those that are counted.
#[cfg(any(target_os = "macos", test))]
const APART: f64 = 1.0;

/// Notes the refreshes from [`Refreshes::begin`] on.
pub struct Refreshes(Option<system::Clock>);

/// In milliseconds after the start.
#[derive(Default)]
pub struct Found {
    /// Counted. Empty when they are not known for certain.
    pub refreshes: Vec<f64>,
    /// As the system told them, where it tells each one.
    pub told: Vec<f64>,
}

impl Refreshes {
    /// Holds the thread that draws for a moment.
    pub fn begin() -> Self {
        let clock = system::Clock::begin();
        if clock.is_some() {
            std::thread::sleep(QUIET);
        }
        Self(clock)
    }

    /// Holds the thread that draws for a moment. None are known when the system does not tell
    /// them, for example without a screen.
    pub fn end(self, start: Instant) -> Found {
        if self.0.is_some() {
            std::thread::sleep(QUIET);
        }
        let found = self.0.map(|clock| clock.end(start));
        found.unwrap_or_default()
    }
}

/// Every one from the start to `now`, when only the last one is known.
#[cfg(any(windows, test))]
fn counted_back(last: f64, period: f64, now: f64) -> Vec<f64> {
    // Slower than 10 Hz or faster than 1000 Hz is no screen.
    if !(1.0..=100.0).contains(&period) {
        return Vec::new();
    }
    let first = last - (last / period).floor() * period;
    let count = ((now - first) / period).floor().max(0.0) as usize + 1;
    (0..count).map(|i| first + period * i as f64).collect()
}

/// The last one of an even row at the end of `told`, and the time between two.
#[cfg(any(target_os = "macos", test))]
fn even_end(told: &[f64]) -> Option<(f64, f64)> {
    let row = &told[told.len().checked_sub(EVEN + 1)?..];
    let (first, last) = (row[0], row[EVEN]);
    let period = (last - first) / EVEN as f64;
    let mut gaps = row.windows(2).map(|w| w[1] - w[0]);
    let even = gaps.all(|g| (g - period).abs() < UNEVEN);
    (even && (1.0..=100.0).contains(&period)).then_some((last, period))
}

/// Counts from the quiet moment before to the one after what was measured. `None` when one of
/// them was not quiet or the two do not agree.
#[cfg(any(target_os = "macos", test))]
fn counted_between(before: &[f64], told: &[f64]) -> Option<Vec<f64>> {
    let (first, period) = even_end(before)?;
    let (last, after) = even_end(told)?;
    let count = ((last - first) / period).round();
    let apart = (last - first - count * period).abs();
    if count < 1.0 || apart > APART || (after - period).abs() > UNEVEN {
        return None;
    }
    let period = (last - first) / count;
    let all = (0..=count as usize).map(|i| first + period * i as f64);
    Some(all.collect())
}

#[cfg(target_os = "macos")]
mod system {
    use super::{Found, counted_between};
    use crate::tasks::lock;
    use std::ffi::c_void;
    use std::sync::Mutex;
    use std::time::Instant;

    type Callback = unsafe extern "C" fn(
        *mut c_void,
        *const u64,
        *const u64,
        u64,
        *mut u64,
        *mut c_void,
    ) -> i32;

    #[link(name = "CoreVideo", kind = "framework")]
    unsafe extern "C" {
        fn CVDisplayLinkCreateWithActiveCGDisplays(link: *mut *mut c_void) -> i32;
        fn CVDisplayLinkSetOutputCallback(link: *mut c_void, f: Callback, data: *mut c_void)
        -> i32;
        fn CVDisplayLinkStart(link: *mut c_void) -> i32;
        fn CVDisplayLinkStop(link: *mut c_void) -> i32;
        fn CVDisplayLinkRelease(link: *mut c_void);
    }

    #[repr(C)]
    #[derive(Default)]
    struct Timebase {
        number: u32,
        of: u32,
    }

    unsafe extern "C" {
        fn mach_absolute_time() -> u64;
        fn mach_timebase_info(info: *mut Timebase) -> i32;
    }

    pub struct Clock {
        link: *mut c_void,
        /// In ticks of the computer. The link holds a pointer to it, so that it is never
        /// given back: it is small, and the link may still call once after its end.
        ticks: &'static Mutex<Vec<u64>>,
    }

    // SAFETY: a display link may be stopped and released by any thread.
    unsafe impl Send for Clock {}

    /// Called by a thread of the system for every refresh.
    unsafe extern "C" fn note(
        _: *mut c_void,
        _: *const u64,
        shown: *const u64,
        _: u64,
        _: *mut u64,
        data: *mut c_void,
    ) -> i32 {
        /// `hostTime` in a `CVTimeStamp`, after two numbers of 32 bits and one of 64.
        const HOST_TIME: usize = 2;
        // SAFETY: the system gives a whole `CVTimeStamp`, and `data` is what `begin` gave.
        let (at, ticks) = unsafe { (*shown.add(HOST_TIME), &*data.cast::<Mutex<Vec<u64>>>()) };
        lock(ticks).push(at);
        0
    }

    impl Clock {
        pub fn begin() -> Option<Self> {
            let mut link = std::ptr::null_mut();
            // SAFETY: the place is there for the call.
            let made = unsafe { CVDisplayLinkCreateWithActiveCGDisplays(&mut link) };
            if made != 0 || link.is_null() {
                return None;
            }
            let ticks: &'static Mutex<Vec<u64>> = Box::leak(Box::default());
            let data = std::ptr::from_ref(ticks).cast_mut().cast();
            let clock = Self { link, ticks };
            // SAFETY: the link was made and lives until `drop`, and `data` lives for ever.
            let runs = unsafe {
                CVDisplayLinkSetOutputCallback(link, note, data) == 0
                    && CVDisplayLinkStart(link) == 0
            };
            runs.then_some(clock)
        }

        pub fn end(self, start: Instant) -> Found {
            let mut base = Timebase::default();
            // SAFETY: two calls of the system without conditions.
            let now = unsafe {
                mach_timebase_info(&mut base);
                mach_absolute_time()
            };
            let ms = start.elapsed().as_secs_f64() * 1e3;
            let ms_of_ticks = f64::from(base.number) / f64::from(base.of.max(1)) / 1e6;
            let ticks = std::mem::take(&mut *lock(self.ticks));
            let after = |t: &u64| ms + (*t as f64 - now as f64) * ms_of_ticks;
            let told: Vec<f64> = ticks.iter().map(after).collect();
            let before = &told[..told.partition_point(|t| *t < 0.0)];
            Found {
                refreshes: counted_between(before, &told).unwrap_or_default(),
                told,
            }
        }
    }

    impl Drop for Clock {
        fn drop(&mut self) {
            // SAFETY: made in `begin`, and not used after this.
            unsafe {
                CVDisplayLinkStop(self.link);
                CVDisplayLinkRelease(self.link);
            }
        }
    }
}

#[cfg(windows)]
mod system {
    use super::Found;
    use std::time::Instant;
    use windows_sys::Win32::Graphics::Dwm::{DWM_TIMING_INFO, DwmGetCompositionTimingInfo};
    use windows_sys::Win32::System::Performance::{
        QueryPerformanceCounter, QueryPerformanceFrequency,
    };

    /// The system tells the last refresh and the time between two.
    pub struct Clock;

    impl Clock {
        pub fn begin() -> Option<Self> {
            Some(Self)
        }

        pub fn end(self, start: Instant) -> Found {
            let mut info = DWM_TIMING_INFO {
                cbSize: size_of::<DWM_TIMING_INFO>() as u32,
                ..Default::default()
            };
            let (mut now, mut a_second) = (0, 0);
            // SAFETY: the places are there for the whole call, and the size is right.
            let failed = unsafe {
                QueryPerformanceCounter(&mut now);
                QueryPerformanceFrequency(&mut a_second);
                DwmGetCompositionTimingInfo(std::ptr::null_mut(), &mut info)
            };
            if failed != 0 || a_second <= 0 {
                return Found::default();
            }
            let ms = start.elapsed().as_secs_f64() * 1e3;
            let ticks = 1e3 / a_second as f64;
            let (last, period) = (info.qpcVBlank, info.qpcRefreshPeriod);
            let last = ms + (last as f64 - now as f64) * ticks;
            Found {
                refreshes: super::counted_back(last, period as f64 * ticks, ms),
                told: Vec::new(),
            }
        }
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
mod system {
    pub struct Clock;

    impl Clock {
        pub fn begin() -> Option<Self> {
            None
        }

        pub fn end(self, _: std::time::Instant) -> super::Found {
            super::Found::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn from_the_last_one_back() {
        assert_eq!(
            counted_back(25.0, 10.0, 47.0),
            [5.0, 15.0, 25.0, 35.0, 45.0]
        );
        assert_eq!(counted_back(25.0, 10.0, 26.0), [5.0, 15.0, 25.0]);
        // No screen.
        assert!(counted_back(25.0, 0.0, 47.0).is_empty());
    }

    fn even(from: f64, count: usize) -> Vec<f64> {
        (0..count).map(|i| from + 10.0 * i as f64).collect()
    }

    #[test]
    fn counted_through_times_that_are_wrong() {
        let before = even(-200.0, 20);
        let mut told = before.clone();
        // Twice as many as there are.
        told.extend((0..100).map(|i| 3.0 + 5.3 * f64::from(i)));
        // An even row, but faster than before.
        assert!(counted_between(&before, &told[..60]).is_none());
        told.extend(even(540.0, 14));
        let found = counted_between(&before, &told).unwrap();
        assert_eq!(found.len(), 69);
        assert!(found.windows(2).all(|w| (w[1] - w[0] - 10.0).abs() < 1e-6));

        let mut moved = before.clone();
        moved.extend(even(543.0, 14));
        assert!(counted_between(&before, &moved).is_none());
        assert!(counted_between(&before[..5], &told).is_none());
    }

    /// Without a screen there are none.
    #[test]
    fn refreshes_follow_each_other() {
        let refreshes = Refreshes::begin();
        let start = Instant::now();
        std::thread::sleep(std::time::Duration::from_millis(300));
        let found = refreshes.end(start).refreshes;
        assert!(found.windows(2).all(|w| w[1] > w[0]), "{found:?}");
        assert!(
            found.iter().all(|t| (-1000.0..5000.0).contains(t)),
            "{found:?}"
        );
    }
}
