//! Everything but the decoder itself, with a decoder that plays a script.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use viewer_engine::{CancelToken, DicomSource, FrameSource};
use viewer_types::{FrameRef, Pixels};
use viewer_video::decoder::{Decoder, Known, Packet, RawPicture};
use viewer_video::{
    Codec, Container, Film, FilmInfo, Films, Layout, Limits, Matrix, Picture, Result, VideoError,
    VideoSource,
};

const STEP: i64 = 400_000; // 25 in a second

/// How the made-up decoder behaves. Pictures are numbered as they are shown.
#[derive(Clone)]
struct Script {
    times: Vec<i64>,
    keys: Vec<u32>,
    /// The packets do not tell their times.
    silent: bool,
    /// Every packet says that decoding can start there.
    all_keys: bool,
    /// A jump lands this many starts too late (-) or too early (+).
    early: i32,
    /// After a jump the first pictures come from before the start.
    leading: u32,
    /// Never come out of the decoder.
    dropped: Vec<u32>,
    corrupt: Vec<u32>,
    /// Only when read from the beginning on.
    only_from_the_start: Vec<u32>,
    /// Added to the time of decoded pictures.
    jitter: i64,
    fails_at: Option<u32>,
    panics_at: Option<u32>,
    hangs_at: Option<u32>,
    /// Shape of the buffers: another size from this picture on.
    grows_at: Option<u32>,
    known: Option<Known>,
}

impl Script {
    fn new(count: u32, every: u32) -> Self {
        Self {
            // Not from 0, as in a transport stream.
            times: (0..i64::from(count))
                .map(|i| 14_000_000 + i * STEP)
                .collect(),
            keys: (0..count).step_by(every as usize).collect(),
            silent: false,
            all_keys: false,
            early: 0,
            leading: 0,
            dropped: vec![],
            corrupt: vec![],
            only_from_the_start: vec![],
            jitter: 0,
            fails_at: None,
            panics_at: None,
            hangs_at: None,
            grows_at: None,
            known: None,
        }
    }
}

#[derive(Default)]
struct Log {
    decoded: AtomicU32,
    seeks: AtomicU32,
    /// Set when the decoder is dropped.
    gone: AtomicBool,
    release: AtomicBool,
    threads: Mutex<Vec<std::thread::ThreadId>>,
}

struct Player {
    script: Script,
    log: Arc<Log>,
    packets: Vec<Packet>,
    next: u32,
    from_the_start: bool,
}

impl Player {
    fn new(script: Script, log: Arc<Log>) -> Self {
        // The order of decoding: 0, 3, 1, 2, 6, 4, 5 ...
        let mut order: Vec<u32> = (0..script.times.len() as u32).collect();
        for group in order[1.min(script.times.len())..].chunks_mut(3) {
            group.rotate_right(1);
        }
        let packets = order.iter().rev().map(|i| Packet {
            time: (!script.silent).then(|| script.times[*i as usize]),
            key: script.all_keys || script.keys.contains(i),
        });
        Self {
            packets: packets.collect(),
            script,
            log,
            next: 0,
            from_the_start: true,
        }
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.log
            .threads
            .lock()
            .unwrap()
            .push(std::thread::current().id());
        self.log.gone.store(true, SeqCst);
    }
}

fn layout(width: u32, height: u32) -> Layout {
    Layout {
        stride: width as usize + 6,
        coded_height: height + 2,
        left: 0,
        top: 0,
        width,
        height,
        matrix: Matrix::Bt601,
        full_range: true,
    }
}

fn raw(number: u32, time: i64, width: u32) -> RawPicture {
    let l = layout(width, 2);
    let mut data = vec![128; l.stride * l.coded_height as usize * 3 / 2];
    for (i, row) in data.chunks_mut(l.stride).take(2).enumerate() {
        for (x, v) in row.iter_mut().enumerate().take(4) {
            // The number, 7 bits in each of the first columns.
            *v = (number >> (7 * x) & 127) as u8 + i as u8;
        }
    }
    RawPicture {
        time,
        corrupt: false,
        layout: l,
        data,
    }
}

fn number(picture: &Picture) -> u32 {
    let rgba = picture.to_rgba();
    (0..4).map(|x| u32::from(rgba[x * 4]) << (7 * x)).sum()
}

impl Decoder for Player {
    fn known(&self) -> Option<Known> {
        self.script.known.clone()
    }

