//! Taking over the database of Horos. Only the place for it until package MIG-1.

use crate::feature::{Command, Feature, FeatureContext, FeatureTab, Kind, Request};
use crate::theme;
use eframe::egui::Ui;
use serde::{Deserialize, Serialize};
use viewer_migrate as _;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {}

#[derive(Default)]
pub struct Migrate {
    /// Number of the newest tab.
    last: u32,
}

impl Feature for Migrate {
    fn name(&self) -> &'static str {
        "Horos database"
    }

    fn command(&mut self, command: Command, cx: &mut FeatureContext) {
        if let Command::Open = command {
            self.last += 1;
            cx.services
                .ask(Request::Show(FeatureTab(Kind::Migrate, self.last)));
        }
    }

    fn ui(&mut self, _: u32, ui: &mut Ui, cx: &mut FeatureContext) {
        if cx.own_window {
            ui.painter().rect_filled(ui.max_rect(), 0.0, theme::PANEL);
        }
        theme::notice(ui, ui.max_rect(), "Not ready yet", "", theme::DIM);
    }
}
