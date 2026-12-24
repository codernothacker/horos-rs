use crate::EditError;
use std::ops::ControlFlow;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    /// `done` counts the voxels found, which rarely get to `total`.
    Growing,
    /// Adding the margin.
    Widening,
    /// Finding the voxels that can or do change.
    Marking,
    /// Reading all voxels, to know the volume again.
    Comparing,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Progress {
    pub stage: Stage,
    pub done: u64,
    pub total: u64,
}

pub(crate) type Callback<'a> = &'a mut dyn FnMut(Progress) -> ControlFlow<()>;

pub(crate) fn report(
    progress: Callback<'_>,
    stage: Stage,
    done: u64,
    total: u64,
) -> Result<(), EditError> {
    match progress(Progress { stage, done, total }) {
        ControlFlow::Continue(()) => Ok(()),
        ControlFlow::Break(()) => Err(EditError::Cancelled),
    }
}

/// Up to this many voxels one thread is faster.
const FEW: u64 = 1 << 20;

/// Calls `work` with the number and the content of every part of `size` elements, on several
/// threads when they stand for many voxels.
pub(crate) fn each_part<T: Send>(
    data: &mut [T],
    size: usize,
    voxels: u64,
    stage: Stage,
    progress: Callback<'_>,
    work: impl Fn(usize, &mut [T]) + Sync,
) -> Result<(), EditError> {
    let total = data.len().div_ceil(size) as u64;
    let threads = match voxels {
        0..=FEW => 1,
        _ => std::thread::available_parallelism().map_or(1, |n| n.get().min(8)),
    };
    let parts = Mutex::new(data.chunks_mut(size).enumerate());
    let (done, stop) = (AtomicU64::new(0), AtomicBool::new(false));
    let next = || {
        let part = parts.lock().unwrap_or_else(|e| e.into_inner()).next();
        part.filter(|_| !stop.load(Relaxed))
    };
    let run = |(i, part): (usize, &mut [T])| {
        work(i, part);
        done.fetch_add(1, Relaxed);
    };
    std::thread::scope(|scope| {
        for _ in 1..threads {
            // Without the thread this one does its part.
            let helper = || {
                while let Some(part) = next() {
                    run(part);
                }
            };
            let _ = std::thread::Builder::new().spawn_scoped(scope, helper);
        }
        loop {
            if let Err(e) = report(progress, stage, done.load(Relaxed), total) {
                stop.store(true, Relaxed);
                return Err(e);
            }
            match next() {
                Some(part) => run(part),
                None => return Ok(()),
            }
        }
    })?;
    // The others may have finished the last parts, so this is the first time that all are done.
    if threads > 1 {
        report(progress, stage, total, total)?;
    }
    Ok(())
}