    fn packet(&mut self) -> Result<Option<Packet>> {
        Ok(self.packets.pop())
    }

    fn seek(&mut self, time: Option<i64>) -> Result<()> {
        self.log.seeks.fetch_add(1, SeqCst);
        self.from_the_start = time.is_none();
        let Some(time) = time else {
            self.next = 0;
            return Ok(());
        };
        let s = &self.script;
        let at = s.keys.partition_point(|k| s.times[*k as usize] <= time);
        let at = (at as i32 - 1 - s.early).clamp(0, s.keys.len() as i32 - 1);
        self.next = s.keys[at as usize].saturating_sub(s.leading);
        Ok(())
    }

    fn picture(&mut self) -> Result<Option<RawPicture>> {
        loop {
            let n = self.next;
            let Some(time) = self.script.times.get(n as usize) else {
                return Ok(None);
            };
            self.next += 1;
            let s = &self.script;
            if s.fails_at == Some(n) {
                return Err(VideoError::System(0xC00D_36B2));
            }
            assert!(s.panics_at != Some(n), "as in the script");
            while s.hangs_at == Some(n) && !self.log.release.load(SeqCst) {
                std::thread::sleep(Duration::from_millis(5));
            }
            let hidden = s.only_from_the_start.contains(&n) && !self.from_the_start;
            if s.dropped.contains(&n) || hidden {
                continue;
            }
            self.log.decoded.fetch_add(1, SeqCst);
            let width = if s.grows_at.is_some_and(|g| n >= g) {
                12
            } else {
                8
            };
            let mut out = raw(n, time + s.jitter, width);
            out.corrupt = s.corrupt.contains(&n);
            return Ok(Some(out));
        }
    }
}

fn info(declared: u32) -> FilmInfo {
    FilmInfo {
        codec: Codec::H264,
        container: Container::Mp4,
        width: 8,
        height: 2,
        declared,
        cut_off: false,
    }
}

fn limits() -> Limits {
    Limits {
        call: Duration::from_secs(20),
        ..Limits::default()
    }
}

fn film_with(script: Script, limits: Limits) -> (Film, Arc<Log>) {
    let log = Arc::new(Log::default());
    let used = Arc::clone(&log);
    let film = Film::new(info(100), limits, move |_| Ok(Player::new(script, used)));
    (film, log)
}

fn film(script: Script) -> (Film, Arc<Log>) {
    film_with(script, limits())
}

fn never() -> bool {
    false
}

#[track_caller]
fn shows(film: &Film, frame: u32) {
    let picture = film.picture(frame, &never).unwrap();
    assert_eq!(number(&picture), frame);
}

/// In any order, and from many threads, each picture is the one asked for.
#[track_caller]
fn check_all(script: Script) {
    let count = script.times.len() as u32;
    let (film, _) = film(script);
    assert_eq!(film.frame_count(&never), Ok(count));
    (0..count).for_each(|n| shows(&film, n));
    (0..count).rev().for_each(|n| shows(&film, n));
    // A fixed order that jumps about.
    (0..count)
        .map(|n| n * 37 % count)
        .for_each(|n| shows(&film, n));
    std::thread::scope(|s| {
        for t in 0..6 {
            let film = &film;
            s.spawn(move || {
                (0..count)
                    .map(|n| (n * 11 + t * 17) % count)
                    .for_each(|n| shows(film, n));
            });
        }
    });
}

#[test]
fn every_picture_in_every_order() {
    check_all(Script::new(101, 12));
    check_all(Script::new(1, 1));
    // One start for all.
    check_all(Script::new(101, 1000));
}

#[test]
fn a_decoder_that_jumps_badly() {
    for early in [-1, 1, 3] {
        check_all(Script {
            early,
            ..Script::new(101, 12)
        });
    }
    check_all(Script {
        leading: 2,
        ..Script::new(101, 12)
    });
    // Rounded times, as from a clock of 90 kHz.
    check_all(Script {
        jitter: 70,
        ..Script::new(101, 12)
    });
    check_all(Script {
        jitter: -100_000,
        ..Script::new(101, 12)
    });
    // Not decoded after a jump to the start that is nearest.
    let only_from_the_start = vec![48, 49, 70];
    check_all(Script {
        only_from_the_start,
        ..Script::new(101, 12)
    });
}

