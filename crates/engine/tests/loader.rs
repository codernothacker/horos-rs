//! The loader with a decoder that is slow, stuck or failing on demand.

mod common;

use std::collections::HashSet;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use common::*;
use viewer_engine::*;
use viewer_types::{Frame, FrameRef, Pixels, VoiFunction};

const SIDE: u32 = 16;
const BYTES: usize = (SIDE * SIDE * 4) as usize;

#[derive(Default)]
struct Rules {
    /// Reads of these files do not return until they are taken out.
    stuck: HashSet<String>,
    /// All decodes wait.
    hold: bool,
    fail: HashSet<u32>,
    panic: HashSet<u32>,
}

#[derive(Default)]
struct Fake {
    rules: Mutex<Rules>,
    changed: Condvar,
    decoded: Mutex<Vec<u32>>,
    headers: AtomicUsize,
    active: AtomicUsize,
    peak: AtomicUsize,
    cancelled: AtomicUsize,
}

impl Fake {
    fn change(&self, f: impl FnOnce(&mut Rules)) {
        f(&mut self.rules.lock().unwrap());
        self.changed.notify_all();
    }

    fn header_of(frame: &FrameRef) -> FrameHeader {
        FrameHeader {
            file: Arc::new(FileHeader {
                study_uid: Some("study".into()),
                frame_of_reference_uid: Some("space".into()),
                ..FileHeader::default()
            }),
            width: SIDE,
            height: SIDE,
            geometry: Some(slice([0.0, 0.0, f64::from(frame.frame)], AXIAL, [SIDE; 2], 1.0).plane),
            ..FrameHeader::default()
        }
    }

    fn wait(&self, frame: &FrameRef, decode: bool, cancel: &CancelToken) -> Result<(), LoadError> {
        let name = frame.path.to_string_lossy().into_owned();
        let mut rules = self.rules.lock().unwrap();
        // A stuck disk does not notice a cancellation; a slow decoder does.
        while rules.stuck.contains(&name) || (decode && rules.hold && !cancel.is_cancelled()) {
            let step = Duration::from_millis(5);
            rules = self.changed.wait_timeout(rules, step).unwrap().0;
        }
        drop(rules);
        cancel.check().inspect_err(|_| {
            self.cancelled.fetch_add(1, Ordering::SeqCst);
        })
    }
}

impl FrameSource for Fake {
    fn header(&self, frame: &FrameRef) -> Result<FrameHeader, LoadError> {
        self.wait(frame, false, &CancelToken::default())?;
        self.headers.fetch_add(1, Ordering::SeqCst);
        if self.rules.lock().unwrap().fail.contains(&frame.frame) {
            return Err(LoadError::decode("bad header"));
        }
        Ok(Self::header_of(frame))
    }

    fn decode(&self, frame: &FrameRef, cancel: &CancelToken) -> Result<LoadedFrame, LoadError> {
        let active = self.active.fetch_add(1, Ordering::SeqCst) + 1;
        self.peak.fetch_max(active, Ordering::SeqCst);
        let waited = self.wait(frame, true, cancel);
        self.active.fetch_sub(1, Ordering::SeqCst);
        waited?;
        let n = frame.frame;
        let (fail, panic) = {
            let rules = self.rules.lock().unwrap();
            (rules.fail.contains(&n), rules.panic.contains(&n))
        };
        assert!(!panic, "requested by the test");
        if fail {
            return Err(LoadError::decode("bad pixels"));
        }
        self.decoded.lock().unwrap().push(n);
        let pixels = Pixels::Gray(vec![n as f32; (SIDE * SIDE) as usize].into());
        let frame = Frame {
            width: SIDE,
            height: SIDE,
            pixels,
            inverted: false,
            geometry: None,
            pixel_spacing: None,
            default_window: None,
            voi_function: VoiFunction::Linear,
            voi_lut: None,
        };
        Ok(LoadedFrame::new(frame, Arc::new(Self::header_of_index(n))))
    }
}

