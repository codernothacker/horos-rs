//! Pictures of a film by number, from a decoder that only goes forward.
//!
//! The decoder lives on a thread of its own. The first pass reads the times of
//! all pictures without decoding them, so the number of pictures comes from
//! the stream and not from the file header, and each decoded picture gets its
//! number from its time and never from counting. When a decoder leaves one
//! out, that number has an error and all others stay right.

use std::collections::BTreeMap;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use viewer_engine::FilmFacts;

use crate::decoder::Decoder;
use crate::picture::Picture;
use crate::probe::{Codec, Container};
use crate::{Result, VideoError};

/// Most pictures in one film: four hours with 60 in a second.
pub(crate) const MAX_FRAMES: usize = 1 << 20;
/// How far reading on is preferred to a jump to a start that is nearer.
const READ_ON: u32 = 8;
/// Where to try next when a jump did not work and the starts are not known.
const STEP_BACK: u32 = 250;
/// Pictures in a row whose times fit nowhere, before the decoder is given up.
const MAX_STRANGE: u32 = 250;

#[derive(Clone, Debug)]
pub struct Limits {
    /// One call of the decoder may take so long.
    pub call: Duration,
    /// For decoded pictures of one film. The one asked for is kept in any
    /// case.
    pub cache_bytes: usize,
    /// Pictures to decode before they are asked for.
    pub ahead: u32,
}

impl Default for Limits {
    /// 20 s, 64 MiB and 4 pictures.
    fn default() -> Self {
        Self {
            call: Duration::from_secs(20),
            cache_bytes: 64 << 20,
            ahead: 4,
        }
    }
}

/// What is known before a picture is decoded.
#[derive(Clone, Debug, PartialEq)]
pub struct FilmInfo {
    pub codec: Codec,
    pub container: Container,
    pub width: u32,
    pub height: u32,
    /// Number of Frames (0028,0008), which can be wrong.
    pub declared: u32,
    /// The file ends before the film does.
    pub cut_off: bool,
}

/// The times of all pictures in the order of showing.
#[derive(Debug, Default)]
struct Index {
    /// Rising, in 100 ns.
    times: Vec<i64>,
    /// Numbers of pictures where decoding can start. `None` when unknown.
    keys: Option<Vec<u32>>,
    /// First and last numbers of pictures that would be wrong.
    broken: Vec<(u32, u32)>,
}

impl Index {
    fn len(&self) -> u32 {
        self.times.len() as u32
    }

    /// The picture whose time this is, with room for rounding: a third of the
    /// distance to its neighbour.
    fn number(&self, time: i64) -> Option<u32> {
        let i = self.times.partition_point(|t| *t < time);
        let near = [i.checked_sub(1), Some(i)]
            .into_iter()
            .flatten()
            .filter(|i| *i < self.times.len())
            .min_by_key(|i| self.times[*i].abs_diff(time))?;
        let off = self.times[near].abs_diff(time);
        let neighbour = [near.checked_sub(1), Some(near + 1)]
            .into_iter()
            .flatten()
            .filter_map(|i| self.times.get(i))
            .map(|t| t.abs_diff(self.times[near]))
            .min();
        (off * 3 < neighbour.unwrap_or(1000)).then_some(near as u32)
    }

    fn is_broken(&self, frame: u32) -> bool {
        let i = self.broken.partition_point(|b| b.1 < frame);
        self.broken.get(i).is_some_and(|b| b.0 <= frame)
    }

    /// The last start of decoding at or before a picture.
    fn start(&self, frame: u32) -> u32 {
        match &self.keys {
            Some(keys) => match keys.partition_point(|k| *k <= frame) {
                0 => 0,
                i => keys[i - 1],
            },
            None => frame,
        }
    }

    /// Where to start for `frame`, the best first. The last is `None`, the
    /// beginning.
    fn starts(&self, frame: u32) -> Vec<Option<u32>> {
        let first = self.start(frame);
        let before = match &self.keys {
            Some(_) => self.start(first.saturating_sub(1)),
            None => first.saturating_sub(STEP_BACK),
        };
        let at = |n| (n > 0).then_some(n);
        let mut all = vec![at(first), at(before), None];
        all.dedup();
        all
    }
}