/// As Windows reads a transport stream.
#[test]
fn starts_that_are_none() {
    for early in [0, -1, 1, 100] {
        check_all(Script {
            all_keys: true,
            early,
            ..Script::new(101, 12)
        });
    }
    check_all(Script::new(40, 1));
}

#[test]
fn packets_without_times() {
    check_all(Script {
        silent: true,
        ..Script::new(101, 12)
    });
    check_all(Script {
        silent: true,
        early: -1,
        ..Script::new(101, 12)
    });
}

#[test]
fn times_and_rate() {
    let mut script = Script::new(300, 30);
    script.times = (0..300).map(|i| 5_000_000 + i * 10_010_000 / 30).collect();
    let (ntsc, _) = film(script);
    let rate = ntsc.rate(&never).unwrap().unwrap();
    assert!((rate - 30_000.0 / 1001.0).abs() < 1e-3, "{rate}");
    assert_eq!(ntsc.time(0, &never), Ok(Duration::ZERO));
    assert_eq!(ntsc.time(30, &never), Ok(Duration::from_millis(1001)));
    let e = ntsc.time(300, &never).unwrap_err();
    assert_eq!(
        e.to_string(),
        "the video has 300 frames, there is no frame 301"
    );
    let (one, _) = film(Script::new(1, 1));
    assert_eq!(one.rate(&never), Ok(None));
    // A pause in the film: numbers follow the times that there are.
    let mut script = Script::new(50, 10);
    script
        .times
        .iter_mut()
        .skip(20)
        .for_each(|t| *t += 50_000_000);
    check_all(script);
}

#[test]
fn the_stream_counts_and_not_the_header() {
    let (film, _) = film(Script::new(77, 10));
    let notes = film.notes(&never).unwrap();
    assert_eq!(
        notes,
        ["The file header says 100 frames, the video has 77."]
    );
    let e = film.picture(77, &never).unwrap_err();
    assert_eq!(
        e,
        VideoError::OutOfRange {
            frame: 77,
            count: 77
        }
    );
    let cut = FilmInfo {
        cut_off: true,
        ..info(77)
    };
    let log = Arc::default();
    let film = Film::new(cut, limits(), move |_| {
        Ok(Player::new(Script::new(77, 10), log))
    });
    let notes = film.notes(&never).unwrap();
    assert!(
        notes.len() == 1 && notes[0].contains("incomplete"),
        "{notes:?}"
    );
}

/// A picture that is missing is an error for its number and no other picture.
#[test]
fn missing_and_damaged_pictures() {
    let mut script = Script::new(60, 12);
    script.dropped = vec![0, 13, 59];
    script.corrupt = vec![30, 31];
    let bad = [0, 13, 59, 30, 31];
    for silent in [false, true] {
        // Then the pictures that never come are not known at all.
        if silent {
            script.dropped.clear();
        }
        let (film, _) = film(Script {
            silent,
            ..script.clone()
        });
        for n in (0..60).chain((0..60).rev()) {
            let missing = script.dropped.contains(&n) || script.corrupt.contains(&n);
            assert!(bad.contains(&n) || !missing);
            match film.picture(n, &never) {
                Ok(p) => assert!(number(&p) == n && !missing, "{n}"),
                Err(e) => assert!(e == VideoError::Frame(n) && missing, "{n} {e}"),
            }
        }
    }
    assert_eq!(
        VideoError::Frame(13).to_string(),
        "frame 14 of the video cannot be decoded"
    );
}

/// The system must count as this crate does, and pictures without all of
/// their data are never shown.
#[test]
fn what_is_certain_about_the_stream() {
    let known = |count, broken| {
        let known = Some(Known { count, broken });
        film(Script {
            known,
            ..Script::new(60, 12)
        })
        .0
    };
    for count in [59, 61] {
        let e = known(count, vec![]).picture(0, &never).unwrap_err();
        let text = format!("it has {count} pictures, but Windows finds 60");
        assert!(e.to_string().contains(&text), "{e}");
    }
    let film = known(60, vec![(0, 0), (20, 23), (58, 59)]);
    let bad = [0, 20, 21, 22, 23, 58, 59];
    for n in (0..60).chain((0..60).rev()) {
        match film.picture(n, &never) {
            Ok(p) => assert!(number(&p) == n && !bad.contains(&n), "{n}"),
            Err(e) => assert!(e == VideoError::Frame(n) && bad.contains(&n), "{n} {e}"),
        }
    }
    let notes = film.notes(&never).unwrap();
    assert!(
        notes[1].contains("7 of its frames cannot be shown"),
        "{notes:?}"
    );
}

