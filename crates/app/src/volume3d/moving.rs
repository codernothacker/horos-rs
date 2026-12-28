//! How fine the pictures are while something moves, with a graphics card.
//!
//! What a frame of a full picture teaches is no measure for that. Its work goes down at once and
//! comes back only through frames that have all they may have, and a draft hardly ever does: it is
//! one of a few sizes. Besides, a card that has little to do lowers its clock, and then seems to
//! be slow. So whole drafts are timed here, and are handed out in one go.

use std::time::{Duration, Instant};
use viewer_render::Quality;

/// Drafts after a trial until its times are known: it is there while the next one begins, and the
/// one in the middle of three counts.
const UNTIL: u32 = 4;
/// From good to bad, with more sizes than where drafts are not timed: a step is small enough to be
/// tried.
const DRAFTS: [Quality; 13] = [
    Quality {
        gap: 1.0,
        pixels: 2,
    },
    Quality {
        gap: 1.5,
        pixels: 2,
    },
    Quality {
        gap: 2.0,
        pixels: 2,
    },
    Quality {
        gap: 1.5,
        pixels: 3,
    },
    Quality {
        gap: 2.0,
        pixels: 3,
    },
    Quality {
        gap: 1.5,
        pixels: 4,
    },
    Quality {
        gap: 2.0,
        pixels: 4,
    },
    Quality {
        gap: 1.5,
        pixels: 5,
    },
    Quality {
        gap: 2.0,
        pixels: 5,
    },
    Quality {
        gap: 1.5,
        pixels: 6,
    },
    Quality {
        gap: 2.0,
        pixels: 6,
    },
    Quality {
        gap: 2.0,
        pixels: 7,
    },
    Quality {
        gap: 2.0,
        pixels: 8,
    },
];

/// The draft before may stay with so many times the budget: the size must not change again and
/// again.
const STAY: f64 = 1.2;
/// The next finer one may be tried with so many times the budget. A card with time to spare
/// lowers its clock until its work just fills that, so its speed is never seen to be higher.
/// If it was that fast after all, a few pictures come some milliseconds late.
pub const TRY: f64 = 1.6;

/// What whole drafts of one kind have shown, in samples in a second.
#[derive(Clone, Copy, Debug, Default)]
pub struct Seen {
    /// The newest first.
    last: [Option<f64>; 3],
}

impl Seen {
    pub fn learn(&mut self, samples: u64, took: Duration) {
        let speed = samples as f64 / took.as_secs_f64().max(1e-4);
        self.last = [Some(speed), self.last[0], self.last[1]];
    }

    /// Samples in so much time. The one in the middle: a single wrong time changes nothing. The
    /// lower one of two.
    pub fn budget(&self, time: Duration) -> Option<u64> {
        let mut known: Vec<f64> = self.last.iter().flatten().copied().collect();
        known.sort_by(f64::total_cmp);
        let speed = known.get(known.len().saturating_sub(1) / 2)?;
        Some((speed * time.as_secs_f64()) as u64)
    }
}

/// When a finer draft may be tried. After each one, and after each that did not stay, the pause
/// gets longer.
#[derive(Clone, Copy, Debug)]
pub struct Trial {
    /// The one that is tried, and how many more of it until its times are known.
    now: Option<(Quality, u32)>,
    /// The one before it, which comes back when that does not stay.
    from: Option<Quality>,
    again: Option<Instant>,
    pause: Duration,
}

impl Default for Trial {
    fn default() -> Self {
        Self {
            now: None,
            from: None,
            again: None,
            pause: Duration::from_millis(500),
        }
    }
}

impl Trial {
    const LONGEST: Duration = Duration::from_secs(8);

    fn is_due(&self, now: Instant) -> bool {
        self.again.is_none_or(|t| now >= t)
    }

    /// With how many times the budget the draft before may stay.
    fn stays(&self) -> f64 {
        let is_open = self.now.is_some_and(|t| t.1 > 0);
        if is_open { TRY } else { STAY }
    }

    /// A draft begins, after the one `before` in the same movement. `over`: it has more than the
    /// budget.
    pub fn follow(&mut self, quality: Quality, before: Option<Quality>, over: bool, now: Instant) {
        let Some(before) = before else {
            *self = Self::default();
            return;
        };
        let place = |q| DRAFTS.iter().position(|d| *d == q);
        let change = place(quality).cmp(&place(before));
        if change.is_lt() && over {
            (self.now, self.from) = (Some((quality, UNTIL)), Some(before));
        } else if let Some((tried, left)) = self.now {
            // An even finer one that fits by now is as good.
            let is_there = place(quality) <= place(tried);
            self.now = (is_there && left > 0).then(|| (tried, left - 1));
            if is_there && left == 0 {
                // It has stayed, so the next one may be tried.
                (self.from, self.again) = (None, None);
            }
        }
        if change.is_lt() && over || change.is_gt() {
            self.again = Some(now + self.pause);
            self.pause = (self.pause * 2).min(Self::LONGEST);
        }
    }
}

