//! What was open, for a new start of the program after the graphics device was lost.
//!
//! The file holds library ids and view settings, no names and nothing else about patients.
//! Fields that are missing or unknown do no harm, see [`crate::viewer::SavedView`].

use crate::feature::{FeatureTab, Kind};
use crate::settings::write_whole;
use crate::viewer::{SavedPair, SavedView};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::Path;

/// In the library folder.
const FILE: &str = "viewer-session.json";

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Session {
    pub studies: Vec<OpenStudy>,
    pub tabs: Vec<OpenTab>,
    /// Studies that are compared.
    pub pairs: Vec<SavedPair>,
    /// By [`Kind`], what [`crate::feature::Feature::save`] gave.
    pub features: BTreeMap<String, Value>,
    /// Index in `studies`, or behind these in `tabs`. None is the study list.
    pub front: Option<usize>,
    pub window: OpenWindow,
    /// An import was running.
    pub import_stopped: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct OpenStudy {
    pub view: SavedView,
    /// None is a tab in the main window.
    pub own_window: Option<OpenWindow>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct OpenTab {
    pub feature: String,
    pub number: u32,
    pub own_window: Option<OpenWindow>,
}

/// Size in points. Without the place, as the screen may be gone together with its device.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct OpenWindow {
    pub size: [f32; 2],
    pub maximised: bool,
}

impl OpenWindow {
    /// None when the file makes no sense.
    pub fn size(&self) -> Option<[f32; 2]> {
        let sane = |v: &f32| (100.0..=20_000.0).contains(v);
        self.size.iter().all(sane).then_some(self.size)
    }
}

impl OpenWindow {
    /// Not larger than the screen that is there now.
    pub fn fit(&mut self, screen: [f32; 2]) {
        for (side, most) in self.size.iter_mut().zip(screen) {
            if most > 200.0 {
                *side = side.min(most * 0.95);
            }
        }
    }
}

impl OpenTab {
    pub fn tab(&self) -> Option<FeatureTab> {
        let kind = Kind::ALL.iter().find(|k| name(**k) == self.feature)?;
        Some(FeatureTab(*kind, self.number))
    }
}

pub fn name(kind: Kind) -> String {
    format!("{kind:?}")
}

impl Session {
    pub fn save(&self, library: &Path) -> std::io::Result<()> {
        write_whole(&library.join(FILE), &serde_json::to_vec(self)?)
    }

    /// Reads the file once. It is gone afterwards.
    pub fn take(library: &Path) -> Option<Self> {
        let file = library.join(FILE);
        let text = std::fs::read(&file);
        let _ = std::fs::remove_file(file);
        serde_json::from_slice(&text.ok()?).ok()
    }
}