/// Bookkeeping that the thread and its callers share.
#[derive(Default)]
struct State {
    index: Option<Arc<Index>>,
    /// The film cannot be used any more.
    dead: Option<VideoError>,
    pictures: BTreeMap<u32, Arc<Picture>>,
    failed: BTreeMap<u32, VideoError>,
    /// How many callers wait for each picture, the first caller first.
    wanted: Vec<(u32, u32)>,
    /// The picture asked for last.
    last: Option<u32>,
    /// Since when a call of the decoder runs.
    busy: Option<Instant>,
    closing: bool,
}

struct Shared {
    state: Mutex<State>,
    changed: Condvar,
    limits: Limits,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn die(&self, error: VideoError) {
        self.lock().dead.get_or_insert(error);
        self.changed.notify_all();
    }

    /// Call the decoder under the eyes of the callers.
    fn watched<T>(&self, f: impl FnOnce() -> Result<T>) -> Result<T> {
        self.lock().busy = Some(Instant::now());
        let out = f();
        let mut state = self.lock();
        state.busy = None;
        match &state.dead {
            Some(e) => Err(e.clone()),
            None if state.closing => Err(VideoError::Cancelled),
            None => out,
        }
    }

    fn wait<'a>(&self, state: MutexGuard<'a, State>, time: Duration) -> MutexGuard<'a, State> {
        let waited = self.changed.wait_timeout(state, time);
        waited.unwrap_or_else(PoisonError::into_inner).0
    }
}

/// A film that is open. Its thread ends when it is dropped.
pub struct Film {
    shared: Arc<Shared>,
    info: FilmInfo,
    facts: OnceLock<Arc<FilmFacts>>,
}

impl Drop for Film {
    fn drop(&mut self) {
        // Not joined: a decoder that hangs would hang the program.
        self.shared.lock().closing = true;
        self.shared.changed.notify_all();
    }
}

impl Film {
    /// Start the thread. `open` runs on it, and what goes wrong there is what
    /// the first request gets. When it takes long it has to call what it is
    /// given now and then, and to end when that fails.
    pub fn new<D: Decoder>(
        info: FilmInfo,
        limits: Limits,
        open: impl FnOnce(&dyn Fn() -> Result<()>) -> Result<D> + Send + 'static,
    ) -> Self {
        let shared = Arc::new(Shared {
            state: Mutex::default(),
            changed: Condvar::new(),
            limits,
        });
        let work = Arc::clone(&shared);
        let started = std::thread::Builder::new()
            .name("video".into())
            .spawn(move || {
                // Everything of the decoder is made and dropped inside.
                let run = std::panic::AssertUnwindSafe(|| Worker::run(&work, open));
                match std::panic::catch_unwind(run) {
                    Ok(Ok(())) => {}
                    Ok(Err(e)) => work.die(e),
                    Err(_) => work.die(VideoError::Panicked),
                }
            });
        if started.is_err() {
            shared.die(VideoError::Panicked);
        }
        Self {
            shared,
            info,
            facts: OnceLock::new(),
        }
    }

    pub fn info(&self) -> &FilmInfo {
        &self.info
    }

    /// Number of pictures in the stream. Waits until that is known.
    pub fn frame_count(&self, cancelled: &dyn Fn() -> bool) -> Result<u32> {
        Ok(self.index(cancelled)?.len())
    }

    /// When a picture is shown, counted from the first.
    pub fn time(&self, frame: u32, cancelled: &dyn Fn() -> bool) -> Result<Duration> {
        let index = self.index(cancelled)?;
        let time = index.times.get(frame as usize);
        let time = time.ok_or(VideoError::OutOfRange {
            frame,
            count: index.len(),
        })?;
        let units = time.abs_diff(index.times[0]);
        Ok(Duration::from_nanos(units.saturating_mul(100)))
    }