impl Fake {
    fn header_of_index(n: u32) -> FrameHeader {
        Self::header_of(&FrameRef {
            path: "".into(),
            frame: n,
        })
    }
}

fn files(name: &str, n: u32) -> Vec<FrameRef> {
    (0..n)
        .map(|frame| FrameRef {
            path: name.into(),
            frame,
        })
        .collect()
}

fn config(workers: usize, frames: usize) -> LoaderConfig {
    LoaderConfig {
        workers,
        cache_bytes: frames * BYTES,
        stall_after: Duration::from_secs(60),
        max_threads: 8,
    }
}

fn loader(fake: &Arc<Fake>, config: LoaderConfig) -> FrameLoader {
    FrameLoader::new(fake.clone(), config, || {}).unwrap()
}

#[track_caller]
fn until(what: &str, condition: impl Fn() -> bool) {
    let start = Instant::now();
    while !condition() {
        assert!(start.elapsed() < Duration::from_secs(20), "timeout: {what}");
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn value(status: &FrameStatus) -> Option<f32> {
    match &status.ready()?.frame.pixels {
        Pixels::Gray(v) => Some(v[0]),
        Pixels::Rgba8(_) => None,
    }
}

/// Waits until nothing runs and nothing more is started.
#[track_caller]
fn settle(l: &FrameLoader) {
    let quiet = AtomicUsize::new(0);
    until("idle", || {
        if l.stats().running > 0 {
            quiet.store(0, Ordering::Relaxed);
        }
        quiet.fetch_add(1, Ordering::Relaxed) >= 20
    });
}

#[test]
fn loads_the_whole_series_and_wakes_the_ui() {
    let fake = Arc::new(Fake::default());
    let wakes = Arc::new(AtomicUsize::new(0));
    let count = wakes.clone();
    let l = FrameLoader::new(fake.clone(), config(3, 100), move || {
        count.fetch_add(1, Ordering::SeqCst);
    })
    .unwrap();
    let s = l.open(files("a", 30));
    until("headers without a focus", || s.headers_done() == 30);
    assert!(fake.decoded.lock().unwrap().is_empty());
    assert!(matches!(s.get(0), FrameStatus::NotScheduled));
    s.set_focus(Focus::frame(4));
    until("all frames", || s.frames_ready() == 30);
    assert_eq!(value(&s.get(17)), Some(17.0));
    assert!(matches!(s.get(30), FrameStatus::OutOfRange));
    assert!(s.header(3).unwrap().is_ok() && s.header(30).is_none());
    until("wake-ups", || wakes.load(Ordering::SeqCst) >= 60);
    assert!(fake.peak.load(Ordering::SeqCst) <= 3);
    let g = s.geometry();
    assert_eq!(g.slice(9).unwrap().plane.origin[2], 9.0);
    assert!(Arc::ptr_eq(&g, &s.geometry()));
}

#[test]
fn order_follows_the_focus_and_direction() {
    let run = |focus: Focus| {
        let fake = Arc::new(Fake::default());
        let l = loader(&fake, config(1, 100));
        let s = l.open(files("a", 10));
        until("headers", || s.headers_done() == 10);
        s.set_focus(focus);
        until("frames", || s.frames_ready() == 10);
        fake.decoded.lock().unwrap().clone()
    };
    let at = |first, count, direction, wrap| Focus {
        first,
        count,
        direction,
        wrap,
    };
    assert_eq!(run(at(5, 1, 0, false)), [5, 6, 4, 7, 3, 8, 2, 9, 1, 0]);
    assert_eq!(run(at(3, 1, 1, false)), [3, 4, 5, 6, 2, 7, 8, 9, 1, 0]);
    assert_eq!(run(at(6, 1, -1, false)), [6, 5, 4, 3, 7, 2, 1, 0, 8, 9]);
    assert_eq!(run(at(4, 3, 1, false)), [4, 5, 6, 7, 8, 9, 3, 2, 1, 0]);
    assert_eq!(run(at(8, 1, 1, true)), [8, 9, 0, 1, 7, 2, 3, 4, 6, 5]);
}

#[test]
fn moving_on_cancels_and_goes_to_the_new_place_first() {
    let fake = Arc::new(Fake::default());
    let l = loader(&fake, config(2, 5));
    let s = l.open(files("a", 1000));
    until("headers", || s.headers_done() == 1000);
    fake.change(|r| r.hold = true);
    s.set_focus(Focus::frame(0));
    until("two decodes", || fake.active.load(Ordering::SeqCst) == 2);
    assert!(matches!(s.get(0), FrameStatus::Loading));
    let before = Instant::now();
    for i in 1..=900 {
        s.set_focus(Focus {
            first: i,
            count: 1,
            direction: 1,
            wrap: false,
        });
        let _ = s.get(i);
    }
    // The caller never waited for the decoder.
    assert!(before.elapsed() < Duration::from_secs(5));
    until("cancelled", || fake.cancelled.load(Ordering::SeqCst) >= 2);
    fake.change(|r| r.hold = false);
    until("visible", || s.get(900).ready().is_some());
    settle(&l);
    let decoded = fake.decoded.lock().unwrap().clone();
    assert!(decoded.iter().all(|i| *i >= 850), "{decoded:?}");
    assert!(matches!(s.get(0), FrameStatus::NotScheduled));
}

#[test]
fn cache_stays_within_its_limit_and_does_not_thrash() {
    let fake = Arc::new(Fake::default());
    let l = loader(&fake, config(3, 8));
    let s = l.open(files("a", 50));
    until("headers", || s.headers_done() == 50);
    for first in [0, 10, 11, 12, 30, 5] {
        s.set_focus(Focus::frame(first));
        until("visible", || s.get(first).ready().is_some());
        settle(&l);
        let stats = l.stats();
        assert!(stats.cached_bytes <= 8 * BYTES, "{stats:?}");
        assert_eq!(stats.cached_bytes, stats.cached_frames * BYTES);
        assert_eq!(stats.cached_frames, 8);
    }
    // At most a full window for each of the places, so nothing was loaded twice in a row.
    assert!(fake.decoded.lock().unwrap().len() <= 40);
    l.set_cache_bytes(2 * BYTES);
    assert_eq!(l.stats().cached_frames, 2);
    assert!(s.get(5).ready().is_some());
}

/// Four tiles, of which one shows many more images than the others.
#[test]
fn small_series_leave_their_memory_to_the_large_one() {
    let fake = Arc::new(Fake::default());
    let l = loader(&fake, config(3, 40));
    let small: Vec<_> = ["a", "b", "c"]
        .iter()
        .map(|name| l.open(files(name, 4)))
        .collect();
    let large = l.open(files("d", 28));
    for s in small.iter().chain([&large]) {
        s.set_focus(Focus::frame(0));
    }
    until("all", || {
        large.frames_ready() == 28 && large.frames_wait() == 0
    });
    assert!(small.iter().all(|s| s.frames_ready() == 4));
    // With less memory than all of them need, the small ones stay whole.
    l.set_cache_bytes(20 * BYTES);
    settle(&l);
    assert!(small.iter().all(|s| s.frames_ready() == 4));
    assert_eq!((large.frames_ready(), large.frames_wait()), (8, 0));
    large.set_focus(Focus::default());
    assert_eq!(large.frames_wait(), 0);
}

#[test]
fn recently_used_frames_survive_longest() {
    let fake = Arc::new(Fake::default());
    let l = loader(&fake, config(1, 3));
    let (a, b) = (l.open(files("a", 3)), l.open(files("b", 1)));
    a.set_focus(Focus::frame(0));
    until("a", || a.frames_ready() == 3);
    a.set_focus(Focus::default());
    for i in [1, 2, 0] {
        assert!(a.get(i).ready().is_some());
    }
    b.set_focus(Focus::frame(0));
    until("b", || b.frames_ready() == 1);
    assert!(a.get(1).ready().is_none());
    assert!(a.get(2).ready().is_some() && a.get(0).ready().is_some());
}

#[test]
fn visible_frames_may_exceed_the_limit() {
    let fake = Arc::new(Fake::default());
    let l = loader(&fake, config(2, 2));
    let s = l.open(files("a", 20));
    s.set_focus(Focus {
        first: 3,
        count: 6,
        ..Focus::default()
    });
    until("tiles", || (3..9).all(|i| s.get(i).ready().is_some()));
    settle(&l);
    assert_eq!(l.stats().cached_frames, 6);
}

#[test]
fn a_bad_frame_does_not_break_the_series() {
    let fake = Arc::new(Fake::default());
    fake.change(|r| {
        r.fail.insert(3);
        r.panic.insert(5);
    });
    let l = loader(&fake, config(2, 100));
    let s = l.open(files("a", 10));
    s.set_focus(Focus::frame(3));
    until("the others", || s.frames_ready() == 8);
    until("headers", || s.headers_done() == 10);
    until("both failures", || {
        [3, 5].map(|i| matches!(s.get(i), FrameStatus::Failed(_))) == [true; 2]
    });
    assert!(matches!(s.get(5), FrameStatus::Failed(LoadError::Panicked)));
    assert!(s.header(3).unwrap().is_err());
    assert_eq!(s.geometry().slices.iter().flatten().count(), 9);

    fake.change(|r| {
        r.fail.clear();
        r.panic.clear();
    });
    s.retry(3);
    until("retry", || s.get(3).ready().is_some());
    assert!(matches!(s.get(5), FrameStatus::Failed(_)));
    s.retry_all();
    until("retry all", || s.frames_ready() == 10);
    until("header again", || s.headers_done() == 10);
    assert_eq!(s.geometry().slices.iter().flatten().count(), 10);
}

#[test]
fn a_dead_disk_does_not_hold_up_other_series() {
    let fake = Arc::new(Fake::default());
    fake.change(|r| {
        r.stuck.insert("dead".into());
    });
    let l = loader(
        &fake,
        LoaderConfig {
            stall_after: Duration::from_millis(50),
            // Room for a frame of unknown size on the dead disk.
            ..config(2, 10_000)
        },
    );
    let dead = l.open(files("dead", 20));
    dead.set_focus(Focus::frame(0));
    until("stall", || matches!(dead.get(0), FrameStatus::Stalled));
    let good = l.open(files("good", 20));
    good.set_focus(Focus::frame(0));
    until("good disk", || good.frames_ready() == 20);
    let stats = l.stats();
    assert!(stats.stalled <= 2 && stats.threads <= 4, "{stats:?}");

    // A second dead disk is noticed too, while the first still hangs.
    fake.change(|r| {
        r.stuck.insert("dead too".into());
    });
    let too = l.open(files("dead too", 1));
    too.set_focus(Focus::frame(0));
    until("stall", || matches!(too.get(0), FrameStatus::Stalled));

    // The disk comes back, and the extra threads go away.
    fake.change(|r| r.stuck.clear());
    until("dead disk is back", || dead.frames_ready() == 20);
    until("threads", || l.stats().threads == 2);
}

#[test]
fn dropping_does_not_wait_for_a_stuck_read() {
    let fake = Arc::new(Fake::default());
    fake.change(|r| {
        r.stuck.insert("dead".into());
    });
    let l = loader(&fake, config(2, 100));
    let s = l.open(files("dead", 5));
    s.set_focus(Focus::frame(0));
    until("stuck", || l.stats().running == 2);
    let start = Instant::now();
    drop(l);
    assert!(matches!(s.get(0), FrameStatus::NotScheduled));
    s.set_focus(Focus::frame(2));
    drop(s);
    assert!(start.elapsed() < Duration::from_secs(1));
    fake.change(|r| r.stuck.clear());
    // All threads let go of the source.
    until("threads end", || Arc::strong_count(&fake) == 1);
}

#[test]
fn series_share_frames_and_closing_keeps_them() {
    let fake = Arc::new(Fake::default());
    let l = loader(&fake, config(2, 100));
    let (a, b) = (l.open(files("a", 10)), l.open(files("a", 10)));
    a.set_focus(Focus::frame(0));
    b.set_focus(Focus::frame(9));
    until("both", || a.frames_ready() == 10 && b.frames_ready() == 10);
    settle(&l);
    assert_eq!(fake.decoded.lock().unwrap().len(), 10);
    drop(a);
    assert_eq!(b.frames_ready(), 10);
    drop(b);
    assert_eq!(l.stats().cached_frames, 10);
    let again = l.open(files("a", 10));
    assert_eq!((again.frames_ready(), again.headers_done()), (10, 10));
    drop(again);
    l.forget_closed();
    assert_eq!((l.stats().cached_frames, l.stats().cached_bytes), (0, 0));
}

#[test]
fn empty_series() {
    let fake = Arc::new(Fake::default());
    let l = loader(&fake, config(1, 1));
    let s = l.open(Vec::new());
    s.set_focus(Focus::frame(0));
    s.retry_all();
    assert!(s.is_empty() && matches!(s.get(0), FrameStatus::OutOfRange));
    assert!(s.geometry().slices.is_empty());
}

/// What is told about frames changes while they are read, cached and shown twice.
#[test]
fn reload_after_a_change_of_what_is_set() {
    let fake = Arc::new(Fake::default());
    let value_now = Arc::new(AtomicUsize::new(0));
    let set = value_now.clone();
    let source = AdjustedSource::new(Shared(fake.clone()), move |frame, _| {
        let value = set.load(Ordering::SeqCst) as f32;
        let work = Work::Set {
            value,
            limits: [None, None],
        };
        let change = ValueChange {
            place: ValuePlace::Everywhere,
            work,
        };
        let changes = (frame.frame < 5 && value > 0.0).then_some(change);
        Adjustment {
            spacing: None,
            values: changes.into_iter().collect(),
        }
    });
    let l = FrameLoader::new(Arc::new(source), config(3, 100), || {}).unwrap();
    let (a, b) = (l.open(files("a", 10)), l.open(files("a", 10)));
    a.set_focus(Focus::frame(0));
    until("all", || a.frames_ready() == 10 && a.headers_done() == 10);
    settle(&l);
    let (cached, geometry) = (l.stats().cached_bytes, a.geometry());

    // Again and again while the last change is still being read.
    let some = files("a", 7);
    for now in 1..=20 {
        value_now.store(now, Ordering::SeqCst);
        l.reload(&some[..5]);
        std::thread::sleep(Duration::from_micros(200 * now as u64));
    }
    until("again", || {
        a.frames_ready() == 10 && a.headers_done() == 10 && b.headers_done() == 10
    });
    settle(&l);
    for i in 0..10 {
        let expected = if i < 5 { 20.0 } else { i as f32 };
        assert_eq!(value(&a.get(i)), Some(expected));
        assert_eq!(a.header(i).unwrap().unwrap().changed, i < 5);
        assert_eq!(b.header(i).unwrap().unwrap().changed, i < 5);
    }
    assert_eq!(l.stats().cached_bytes, cached);
    assert!(!Arc::ptr_eq(&geometry, &a.geometry()));
    // Of a series that is closed, and of one that was never open.
    drop((a, b));
    l.reload(&files("a", 10));
    l.reload(&files("other", 3));
    assert_eq!(l.stats().cached_bytes, 0);
}

struct Shared(Arc<Fake>);

impl FrameSource for Shared {
    fn header(&self, frame: &FrameRef) -> Result<FrameHeader, LoadError> {
        self.0.header(frame)
    }

    fn decode(&self, frame: &FrameRef, cancel: &CancelToken) -> Result<LoadedFrame, LoadError> {
        self.0.decode(frame, cancel)
    }
}
