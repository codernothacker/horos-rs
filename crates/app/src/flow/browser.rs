//! Steps for what the study list can do beyond the base. Data:
//! `examples/make_test_data/browser.rs`.

use super::{Stage, Step};
use crate::app::App;
use crate::timing::Action;
use eframe::egui;

pub fn steps() -> Vec<Box<dyn Step>> {
    vec![Box::new(LastStudy)]
}

/// The end of a list that is read in parts.
struct LastStudy;

impl Step for LastStudy {
    fn name(&self) -> String {
        "last-study".into()
    }

    fn action(&self) -> Option<Action> {
        Some(Action::Open)
    }

    fn begin(&mut self, _: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        let total = app.browser.total().unwrap_or(0);
        app.browser
            .reveal(total.checked_sub(1).ok_or("the library is empty")?);
        Ok(())
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        _: &egui::Context,
    ) -> Result<bool, String> {
        let last = app.browser.total().unwrap_or(0).saturating_sub(1);
        let Some(study) = app.browser.row(last).map(|r| r.id) else {
            return Ok(false);
        };
        app.browser.select(last, study);
        stage.note = Some(format!("study {} selected", last + 1));
        Ok(app.browser.preview().is_some_and(|p| !p.is_empty()) && app.pictures_ready())
    }
}
