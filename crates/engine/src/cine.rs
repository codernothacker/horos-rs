//! Cine playback. Time is passed in, so nothing depends on how often the UI repaints.

use std::collections::VecDeque;
use std::ops::RangeInclusive;
use std::time::Duration;

/// Fraction of a step by which a frame may come early, against rounding at exact multiples
/// of the frame time.
const EARLY: f64 = 1e-6;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CineMode {
    #[default]
    Loop,
    /// Forwards and backwards in turn. The end frames are shown once per turn.
    Bounce,
    /// Stops at the end.
    Once,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Direction {
    #[default]
    Forward,
    Reverse,
}

/// Playback attributes of a file.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CineTiming {
    /// Frames per second: Recommended Display Frame Rate, Cine Rate, Frame Time, or the mean
    /// of Frame Time Vector, whichever is present first.
    pub rate: Option<f64>,
    /// Preferred Playback Sequencing asks for back and forth.
    pub bounce: bool,
}

/// A frame-rate clock. `now` is the time since any fixed moment, the same one for all calls.
/// The frame depends only on the time that has passed, so late repaints skip frames and the
/// speed stays right.
#[derive(Clone, Debug, PartialEq)]
pub struct Cine {
    first: usize,
    last: usize,
    /// Length of the series.
    frames: usize,
    rate: f64,
    mode: CineMode,
    direction: Direction,
    /// Frame while stopped.
    frame: usize,
    playing: Option<Start>,
}

/// At `time` (seconds) the sequence was at step `phase`.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Start {
    time: f64,
    phase: u64,
}

impl Cine {
    pub const DEFAULT_RATE: f64 = 10.0;
    pub const MIN_RATE: f64 = 0.1;
    pub const MAX_RATE: f64 = 240.0;

    /// Stopped, over all `frames`, at the rate of the file or [`Self::DEFAULT_RATE`].
    pub fn new(frames: usize, timing: CineTiming) -> Self {
        Self {
            first: 0,
            last: frames.saturating_sub(1),
            frames,
            rate: limit_rate(timing.rate.unwrap_or(Self::DEFAULT_RATE)),
            mode: if timing.bounce {
                CineMode::Bounce
            } else {
                CineMode::Loop
            },
            direction: Direction::Forward,
            frame: 0,
            playing: None,
        }
    }

    /// Call when images were added to the series. `place` gives the new number of an image. A
    /// range that was chosen stays between the same images, and it plays on from `frame`, which
    /// has its new number already.
    pub fn renumber(
        &mut self,
        frames: usize,
        frame: usize,
        place: impl Fn(usize) -> usize,
        now: Duration,
    ) {
        let playing = self.is_playing(now);
        let whole = self.first == 0 && self.last + 1 >= self.frames;
        let last = frames.saturating_sub(1);
        let [a, b] = if whole {
            [0, last]
        } else {
            [self.first, self.last].map(|i| place(i).min(last))
        };
        self.frames = frames;
        self.first = a.min(b);
        self.last = a.max(b);
        self.playing = None;
        self.frame = frame.clamp(self.first, self.last);
        if playing {
            self.play(frame, now);
        }
    }

    /// Starts at `frame`, or at the nearest end of the range when it is outside. With
    /// [`CineMode::Once`], starting at the end begins again.
    pub fn play(&mut self, frame: usize, now: Duration) {
        self.frame = frame.clamp(self.first, self.last);
        if self.mode == CineMode::Once && self.phase_of(self.frame) == self.steps() {
            self.frame = match self.direction {
                Direction::Forward => self.first,
                Direction::Reverse => self.last,
            };
        }
        self.start(now.as_secs_f64());
    }

    /// Stops and returns the frame it stopped at.
    pub fn stop(&mut self, now: Duration) -> usize {
        self.frame = self.frame(now);
        if self.playing.is_some() {
            self.direction = self.heading(now);
        }
        self.playing = None;
        self.frame
    }

    /// False once [`CineMode::Once`] has reached the end.
    pub fn is_playing(&self, now: Duration) -> bool {
        match self.position(now) {
            Some((phase, _)) => self.mode != CineMode::Once || phase < self.steps(),
            None => false,
        }
    }

    /// The frame that belongs on screen now. When it is not decoded yet, leave the previous
    /// one and ask again; do not wait for it.
    pub fn frame(&self, now: Duration) -> usize {
        let Some((phase, _)) = self.position(now) else {
            return self.frame;
        };
        let steps = self.steps();
        if steps == 0 {
            return self.first;
        }
        let offset = match self.mode {
            CineMode::Loop => phase % (steps + 1),
            CineMode::Once => phase.min(steps),
            CineMode::Bounce => {
                let p = phase % (2 * steps);
                return self.first + p.min(2 * steps - p) as usize;
            }
        } as usize;
        match self.direction {
            Direction::Forward => self.first + offset,
            Direction::Reverse => self.last - offset,
        }
    }

    /// Time until the frame changes, for scheduling the next repaint. `None` when it will not
    /// change.
    pub fn next_change(&self, now: Duration) -> Option<Duration> {
        if !self.is_playing(now) || self.steps() == 0 {
            return None;
        }
        let (_, fraction) = self.position(now)?;
        Some(Duration::from_secs_f64(
            ((1.0 - fraction) / self.rate).max(0.0),
        ))
    }

