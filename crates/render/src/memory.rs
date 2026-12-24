//! Bytes held by the textures of this crate, and an optional limit for them.
//!
//! Both are for the whole process. wgpu does not say how much memory a graphics card has free,
//! so the caller has to choose the budget. Counted are the texels of images, volumes, lookup
//! tables and render targets, from creation until the last clone and the last
//! [`crate::ViewSlot`] that shows them are dropped, and every [`Reservation`]. Not counted are
//! the padding that a driver adds, small buffers, a 64 KiB picture while a [`crate::Raycaster`] prepares, and what an upload needs on its way: about
//! 128 MiB in main memory. A driver frees the memory only after the GPU has finished with it.

use crate::RenderError;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

static USED: AtomicU64 = AtomicU64::new(0);
static BUDGET: AtomicU64 = AtomicU64::new(u64::MAX);

/// New textures beyond `bytes` in all are refused with [`RenderError::OverBudget`]. Existing
/// ones stay, also when they are already beyond it. `None`, the default, is no limit.
pub fn set_budget(bytes: Option<u64>) {
    BUDGET.store(bytes.unwrap_or(u64::MAX), Ordering::Relaxed);
}

pub fn budget() -> Option<u64> {
    Some(BUDGET.load(Ordering::Relaxed)).filter(|&b| b != u64::MAX)
}

pub fn used() -> u64 {
    USED.load(Ordering::Relaxed)
}

/// A share of the budget, for textures that others make on the same graphics card. Counts its
/// bytes until the last clone is dropped, so keep it beside the texture.
#[derive(Clone, Debug)]
pub struct Reservation(Arc<Bytes>);

#[derive(Debug)]
struct Bytes(u64);

impl Drop for Bytes {
    fn drop(&mut self) {
        USED.fetch_sub(self.0, Ordering::Relaxed);
    }
}

impl Reservation {
    /// Refused with [`RenderError::OverBudget`] when it does not fit. `what` is for the text of
    /// that.
    pub fn new(what: &'static str, bytes: u64) -> Result<Self, RenderError> {
        let budget = BUDGET.load(Ordering::Relaxed);
        USED.try_update(Ordering::Relaxed, Ordering::Relaxed, |used| {
            used.checked_add(bytes).filter(|&n| n <= budget)
        })
        .map_err(|used| RenderError::OverBudget {
            what,
            needed: bytes,
            used,
            budget,
        })?;
        Ok(Self(Arc::new(Bytes(bytes))))
    }

    pub fn bytes(&self) -> u64 {
        self.0.0
    }

    /// For the 1 KiB of a colour table, whose upload cannot fail.
    pub(crate) fn always(bytes: u64) -> Self {
        USED.fetch_add(bytes, Ordering::Relaxed);
        Self(Arc::new(Bytes(bytes)))
    }
}
