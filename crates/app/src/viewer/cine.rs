//! Playing the images of a tile.

use super::{Content, StudyView, Tile, ViewContext, ViewRequest};
use eframe::egui::{Context, ViewportId};
use std::time::Duration;
use viewer_engine::{Cine, CineMode, CineTiming, Direction, RateMeter};

/// The time of the main window, which draws all others. Every window has its own idea of time.
pub fn clock(ctx: &Context) -> Duration {
    let time = ctx.input_for(ViewportId::ROOT, |i| i.time);
    Duration::try_from_secs_f64(time).unwrap_or_default()
}

/// More images per second are of no use on any display.
pub const MAX_RATE: f64 = 120.0;

pub struct Player {
    pub cine: Cine,
    playing: bool,
    /// The user has chosen the speed.
    chosen: bool,
    /// Images that came on screen.
    meter: RateMeter,
    last: Option<usize>,
    /// When it was last looked at.
    now: Duration,
}

impl Player {
    pub fn playing(&self) -> bool {
        self.playing
    }

    pub fn renumber(&mut self, frames: usize, frame: usize, place: impl Fn(usize) -> usize) {
        self.cine.renumber(frames, frame, place, self.now);
        self.last = None;
    }

    /// The speed, and the real one when that is clearly lower.
    pub fn speed(&self) -> String {
        let wanted = self.cine.rate();
        let number = |v: f64| {
            if v < 10.0 {
                format!("{:.1}", (v * 10.0).round() / 10.0)
            } else {
                format!("{v:.0}")
            }
        };
        match self.behind() {
            Some(rate) => format!("{} of {} images/s", number(rate), number(wanted)),
            None => format!("{} images/s", number(wanted)),
        }
    }

    pub fn behind(&self) -> Option<f64> {
        self.meter.behind(self.cine.rate(), self.now)
    }

    /// Images that really come on screen, per second.
    pub fn real_rate(&self) -> Option<f64> {
        self.meter.rate(self.now)
    }
}

impl Content {
    /// Before the first image is there nobody knows what its file says. A player made then would
    /// keep the wrong speed.
    pub fn speed_known(&self) -> bool {
        self.player.is_some() || self.header().is_some()
    }

    /// Made when it is first needed, because the file knows how fast it should be. `usual` is
    /// the speed for files that do not say.
    pub fn player(&mut self, usual: f64) -> &mut Player {
        let of_film = self.film_rate();
        let header = self.header();
        let frames = self.viewport.frame_count();
        self.player.get_or_insert_with(|| {
            let file = header.map_or(CineTiming::default(), |h| h.file.cine);
            let timing = CineTiming {
                rate: of_film.or(file.rate).or(Some(usual)),
                ..file
            };
            Player {
                cine: Cine::new(frames, timing),
                playing: false,
                chosen: false,
                meter: RateMeter::default(),
                last: None,
                now: Duration::ZERO,
            }
        })
    }

    /// The video knows its speed better than the header of its file.
    fn film_rate(&self) -> Option<f64> {
        let image = self.key_images.entry(self.viewport.state().frame)?.image;
        let rate = self.key_images.film(image)?.rate?;
        Some(rate.clamp(Cine::MIN_RATE, MAX_RATE))
    }

    /// The film may have told its speed after the loop was started.
    pub fn take_film_rate(&mut self) {
        let rate = self.film_rate();
        if let (Some(rate), Some(player)) = (rate, self.player.as_mut().filter(|p| !p.chosen)) {
            player.cine.set_rate(rate, player.now);
        }
    }

    pub fn playing(&self) -> bool {
        self.player.as_ref().is_some_and(Player::playing)
    }

    pub fn play(&mut self, now: Duration, usual: f64) {
        let frame = self.viewport.state().frame;
        if self.viewport.frame_count() < 2 {
            return;
        }
        let player = self.player(usual);
        player.cine.play(frame, now);
        player.playing = true;
        player.meter.clear();
        player.last = None;
        player.now = now;
    }

