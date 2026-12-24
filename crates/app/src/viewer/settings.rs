use serde::{Deserialize, Serialize};

/// Remembered between starts. A value that is missing in the file gets its default.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Text in the corners of the images.
    pub annotations: bool,
    /// Leaves out names and ids on the images, for demonstrations.
    pub hide_identity: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            annotations: true,
            hide_identity: false,
        }
    }
}
