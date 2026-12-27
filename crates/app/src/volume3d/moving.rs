//! How fine the pictures are while something moves, with a graphics card.
//!
//! What a frame of a full picture teaches is no measure for that. Its work goes down at once and
//! comes back only through frames that have all they may have, and a draft hardly ever does: it is
//! one of a few sizes. Besides, a card that has little to do lowers its clock, and then seems to
//! be slow. So whole drafts are timed here, and are handed out in one go.

use super::gpu::DRAFTS;
use std::time::{Duration, Instant};
use viewer_render::Quality;

/// From one draft to the next: two pictures of a usual screen. More of them would come at uneven
/// distances, as a draft of a useful size takes longer than one.
pub const EVERY: Duration = Duration::from_nanos(1_000_000_000 / 30);
/// A frame of the window never comes at the very moment.
const EARLY: Duration = Duration::from_millis(4);
/// The draft before may stay with so many times the budget: the size must not change again and
/// again.
const STAY: f64 = 1.2;
/// The next finer one may be tried with so many times the budget. A card with time to spare
/// lowers its clock until its work just fills that, so its speed is never seen to be higher.
pub const TRY: f64 = 1.35;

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

/// When a finer draft may be tried: after each one, and after each that did
/// not stay, the pause gets longer.
#[derive(Clone, Copy, Debug)]
pub struct Trial {
    /// The one that is tried, until its times are known.
    now: Option<(Quality, Instant)>,
    again: Option<Instant>,
    pause: Duration,
}

impl Default for Trial {
    fn default() -> Self {
        Self {
            now: None,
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
    fn stays(&self, now: Instant) -> f64 {
        let is_on = self.now.is_some_and(|t| now < t.1);
        if is_on { TRY } else { STAY }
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
            self.now = Some((quality, now + EVERY * 7 / 2));
        } else if self.now.is_some_and(|t| t.0 == quality && now >= t.1) {
            // It has stayed, so the next one may be tried.
            (self.now, self.again) = (None, None);
        }
        if change.is_lt() && over || change.is_gt() {
            self.again = Some(now + self.pause);
            self.pause = (self.pause * 2).min(Self::LONGEST);
        }
    }
}

/// The best draft for a budget, after the one `before` if it was seen just now. Or the next finer
/// one than that, when it may be tried.
pub fn choose(
    cost: impl Fn(Quality) -> u64,
    budget: u64,
    before: Option<Quality>,
    (trial, now): (&Trial, Instant),
) -> Option<Quality> {
    let within = |i: &usize, part: f64| cost(DRAFTS[*i]) as f64 <= budget as f64 * part;
    let best = DRAFTS.iter().position(|q| cost(*q) <= budget);
    let kept = before
        .and_then(|b| DRAFTS.iter().position(|q| *q == b))
        .filter(|i| within(i, trial.stays(now)));
    let finer = || {
        kept?
            .checked_sub(1)
            .filter(|i| trial.is_due(now) && within(i, TRY))
    };
    let kept = finer().or(kept);
    let found = match (best, kept) {
        (Some(best), Some(kept)) => Some(best.min(kept)),
        (best, kept) => best.or(kept),
    };
    found.map(|i| DRAFTS[i])
}

/// When the next draft may begin.
#[derive(Clone, Copy, Debug, Default)]
pub struct Beat {
    next: Option<Instant>,
}

impl Beat {
    /// How long to wait. Nothing when it is time.
    pub fn wait(&self, now: Instant) -> Option<Duration> {
        let left = self.next?.saturating_duration_since(now);
        (left > EARLY).then_some(left)
    }