    pub fn rate(&self) -> f64 {
        self.rate
    }

    /// Frames per second, limited to [`Self::MIN_RATE`]..=[`Self::MAX_RATE`]. Playback goes
    /// on from the current frame.
    pub fn set_rate(&mut self, rate: f64, now: Duration) {
        self.change(now, |c| c.rate = limit_rate(rate));
    }

    pub fn mode(&self) -> CineMode {
        self.mode
    }

    pub fn set_mode(&mut self, mode: CineMode, now: Duration) {
        self.change(now, |c| c.mode = mode);
    }

    /// The direction set last. [`CineMode::Bounce`] starts with it and then alternates.
    pub fn direction(&self) -> Direction {
        self.direction
    }

    pub fn set_direction(&mut self, direction: Direction, now: Duration) {
        self.change(now, |c| c.direction = direction);
    }

    pub fn range(&self) -> RangeInclusive<usize> {
        self.first..=self.last
    }

    /// Plays only these frames. Clamped to the series.
    pub fn set_range(&mut self, range: RangeInclusive<usize>, now: Duration) {
        let (a, b) = (*range.start(), *range.end());
        self.change(now, |c| {
            let end = c.frames.saturating_sub(1);
            c.first = a.min(b).min(end);
            c.last = a.max(b).min(end);
        });
    }

    /// Steps from the first to the last frame of the range.
    fn steps(&self) -> u64 {
        (self.last - self.first) as u64
    }

    /// Phase at which a frame is shown while moving in the set direction.
    fn phase_of(&self, frame: usize) -> u64 {
        match (self.direction, self.mode) {
            (Direction::Forward, _) => (frame - self.first) as u64,
            (Direction::Reverse, CineMode::Bounce) => {
                2 * self.steps() - (frame - self.first) as u64
            }
            (Direction::Reverse, _) => (self.last - frame) as u64,
        }
    }

    fn start(&mut self, time: f64) {
        let phase = self.phase_of(self.frame);
        self.playing = Some(Start { time, phase });
    }

    /// Whole steps, and the fraction of the current one that has passed.
    fn position(&self, now: Duration) -> Option<(u64, f64)> {
        let start = self.playing?;
        let steps = ((now.as_secs_f64() - start.time) * self.rate + EARLY).max(0.0);
        Some((start.phase + steps as u64, (steps.fract() - EARLY).max(0.0)))
    }

    /// Which way the frame is moving now.
    fn heading(&self, now: Duration) -> Direction {
        match (self.mode, self.position(now)) {
            (CineMode::Bounce, Some((phase, _))) if self.steps() > 0 => {
                if phase % (2 * self.steps()) < self.steps() {
                    Direction::Forward
                } else {
                    Direction::Reverse
                }
            }
            _ => self.direction,
        }
    }

    /// Changes a setting without a jump in the picture.
    fn change(&mut self, now: Duration, edit: impl FnOnce(&mut Self)) {
        let fraction = self.position(now).map(|(_, fraction)| fraction);
        let playing = self.is_playing(now);
        self.stop(now);
        edit(self);
        self.frame = self.frame.clamp(self.first, self.last);
        if let Some(fraction) = fraction.filter(|_| playing) {
            self.start(now.as_secs_f64() - fraction / self.rate);
        }
    }
}

fn limit_rate(rate: f64) -> f64 {
    if rate.is_finite() {
        rate.clamp(Cine::MIN_RATE, Cine::MAX_RATE)
    } else {
        Cine::DEFAULT_RATE
    }
}

/// How many images per second are really shown.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RateMeter {
    /// Seconds.
    times: VecDeque<f64>,
}

impl RateMeter {
    /// Longest time that is looked back, unless fewer than [`Self::ENOUGH`] images are in it.
    const SPAN: f64 = 2.0;
    const ENOUGH: usize = 4;

    /// Call when another image comes on screen. `now` as for [`Cine`].
    pub fn shown(&mut self, now: Duration) {
        let now = now.as_secs_f64();
        self.times.push_back(now);
        while self.times.len() > Self::ENOUGH && now - self.times[0] > Self::SPAN {
            self.times.pop_front();
        }
    }

    pub fn clear(&mut self) {
        self.times.clear();
    }

    /// `None` until there is enough to tell.
    pub fn rate(&self, now: Duration) -> Option<f64> {
        let (first, last) = (*self.times.front()?, *self.times.back()?);
        if self.times.len() < Self::ENOUGH {
            return None;
        }
        let steps = (self.times.len() - 1) as f64;
        let mean = (last - first) / steps;
        // An image that is overdue counts against the rate as soon as it is.
        let late = (now.as_secs_f64() - last - 1.5 * mean).max(0.0);
        let rate = steps / (last - first + late);
        rate.is_finite().then_some(rate)
    }

    /// The rate, when it is clearly lower than the wanted one.
    pub fn behind(&self, wanted: f64, now: Duration) -> Option<f64> {
        self.rate(now).filter(|rate| *rate < 0.93 * wanted)
    }
}
