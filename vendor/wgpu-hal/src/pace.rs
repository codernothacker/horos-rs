//! Not in the original: see `vendor/README.md` of the DICOM viewer.

/// Frames of one window that were begun although the wait for the one before had timed out.
///
/// DXGI gives a sign for each frame that is done, and every wait uses one up. After a wait
/// without a sign, the sign still comes, but nobody has waited for it: from then on, each wait
/// ends one frame too early, and there is always one frame more under way than was asked for.
/// Each further timeout adds another one. Input is seen that many frames later, and so is
/// whatever needs the end of a frame.
#[derive(Clone, Copy, Debug, Default)]
pub struct Pace {
    ahead: u32,
    /// How often in a row a sign that was missed did not come when it was waited for.
    in_vain: u32,
    /// Frames until it is waited for again.
    pause: u32,
}

/// While frames take longer than the time limit, a sign that was missed can be late as well, so
/// it is tried again, after 1, 2, 4 and more frames. After these many times the count was wrong.
const TRIES: u32 = 6;

/// How many time limits a frame is waited for before the next one is begun without its sign.
/// With one alone, a frame that takes a little longer would get another one behind it, which
/// takes as long again, and both had to be waited for.
const PATIENCE: u32 = 3;

/// The same when there is already one too many under way, so that they do not become more.
const MORE_PATIENCE: u32 = 5;

impl Pace {
    /// Before each frame. `wait` says whether the sign came before its time limit. The frame is
    /// drawn in any case, so that no window stands still because of a sign that never comes.
    pub fn wait<E>(&mut self, mut wait: impl FnMut() -> Result<bool, E>) -> Result<(), E> {
        let mut came = false;
        let limits = if self.ahead > 0 {
            MORE_PATIENCE
        } else {
            PATIENCE
        };
        for _ in 0..limits {
            came = wait()?;
            if came {
                break;
            }
        }
        if !came {
            self.ahead += 1;
        } else if self.ahead > 0 && self.pause > 0 {
            self.pause -= 1;
        } else if self.ahead > 0 {
            if wait()? {
                (self.ahead, self.in_vain) = (self.ahead - 1, 0);
            } else if self.in_vain + 1 == TRIES {
                *self = Self::default();
            } else {
                self.pause = 1 << self.in_vain;
                self.in_vain += 1;
            }
        }
        Ok(())
    }
}