/// The best draft for a budget, after the one `before` if it was seen just now. Or the next finer
/// one than that, when it may be tried `now`. A trial that fails makes some pictures late, so there
/// are none while a hand waits for each of them.
pub fn choose(
    cost: impl Fn(Quality) -> u64,
    budget: u64,
    before: Option<Quality>,
    trial: &Trial,
    now: Option<Instant>,
) -> Option<Quality> {
    let within = |i: &usize, part: f64| cost(DRAFTS[*i]) as f64 <= budget as f64 * part;
    let best = DRAFTS.iter().position(|q| cost(*q) <= budget);
    let kept = |q: Option<Quality>, part| {
        let place = DRAFTS.iter().position(|d| Some(*d) == q);
        place.filter(|i| within(i, part))
    };
    let kept = kept(before, trial.stays()).or_else(|| before.and(kept(trial.from, STAY)));
    let finer = || {
        kept?
            .checked_sub(1)
            .filter(|i| now.is_some_and(|now| trial.is_due(now)) && within(i, TRY))
    };
    let kept = finer().or(kept);
    let found = match (best, kept) {
        (Some(best), Some(kept)) => Some(best.min(kept)),
        (best, kept) => best.or(kept),
    };
    found.map(|i| DRAFTS[i])
}

#[cfg(test)]
mod tests {
    use super::*;

    const TIME: Duration = Duration::from_millis(12);
    const EVERY: Duration = Duration::from_micros(16_667);

    fn cost(full: f64) -> impl Fn(Quality) -> u64 {
        move |q| (full * 0.5 / q.gap / f64::from(q.pixels).powi(2)) as u64
    }

    /// Eighty drafts, one after the other, that take the time that is said for their samples: their
    /// pixels. Finer ones are tried when there is more time than for sixty in a second.
    fn drafts(
        seen: &mut Seen,
        full: f64,
        time: Duration,
        took: impl Fn(usize, f64) -> f64,
    ) -> Vec<u32> {
        let (mut before, mut trial) = (None, Trial::default());
        let start = Instant::now();
        let one = |i| {
            let now = start + EVERY * i as u32;
            let budget = seen.budget(time).unwrap_or(1);
            let quality = choose(
                cost(full),
                budget,
                before,
                &trial,
                (time > TIME).then_some(now),
            );
            let quality = quality.unwrap_or(DRAFTS[DRAFTS.len() - 1]);
            let samples = cost(full)(quality);
            trial.follow(quality, before, samples > budget, now);
            before = Some(quality);
            seen.learn(samples, Duration::from_secs_f64(took(i, samples as f64)));
            quality.pixels
        };
        (0..80).map(one).collect()
    }

    /// The same with samples in a second.
    fn turn(seen: &mut Seen, full: f64, speed: impl Fn(usize) -> f64) -> Vec<u32> {
        drafts(seen, full, TIME, |i, samples| samples / speed(i))
    }

    #[test]
    fn a_draft_is_as_fine_as_the_adapter_allows() {
        // A CT of the abdomen with a small and a good graphics card.
        let end = |speed| turn(&mut Seen::default(), 9e9, |_| speed)[79];
        assert_eq!([1e8, 5e9, 30e9].map(end), [8, 7, 3]);
        // One that becomes ten times slower gives coarser drafts after two of them.
        let mut seen = Seen::default();
        let pixels = turn(&mut seen, 9e9, |i| if i < 20 { 14e9 } else { 1.4e9 });
        assert_eq!([pixels[19], pixels[21], pixels[22]], [4, 4, 8]);
    }

    #[test]
    fn one_wrong_time_changes_nothing() {
        let speed = |i, wrong| if i == 40 { wrong } else { 14e9 };
        let pixels = |wrong| turn(&mut Seen::default(), 9e9, |i| speed(i, wrong));
        for wrong in [1e6, 1e13] {
            assert_eq!(pixels(wrong), pixels(14e9));
        }
    }

    /// Numbers of a small card: at full clock it does 5.4 thousand million samples in a second,
    /// but with less work it is only as fast as it has to be. A projection took as long with step
    /// 8 as with 4.
    #[test]
    fn a_clock_that_follows_the_work_does_not_keep_drafts_coarse() {
        for (full, least, wanted) in [(8.6e9, 0.022, 4), (2.17e9, 0.022, 3)] {
            let took = |_, samples: f64| (samples / 5.4e9).max(least);
            let pixels = drafts(&mut Seen::default(), full, 2 * TIME, took);
            assert!(pixels[60..].iter().all(|p| *p <= wanted), "{pixels:?}");
        }
    }

    /// The same card while a hand turns the volume. No picture is late for a finer one that is
    /// tried.
    #[test]
    fn nothing_is_tried_while_a_hand_waits() {
        for full in [8.6e9, 2.17e9] {
            let took = |_, samples: f64| (samples / 5.4e9).max(0.013);
            let pixels = drafts(&mut Seen::default(), full, TIME, took);
            assert!(pixels.windows(2).all(|p| p[0] == p[1]), "{pixels:?}");
        }
    }

    /// Times differ by a tenth, wherever the limit between two drafts is. Then a finer one is
    /// tried a few times, and else nothing changes.
    #[test]
    fn the_size_does_not_go_back_and_forth() {
        for (i, time) in (0..60).flat_map(|i| [(i, TIME), (i, 2 * TIME)]) {
            let speed = 2e9 * 1.05f64.powi(i);
            let noise = |i: usize| [1.0, 1.08, 0.93, 1.03, 0.95][i % 5];
            let took = |i, samples: f64| samples / speed / noise(i);
            let pixels = drafts(&mut Seen::default(), 9e9, time, took);
            let changes = pixels[5..].windows(2).filter(|p| p[0] != p[1]).count();
            assert!(changes <= 4, "{pixels:?}");
        }
    }
}