#[test]
fn a_failure_in_one_place_leaves_the_rest() {
    let (film, _) = film(Script {
        fails_at: Some(30),
        ..Script::new(60, 12)
    });
    for n in (0..60).rev().chain(0..60) {
        // After the place the decoder can start again only at 36.
        match film.picture(n, &never) {
            Ok(p) => assert!(number(&p) == n && !(30..36).contains(&n)),
            Err(e) => assert!(e == VideoError::Frame(n) && (30..36).contains(&n)),
        }
    }
}

#[test]
fn nothing_hangs_and_nothing_falls_over() {
    // A call that does not come back.
    let quick = Limits {
        call: Duration::from_millis(200),
        ..limits()
    };
    let (hanging, log) = film_with(
        Script {
            hangs_at: Some(5),
            ..Script::new(60, 12)
        },
        quick,
    );
    shows(&hanging, 0);
    let start = Instant::now();
    assert_eq!(hanging.picture(5, &never), Err(VideoError::TimedOut));
    assert!(start.elapsed() < Duration::from_secs(10));
    // What is there already can still be shown, and no more is tried.
    shows(&hanging, 0);
    assert_eq!(hanging.picture(40, &never), Err(VideoError::TimedOut));
    drop(hanging);
    assert!(!log.gone.load(SeqCst));
    log.release.store(true, SeqCst);
    until(|| log.gone.load(SeqCst));

    let (panics, _) = film(Script {
        panics_at: Some(5),
        ..Script::new(60, 12)
    });
    assert_eq!(panics.picture(5, &never), Err(VideoError::Panicked));

    let missing = VideoError::NoDecoder(Codec::Mpeg2);
    let e = missing.clone();
    let none = Film::new(info(1), limits(), move |_| Err::<Player, _>(e));
    assert_eq!(none.frame_count(&never), Err(missing.clone()));
    assert_eq!(none.picture(0, &never), Err(missing));

    let (empty, _) = film(Script::new(0, 1));
    assert!(matches!(
        empty.frame_count(&never),
        Err(VideoError::Damaged(_))
    ));
    // Two pictures at the same time cannot be told apart.
    let mut same = Script::new(10, 5);
    same.times[4] = same.times[3];
    let (same, _) = film(same);
    assert!(matches!(
        same.frame_count(&never),
        Err(VideoError::Damaged(_))
    ));
    // Times that do not belong to the film.
    let strange = Script {
        jitter: i64::MAX / 2,
        ..Script::new(600, 5)
    };
    let (strange, _) = film(strange);
    assert!(matches!(
        strange.picture(3, &never),
        Err(VideoError::Damaged(_))
    ));
}

fn until(done: impl Fn() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < Duration::from_secs(20));
        std::thread::sleep(Duration::from_millis(2));
    }
}

#[test]
fn a_request_can_be_given_up() {
    let (film, log) = film(Script {
        hangs_at: Some(5),
        ..Script::new(60, 60)
    });
    shows(&film, 0);
    let stop = AtomicBool::new(false);
    std::thread::scope(|s| {
        let waiting = s.spawn(|| film.picture(59, &|| stop.load(SeqCst)));
        std::thread::sleep(Duration::from_millis(50));
        stop.store(true, SeqCst);
        assert_eq!(waiting.join().unwrap(), Err(VideoError::Cancelled));
    });
    log.release.store(true, SeqCst);
    // The way to 59 is not taken to its end for nobody.
    shows(&film, 6);
    std::thread::sleep(Duration::from_millis(100));
    assert!(log.decoded.load(SeqCst) < 30);
}