    /// Pictures in a second on average, `None` for a single one.
    pub fn rate(&self, cancelled: &dyn Fn() -> bool) -> Result<Option<f64>> {
        let index = self.index(cancelled)?;
        let steps = index.times.len().saturating_sub(1);
        Ok((steps > 0).then(|| {
            let units = index.times[steps].abs_diff(index.times[0]);
            steps as f64 * 1e7 / units as f64
        }))
    }

    /// What the user should know about a film that can be played.
    pub fn notes(&self, cancelled: &dyn Fn() -> bool) -> Result<Vec<String>> {
        let count = self.frame_count(cancelled)?;
        let mut notes = Vec::new();
        if count != self.info.declared {
            notes.push(format!(
                "The file header says {} frames, the video has {count}.",
                self.info.declared
            ));
        }
        if self.info.cut_off {
            notes.push("The file is incomplete, the end of the video is missing.".into());
        }
        let broken = &self.index(cancelled)?.broken;
        if !broken.is_empty() {
            let missing: u32 = broken.iter().map(|b| b.1 - b.0 + 1).sum();
            notes.push(format!(
                "Data is missing in the video, {missing} of its frames cannot be shown."
            ));
        }
        Ok(notes)
    }

    /// What the stream says. Waits until that is known.
    pub fn facts(&self, cancelled: &dyn Fn() -> bool) -> Result<Arc<FilmFacts>> {
        if let Some(facts) = self.facts.get() {
            return Ok(Arc::clone(facts));
        }
        let facts = FilmFacts {
            frames: self.frame_count(cancelled)?,
            rate: self.rate(cancelled)?,
            notes: self.notes(cancelled)?,
        };
        Ok(Arc::clone(self.facts.get_or_init(|| Arc::new(facts))))
    }

    /// As [`Self::facts`], `None` while it is not known.
    pub fn facts_now(&self) -> Option<Arc<FilmFacts>> {
        let known = self.shared.lock().index.is_some();
        known.then(|| self.facts(&|| false).ok()).flatten()
    }

    /// Why no more pictures can come, when that is so.
    pub fn failure(&self) -> Option<VideoError> {
        self.shared.lock().dead.clone()
    }

    /// A decoded picture. Waits for it, and may be called by several threads.
    pub fn picture(&self, frame: u32, cancelled: &dyn Fn() -> bool) -> Result<Arc<Picture>> {
        let count = self.frame_count(cancelled)?;
        if frame >= count {
            return Err(VideoError::OutOfRange { frame, count });
        }
        {
            let mut state = self.shared.lock();
            state.last = Some(frame);
            match state.wanted.iter_mut().find(|w| w.0 == frame) {
                Some(w) => w.1 += 1,
                None => state.wanted.push((frame, 1)),
            }
            self.shared.changed.notify_all();
        }
        let result = self.wait_for(cancelled, |state| {
            if let Some(picture) = state.pictures.get(&frame) {
                return Some(Ok(Arc::clone(picture)));
            }
            state.failed.get(&frame).map(|e| Err(e.clone()))
        });
        let mut state = self.shared.lock();
        if let Some(i) = state.wanted.iter().position(|w| w.0 == frame) {
            state.wanted[i].1 -= 1;
            if state.wanted[i].1 == 0 {
                state.wanted.remove(i);
            }
        }
        result
    }

    fn index(&self, cancelled: &dyn Fn() -> bool) -> Result<Arc<Index>> {
        self.wait_for(cancelled, |state| state.index.clone().map(Ok))
    }

    fn wait_for<T>(
        &self,
        cancelled: &dyn Fn() -> bool,
        ready: impl Fn(&State) -> Option<Result<T>>,
    ) -> Result<T> {
        let mut state = self.shared.lock();
        loop {
            if let Some(result) = ready(&state) {
                return result;
            }
            if let Some(e) = &state.dead {
                return Err(e.clone());
            }
            if cancelled() {
                return Err(VideoError::Cancelled);
            }
            if state
                .busy
                .is_some_and(|since| since.elapsed() > self.shared.limits.call)
            {
                state.dead = Some(VideoError::TimedOut);
                self.shared.changed.notify_all();
                return Err(VideoError::TimedOut);
            }
            state = self.shared.wait(state, Duration::from_millis(20));
        }
    }
}

