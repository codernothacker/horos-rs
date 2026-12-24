use serde::{Deserialize, Serialize};
use viewer_engine::Cine;

/// Remembered between starts. A value that is missing in the file gets its default.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Text in the corners of the images.
    pub annotations: bool,
    /// Leaves out names and ids on the images, for demonstrations.
    pub hide_identity: bool,
    /// Which changes of one tile the others of the study follow.
    pub sync_position: bool,
    pub sync_window: bool,
    /// Zoom and pan.
    pub sync_zoom: bool,
    /// Which changes of a study the one it is compared with follows.
    pub pair_scroll: bool,
    pub pair_window: bool,
    /// Zoom by real size, and pan.
    pub pair_zoom: bool,
    /// Where the image of the active tile cuts the others.
    pub reference_lines: bool,
    /// Those of its first and last slice too.
    pub reference_ends: bool,
    /// Drawings that come with the images.
    pub overlays: bool,
    /// Smooth pixels, or squares.
    pub smooth: bool,
    pub rois: crate::roi::Settings,
    /// Images per second of a loop when the files do not say.
    pub cine_rate: f64,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            annotations: true,
            hide_identity: false,
            sync_position: true,
            sync_window: false,
            sync_zoom: false,
            pair_scroll: true,
            pair_window: false,
            pair_zoom: false,
            reference_lines: true,
            reference_ends: false,
            overlays: true,
            smooth: true,
            rois: Default::default(),
            cine_rate: Cine::DEFAULT_RATE,
        }
    }
}
