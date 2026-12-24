//! Frames to build a volume from.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::Duration;

use viewer_engine::{
    CancelToken, Focus, FrameHeader, FrameSource, FrameStatus, LoadError, LoadedFrame, Series,
};
use viewer_types::FrameRef;

/// The frames of a series, in any order. Called on a worker thread, and may block.
pub trait Frames: Send + Sync {
    fn len(&self) -> usize;

    fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn header(&self, index: usize, cancel: &CancelToken) -> Result<Arc<FrameHeader>, LoadError>;

    fn load(&self, index: usize, cancel: &CancelToken) -> Result<Arc<LoadedFrame>, LoadError>;
}

const POLL: Duration = Duration::from_millis(2);

/// A series of the engine, so that decoded frames, the SUV conversion and the cache are
/// shared with the 2D viewer. Open a [`Series`] for this alone, because it moves the focus.
/// Frames that the 2D viewer has decoded are not decoded again, and all frames stay in the
/// cache within its limit after this is dropped.
pub struct SeriesFrames {
    series: Series,
    focus: Mutex<usize>,
}

impl SeriesFrames {
    pub fn new(series: Series) -> Self {
        series.set_focus(Focus::frame(0));
        Self {
            series,
            focus: Mutex::new(0),
        }
    }
}

fn closed() -> LoadError {
    LoadError::decode("the loader was closed")
}

impl Frames for SeriesFrames {
    fn len(&self) -> usize {
        self.series.len()
    }

    fn header(&self, index: usize, cancel: &CancelToken) -> Result<Arc<FrameHeader>, LoadError> {
        loop {
            cancel.check()?;
            if let Some(header) = self.series.header(index) {
                return header;
            }
            // The frame in focus is always scheduled, unless the loader has gone.
            let focus = *self.focus.lock().unwrap_or_else(PoisonError::into_inner);
            if index >= self.len()
                || matches!(self.series.get(focus), FrameStatus::NotScheduled)
                    && self.series.header(index).is_none()
            {
                return Err(closed());
            }
            thread::sleep(POLL);
        }
    }

    fn load(&self, index: usize, cancel: &CancelToken) -> Result<Arc<LoadedFrame>, LoadError> {
        // Held while waiting: a second caller would move the focus away.
        let mut focus = self.focus.lock().unwrap_or_else(PoisonError::into_inner);
        self.series.set_focus(Focus {
            direction: if index >= *focus { 1 } else { -1 },
            ..Focus::frame(index)
        });
        *focus = index;
        loop {
            cancel.check()?;
            match self.series.get(index) {
                FrameStatus::Ready(frame) => return Ok(frame),
                FrameStatus::Failed(error) => return Err(error),
                FrameStatus::Loading | FrameStatus::Stalled => thread::sleep(POLL),
                FrameStatus::NotScheduled | FrameStatus::OutOfRange => return Err(closed()),
            }
        }
    }
}

/// Reads directly from a [`FrameSource`], without a cache.
pub struct SourceFrames {
    source: Arc<dyn FrameSource>,
    frames: Vec<FrameRef>,
}

impl SourceFrames {
    pub fn new(source: Arc<dyn FrameSource>, frames: Vec<FrameRef>) -> Self {
        Self { source, frames }
    }

    fn call<T>(
        &self,
        index: usize,
        f: impl FnOnce(&FrameRef) -> Result<T, LoadError>,
    ) -> Result<Arc<T>, LoadError> {
        let frame = self
            .frames
            .get(index)
            .ok_or_else(|| LoadError::decode("there is no such frame"))?;
        // As in the loader: third-party decoders may panic.
        catch_unwind(AssertUnwindSafe(|| f(frame)))
            .unwrap_or(Err(LoadError::Panicked))
            .map(Arc::new)
    }
}

impl Frames for SourceFrames {
    fn len(&self) -> usize {
        self.frames.len()
    }

    fn header(&self, index: usize, cancel: &CancelToken) -> Result<Arc<FrameHeader>, LoadError> {
        cancel.check()?;
        self.call(index, |f| self.source.header(f))
    }

    fn load(&self, index: usize, cancel: &CancelToken) -> Result<Arc<LoadedFrame>, LoadError> {
        self.call(index, |f| self.source.decode(f, cancel))
    }
}

/// Some frames of a series as a series of its own, for example one echo.
pub struct Selection {
    frames: Arc<dyn Frames>,
    chosen: Vec<usize>,
}

impl Selection {
    /// `chosen` are indices into `frames`.
    pub fn new(frames: Arc<dyn Frames>, chosen: Vec<usize>) -> Self {
        Self { frames, chosen }
    }

    fn index(&self, index: usize) -> Result<usize, LoadError> {
        self.chosen
            .get(index)
            .copied()
            .filter(|i| *i < self.frames.len())
            .ok_or_else(|| LoadError::decode("there is no such frame"))
    }
}

impl Frames for Selection {
    fn len(&self) -> usize {
        self.chosen.len()
    }

    fn header(&self, index: usize, cancel: &CancelToken) -> Result<Arc<FrameHeader>, LoadError> {
        self.frames.header(self.index(index)?, cancel)
    }

    fn load(&self, index: usize, cancel: &CancelToken) -> Result<Arc<LoadedFrame>, LoadError> {
        self.frames.load(self.index(index)?, cancel)
    }
}
