//! Added for the viewer, see `vendor/README.md`.

use std::collections::VecDeque;
use std::time::Duration;

/// Frames of one window that the graphics card may have at once, with the new one.
pub const MOST: usize = 2;

/// Longer than any frame. Then the next one is drawn all the same, so that no window stands
/// still because of a sign that never comes.
pub const PATIENCE: Duration = Duration::from_secs(10);

/// Drawn frames that the graphics card may not have finished yet. DX12 has such a limit of its
/// own; this one holds everywhere.
#[derive(Debug)]
pub struct UnderWay<T>(VecDeque<T>);

impl<T> Default for UnderWay<T> {
    fn default() -> Self {
        Self(VecDeque::new())
    }
}

impl<T> UnderWay<T> {
    /// Before the work for the next frame. `wait` returns when that frame is finished.
    pub fn make_room(&mut self, mut wait: impl FnMut(T)) {
        while self.0.len() >= MOST {
            if let Some(oldest) = self.0.pop_front() {
                wait(oldest);
            }
        }
    }

    pub fn add(&mut self, frame: T) {
        self.0.push_back(frame);
    }
}
