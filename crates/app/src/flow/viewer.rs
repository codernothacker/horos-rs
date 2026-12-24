//! Steps for what the viewer can do beyond the base. Data: `examples/make_test_data/viewer.rs`.

use super::base::{CloseStudy, OpenStudy, Pixels};
use super::{Picture, Stage, Step};
use crate::app::App;
use crate::timing::Action;
use eframe::egui;
use viewer_engine::Command;

pub fn steps() -> Vec<Box<dyn Step>> {
    vec![
        Box::new(OpenStudy {
            place: 0,
            layout: Some((1, 2)),
            name: "two-series".into(),
        }),
        Box::new(OneOfTwo),
        Box::new(Pixels),
        Box::new(CloseStudy { then_all: false }),
    ]
}

/// Scrolling changes the active tile only.
struct OneOfTwo;

impl Step for OneOfTwo {
    fn name(&self) -> String {
        "scroll-one-of-two".into()
    }

    fn action(&self) -> Option<Action> {
        Some(Action::Image)
    }

    fn begin(&mut self, stage: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        let view = stage.view_mut(app)?;
        view.activate(0);
        view.apply(Command::Scroll(3));
        Ok(())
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
        let tiles = stage.view(app).ok_or("no open study")?.record();
        let shown: Vec<_> = tiles.iter().map(|t| t.shown).collect();
        if shown != [Some(4), Some(1)] {
            return Err(format!("images {shown:?} are shown instead of 4 and 1"));
        }
        Ok(())
    }
}