#[test]
fn reading_ahead_and_memory() {
    let (film, log) = film(Script::new(1000, 25));
    shows(&film, 0);
    // The one asked for, and four more. Then it waits.
    until(|| log.decoded.load(SeqCst) == 5);
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(log.decoded.load(SeqCst), 5);
    (0..500).for_each(|n| shows(&film, n));
    // Forward in one go: a single jump, to the beginning, and nothing twice.
    assert_eq!(log.seeks.load(SeqCst), 1);
    assert!(log.decoded.load(SeqCst) <= 504);
    // A near place is reached by reading on, a far one by a jump.
    shows(&film, 510);
    assert_eq!(log.seeks.load(SeqCst), 1);
    shows(&film, 900);
    assert_eq!(log.seeks.load(SeqCst), 2);
    until(|| log.decoded.load(SeqCst) <= 520);
    drop(film);
    until(|| log.gone.load(SeqCst));
    // Dropped on its own thread.
    assert_ne!(log.threads.lock().unwrap()[0], std::thread::current().id());

    // Little memory: right pictures all the same, also backwards, and most
    // of a group is kept for the next step back.
    let picture = 8 * 2 * 3 / 2;
    let small = Limits {
        cache_bytes: picture * 10,
        ..limits()
    };
    let (film, log) = film_with(Script::new(100, 25), small);
    (0..100).rev().for_each(|n| shows(&film, n));
    let decoded = log.decoded.load(SeqCst);
    assert!(decoded < 400, "{decoded}");
    let none = Limits {
        cache_bytes: 0,
        ahead: 0,
        ..limits()
    };
    let (film, _) = film_with(Script::new(30, 10), none);
    (0..30).rev().chain(0..30).for_each(|n| shows(&film, n));
}

#[test]
fn a_picture_may_change_its_size_only_when_told() {
    // `Picture` keeps the size of its own layout; the Windows part refuses a
    // size other than that of the header before it gets here.
    let (film, _) = film(Script {
        grows_at: Some(3),
        ..Script::new(10, 5)
    });
    assert_eq!(film.picture(2, &never).unwrap().size(), (8, 2));
    assert_eq!(film.picture(3, &never).unwrap().size(), (12, 2));
}

// ------------------------------------------------------------- pictures

mod common;

#[test]
fn colours_match_ffmpeg() {
    let data = include_bytes!("../films/nv12.nv12");
    let expected = include_bytes!("../films/nv12.grid");
    let layout = Layout {
        stride: 160,
        coded_height: 90,
        left: 0,
        top: 0,
        width: 160,
        height: 90,
        matrix: Matrix::Bt601,
        full_range: false,
    };
    let grid_of = |l: &Layout| common::grid(&Picture::from_nv12(data, l).unwrap().to_rgba());
    let difference = common::difference(&grid_of(&layout), expected);
    println!("largest difference from ffmpeg {difference}");
    assert!(difference <= 1, "{difference}");
    // The other equations are seen.
    let other = Layout {
        matrix: Matrix::Bt709,
        ..layout
    };
    assert!(common::difference(&grid_of(&other), expected) > 8);
    let other = Layout {
        full_range: true,
        ..layout
    };
    assert!(common::difference(&grid_of(&other), expected) > 8);
}

/// Expected values from Kr = 0.299, Kb = 0.114 (BT.601) and Kr = 0.2126,
/// Kb = 0.0722 (BT.709) with luma 16 to 235 and chroma 16 to 240.
#[test]
fn colours_of_the_standards() {
    let one = |matrix, full_range, [y, cb, cr]: [u8; 3]| {
        let l = Layout {
            matrix,
            full_range,
            stride: 2,
            coded_height: 2,
            ..layout(2, 2)
        };
        let p = Picture::from_nv12(&[y, y, y, y, cb, cr], &l).unwrap();
        let rgba = p.to_rgba();
        assert!(rgba.as_chunks::<4>().0.iter().all(|q| *q == rgba[..4]));
        [rgba[0], rgba[1], rgba[2]]
    };
    use Matrix::{Bt601, Bt709};
    for m in [Bt601, Bt709] {
        assert_eq!(one(m, false, [16, 128, 128]), [0; 3]);
        assert_eq!(one(m, false, [235, 128, 128]), [255; 3]);
        assert_eq!(one(m, false, [126, 128, 128]), [128; 3]);
        assert_eq!(one(m, true, [126, 128, 128]), [126; 3]);
        assert_eq!(one(m, false, [0, 128, 128]), [0; 3]);
        assert_eq!(one(m, false, [255, 128, 128]), [255; 3]);
    }
    // The primaries as the equations code them, back within rounding.
    let near = |a: [u8; 3], b: [u8; 3]| {
        let far = a.iter().zip(b).any(|(a, b)| a.abs_diff(b) > 2);
        assert!(!far, "{a:?} {b:?}");
    };
    near(one(Bt601, false, [81, 90, 240]), [255, 0, 0]);
    near(one(Bt601, false, [145, 54, 34]), [0, 255, 0]);
    near(one(Bt601, false, [41, 240, 110]), [0, 0, 255]);
    near(one(Bt709, false, [63, 102, 240]), [255, 0, 0]);
    near(one(Bt709, false, [173, 42, 26]), [0, 255, 0]);
    near(one(Bt709, false, [32, 240, 118]), [0, 0, 255]);
}

