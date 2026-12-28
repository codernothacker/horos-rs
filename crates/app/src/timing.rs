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

/// Pictures that were prepared for the adapter because something in them had changed.
static NEW_PICTURES: AtomicU64 = AtomicU64::new(0);

/// A tile or a view is drawn differently from now on. Gives a number that no other picture has.
pub fn note_new_picture() -> u64 {
    static NUMBER: AtomicU64 = AtomicU64::new(1);
    NEW_PICTURES.fetch_add(1, Ordering::Relaxed);
    NUMBER.fetch_add(1, Ordering::Relaxed)
}

/// Since the last call.
pub fn take_new_pictures() -> u64 {
    NEW_PICTURES.swap(0, Ordering::Relaxed)
}

/// Bytes of the main memory that belong to this program alone, as the system counts them.
#[cfg(windows)]
pub fn memory() -> Option<u64> {
    use windows_sys::Win32::System::ProcessStatus::{
        GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX,
    };
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let mut found = PROCESS_MEMORY_COUNTERS_EX::default();
    let size = size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
    let place = (&raw mut found).cast::<PROCESS_MEMORY_COUNTERS>();
    // SAFETY: the handle is always that of this program, and the place has the size it says.
    let known = unsafe { GetProcessMemoryInfo(GetCurrentProcess(), place, size) };
    (known != 0).then_some(found.PrivateUsage as u64)
}

#[cfg(target_os = "macos")]
pub fn memory() -> Option<u64> {
    /// After the identifier, which takes the place of two numbers, and seven others.
    const FOOTPRINT: usize = 9;
    /// `RUSAGE_INFO_V0`
    const VERSION: i32 = 0;
    unsafe extern "C" {
        fn proc_pid_rusage(pid: i32, version: i32, place: *mut u64) -> i32;
    }
    let mut found = [0_u64; 32];
    let pid = std::process::id() as i32;
    // SAFETY: a call of the C library, whose first version writes 96 bytes.
    let failed = unsafe { proc_pid_rusage(pid, VERSION, found.as_mut_ptr()) };
    (failed == 0).then_some(found[FOOTPRINT])
}

#[cfg(not(any(windows, target_os = "macos")))]
pub fn memory() -> Option<u64> {
    None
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
    /// Of the middle one of all changes of an image.
    image_median_ms: f64,
}

/// Frames of one window that the adapter may have at once.
const UNDER_WAY: u32 = 2;

/// Frames in a second that one window may draw although nothing in it changes.
const STILL: f64 = 20.0;

/// `most` drawn frames were given to the adapter at once by so many windows. A frame counts
/// until the message about its end is there. With every frame drawn, one more than possible was
/// seen. Probably another thread had taken the message and not passed it on yet; that is not
/// proven. So one more is no fault. In a flood there are hundreds.
pub fn check_under_way(most: u32, windows: usize) -> Result<(), String> {
    let limit = UNDER_WAY * windows as u32 + 1;
    if most > limit {
        return Err(format!(
            "{most} frames were given to the adapter at once, and not {limit} at most"
        ));
    }
    Ok(())
}

/// So many frames were drawn in this time, in which nothing changed.
pub fn check_still(drawn: u32, seconds: f64, windows: usize) -> Result<(), String> {
    // There are only whole frames.
    let limit = (STILL * seconds * windows as f64).ceil();
    if f64::from(drawn) > limit.max(2.0 * windows as f64) {
        return Err(format!(
            "{drawn} frames were drawn in {seconds:.1} s, and nothing had changed"
        ));
    }
    Ok(())
}

/// More of these in one run are no accident.
const ACCIDENTS: usize = 2;

impl Limits {
    pub const HARDWARE: Self = Self {
        image_ms: 200.0,
        open_ms: 1000.0,
        gap_ms: 250.0,
        image_median_ms: 200.0,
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
        image_median_ms: 1000.0,
    };