struct Worker<'a, D> {
    shared: &'a Shared,
    decoder: D,
    index: Arc<Index>,
    /// Number of the next picture, when the decoder is somewhere known.
    next: Option<u32>,
}

enum Reached {
    Yes,
    /// The decoder went past it, came to the end, or gave a damaged picture.
    No,
    /// Nobody waits for it any more.
    Abandoned,
}

impl<D: Decoder> Worker<'_, D> {
    fn run(shared: &Shared, open: impl FnOnce(&dyn Fn() -> Result<()>) -> Result<D>) -> Result<()> {
        let alive = || {
            let mut state = shared.lock();
            state.busy = Some(Instant::now());
            match &state.dead {
                Some(e) => Err(e.clone()),
                None if state.closing => Err(VideoError::Cancelled),
                None => Ok(()),
            }
        };
        let mut decoder = shared.watched(|| open(&alive))?;
        let mut index = match index_by_packets(shared, &mut decoder)? {
            Some(index) => index,
            None => index_by_pictures(shared, &mut decoder)?,
        };
        if index.times.is_empty() {
            return Err(VideoError::Damaged("it has no pictures".into()));
        }
        if let Some(known) = decoder.known() {
            // Otherwise a number could mean another picture.
            if known.count != index.len() {
                return Err(VideoError::Damaged(format!(
                    "it has {} pictures, but Windows finds {}",
                    known.count,
                    index.len()
                )));
            }
            index.broken = known.broken;
        }
        let index = Arc::new(index);
        shared.lock().index = Some(Arc::clone(&index));
        shared.changed.notify_all();
        let mut worker = Worker {
            shared,
            decoder,
            index,
            next: None,
        };
        worker.serve()
    }

    fn serve(&mut self) -> Result<()> {
        loop {
            let state = self.shared.lock();
            if state.closing || state.dead.is_some() {
                return Ok(());
            }
            let done = |n: &u32| state.pictures.contains_key(n) || state.failed.contains_key(n);
            let wanted = state.wanted.iter().map(|w| w.0).find(|n| !done(n));
            let ahead = state.last.and_then(|last| {
                let end = last.saturating_add(self.shared.limits.ahead);
                let next = self.next.filter(|n| *n > last && *n <= end);
                next.filter(|n| *n < self.index.len() && !done(n))
            });
            match (wanted, ahead) {
                (Some(frame), _) => {
                    drop(state);
                    self.fetch(frame)?;
                }
                (None, Some(frame)) => {
                    drop(state);
                    self.advance(frame, false)?;
                }
                (None, None) => drop(self.shared.wait(state, Duration::from_secs(1))),
            }
        }
    }

    /// Decode a picture that someone waits for, or note that it cannot be.
    fn fetch(&mut self, frame: u32) -> Result<()> {
        if self.index.is_broken(frame) {
            self.shared
                .lock()
                .failed
                .insert(frame, VideoError::Frame(frame));
            self.shared.changed.notify_all();
            return Ok(());
        }
        let start = self.index.start(frame);
        let on_the_way = self
            .next
            .is_some_and(|n| n <= frame && start <= n.saturating_add(READ_ON));
        let jumps = self.index.starts(frame).into_iter().map(Some);
        let ways = on_the_way.then_some(None).into_iter().chain(jumps);
        for way in ways {
            if let Some(start) = way {
                let time = start.map(|n: u32| self.index.times[n as usize]);
                self.next = None;
                self.shared.watched(|| self.decoder.seek(time))?;
                self.next = Some(start.unwrap_or(0));
            }
            match self.advance(frame, true)? {
                Reached::Yes | Reached::Abandoned => return Ok(()),
                Reached::No => {}
            }
        }
        let mut state = self.shared.lock();
        state.failed.insert(frame, VideoError::Frame(frame));
        self.shared.changed.notify_all();
        Ok(())
    }

    /// Decode from the present place up to `frame` and keep what comes by.
    fn advance(&mut self, frame: u32, for_someone: bool) -> Result<Reached> {
        let mut strange = 0;
        while let Some(next) = self.next.filter(|n| *n <= frame) {
            if for_someone && !self.shared.lock().wanted.iter().any(|w| w.0 == frame) {
                return Ok(Reached::Abandoned);
            }
            let raw = match self.shared.watched(|| self.decoder.picture()) {
                // Damage in one place must not take the rest away.
                Ok(None) | Err(VideoError::System(_) | VideoError::Damaged(_)) => {
                    self.next = None;
                    break;
                }
                Ok(Some(raw)) => raw,
                Err(e) => return Err(e),
            };
            let Some(number) = self.index.number(raw.time) else {
                strange += 1;
                if strange > MAX_STRANGE {
                    return Err(VideoError::Damaged("the times of the pictures".into()));
                }
                continue;
            };
            strange = 0;
            // After a jump: from before the start, or without what they need.
            if number < next {
                continue;
            }
            self.next = Some(number + 1);
            if raw.corrupt || self.index.is_broken(number) {
                continue;
            }
            let picture = Picture::from_nv12(&raw.data, &raw.layout)?;
            self.keep(number, picture);
            if number == frame {
                return Ok(Reached::Yes);
            }
        }
        Ok(Reached::No)
    }

    fn keep(&self, number: u32, picture: Picture) {
        let mut state = self.shared.lock();
        // A second way may give what a first one did not.
        state.failed.remove(&number);
        state.pictures.insert(number, Arc::new(picture));
        // Those next to the place where the user is stay longest.
        let place = state.last.unwrap_or(number);
        let mut bytes: usize = state.pictures.values().map(|p| p.bytes()).sum();
        while bytes > self.shared.limits.cache_bytes {
            let wanted = |n: u32| state.wanted.iter().any(|w| w.0 == n);
            let candidates = state.pictures.keys().copied().filter(|n| !wanted(*n));
            let Some(far) = candidates.max_by_key(|n| n.abs_diff(place)) else {
                break;
            };
            bytes -= state.pictures.remove(&far).map_or(0, |p| p.bytes());
        }
        self.shared.changed.notify_all();
    }
}

