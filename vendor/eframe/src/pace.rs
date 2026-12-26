//! Added for the viewer, see `vendor/README.md`.

use core::hash::Hash;
use core::time::Duration;
use std::collections::HashMap;
use std::time::Instant;

/// Between the beginnings of two frames that the program asks for by itself. A frame that shows
/// nothing new is not drawn, so that nothing else slows down a program that asks again and again.
/// Shorter than a refresh of the screen, because work that is done in pieces, one with each
/// frame, would take longer otherwise.
pub const BETWEEN: Duration = Duration::from_millis(4);

/// When the windows were drawn last. Mouse and keyboard never wait.
#[derive(Debug)]
pub struct Pace<W>(HashMap<W, Instant>);

impl<W> Default for Pace<W> {
    fn default() -> Self {
        Self(HashMap::new())
    }
}

impl<W: Eq + Hash> Pace<W> {
    /// A frame begins.
    pub fn begins(&mut self, window: W, now: Instant) {
        self.0.insert(window, now);
    }

    /// The window was closed.
    pub fn gone(&mut self, window: &W) {
        self.0.remove(window);
    }

    /// When the program gets the frame that it wants at `when`.
    pub fn at(&self, window: &W, when: Instant) -> Instant {
        self.0.get(window).map_or(when, |last| when.max(*last + BETWEEN))
    }
}
