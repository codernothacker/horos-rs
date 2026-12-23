//! Work on a thread of its own, with progress and cancelling.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::thread;

use viewer_engine::CancelToken;

use crate::source::Frames;
use crate::volume::{BuildError, BuildOptions, SeriesVolume, build_volume};

/// Steps of a job: one per header and one per slice.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Progress {
    pub done: usize,
    /// 0 until it is known.
    pub total: usize,
}

#[derive(Default)]
struct Counter {
    done: AtomicUsize,
    total: AtomicUsize,
}

/// A running job. Dropping it cancels the work without waiting for it.
pub struct Job<T> {
    counter: Arc<Counter>,
    cancel: CancelToken,
    result: Receiver<Result<T, BuildError>>,
}

impl<T: Send + 'static> Job<T> {
    /// Runs `work` on a new thread. `wake` is called there after each step and at the end,
    /// and should only ask the UI to repaint. A panic in `work` becomes
    /// [`BuildError::Panicked`].
    pub fn spawn(
        work: impl FnOnce(&CancelToken, &mut dyn FnMut(Progress)) -> Result<T, BuildError>
        + Send
        + 'static,
        wake: impl Fn() + Send + 'static,
    ) -> Self {
        let (sender, result) = channel();
        let (counter, cancel) = (Arc::new(Counter::default()), CancelToken::default());
        let job = Self {
            counter: Arc::clone(&counter),
            cancel: cancel.clone(),
            result,
        };
        let on_error = sender.clone();
        let started = thread::Builder::new()
            .name("mpr-job".into())
            .spawn(move || {
                // A panic in the callback must not lose the result.
                let wake = || {
                    let _ = catch_unwind(AssertUnwindSafe(&wake));
                };
                let mut progress = |p: Progress| {
                    counter.total.store(p.total, Ordering::Relaxed);
                    counter.done.store(p.done, Ordering::Relaxed);
                    wake();
                };
                let result = catch_unwind(AssertUnwindSafe(|| work(&cancel, &mut progress)))
                    .unwrap_or(Err(BuildError::Panicked));
                let _ = sender.send(result);
                wake();
            });
        if started.is_err() {
            let _ = on_error.send(Err(BuildError::NoThread));
        }
        job
    }

    pub fn progress(&self) -> Progress {
        Progress {
            done: self.counter.done.load(Ordering::Relaxed),
            total: self.counter.total.load(Ordering::Relaxed),
        }
    }

    /// The job ends soon, usually with [`BuildError::Cancelled`].
    pub fn cancel(&self) {
        self.cancel.cancel();
    }

    /// The result, once; after that [`BuildError::Cancelled`]. `None` while the work goes on.
    /// Never blocks.
    pub fn poll(&self) -> Option<Result<T, BuildError>> {
        match self.result.try_recv() {
            Ok(result) => Some(result),
            Err(TryRecvError::Empty) => None,
            // Only when the result was taken already.
            Err(TryRecvError::Disconnected) => Some(Err(BuildError::Cancelled)),
        }
    }

    /// Blocks until the work is done.
    pub fn wait(self) -> Result<T, BuildError> {
        self.result.recv().unwrap_or(Err(BuildError::Cancelled))
    }
}

impl Job<SeriesVolume> {
    /// Builds a volume from all frames of a series. See [`build_volume`].
    pub fn volume(
        frames: Arc<dyn Frames>,
        options: BuildOptions,
        wake: impl Fn() + Send + 'static,
    ) -> Self {
        Self::spawn(
            move |cancel, progress| build_volume(&*frames, &options, cancel, progress),
            wake,
        )
    }
}

impl<T> Drop for Job<T> {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}