    /// For images and windows without anything three-dimensional, on an adapter that needs so
    /// many milliseconds for one plain area over a window. GitHub's computers need 6 or 72 to
    /// 96. In 13 runs there, the middle change of an image took up to 57 ms on the fast ones
    /// and up to 259 ms on the others, and no window or layout more than 138 and 1187 ms.
    pub fn at_speed(self, plain_area_ms: f64) -> Self {
        Self {
            image_median_ms: self.image_median_ms.min(60.0 + 5.0 * plain_area_ms),
            open_ms: self.open_ms.min(500.0 + 15.0 * plain_area_ms),
            ..self
        }
    }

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
            image_median_ms: Self::SOFTWARE.image_median_ms * by,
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
        let images = inputs.iter().filter(|i| i.0 == Action::Image);
        let images = Summary::of(images.map(|i| i.1));
        if images.count >= 10 && images.median > self.image_median_ms {
            return Err(format!(
                "half of the changes of an image took more than {:.0} ms to appear",
                images.median
            ));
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
    use eframe::egui::{Color32, Rect, epaint, pos2, vec2};
    use eframe::egui_wgpu::unchanged::{Shown, Window};
    use eframe::egui_wgpu::{Callback, CallbackResources, CallbackTrait, wgpu};
    use epaint::{ClippedPrimitive, Mesh, PaintCallbackInfo, Primitive};

    struct Drawn(Option<u64>);

    impl CallbackTrait for Drawn {
        fn paint(
            &self,
            _: PaintCallbackInfo,
            _: &mut wgpu::RenderPass<'static>,
            _: &CallbackResources,
        ) {
        }

        fn picture(&self) -> Option<u64> {
            self.0
        }
    }

    /// Text and a picture over it.
    fn frame(text: Color32, picture: Option<u64>, left: f32) -> Vec<ClippedPrimitive> {
        let all = Rect::from_min_size(pos2(0.0, 0.0), vec2(100.0, 100.0));
        let mut mesh = Mesh::default();
        mesh.add_colored_rect(all, text);
        let place = all.translate(vec2(left, 0.0));
        let picture = Callback::new_paint_callback(place, Drawn(picture));
        [Primitive::Mesh(mesh), Primitive::Callback(picture)]
            .map(|primitive| ClippedPrimitive {
                clip_rect: all,
                primitive,
            })
            .into()
    }

    #[test]
    fn only_frames_of_the_program_itself_wait() {
        use eframe::pace::{BETWEEN, Pace};
        let (mut pace, start) = (Pace::default(), Instant::now());
        let ms = |n| start + Duration::from_millis(n);
        assert_eq!(pace.at(&1, ms(0)), ms(0));
        pace.begins(1, ms(0));
        assert_eq!(pace.at(&1, ms(1)), ms(0) + BETWEEN);
        assert_eq!(pace.at(&1, ms(50)), ms(50), "later is not made earlier");
        assert_eq!(pace.at(&2, ms(1)), ms(1), "another window");

        // A program that wants the next frame as soon as one begins.
        let (mut now, mut frames) = (ms(0), 0);
        while now < ms(1000) {
            pace.begins(1, now);
            now = pace.at(&1, now);
            frames += 1;
        }
        assert_eq!(frames, 250);
    }

    /// Without a limit, an adapter that needs 50 ms for each frame would be 12 s behind.
    #[test]
    fn frames_do_not_pile_up() {
        use eframe::egui_wgpu::under_way::{MOST, UnderWay};
        const NEEDS: u64 = 50;
        let (mut under_way, mut now, mut last) = (UnderWay::default(), 0_u64, 0_u64);
        let mut ends = Vec::new();
        for _ in 0..250 {
            now += 4;
            under_way.make_room(|end: u64| now = now.max(end));
            last = last.max(now) + NEEDS;
            under_way.add(last);
            ends.push(last);
            let at_once = ends.iter().filter(|end| **end > now).count();
            assert!(at_once <= MOST, "{at_once}");
        }
        // It is not held back more than needed either.
        assert_eq!(last, 4 + 250 * NEEDS);
        // Finished frames are waited for in vain, but not again.
        let mut waits = 0;
        under_way.make_room(|_| waits += 1);
        under_way.make_room(|_| waits += 1);
        assert_eq!(waits, 1);
    }

    /// Between two frames the device may be lost. The next one finds that out in order.
    #[test]
    fn waiting_for_a_frame_survives_a_lost_device() {
        use eframe::egui_wgpu::under_way::{finish, look, wait};
        use viewer_render::wgpu::{self, PollError};
        // As wgpu does it when the driver was reset.
        for in_pieces in [false, true] {
            wait::<()>(Duration::from_secs(60), in_pieces, |_| {
                panic!("made by the test: Error in Device::poll: Parent device is lost")
            });
        }
        // With OpenGL the others have a turn in between, and it ends.
        let mut asked = 0;
        wait::<()>(Duration::from_millis(40), true, |timeout| {
            asked += 1;
            assert!(timeout <= Duration::from_millis(1));
            Err(PollError::Timeout)
        });
        assert!(asked > 1);
        let mut asked = 0;
        wait::<()>(Duration::from_millis(40), false, |timeout| {
            asked += 1;
            assert_eq!(timeout, Duration::from_millis(40));
            Err(PollError::Timeout)
        });
        assert_eq!(asked, 1);
        // And a real one.
        let adapter =
            pollster::block_on(wgpu::Instance::default().request_adapter(&Default::default()));
        let Ok(adapter) = adapter else {
            return;
        };
        let (device, queue) =
            pollster::block_on(adapter.request_device(&Default::default())).unwrap();
        let frame = queue.submit([]);
        device.destroy();
        finish(&device, &frame);
        look(&device);
        assert!(viewer_render::is_lost(&device));
    }

    #[test]
    fn only_frames_with_something_new_are_drawn() {
        const RED: Color32 = Color32::RED;
        let window = Window {
            size: [200, 200],
            pixels_per_point: 2.0,
            clear_color: [0.0; 4],
        };
        let (mut shown, now) = (Shown::default(), Instant::now());
        let one = || frame(RED, Some(1), 0.0);
        assert!(!shown.is(&window, &one(), now), "nothing is shown yet");
        shown.set(window, &one(), now);
        assert!(shown.is(&window, &one(), now));

        // Another tile in the same place has another picture, although it was prepared before.
        assert!(!shown.is(&window, &frame(RED, Some(2), 0.0), now));
        assert!(!shown.is(&window, &frame(Color32::BLUE, Some(1), 0.0), now));
        assert!(!shown.is(&window, &frame(RED, Some(1), 0.5), now));
        assert!(!shown.is(&window, &one()[..1], now));
        assert!(!shown.is(&window, &frame(RED, None, 0.0), now));
        let larger = Window {
            size: [201, 200],
            ..window
        };
        assert!(!shown.is(&larger, &one(), now));
        // In case the system has lost it.
        assert!(!shown.is(&window, &one(), now + Duration::from_secs(2)));

        // A callback that does not know what it draws is drawn each time.
        shown.set(window, &frame(RED, None, 0.0), now);
        assert!(!shown.is(&window, &frame(RED, None, 0.0), now));
        shown.set(window, &one(), now);
        shown.forget();
        assert!(!shown.is(&window, &one(), now));
    }

    #[test]
    #[cfg(any(windows, target_os = "macos"))]
    fn memory_that_is_used_is_counted() {
        let grows = || {
            let before = memory().unwrap();
            let used = vec![1_u8; 200 << 20];
            let after = memory().unwrap();
            assert!(std::hint::black_box(&used)[used.len() - 1] == 1);
            assert!(after < 1 << 36, "{after}");
            after > before + (100 << 20)
        };
        // Other tests can give as much back at the same moment, but not each time.
        let again = || {
            std::thread::sleep(Duration::from_millis(200));
            grows()
        };
        assert!(grows() || (0..20).any(|_| again()));
    }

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
    fn a_flood_of_frames_is_found() {
        assert_eq!(check_under_way(3, 1), Ok(()));
        assert!(check_under_way(4, 1).is_err());
        assert_eq!(check_under_way(5, 2), Ok(()));
        // One frame more now and then, as the system may have lost the last one.
        assert_eq!(check_still(2, 0.05, 1), Ok(()));
        assert_eq!(check_still(6, 0.3, 1), Ok(()));
        assert!(check_still(60, 0.3, 1).is_err());
        // None of them alone is too late.
        let images = |ms| [(Action::Image, ms); 10];
        assert!(Limits::SOFTWARE.check(&images(1200.0), &[]).is_err());
        // The same picture is late on one computer, and not on another one.
        let (fast, slow) = (
            Limits::SOFTWARE.at_speed(6.6),
            Limits::SOFTWARE.at_speed(74.0),
        );
        assert_eq!(fast.check(&images(47.0), &[]), Ok(()));
        assert!(fast.check(&images(230.0), &[]).is_err());
        assert_eq!(slow.check(&images(230.0), &[]), Ok(()));
        assert!(slow.check(&images(600.0), &[]).is_err());
        let opened = [(Action::Open, 8500.0); 3];
        assert!(slow.check(&opened, &[]).is_err());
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