    /// One begins. The distance is kept from beat to beat, so that small delays do not add up.
    pub fn begin(&mut self, now: Instant) {
        let on_time = |n: &Instant| now < *n + EVERY / 4;
        self.next = Some(self.next.filter(on_time).unwrap_or(now) + EVERY);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TIME: Duration = Duration::from_millis(24);

    fn cost(full: f64) -> impl Fn(Quality) -> u64 {
        move |q| (full * 0.5 / q.gap / f64::from(q.pixels).powi(2)) as u64
    }

    /// Forty drafts, one after the other, that take the time that is said for their samples: their
    /// pixels.
    fn drafts(seen: &mut Seen, full: f64, took: impl Fn(usize, f64) -> f64) -> Vec<u32> {
        let (mut before, mut trial) = (None, Trial::default());
        let start = Instant::now();
        let one = |i| {
            let now = start + EVERY * i as u32;
            let budget = seen.budget(TIME).unwrap_or(1);
            let quality = choose(cost(full), budget, before, (&trial, now));
            let quality = quality.unwrap_or(DRAFTS[DRAFTS.len() - 1]);
            let samples = cost(full)(quality);
            trial.follow(quality, before, samples > budget, now);
            before = Some(quality);
            seen.learn(samples, Duration::from_secs_f64(took(i, samples as f64)));
            quality.pixels
        };
        (0..40).map(one).collect()
    }

    /// The same with samples in a second.
    fn turn(seen: &mut Seen, full: f64, speed: impl Fn(usize) -> f64) -> Vec<u32> {
        drafts(seen, full, |i, samples| samples / speed(i))
    }

    #[test]
    fn a_draft_is_as_fine_as_the_adapter_allows() {
        // A CT of the abdomen with a small and a good graphics card.
        let end = |speed| turn(&mut Seen::default(), 9e9, |_| speed)[39];
        assert_eq!([1e8, 5e9, 30e9].map(end), [8, 4, 2]);
        // One that becomes ten times slower gives coarser drafts after two of them.
        let mut seen = Seen::default();
        let pixels = turn(&mut seen, 9e9, |i| if i < 20 { 14e9 } else { 1.4e9 });
        assert_eq!([pixels[19], pixels[21], pixels[22]], [3, 3, 8]);
    }

    #[test]
    fn one_wrong_time_changes_nothing() {
        for wrong in [1e6, 1e13] {
            let pixels = turn(&mut Seen::default(), 9e9, |i| match i {
                20 => wrong,
                _ => 14e9,
            });
            assert!(pixels[2..].iter().all(|p| *p == pixels[10]), "{pixels:?}");
        }
    }

    /// Numbers of a small card: at full clock it does 5.4 thousand million samples in a second,
    /// but with less work it is as slow as it can be to be done in 20 ms.
    #[test]
    fn a_clock_that_follows_the_work_does_not_keep_drafts_coarse() {
        let pixels = drafts(&mut Seen::default(), 8.6e9, |_, samples| {
            (samples / 5.4e9).max(0.02)
        });
        assert!(pixels[30..].iter().all(|p| *p == 4), "{pixels:?}");
    }

    /// Times differ by a tenth, wherever the limit between two drafts is. Then a finer one is
    /// tried a few times, and else nothing changes.
    #[test]
    fn the_size_does_not_go_back_and_forth() {
        for i in 0..60 {
            let speed = 2e9 * 1.05f64.powi(i);
            let noise = |i: usize| [1.0, 1.08, 0.93, 1.03, 0.95][i % 5];
            let pixels = turn(&mut Seen::default(), 9e9, |i| speed * noise(i));
            let changes = pixels[5..].windows(2).filter(|p| p[0] != p[1]).count();
            assert!(changes <= 4, "{pixels:?}");
        }
    }

    #[test]
    fn drafts_keep_their_distance() {
        let ms = |t: u64| Duration::from_micros(t * 1000);
        let start = Instant::now();
        let mut beat = Beat::default();
        assert_eq!(beat.wait(start), None);
        beat.begin(start);
        assert!(beat.wait(start + ms(17)).is_some());
        // Each frame is a bit late, and still there are thirty in a second.
        let (mut now, mut begun) = (start, 1);
        while now < start + ms(1000) {
            now += ms(1);
            if beat.wait(now + ms(3)).is_none() {
                beat.begin(now);
                begun += 1;
            }
        }
        assert!((30..=31).contains(&begun), "{begun}");
        // After a rest at once, and then again at the usual distance.
        let later = start + ms(5000);
        assert_eq!(beat.wait(later), None);
        beat.begin(later);
        assert_eq!(beat.wait(later), Some(EVERY));
    }
}
