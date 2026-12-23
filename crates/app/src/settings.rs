//! Where the library is, and the few things that are remembered between starts.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// In the library folder, so that `--library` separates everything.
const FILE: &str = "viewer-settings.json";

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

impl Settings {
    /// Defaults when there is no file or it cannot be read.
    pub fn load(library: &Path) -> Self {
        std::fs::read(library.join(FILE))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, library: &Path) -> std::io::Result<()> {
        let text = serde_json::to_vec_pretty(self)?;
        std::fs::write(library.join(FILE), text)
    }
}

/// `%LOCALAPPDATA%\Viewer\Library`, or the like on macOS.
pub fn default_library() -> Result<PathBuf, String> {
    let base = if cfg!(windows) {
        std::env::var_os("LOCALAPPDATA").map(PathBuf::from)
    } else {
        std::env::var_os("HOME").map(|h| Path::new(&h).join("Library/Application Support"))
    };
    let base = base.filter(|b| b.is_absolute());
    let base = base.ok_or("The folder for application data is not known. Use --library.")?;
    Ok(base.join("Viewer").join("Library"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_survive_and_damage_gives_defaults() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(Settings::load(dir.path()), Settings::default());
        let changed = Settings {
            hide_identity: true,
            ..Default::default()
        };
        changed.save(dir.path()).unwrap();
        assert_eq!(Settings::load(dir.path()), changed);
        std::fs::write(dir.path().join(FILE), "{").unwrap();
        assert_eq!(Settings::load(dir.path()), Settings::default());
    }
}