#[test]
fn cutting_and_chroma_places() {
    // 6 x 6 coded with a stride of 8; the visible part is 3 x 3 at (2, 2).
    let mut data = vec![0u8; 8 * 6 + 8 * 3];
    for y in 0..6 {
        for x in 0..6 {
            data[y * 8 + x] = (y * 10 + x) as u8;
        }
    }
    for y in 0..3 {
        for x in 0..3 {
            data[48 + y * 8 + x * 2] = 128;
            // Red grows from column to column and from row to row.
            data[48 + y * 8 + x * 2 + 1] = 128 + (x * 40 + y * 20) as u8;
        }
    }
    let l = Layout {
        stride: 8,
        coded_height: 6,
        left: 2,
        top: 2,
        width: 3,
        height: 3,
        matrix: Matrix::Bt601,
        full_range: true,
    };
    let p = Picture::from_nv12(&data, &l).unwrap();
    assert_eq!((p.size(), p.bytes()), ((3, 3), 9 + 8));
    let rgba = p.to_rgba();
    // Cr - 128 of the visible part is 60, 100 above 80, 120. Columns: at the
    // first, half way, at the second. Rows: 1/4 over, 1/4 and 3/4 between.
    let cr = [
        [60.0, 80.0, 100.0],
        [65.0, 85.0, 105.0],
        [75.0, 95.0, 115.0],
    ];
    for y in 0..3 {
        for x in 0..3 {
            let luma = ((y + 2) * 10 + x + 2) as f64;
            let expected = (luma + 1.402 * cr[y][x]).round() as u8;
            let found = rgba[(y * 3 + x) * 4];
            assert!(found.abs_diff(expected) <= 1, "{x} {y}: {found} {expected}");
        }
    }

    for bad in [
        Layout { left: 1, ..l },
        Layout { top: 3, ..l },
        Layout { left: 6, ..l },
        Layout { height: 5, ..l },
        Layout { width: 0, ..l },
        Layout { height: 0, ..l },
        Layout {
            coded_height: 5,
            ..l
        },
        Layout { stride: 3, ..l },
        Layout {
            stride: usize::MAX,
            ..l
        },
        Layout { stride: 100, ..l },
    ] {
        let e = Picture::from_nv12(&data, &bad);
        assert!(matches!(e, Err(VideoError::Damaged(_))), "{bad:?}");
    }
    // 8 + 4 rows of 8 bytes: the buffer has 8 rows and not 6.
    let more = l.with_rows_of(8 * 12);
    assert_eq!(
        more,
        Layout {
            coded_height: 8,
            ..l
        }
    );
    for same in [8 * 9, 0, 8 * 100, usize::MAX] {
        assert_eq!(l.with_rows_of(same), l, "{same}");
    }
    assert!(Picture::from_nv12(&data[..71], &l).is_err());
    let padded = layout(1920, 1088);
    assert_eq!(padded.without_padding(1920, 1080).height, 1080);
    assert_eq!(padded.without_padding(1920, 1072), padded);
    assert_eq!(padded.without_padding(1920, 1090), padded);
}

// ------------------------------------------- the check itself, with ffmpeg

/// Pictures that ffmpeg has decoded, in the place of the decoder of Windows.
struct Ffmpeg {
    packets: Vec<Packet>,
    times: Vec<i64>,
    data: Vec<u8>,
    matrix: Matrix,
    next: usize,
}

