//! Reformatted planes and fusion. Only the place for it until package APP-6.

use crate::feature::{Command, Feature, FeatureContext, FeatureTab, Kind, Request};
use crate::theme;
use eframe::egui::Ui;
use serde::{Deserialize, Serialize};
// Here already, because this folder's package does not change `Cargo.toml`.
use viewer_mpr as _;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {}

#[derive(Default)]
pub struct Mpr {
    /// Number of the newest tab.
    last: u32,
}

impl Feature for Mpr {
    fn name(&self) -> &'static str {
        "MPR"
    }

    fn command(&mut self, command: Command, cx: &mut FeatureContext) {
        if let Command::OpenSeries(_) | Command::Fuse(..) = command {
            self.last += 1;
            cx.services
                .ask(Request::Show(FeatureTab(Kind::Mpr, self.last)));
        }
    }

    fn ui(&mut self, _: u32, ui: &mut Ui, cx: &mut FeatureContext) {
        if cx.own_window {
            ui.painter().rect_filled(ui.max_rect(), 0.0, theme::PANEL);
        }
        theme::notice(ui, ui.max_rect(), "MPR is not ready yet", "", theme::DIM);
    }
}
