//! The 3D window. Only the place for it until package APP-7a.

use crate::feature::{Command, Feature, FeatureContext, FeatureTab, Kind, Request};
use crate::theme;
use eframe::egui::Ui;
use serde::{Deserialize, Serialize};
// Here already, because this folder's package does not change `Cargo.toml`.
use viewer_surface as _;
use viewer_volume_edit as _;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {}

#[derive(Default)]
pub struct Volume3d {
    /// Number of the newest tab.
    last: u32,
}

impl Feature for Volume3d {
    fn name(&self) -> &'static str {
        "3D"
    }

    fn command(&mut self, command: Command, cx: &mut FeatureContext) {
        if let Command::OpenSeries(_) = command {
            self.last += 1;
            cx.services
                .ask(Request::Show(FeatureTab(Kind::Volume3d, self.last)));
        }
    }

    fn ui(&mut self, _: u32, ui: &mut Ui, cx: &mut FeatureContext) {
        if cx.own_window {
            ui.painter().rect_filled(ui.max_rect(), 0.0, theme::PANEL);
        }
        theme::notice(ui, ui.max_rect(), "Not ready yet", "", theme::DIM);
    }
}
