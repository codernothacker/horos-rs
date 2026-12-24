//! Not in the original: see `vendor/README.md` of the DICOM viewer.

use core::sync::atomic::{AtomicU64, Ordering};
use core::time::Duration;
use parking_lot::{Mutex, MutexGuard};
use std::boxed::Box;
use std::sync::OnceLock;

/// How often something is said about a long wait.
const STEP: Duration = Duration::from_secs(5);
/// In milliseconds. After two minutes nobody will let go of it any more.
static LIMIT: AtomicU64 = AtomicU64::new(120_000);
static STUCK: OnceLock<Box<dyn Fn() + Send + Sync>> = OnceLock::new();

/// Another limit, to try out what happens. The original has one second.
pub fn set_limit(limit: Duration) {
    LIMIT.store(limit.as_millis() as u64, Ordering::Relaxed);
}

/// Called once the limit is over, on the thread that waited. It should end the program: when it
/// returns, or without it, that thread panics. Nothing of the graphics can be used or dropped in
/// it, as that needs the context too. Only the first one given counts.
pub fn on_stuck(end: impl Fn() + Send + Sync + 'static) {
    let _ = STUCK.set(Box::new(end));
}

/// Waits for a context that other threads use as well. One call of a driver can take seconds,
/// for example when it compiles a shader or the computer is busy, and that is no deadlock.
#[track_caller]
pub fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    let limit = Duration::from_millis(LIMIT.load(Ordering::Relaxed));
    let mut waited = Duration::ZERO;
    while waited < limit {
        let step = STEP.min(limit - waited);
        if let Some(guard) = mutex.try_lock_for(step) {
            return guard;
        }
        waited += step;
        std::eprintln!("graphics: waiting for the OpenGL context for {waited:?}");
    }
    if let Some(end) = STUCK.get() {
        end();
    }
    panic!("Could not lock adapter context. This is most-likely a deadlock.");
}
