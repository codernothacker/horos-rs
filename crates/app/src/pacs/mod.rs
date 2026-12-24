//! Query, retrieve and send. Only the place for it until package APP-4.

use crate::feature::{Feature, FeatureContext};
use crate::theme;
use eframe::egui::Ui;
use serde::{Deserialize, Serialize};
// Here already, because this folder's package does not change `Cargo.toml`.
use viewer_deid as _;
use viewer_pacs as _;

/// Nodes and the listener are in the database of the PACS service.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {}

#[derive(Default)]
pub struct Pacs {}

impl Feature for Pacs {
    fn name(&self) -> &'static str {
        "PACS"
    }

    fn ui(&mut self, _: u32, ui: &mut Ui, cx: &mut FeatureContext) {
        if cx.own_window {
            ui.painter().rect_filled(ui.max_rect(), 0.0, theme::PANEL);
        }
        theme::notice(ui, ui.max_rect(), "PACS is not ready yet", "", theme::DIM);
    }
}