impl Decoder for Ffmpeg {
    fn packet(&mut self) -> Result<Option<Packet>> {
        Ok(self.packets.pop())
    }
    fn seek(&mut self, time: Option<i64>) -> Result<()> {
        let time = time.unwrap_or(0);
        self.next = self.times.partition_point(|t| *t <= time).saturating_sub(5);
        Ok(())
    }
    fn picture(&mut self) -> Result<Option<RawPicture>> {
        let size = common::WIDTH * common::HEIGHT * 3 / 2;
        let Some(time) = self.times.get(self.next).copied() else {
            return Ok(None);
        };
        let data = self.data[self.next * size..][..size].to_vec();
        self.next += 1;
        Ok(Some(RawPicture {
            time,
            corrupt: false,
            layout: Layout {
                stride: common::WIDTH,
                coded_height: common::HEIGHT as u32,
                matrix: self.matrix,
                full_range: false,
                ..layout(common::WIDTH as u32, common::HEIGHT as u32)
            },
            data,
        }))
    }
}

/// Everything of `play_check` but Windows: the same films, the same checks.
#[test]
#[ignore = "needs ffmpeg and ffprobe in the folder VIEWER_FFMPEG"]
fn play_check_with_ffmpeg() {
    let tools = std::path::PathBuf::from(std::env::var_os("VIEWER_FFMPEG").unwrap());
    let run = |tool: &str, arguments: &[&str]| {
        let command = std::process::Command::new(tools.join(tool))
            .args(arguments)
            .output();
        let out = command.unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        out.stdout
    };
    for example in &common::EXAMPLES {
        let films = concat!(env!("CARGO_MANIFEST_DIR"), "/films/");
        let path = format!("{films}{}", example.name);
        let select = [
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-of",
            "csv=p=0",
            "-show_entries",
        ];
        let list = |entries: &str| {
            let out = run("ffprobe", &[&select[..], &[entries, &path]].concat());
            String::from_utf8(out).unwrap()
        };
        let units = |t: &str| t.parse::<f64>().ok().map(|t| (t * 1e7).round() as i64);
        let packets = list("packet=pts_time,flags");
        let packets = packets.lines().rev().map(|l| {
            let (time, flags) = l.split_once(',').unwrap();
            Packet {
                time: units(time),
                key: flags.starts_with('K'),
            }
        });
        let packets: Vec<_> = packets.collect();
        let mut times: Vec<i64> = Vec::new();
        for line in list("frame=best_effort_timestamp_time").lines() {
            // ffprobe does not know the time of the last picture in a program
            // stream.
            let next = |t: &i64| t + (1e7 / example.rate).round() as i64;
            let time = units(line.split(',').next().unwrap());
            times.push(time.or_else(|| times.last().map(next)).unwrap());
        }
        let raw = [
            "-pix_fmt",
            "nv12",
            "-fps_mode",
            "passthrough",
            "-f",
            "rawvideo",
            "-",
        ];
        let data = run(
            "ffmpeg",
            &[&["-v", "error", "-i", &path][..], &raw].concat(),
        );
        let matrix = if example.name == "h264_29.mp4" {
            Matrix::Bt709
        } else {
            Matrix::Bt601
        };
        let open = |bytes: Vec<u8>| {
            // The stream comes out of the DICOM file as it went in.
            let file = viewer_dicom_core::DicomFile::from_bytes(bytes).unwrap();
            let stream = file.encoded_stream().unwrap();
            let mut back = vec![0; stream.len() as usize];
            stream.read_at(0, &mut back).unwrap();
            assert!(back.starts_with(example.stream) && back.len() <= example.stream.len() + 1);
            let decoder = Ffmpeg {
                packets: packets.clone(),
                times: times.clone(),
                data: data.clone(),
                matrix,
                next: 0,
            };
            let info = FilmInfo {
                width: 160,
                height: 90,
                ..info(file.frame_count())
            };
            Ok(Film::new(info, limits(), move |_| Ok(decoder)))
        };
        assert_eq!(common::play_with(example, true, &open), Ok(Some(())));
    }
}

/// A folder with DICOM files that say they have 3 frames. The films in them have 5.
fn files(name: &str, count: usize) -> (std::path::PathBuf, Vec<std::path::PathBuf>) {
    let folder = std::env::temp_dir().join(format!("viewer-video-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let files = (0..count).map(|i| {
        let path = folder.join(format!("{i}.dcm"));
        let h264 = "1.2.840.10008.1.2.4.102";
        std::fs::write(&path, common::dicom(h264, &[1; 64], 4096, "3")).unwrap();
        path
    });
    (folder.clone(), files.collect())
}

