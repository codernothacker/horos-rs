//! Background decoding on a bounded pool, with a byte-limited cache.
//!
//! No call here waits for a disk. There is no queue: a worker that becomes free picks the
//! most useful missing frame, so moving the focus re-orders all remaining work at once.

use std::collections::{BTreeMap, HashMap};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use viewer_types::FrameRef;

use crate::source::{CancelToken, FrameHeader, FrameSource, LoadError, LoadedFrame};
use crate::spatial::{SeriesGeometry, Slice};

/// Assumed size of a frame until a header or a decoded frame tells it.
const UNKNOWN_FRAME_BYTES: usize = 512 * 512 * 4;

#[derive(Clone, Debug)]
pub struct LoaderConfig {
    /// Threads that decode at the same time, at least 1.
    pub workers: usize,
    /// Limit for decoded pixels, shared by all series. Only frames that are visible now may
    /// exceed it. Frames that a caller still holds are not counted once evicted.
    pub cache_bytes: usize,
    /// A read that takes longer counts as stalled, and another thread takes its place.
    pub stall_after: Duration,
    /// Limit for all worker threads, stalled ones included.
    pub max_threads: usize,
}

impl Default for LoaderConfig {
    /// Up to 4 workers, 1 GiB, 5 s and 16 threads.
    fn default() -> Self {
        Self {
            workers: thread::available_parallelism().map_or(2, |n| n.get().clamp(1, 4)),
            cache_bytes: 1 << 30,
            stall_after: Duration::from_secs(5),
            max_threads: 16,
        }
    }
}

/// What the user is looking at in one series.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Focus {
    /// First visible frame.
    pub first: usize,
    /// Number of visible frames, more than 1 with image tiling. 0 means that nothing is
    /// visible and nothing is decoded.
    pub count: usize,
    /// Scroll direction: positive, negative, or 0 for unknown.
    pub direction: i32,
    /// After the last frame comes the first, as in a cine loop.
    pub wrap: bool,
}

impl Focus {
    /// One visible frame, no direction.
    pub fn frame(index: usize) -> Self {
        Self {
            first: index,
            count: 1,
            ..Self::default()
        }
    }

    /// All frames of a series of `n`, the most useful first, and the number of visible ones.
    fn order(&self, n: usize) -> (Vec<usize>, usize) {
        if n == 0 {
            return (Vec::new(), 0);
        }
        let first = self.first.min(n - 1);
        let end = first.saturating_add(self.count).min(n);
        let mut order: Vec<usize> = (first..end).collect();
        let visible = order.len();
        // Steps upwards from the last visible frame, and downwards from the first.
        let base = if visible == 0 { first } else { end - 1 };
        let up = |k: usize| {
            let i = base + k;
            if i < n {
                Some(i)
            } else {
                self.wrap.then(|| i % n)
            }
        };
        let down = |k: usize| match first.checked_sub(k) {
            Some(i) => Some(i),
            None => self.wrap.then(|| first + n - k),
        };
        if visible == 0 {
            order.push(first);
        }
        // Against the direction one step counts as three; the direction wins a tie.
        let up_first = |u: usize, d: usize| match self.direction.signum() {
            1 => u <= 3 * d,
            -1 => 3 * u < d,
            _ => u <= d,
        };
        let (mut u, mut d) = (1, 1);
        while order.len() < n {
            match (up(u), down(d)) {
                (Some(i), other) if other.is_none() || up_first(u, d) => {
                    order.push(i);
                    u += 1;
                }
                (_, Some(i)) => {
                    order.push(i);
                    d += 1;
                }
                (_, None) => break,
            }
        }
        (order, visible)
    }
}

#[derive(Clone, Debug)]
pub enum FrameStatus {
    Ready(Arc<LoadedFrame>),
    /// Will be loaded; the wake-up callback runs when that is done.
    Loading,
    /// As `Loading`, but the disk has not answered for longer than
    /// [`LoaderConfig::stall_after`].
    Stalled,
    /// Stays until [`Series::retry`]. Other frames are not affected.
    Failed(LoadError),
    /// Too far from the focus to be loaded within the memory limit. Move the focus to load it.
    NotScheduled,
    /// The series has no such frame.
    OutOfRange,
}

impl FrameStatus {
    pub fn ready(&self) -> Option<&Arc<LoadedFrame>> {
        match self {
            Self::Ready(f) => Some(f),
            _ => None,
        }
    }
}

