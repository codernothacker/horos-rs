//! Steps for what the viewer can do beyond the base. Data: `examples/make_test_data/viewer.rs`.

use super::base::{CloseStudy, OpenStudy, Pixels};
use super::{Picture, Stage, Step};
use crate::app::App;
use crate::timing::Action;
use crate::viewer::TileRecord;
use eframe::egui;
use std::time::{Duration, Instant};
use viewer_engine::Command;

pub fn steps() -> Vec<Box<dyn Step>> {
    vec![
        Box::new(OpenStudy {
            place: 1,
            layout: Some((1, 2)),
            name: "two-series".into(),
        }),
        Box::new(Act {
            name: "scroll-one-of-two",
            begin: |stage, app| {
                app.settings_mut().viewer.sync_position = false;
                scroll(stage, app, 0, Command::Scroll(3))
            },
            check: |stage, app| {
                app.settings_mut().viewer.sync_position = true;
                images(stage, app, &[4, 1])
            },
        }),
        Box::new(Act {
            name: "scroll-both",
            begin: |stage, app| scroll(stage, app, 1, Command::Scroll(5)),
            check: |stage, app| images(stage, app, &[6, 6]),
        }),
        Box::new(Pixels),
        Box::new(CloseStudy { then_all: false }),
        Box::new(OpenStudy {
            place: 0,
            layout: Some((2, 2)),
            name: "planes".into(),
        }),
        Box::new(Act {
            name: "reference-lines",
            begin: |stage, app| {
                app.settings_mut().viewer.reference_ends = true;
                scroll(stage, app, 0, Command::GoTo(7))
            },
            check: |stage, app| {
                app.settings_mut().viewer.reference_ends = false;
                let tiles = tiles(stage, app)?;
                let lines: Vec<_> = tiles.iter().map(|t| t.lines).collect();
                expect("lines", &lines, &[0, 3, 3, 0])?;
                let refused = |t: &TileRecord| t.refused.is_some();
                let refused: Vec<_> = tiles.iter().map(refused).collect();
                expect("refusals", &refused, &[false, true, true, true])
            },
        }),
        Box::new(Loops::default()),
        Box::new(CloseStudy { then_all: false }),
    ]
}

/// One thing that is done to the open study.
struct Act {
    name: &'static str,
    begin: fn(&mut Stage, &mut App) -> Result<(), String>,
    check: fn(&mut Stage, &mut App) -> Result<(), String>,
}

impl Step for Act {
    fn name(&self) -> String {
        self.name.into()
    }

    fn action(&self) -> Option<Action> {
        Some(Action::Image)
    }

    fn begin(&mut self, stage: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        (self.begin)(stage, app)
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        _: &egui::Context,
    ) -> Result<bool, String> {
        Ok(stage.settled(app))
    }

    fn check(&mut self, stage: &mut Stage, app: &mut App, _: &[Picture]) -> Result<(), String> {
        (self.check)(stage, app)
    }
}

/// Four series play side by side.
#[derive(Default)]
struct Loops {
    started: Option<Instant>,
    before: Option<Instant>,
    /// Largest difference from the image that belongs to the time, in images, without what one
    /// frame explains.
    off: f64,
    rates: Vec<f64>,
}

impl Loops {
    const RATE: f64 = 30.0;
    const LENGTH: Duration = Duration::from_secs(5);
}

impl Step for Loops {
    fn name(&self) -> String {
        "cine-2x2".into()
    }

    fn begin(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        ctx: &egui::Context,
    ) -> Result<(), String> {
        let view = stage.view_mut(app)?;
        view.apply_to_all(&Command::GoTo(0));
        view.play_all(ctx, Self::RATE);
        self.started = Some(Instant::now());
        Ok(())
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        _: &egui::Context,
    ) -> Result<bool, String> {
        let elapsed = self.started.ok_or("not started")?.elapsed().as_secs_f64();
        let gap = self.before.replace(Instant::now()).map(|b| b.elapsed());
        let state = stage.state(app).ok_or("no open series")?;
        let count = stage.images(app) as f64;
        let wanted = (elapsed * Self::RATE) % count;
        let off = (state.frame as f64 - wanted).abs();
        let off = off.min(count - off) - gap.unwrap_or_default().as_secs_f64() * Self::RATE;
        self.off = self.off.max(off);
        self.rates = tiles(stage, app)?.iter().filter_map(|t| t.rate).collect();
        Ok(elapsed >= Self::LENGTH.as_secs_f64())
    }

    fn check(&mut self, stage: &mut Stage, app: &mut App, _: &[Picture]) -> Result<(), String> {
        stage.view_mut(app)?.stop_all();
        let rates: Vec<_> = self.rates.iter().map(|r| format!("{r:.1}")).collect();
        stage.note = Some(format!(
            "{} images/s wanted, {} shown, at most {:.1} images off the clock",
            Self::RATE,
            rates.join(", "),
            self.off
        ));
        if self.rates.len() != 4 {
            return Err("not all tiles play".into());
        }
        // The rate depends on the computer, the image for a moment does not.
        if self.off > 3.0 {
            return Err(format!("{:.1} images away from the clock", self.off));
        }
        Ok(())
    }
}

fn scroll(stage: &Stage, app: &mut App, tile: usize, command: Command) -> Result<(), String> {
    let view = stage.view_mut(app)?;
    view.activate(tile);
    view.apply(command);
    Ok(())
}

fn tiles(stage: &Stage, app: &App) -> Result<Vec<TileRecord>, String> {
    Ok(stage.view(app).ok_or("no open study")?.record())
}

/// Which images the tiles really show, from 1.
fn images(stage: &Stage, app: &App, wanted: &[usize]) -> Result<(), String> {
    let tiles = tiles(stage, app)?;
    let shown: Vec<_> = tiles.iter().map(|t| t.shown.unwrap_or(0)).collect();
    expect("images", &shown, wanted)
}

fn expect<T: PartialEq + std::fmt::Debug>(
    what: &str,
    found: &[T],
    wanted: &[T],
) -> Result<(), String> {
    if found == wanted {
        Ok(())
    } else {
        Err(format!("{what}: {found:?} instead of {wanted:?}"))
    }
}
