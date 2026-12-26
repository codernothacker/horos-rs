//! When the screen shows another picture. What is drawn between two of these moments is never
//! seen when more follows before the second one.

use std::time::Instant;

/// Notes the refreshes from [`Refreshes::begin`] on.
pub struct Refreshes(Option<system::Clock>);

impl Refreshes {
    pub fn begin() -> Self {
        Self(system::Clock::begin())
    }

    /// In milliseconds after `start`. None are known when the system does not tell them, for
    /// example without a screen.
    pub fn end(self, start: Instant) -> Vec<f64> {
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

#[cfg(target_os = "macos")]
mod system {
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

        pub fn end(self, start: Instant) -> Vec<f64> {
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
            ticks.iter().map(after).collect()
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

        pub fn end(self, start: Instant) -> Vec<f64> {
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
                return Vec::new();
            }
            let ms = start.elapsed().as_secs_f64() * 1e3;
            let ticks = 1e3 / a_second as f64;
            let (last, period) = (info.qpcVBlank, info.qpcRefreshPeriod);
            let last = ms + (last as f64 - now as f64) * ticks;
            super::counted_back(last, period as f64 * ticks, ms)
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

        pub fn end(self, _: std::time::Instant) -> Vec<f64> {
            Vec::new()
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

    /// Without a screen there are none.
    #[test]
    fn refreshes_follow_each_other() {
        let start = Instant::now();
        let refreshes = Refreshes::begin();
        std::thread::sleep(std::time::Duration::from_millis(300));
        let found = refreshes.end(start);
        assert!(found.windows(2).all(|w| w[1] > w[0]), "{found:?}");
        assert!(
            found.iter().all(|t| (-200.0..5000.0).contains(t)),
            "{found:?}"
        );
    }
}