/// A snapshot for a status display.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LoaderStats {
    pub cached_bytes: usize,
    pub cached_frames: usize,
    /// Reads and decodes in progress, stalled ones included.
    pub running: usize,
    pub stalled: usize,
    pub threads: usize,
}

type SlotId = usize;
type JobId = u64;
type SeriesId = u64;

enum PixelState {
    Missing,
    Ready {
        frame: Arc<LoadedFrame>,
        bytes: usize,
        used: u64,
    },
    Failed(LoadError),
}

/// One frame, shared by all series that contain it.
struct Slot {
    frame: Arc<FrameRef>,
    /// `None` until it is read.
    header: Option<Result<Arc<FrameHeader>, LoadError>>,
    header_job: bool,
    pixels: PixelState,
    decode_job: Option<JobId>,
    users: Vec<(SeriesId, usize)>,
}

struct SeriesState {
    slots: Vec<SlotId>,
    /// Series indices, the most useful first.
    order: Vec<usize>,
    /// Position of each index in `order`.
    rank: Vec<usize>,
    /// Leading entries of `order` that are visible.
    visible: usize,
    /// Leading entries of `order` that are to be loaded.
    window: usize,
    /// All entries of `order` before this one have a header or a header job.
    header_cursor: usize,
    headers_done: usize,
    /// Largest known frame, once known.
    frame_bytes: Option<usize>,
    geometry: Option<Arc<SeriesGeometry>>,
}

impl SeriesState {
    fn set_focus(&mut self, focus: Focus) {
        (self.order, self.visible) = focus.order(self.slots.len());
        for (rank, index) in self.order.iter().enumerate() {
            self.rank[*index] = rank;
        }
        self.header_cursor = 0;
    }