/// `None` when the packets do not tell the time of each picture.
fn index_by_packets(shared: &Shared, decoder: &mut impl Decoder) -> Result<Option<Index>> {
    let mut packets = Vec::new();
    while let Some(packet) = shared.watched(|| decoder.packet())? {
        let Some(time) = packet.time else {
            return Ok(None);
        };
        check_count(packets.len())?;
        packets.push((time, packet.key));
    }
    packets.sort_unstable();
    if packets.windows(2).any(|w| w[0].0 == w[1].0) || !fits(&packets) {
        return Ok(None);
    }
    let keys = (0..).zip(&packets).filter(|(_, p)| p.1).map(|(i, _)| i);
    // Windows calls every packet of a transport stream a start.
    let told = packets.iter().any(|p| !p.1);
    Ok(Some(Index {
        keys: told.then(|| keys.collect()),
        times: packets.iter().map(|p| p.0).collect(),
        broken: Vec::new(),
    }))
}

/// Times that are nearly the same cannot be told apart later.
fn fits(packets: &[(i64, bool)]) -> bool {
    const LEAST: u64 = 10_000; // 1 ms
    packets.windows(2).all(|w| w[1].0.abs_diff(w[0].0) >= LEAST)
}

/// Slower, but it always gives the pictures that there are.
fn index_by_pictures(shared: &Shared, decoder: &mut impl Decoder) -> Result<Index> {
    shared.watched(|| decoder.seek(None))?;
    let mut packets = Vec::new();
    while let Some(raw) = shared.watched(|| decoder.picture())? {
        check_count(packets.len())?;
        packets.push((raw.time, false));
    }
    packets.sort_unstable();
    if !fits(&packets) {
        return Err(VideoError::Damaged("the times of the pictures".into()));
    }
    Ok(Index {
        times: packets.iter().map(|p| p.0).collect(),
        keys: None,
        broken: Vec::new(),
    })
}

fn check_count(count: usize) -> Result<()> {
    if count >= MAX_FRAMES {
        return Err(VideoError::Unsupported(format!(
            "more than {MAX_FRAMES} frames"
        )));
    }
    Ok(())
}
