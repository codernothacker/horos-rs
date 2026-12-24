use serde::{Deserialize, Serialize};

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
    /// Where the image of the active tile cuts the others.
    pub reference_lines: bool,
    /// Those of its first and last slice too.
    pub reference_ends: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            annotations: true,
            hide_identity: false,
            sync_position: true,
            sync_window: false,
            sync_zoom: false,
            reference_lines: true,
            reference_ends: false,
        }
    }
}