    fn estimate(&self) -> usize {
        self.frame_bytes.unwrap_or(UNKNOWN_FRAME_BYTES).max(1)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum JobKind {
    Header,
    Decode,
}

struct Job {
    slot: SlotId,
    kind: JobKind,
    started: Instant,
    stalled: bool,
    /// Its result is about the frame as it was before [`FrameLoader::reload`].
    outdated: bool,
    cancel: CancelToken,
}

struct State {
    slots: Vec<Option<Slot>>,
    free: Vec<SlotId>,
    ids: HashMap<Arc<FrameRef>, SlotId>,
    series: BTreeMap<SeriesId, SeriesState>,
    jobs: BTreeMap<JobId, Job>,
    next_id: u64,
    cached_bytes: usize,
    limit: usize,
    /// Counts uses of the cache, for its order.
    clock: u64,
    threads: usize,
    workers: usize,
    max_threads: usize,
    shutdown: bool,
}

struct Shared {
    source: Arc<dyn FrameSource>,
    state: Mutex<State>,
    /// There may be something to do for a worker.
    work: Condvar,
    /// A job started while no other one was being watched, or the loader shuts down.
    watch: Condvar,
    stall_after: Duration,
    wake: Box<dyn Fn() + Send + Sync>,
}

impl State {
    fn slot(&self, id: SlotId) -> Option<&Slot> {
        self.slots.get(id)?.as_ref()
    }

    fn slot_mut(&mut self, id: SlotId) -> Option<&mut Slot> {
        self.slots.get_mut(id)?.as_mut()
    }

    fn new_id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    /// The slot of a frame, with one more user.
    fn attach(&mut self, frame: FrameRef, user: (SeriesId, usize)) -> SlotId {
        if let Some(id) = self.ids.get(&frame).copied()
            && let Some(slot) = self.slot_mut(id)
        {
            slot.users.push(user);
            return id;
        }
        let frame = Arc::new(frame);
        let slot = Slot {
            frame: Arc::clone(&frame),
            header: None,
            header_job: false,
            pixels: PixelState::Missing,
            decode_job: None,
            users: vec![user],
        };
        let id = match self.free.pop() {
            Some(id) => {
                self.slots[id] = Some(slot);
                id
            }
            None => {
                self.slots.push(Some(slot));
                self.slots.len() - 1
            }
        };
        self.ids.insert(frame, id);
        id
    }

    /// Removes a slot that nobody needs: no user, no job and no cached pixels.
    fn release(&mut self, id: SlotId) {
        let unused = self.slot(id).is_some_and(|s| {
            s.users.is_empty()
                && !s.header_job
                && s.decode_job.is_none()
                && !matches!(s.pixels, PixelState::Ready { .. })
        });
        if unused && let Some(slot) = self.slots[id].take() {
            self.ids.remove(&slot.frame);
            self.free.push(id);
        }
    }

    /// Best rank of a slot that is to be loaded, and whether it is visible.
    fn wanted(&self, slot: &Slot) -> Option<(usize, bool)> {
        slot.users
            .iter()
            .filter_map(|(id, index)| {
                let s = self.series.get(id)?;
                let rank = s.rank[*index];
                (rank < s.window).then_some((rank, rank < s.visible))
            })
            .reduce(|a, b| (a.0.min(b.0), a.1 || b.1))
    }

    /// Divides the memory: visible frames first, the rest in equal parts among the series
    /// that are on screen. What a small series does not need goes to the larger ones.
    fn plan(&mut self) {
        let visible: usize = self
            .series
            .values()
            .map(|s| s.visible.saturating_mul(s.estimate()))
            .fold(0, usize::saturating_add);
        let mut room = self.limit.saturating_sub(visible);
        let (mut shown, hidden): (Vec<_>, Vec<_>) =
            self.series.values_mut().partition(|s| s.visible > 0);
        for s in hidden {
            s.window = 0;
        }
        let rest = |s: &SeriesState| s.order.len().saturating_sub(s.visible);
        shown.sort_by_key(|s| rest(s).saturating_mul(s.estimate()));
        let mut others = shown.len();
        for s in shown {
            let more = rest(s).min(room / others / s.estimate());
            s.window = (s.visible + more).min(s.order.len());
            room -= more * s.estimate();
            others -= 1;
        }
    }

    /// Evicts until the cache fits: first what is not wanted, the least recently used first,
    /// then read-ahead, the farthest first. Visible frames stay.
    fn trim(&mut self) {
        while self.cached_bytes > self.limit {
            let victim = self
                .slots
                .iter()
                .enumerate()
                .filter_map(|(id, slot)| {
                    let slot = slot.as_ref()?;
                    let PixelState::Ready { used, .. } = slot.pixels else {
                        return None;
                    };
                    match self.wanted(slot) {
                        None => Some(((0, used), id)),
                        Some((rank, false)) => Some(((1, u64::MAX - rank as u64), id)),
                        Some((_, true)) => None,
                    }
                })
                .min();
            let Some((_, id)) = victim else {
                return;
            };
            self.evict(id);
        }
    }

    fn evict(&mut self, id: SlotId) {
        if let Some(slot) = self.slot_mut(id)
            && let PixelState::Ready { bytes, .. } = slot.pixels
        {
            slot.pixels = PixelState::Missing;
            self.cached_bytes -= bytes;
        }
        self.release(id);
    }

    /// Cancels decodes whose frame is not wanted any more.
    fn cancel_unwanted(&self) {
        for job in self.jobs.values().filter(|j| j.kind == JobKind::Decode) {
            if self
                .slot(job.slot)
                .is_none_or(|slot| self.wanted(slot).is_none())
            {
                job.cancel.cancel();
            }
        }
    }

    fn stalled(&self) -> usize {
        self.jobs.values().filter(|j| j.stalled).count()
    }

    /// Jobs of a series, and how many of them are stalled.
    fn jobs_of(&self, series: SeriesId) -> (usize, usize) {
        let mut count = (0, 0);
        for job in self.jobs.values() {
            let slot = self.slot(job.slot);
            if slot.is_some_and(|s| s.users.iter().any(|u| u.0 == series)) {
                count.0 += 1;
                count.1 += usize::from(job.stalled);
            }
        }
        count
    }

    /// The most useful thing to do now.
    fn pick(&mut self) -> Option<(SlotId, JobKind)> {
        // One series on a dead disk must not use up the threads of the others.
        let open: Vec<SeriesId> = self
            .series
            .keys()
            .copied()
            .filter(|id| self.jobs_of(*id).0 < self.workers)
            .collect();
        if let Some(slot) = self.missing(&open, true) {
            return Some((slot, JobKind::Decode));
        }
        let headers = self
            .jobs
            .values()
            .filter(|j| j.kind == JobKind::Header && !j.stalled)
            .count();
        // Headers are needed for synchronisation, but must not hold up all read-ahead.
        if headers < (self.workers / 2).max(1)
            && let Some(slot) = self.unread_header(&open)
        {
            return Some((slot, JobKind::Header));
        }
        if let Some(slot) = self.missing(&open, false)
            && self.has_room(slot)
        {
            return Some((slot, JobKind::Decode));
        }
        Some((self.unread_header(&open)?, JobKind::Header))
    }

    /// The missing frame with the best rank.
    fn missing(&self, open: &[SeriesId], visible: bool) -> Option<SlotId> {
        open.iter()
            .filter_map(|id| {
                let s = self.series.get(id)?;
                let end = if visible { s.visible } else { s.window };
                s.order[..end].iter().enumerate().find_map(|(rank, index)| {
                    let id = s.slots[*index];
                    let slot = self.slot(id)?;
                    let missing =
                        matches!(slot.pixels, PixelState::Missing) && slot.decode_job.is_none();
                    missing.then_some((rank, id))
                })
            })
            .min()
            .map(|(_, id)| id)
    }

    /// Whether one more frame fits without evicting another one that is wanted.
    fn has_room(&self, id: SlotId) -> bool {
        let estimate = |slot: &Slot| {
            slot.users
                .iter()
                .filter_map(|u| Some(self.series.get(&u.0)?.estimate()))
                .max()
                .unwrap_or(0)
        };
        let kept: usize = self
            .slots
            .iter()
            .flatten()
            .map(|slot| match slot.pixels {
                PixelState::Ready { bytes, .. } if self.wanted(slot).is_some() => bytes,
                _ if slot.decode_job.is_some() => estimate(slot),
                _ => 0,
            })
            .fold(0, usize::saturating_add);
        let more = self.slot(id).map_or(0, estimate);
        kept.saturating_add(more) <= self.limit
    }

    fn unread_header(&mut self, open: &[SeriesId]) -> Option<SlotId> {
        for id in open {
            let Some(s) = self.series.get_mut(id) else {
                continue;
            };
            while let Some(index) = s.order.get(s.header_cursor) {
                let slot = s.slots[*index];
                if let Some(Some(found)) = self.slots.get(slot)
                    && found.header.is_none()
                    && !found.header_job
                {
                    return Some(slot);
                }
                s.header_cursor += 1;
            }
        }
        None
    }

    fn set_header(&mut self, id: SlotId, header: Result<Arc<FrameHeader>, LoadError>) {
        let bytes = header
            .as_ref()
            .map_or(0, |h| h.width as usize * h.height as usize * 4);
        let Some(slot) = self.slot_mut(id) else {
            return;
        };
        if slot.header.is_some() {
            return;
        }
        slot.header = Some(header);
        for user in slot.users.clone() {
            if let Some(s) = self.series.get_mut(&user.0) {
                s.headers_done += 1;
                s.geometry = None;
            }
        }
        self.learn_size(id, bytes);
    }

    /// Forgets what is known of a frame. It is read again as if it was new.
    fn forget(&mut self, id: SlotId) {
        for job in self.jobs.values_mut().filter(|j| j.slot == id) {
            job.outdated = true;
            job.cancel.cancel();
        }
        let Some(slot) = self.slot_mut(id) else {
            return;
        };
        let known = slot.header.take().is_some();
        let pixels = std::mem::replace(&mut slot.pixels, PixelState::Missing);
        let users = slot.users.clone();
        if let PixelState::Ready { bytes, .. } = pixels {
            self.cached_bytes -= bytes;
        }
        for (series, _) in users {
            if let Some(s) = self.series.get_mut(&series) {
                s.headers_done -= usize::from(known);
                s.geometry = None;
                s.header_cursor = 0;
            }
        }
        self.release(id);
    }

    /// Ends a job without a result.
    fn give_up(&mut self, id: SlotId, kind: JobKind) {
        let Some(slot) = self.slot_mut(id) else {
            return;
        };
        match kind {
            JobKind::Header => slot.header_job = false,
            JobKind::Decode => slot.decode_job = None,
        }
        for (series, _) in slot.users.clone() {
            if let Some(s) = self.series.get_mut(&series) {
                s.header_cursor = 0;
            }
        }
    }

    fn learn_size(&mut self, id: SlotId, bytes: usize) {
        let users = self.slot(id).map_or(Vec::new(), |s| s.users.clone());
        let mut changed = false;
        for user in users {
            if let Some(s) = self.series.get_mut(&user.0)
                && bytes > s.frame_bytes.unwrap_or(0)
            {
                s.frame_bytes = Some(bytes);
                changed = true;
            }
        }
        if changed {
            self.plan();
        }
    }

    fn set_pixels(&mut self, id: SlotId, result: Result<LoadedFrame, LoadError>) {
        self.clock += 1;
        let used = self.clock;
        match result {
            Ok(loaded) => {
                let bytes = loaded.bytes();
                self.set_header(id, Ok(Arc::clone(&loaded.header)));
                self.learn_size(id, bytes);
                if let Some(slot) = self.slot_mut(id) {
                    slot.pixels = PixelState::Ready {
                        frame: Arc::new(loaded),
                        bytes,
                        used,
                    };
                    self.cached_bytes += bytes;
                }
                self.trim();
            }
            Err(LoadError::Cancelled) => {}
            Err(error) => {
                if let Some(slot) = self.slot_mut(id) {
                    slot.pixels = PixelState::Failed(error);
                }
            }
        }
    }
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn call_wake(&self) {
        // A panic in the callback must not take a worker with it.
        let _ = catch_unwind(AssertUnwindSafe(|| (self.wake)()));
    }

    /// Starts workers for the free places, stalled ones not counted.
    fn fill_threads(self: &Arc<Self>, state: &mut State) -> std::io::Result<()> {
        while state.threads < (state.workers + state.stalled()).min(state.max_threads) {
            let shared = Arc::clone(self);
            thread::Builder::new()
                .name("frame-loader".into())
                .spawn(move || shared.work_loop())?;
            state.threads += 1;
        }
        Ok(())
    }

    fn work_loop(&self) {
        let mut state = self.lock();
        loop {
            // More threads than places: a stalled read has come back.
            if state.shutdown || state.threads > state.workers + state.stalled() {
                state.threads -= 1;
                return;
            }
            let Some((slot_id, kind)) = state.pick() else {
                state = self
                    .work
                    .wait(state)
                    .unwrap_or_else(PoisonError::into_inner);
                continue;
            };
            let id = state.new_id();
            let Some(slot) = state.slot_mut(slot_id) else {
                continue;
            };
            match kind {
                JobKind::Header => slot.header_job = true,
                JobKind::Decode => slot.decode_job = Some(id),
            }
            let frame = Arc::clone(&slot.frame);
            let cancel = CancelToken::default();
            let job = Job {
                slot: slot_id,
                kind,
                started: Instant::now(),
                stalled: false,
                outdated: false,
                cancel: cancel.clone(),
            };
            // Otherwise the watcher already waits for an older job.
            if state.jobs.values().all(|j| j.stalled) {
                self.watch.notify_all();
            }
            state.jobs.insert(id, job);
            drop(state);

            // Third-party code may panic, and then only this frame has failed.
            let finish: Box<dyn FnOnce(&mut State)> = match kind {
                JobKind::Header => {
                    let run = AssertUnwindSafe(|| self.source.header(&frame));
                    let header = catch_unwind(run)
                        .unwrap_or(Err(LoadError::Panicked))
                        .map(Arc::new);
                    Box::new(move |state| {
                        if let Some(slot) = state.slot_mut(slot_id) {
                            slot.header_job = false;
                        }
                        state.set_header(slot_id, header);
                    })
                }
                JobKind::Decode => {
                    let run = AssertUnwindSafe(|| self.source.decode(&frame, &cancel));
                    let mut result = catch_unwind(run).unwrap_or(Err(LoadError::Panicked));
                    // Only this loader can say that a frame is not needed.
                    if result.is_err() && cancel.is_cancelled() {
                        result = Err(LoadError::Cancelled);
                    } else if result.as_ref().err() == Some(&LoadError::Cancelled) {
                        result = Err(LoadError::decode("the decoder gave up"));
                    }
                    Box::new(move |state| {
                        if let Some(slot) = state.slot_mut(slot_id) {
                            slot.decode_job = None;
                        }
                        state.set_pixels(slot_id, result);
                    })
                }
            };

            state = self.lock();
            let outdated = state.jobs.remove(&id).is_some_and(|j| j.outdated);
            if outdated {
                state.give_up(slot_id, kind);
            } else {
                finish(&mut state);
            }
            state.release(slot_id);
            drop(state);
            self.work.notify_all();
            self.call_wake();
            state = self.lock();
        }
    }

    /// Finds reads that hang, and starts threads in their place.
    fn watch_loop(self: Arc<Self>) {
        let mut state = self.lock();
        while !state.shutdown {
            let now = Instant::now();
            let mut newly = false;
            let mut next: Option<Duration> = None;
            for job in state.jobs.values_mut().filter(|j| !j.stalled) {
                let age = now.saturating_duration_since(job.started);
                if age >= self.stall_after {
                    job.stalled = true;
                    newly = true;
                } else {
                    let left = self.stall_after - age;
                    next = Some(next.map_or(left, |n| n.min(left)));
                }
            }
            if newly {
                // Without a new thread the others go on; there is nothing better to do.
                let _ = self.fill_threads(&mut state);
                drop(state);
                self.work.notify_all();
                self.call_wake();
                state = self.lock();
                continue;
            }
            state = match next {
                Some(left) => {
                    self.watch
                        .wait_timeout(state, left)
                        .unwrap_or_else(PoisonError::into_inner)
                        .0
                }
                None => self
                    .watch
                    .wait(state)
                    .unwrap_or_else(PoisonError::into_inner),
            };
        }
    }
}

/// The worker pool and the cache. Create one per application. Dropping it stops the work
/// without waiting for reads that are in progress; the open [`Series`] then load no more.
pub struct FrameLoader {
    shared: Arc<Shared>,
}

impl FrameLoader {
    /// `wake` is called on a worker thread, with no lock held, each time something that a
    /// caller can see has changed. It should only ask the UI to repaint.
    ///
    /// Fails when the threads cannot be started.
    pub fn new(
        source: Arc<dyn FrameSource>,
        config: LoaderConfig,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> std::io::Result<Self> {
        let workers = config.workers.max(1);
        let loader = Self {
            shared: Arc::new(Shared {
                source,
                state: Mutex::new(State {
                    slots: Vec::new(),
                    free: Vec::new(),
                    ids: HashMap::new(),
                    series: BTreeMap::new(),
                    jobs: BTreeMap::new(),
                    next_id: 0,
                    cached_bytes: 0,
                    limit: config.cache_bytes,
                    clock: 0,
                    threads: 0,
                    workers,
                    max_threads: config.max_threads.max(workers),
                    shutdown: false,
                }),
                work: Condvar::new(),
                watch: Condvar::new(),
                stall_after: config.stall_after,
                wake: Box::new(wake),
            }),
        };
        // On an error the drop of `loader` stops the threads that did start.
        loader.shared.fill_threads(&mut loader.shared.lock())?;
        let shared = Arc::clone(&loader.shared);
        thread::Builder::new()
            .name("frame-loader-watch".into())
            .spawn(move || shared.watch_loop())?;
        Ok(loader)
    }

    /// Starts reading headers right away. Frames are decoded after [`Series::set_focus`].
    /// A frame that is open in several series is decoded and stored once.
    pub fn open(&self, frames: Vec<FrameRef>) -> Series {
        let mut state = self.shared.lock();
        let id = state.new_id();
        let n = frames.len();
        let frames: Arc<[FrameRef]> = frames.into();
        let slots: Vec<SlotId> = frames
            .iter()
            .enumerate()
            .map(|(index, frame)| state.attach(frame.clone(), (id, index)))
            .collect();
        let known: Vec<_> = slots
            .iter()
            .filter_map(|s| state.slot(*s)?.header.as_ref())
            .collect();
        let mut series = SeriesState {
            headers_done: known.len(),
            frame_bytes: known
                .iter()
                .filter_map(|h| h.as_ref().ok())
                .map(|h| h.width as usize * h.height as usize * 4)
                .max(),
            slots,
            order: Vec::new(),
            rank: vec![0; n],
            visible: 0,
            window: 0,
            header_cursor: 0,
            geometry: None,
        };
        series.set_focus(Focus::default());
        state.series.insert(id, series);
        drop(state);
        self.shared.work.notify_all();
        Series {
            shared: Arc::clone(&self.shared),
            id,
            frames,
        }
    }

    /// Changes the cache limit and evicts what no longer fits.
    pub fn set_cache_bytes(&self, bytes: usize) {
        let mut state = self.shared.lock();
        state.limit = bytes;
        state.plan();
        state.cancel_unwanted();
        state.trim();
        drop(state);
        self.shared.work.notify_all();
    }

    /// Reads these frames again, because the source now has something else for them. Until they
    /// are there, open series say that they are loading. Not for files that changed: a source
    /// can have its own memory of them.
    pub fn reload<'a>(&self, frames: impl IntoIterator<Item = &'a FrameRef>) {
        let mut state = self.shared.lock();
        for frame in frames {
            if let Some(id) = state.ids.get(frame).copied() {
                state.forget(id);
            }
        }
        drop(state);
        self.shared.work.notify_all();
    }

    /// Drops cached frames that belong to no open series, for example after files changed.
    pub fn forget_closed(&self) {
        let mut state = self.shared.lock();
        for id in 0..state.slots.len() {
            if state.slot(id).is_some_and(|s| s.users.is_empty()) {
                state.evict(id);
            }
        }
    }

    pub fn stats(&self) -> LoaderStats {
        let state = self.shared.lock();
        LoaderStats {
            cached_bytes: state.cached_bytes,
            cached_frames: state
                .slots
                .iter()
                .flatten()
                .filter(|s| matches!(s.pixels, PixelState::Ready { .. }))
                .count(),
            running: state.jobs.len(),
            stalled: state.stalled(),
            threads: state.threads,
        }
    }
}

impl Drop for FrameLoader {
    fn drop(&mut self) {
        let mut state = self.shared.lock();
        state.shutdown = true;
        for job in state.jobs.values() {
            job.cancel.cancel();
        }
        drop(state);
        self.shared.work.notify_all();
        self.shared.watch.notify_all();
    }
}

/// One open series. Dropping it cancels its work; its frames stay cached until the memory is
/// needed.
pub struct Series {
    shared: Arc<Shared>,
    id: SeriesId,
    frames: Arc<[FrameRef]>,
}

impl Series {
    pub fn len(&self) -> usize {
        self.frames.len()
    }

    pub fn is_empty(&self) -> bool {
        self.frames.is_empty()
    }

    pub fn frame_ref(&self, index: usize) -> Option<&FrameRef> {
        self.frames.get(index)
    }

    /// Orders all work around what is visible, and cancels what is no longer useful. Cheap
    /// enough to call for every scroll step.
    pub fn set_focus(&self, focus: Focus) {
        let mut state = self.shared.lock();
        if let Some(series) = state.series.get_mut(&self.id) {
            series.set_focus(focus);
        }
        state.plan();
        state.cancel_unwanted();
        state.trim();
        drop(state);
        self.shared.work.notify_all();
    }

    /// Never waits for a decoder or a disk.
    pub fn get(&self, index: usize) -> FrameStatus {
        let mut state = self.shared.lock();
        state.clock += 1;
        let now = state.clock;
        let slot_id = state.series.get(&self.id).and_then(|s| s.slots.get(index));
        let Some(slot_id) = slot_id.copied() else {
            return FrameStatus::OutOfRange;
        };
        if let Some(slot) = state.slot_mut(slot_id) {
            match &mut slot.pixels {
                PixelState::Ready { frame, used, .. } => {
                    *used = now;
                    return FrameStatus::Ready(Arc::clone(frame));
                }
                PixelState::Failed(error) => return FrameStatus::Failed(error.clone()),
                PixelState::Missing => {}
            }
        }
        let Some(slot) = state.slot(slot_id) else {
            return FrameStatus::OutOfRange;
        };
        if state.shutdown || state.wanted(slot).is_none() {
            return FrameStatus::NotScheduled;
        }
        let stalled = match slot.decode_job {
            Some(id) => state.jobs.get(&id).is_some_and(|j| j.stalled),
            // All threads this series may use are stuck.
            None => state.jobs_of(self.id).1 >= state.workers,
        };
        if stalled {
            FrameStatus::Stalled
        } else {
            FrameStatus::Loading
        }
    }

    /// Header of a frame, which usually arrives long before its pixels. `None` while it is
    /// not read yet, and outside the series.
    pub fn header(&self, index: usize) -> Option<Result<Arc<FrameHeader>, LoadError>> {
        let state = self.shared.lock();
        let slot = *state.series.get(&self.id)?.slots.get(index)?;
        state.slot(slot)?.header.clone()
    }

    /// Number of headers read or failed. Equal to [`Self::len`] when the scan is complete.
    pub fn headers_done(&self) -> usize {
        let state = self.shared.lock();
        state.series.get(&self.id).map_or(0, |s| s.headers_done)
    }

    /// Planes of all headers read so far, for [`crate::sync_frame`],
    /// [`crate::reference_lines`] and [`crate::locate_point`]. The same `Arc` is returned
    /// until something changes.
    ///
    /// The study and Frame of Reference are those of the first frame that has them. Frames
    /// with another Frame of Reference count as frames without a position.
    pub fn geometry(&self) -> Arc<SeriesGeometry> {
        let mut state = self.shared.lock();
        let Some(series) = state.series.get(&self.id) else {
            return Arc::default();
        };
        if let Some(geometry) = &series.geometry {
            return Arc::clone(geometry);
        }
        let headers: Vec<Option<&Arc<FrameHeader>>> = series
            .slots
            .iter()
            .map(|id| state.slot(*id)?.header.as_ref()?.as_ref().ok())
            .collect();
        let known = || headers.iter().flatten();
        let reference = known().find_map(|h| h.file.frame_of_reference_uid.clone());
        let geometry = Arc::new(SeriesGeometry {
            study_uid: known().find_map(|h| h.file.study_uid.clone()),
            slices: headers
                .iter()
                .map(|h| {
                    let h = (*h)?;
                    let same = h.file.frame_of_reference_uid == reference;
                    Some(Slice {
                        plane: h.geometry.filter(|_| same)?,
                        size: [h.width, h.height],
                        thickness: h.slice_thickness,
                    })
                })
                .collect(),
            frame_of_reference_uid: reference,
        });
        if let Some(series) = state.series.get_mut(&self.id) {
            series.geometry = Some(Arc::clone(&geometry));
        }
        geometry
    }

    /// The limit of the cache for decoded pixels, which all series share.
    pub fn cache_bytes(&self) -> usize {
        self.shared.lock().limit
    }

    /// Number of frames that can be shown at once.
    pub fn frames_ready(&self) -> usize {
        let state = self.shared.lock();
        let Some(series) = state.series.get(&self.id) else {
            return 0;
        };
        let ready = |id: &&SlotId| {
            state
                .slot(**id)
                .is_some_and(|s| matches!(s.pixels, PixelState::Ready { .. }))
        };
        series.slots.iter().filter(ready).count()
    }

    /// Frames that are still to be loaded, as far as the memory for them allows. None of a
    /// series that is not on screen.
    pub fn frames_wait(&self) -> usize {
        let state = self.shared.lock();
        let Some(series) = state.series.get(&self.id) else {
            return 0;
        };
        let missing = |index: &&usize| {
            let slot = state.slot(series.slots[**index]);
            slot.is_some_and(|s| matches!(s.pixels, PixelState::Missing))
        };
        series.order[..series.window].iter().filter(missing).count()
    }

    /// Tries a failed frame again.
    pub fn retry(&self, index: usize) {
        self.retry_range(index..index.saturating_add(1));
    }

    pub fn retry_all(&self) {
        self.retry_range(0..self.len());
    }

    fn retry_range(&self, range: std::ops::Range<usize>) {
        let mut state = self.shared.lock();
        let slots = state.series.get(&self.id).and_then(|s| s.slots.get(range));
        for id in slots.map(<[_]>::to_vec).unwrap_or_default() {
            let Some(slot) = state.slot_mut(id) else {
                continue;
            };
            if matches!(slot.pixels, PixelState::Failed(_)) {
                slot.pixels = PixelState::Missing;
            }
            if slot.header.as_ref().is_some_and(Result::is_err) {
                slot.header = None;
                for user in slot.users.clone() {
                    if let Some(s) = state.series.get_mut(&user.0) {
                        s.headers_done -= 1;
                        s.header_cursor = 0;
                    }
                }
            }
        }
        drop(state);
        self.shared.work.notify_all();
    }
}

impl Drop for Series {
    fn drop(&mut self) {
        let mut state = self.shared.lock();
        let Some(series) = state.series.remove(&self.id) else {
            return;
        };
        for id in series.slots {
            if let Some(slot) = state.slot_mut(id) {
                slot.users.retain(|u| u.0 != self.id);
                if slot.users.is_empty() && matches!(slot.pixels, PixelState::Failed(_)) {
                    slot.pixels = PixelState::Missing;
                }
            }
            state.release(id);
        }
        state.plan();
        state.cancel_unwanted();
        drop(state);
        self.shared.work.notify_all();
    }
}
