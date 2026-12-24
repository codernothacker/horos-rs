//! Steps for what the viewer can do beyond the base. Data: `examples/make_test_data/viewer.rs`.

use super::base::{CloseStudy, OpenStudy, Pixels};
use super::{Picture, Stage, Step};
use crate::app::App;
use crate::timing::Action;
use crate::viewer::TileRecord;
use eframe::egui;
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
