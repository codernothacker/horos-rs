//! Added for the viewer, see `vendor/README.md`.

use std::collections::VecDeque;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::time::{Duration, Instant};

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

/// With OpenGL one thread at a time uses the device, and a single wait would keep all others
/// from it for so long.
const PIECE: Duration = Duration::from_millis(1);

/// Waits until a frame is finished, but no longer than [`PATIENCE`]. Whether it is.
pub fn finish(device: &wgpu::Device, frame: &wgpu::SubmissionIndex) -> bool {
    let in_pieces = device.adapter_info().backend == wgpu::Backend::Gl;
    let mut finished = false;
    wait(PATIENCE, in_pieces, |timeout| {
        let answer = device.poll(wgpu::PollType::Wait {
            submission_index: Some(frame.clone()),
            timeout: Some(timeout),
        });
        finished = answer.is_ok();
        answer
    });
    finished
}

/// Tells those who wait for work that it is finished.
pub fn look(device: &wgpu::Device) {
    guarded(|| device.poll(wgpu::PollType::Poll));
}

/// Asks once for all of `patience`, or again and again with pauses for the others.
pub fn wait<T>(
    patience: Duration,
    in_pieces: bool,
    mut poll: impl FnMut(Duration) -> Result<T, wgpu::PollError>,
) {
    let begun = Instant::now();
    loop {
        let timeout = if in_pieces { PIECE } else { patience };
        let answer = guarded(|| poll(timeout));
        let again = in_pieces && matches!(answer, Some(Err(wgpu::PollError::Timeout)));
        if !again || begun.elapsed() >= patience {
            return;
        }
        std::thread::sleep(PIECE);
    }
}

/// wgpu panics in `poll` when the driver says that the device is lost. That is no reason to end
/// in the middle of a frame: the next one asks the device itself, and the viewer starts again.
fn guarded<T>(poll: impl FnOnce() -> T) -> Option<T> {
    catch_unwind(AssertUnwindSafe(poll)).ok()
}