#[test]
fn the_engine_gets_every_frame_that_there_is() {
    let (folder, paths) = files("engine", 1);
    let films = Films::with_opener(|_, limits| Ok(film_with(Script::new(5, 2), limits).0));
    let source = VideoSource::new(DicomSource::default(), films.clone());
    let at = |frame| FrameRef {
        path: paths[0].clone(),
        frame,
    };
    assert_eq!(films.facts(&paths[0]), None);
    assert!(source.header(&at(0)).unwrap().file.video);
    for frame in [0, 2, 4] {
        assert_eq!(source.header(&at(frame)).unwrap().frame, frame);
        let loaded = source.decode(&at(frame), &CancelToken::default()).unwrap();
        assert_eq!((loaded.header.frame, loaded.frame.width), (frame, 8));
        let Pixels::Rgba8(rgba) = &loaded.frame.pixels else {
            panic!("a film is in colour");
        };
        assert_eq!(u32::from(rgba[0]), frame);
    }
    let e = source.decode(&at(5), &CancelToken::default()).unwrap_err();
    assert!(
        e.to_string().contains("5 frames, there is no frame 6"),
        "{e}"
    );
    let facts = films.facts(&paths[0]).unwrap();
    assert_eq!((facts.frames, facts.rate), (5, Some(25.0)));
    assert!(facts.notes[0].contains("header says 100 frames, the video has 5"));
    let loaded = source.decode(&at(1), &CancelToken::default()).unwrap();
    assert_eq!(loaded.film.as_ref(), Some(&facts));
    assert_eq!(films.read_facts(&paths[0], &never), Some(Ok(facts)));
    std::fs::remove_dir_all(folder).unwrap();
}

#[test]
fn a_film_that_failed_can_be_tried_again() {
    let (folder, paths) = files("again", 1);
    let opened = Arc::new(AtomicU32::new(0));
    let count = Arc::clone(&opened);
    let films = Films::with_opener(move |_, limits| {
        if count.fetch_add(1, SeqCst) > 0 {
            return Ok(film_with(Script::new(5, 2), limits).0);
        }
        let open =
            |_: &dyn Fn() -> Result<()>| Err::<Player, _>(VideoError::NoDecoder(Codec::H264));
        Ok(Film::new(info(5), limits, open))
    });
    let source = VideoSource::new(DicomSource::default(), films);
    let decode = |frame| {
        let path = paths[0].clone();
        source.decode(&FrameRef { path, frame }, &CancelToken::default())
    };
    // Many frames fail together, and the film is not read for each.
    for frame in 0..3 {
        let e = decode(frame).unwrap_err().to_string();
        assert!(e.contains("no decoder for H.264"), "{e}");
    }
    assert_eq!(opened.load(SeqCst), 1);
    std::thread::sleep(Duration::from_millis(3100));
    assert!(decode(1).is_ok());
    assert_eq!(opened.load(SeqCst), 2);
    std::fs::remove_dir_all(folder).unwrap();
}

#[test]
fn only_some_films_stay_open() {
    let (folder, paths) = files("open", 12);
    let logs = Arc::new(Mutex::new(Vec::new()));
    let kept = Arc::clone(&logs);
    let films = Films::with_opener(move |_, limits| {
        let (film, log) = film_with(Script::new(5, 2), limits);
        kept.lock().unwrap().push(log);
        Ok(film)
    });
    for path in &paths {
        films
            .open(path)
            .unwrap()
            .unwrap()
            .picture(3, &never)
            .unwrap();
    }
    assert_eq!(films.reserved_bytes(), 9 * (32 << 20));
    let gone = || {
        let logs = logs.lock().unwrap();
        logs.iter().filter(|l| l.gone.load(SeqCst)).count()
    };
    let wait = |n| {
        let started = Instant::now();
        while gone() < n {
            assert!(
                started.elapsed() < Duration::from_secs(20),
                "{} closed",
                gone()
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    wait(3);
    assert_eq!(gone(), 3);
    let file = viewer_dicom_core::DicomFile::open(&paths[0]).unwrap();
    let frame = films.single(&paths[0], &file, 4, &never).unwrap();
    assert_eq!(frame.width, 8);
    assert!(films.film(&paths[0]).is_none());
    films.close();
    assert_eq!(films.reserved_bytes(), 0);
    wait(13);
    std::fs::remove_dir_all(folder).unwrap();
}