    /// Remembers the speed when the file has none.
    pub fn set_speed(&mut self, rate: f64, now: Duration, cx: &mut ViewContext) {
        let rate = rate.clamp(Cine::MIN_RATE, MAX_RATE);
        let from_file =
            self.film_rate().is_some() || self.header().is_some_and(|h| h.file.cine.rate.is_some());
        let player = self.player(rate);
        player.cine.set_rate(rate, now);
        player.chosen = true;
        if !from_file {
            cx.settings.cine_rate = rate;
            cx.requests.push(ViewRequest::SaveSettings);
        }
    }

    pub fn stop(&mut self) {
        if let Some(player) = self.player.as_mut().filter(|p| p.playing) {
            player.cine.stop(player.now);
            player.playing = false;
        }
    }

    /// Puts the image of this moment in the tile. Returns the time until the next one.
    pub(super) fn tick(&mut self, now: Duration) -> Option<Duration> {
        let player = self.player.as_mut().filter(|p| p.playing)?;
        player.now = now;
        let frame = player.cine.frame(now);
        let next = player.cine.next_change(now);
        // At the end of a loop the next image is the first one, not one before.
        let ahead = match player.cine.direction() {
            _ if player.cine.mode() == CineMode::Bounce => None,
            Direction::Forward => Some(1),
            Direction::Reverse => Some(-1),
        };
        if self.viewport.state().frame != frame {
            self.changed.frame = true;
            self.go(frame, ahead);
        }
        if next.is_none() {
            self.stop();
        }
        next
    }

    /// The loader reads the first images while the last ones are shown.
    pub fn loops(&self) -> bool {
        let looping = |p: &Player| p.playing && p.cine.mode() == CineMode::Loop;
        self.player.as_ref().is_some_and(looping)
    }

    /// Call after the images were put on screen.
    pub fn count_images(&mut self) {
        let shown = self.shown().map(|s| s.0);
        if let Some(player) = self.player.as_mut().filter(|p| p.playing)
            && player.last != shown
        {
            player.last = shown;
            player.meter.shown(player.now);
        }
    }
}

impl StudyView {
    /// Starts or stops the active tile.
    pub fn toggle_cine(&mut self, ctx: &Context, usual: f64) {
        let now = clock(ctx);
        if let Some(content) = self.active_mut() {
            if content.playing() {
                content.stop();
            } else {
                content.play(now, usual);
            }
        }
    }

    pub(super) fn change_speed(&mut self, ctx: &Context, factor: f64, cx: &mut ViewContext) {
        let now = clock(ctx);
        let usual = cx.settings.cine_rate;
        if let Some(content) = self.active_mut() {
            let rate = content.player(usual).cine.rate() * factor;
            content.set_speed((rate * 10.0).round() / 10.0, now, cx);
        }
    }

    /// Plays every tile at this speed, for `--flow`.
    pub fn play_all(&mut self, ctx: &Context, rate: f64) {
        let now = clock(ctx);
        for content in self.tiles.iter_mut().filter_map(Tile::content_mut) {
            let player = content.player(rate);
            player.cine.set_rate(rate, now);
            player.chosen = true;
            content.play(now, rate);
        }
    }

    pub fn stop_all(&mut self) {
        let contents = self.tiles.iter_mut().filter_map(Tile::content_mut);
        contents.for_each(Content::stop);
    }

    /// For the images that come next. The time depends on the clock alone, so that slow frames
    /// leave images out instead of slowing the loop down.
    pub(super) fn tick(&mut self, ctx: &Context) {
        let now = clock(ctx);
        let contents = self.tiles.iter_mut().filter_map(Tile::content_mut);
        if let Some(next) = contents.filter_map(|c| c.tick(now)).min() {
            // Zero would mean two frames.
            let next = next.max(Duration::from_millis(1));
            ctx.request_repaint_after_for(next, ViewportId::ROOT);
        }
    }
}
