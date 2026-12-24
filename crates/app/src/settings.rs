//! Where the library is, and the few things that are remembered between starts.

use crate::{browser, mpr, pacs, viewer};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use std::io::Write;
use std::path::{Path, PathBuf};

/// In the library folder, so that `--library` separates everything.
const FILE: &str = "viewer-settings.json";
const NEW_FILE: &str = "viewer-settings.new";

/// Each feature defines its own part, with a default for every value.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Settings {
    pub viewer: viewer::Settings,
    pub browser: browser::Settings,
    pub pacs: pacs::Settings,
    pub mpr: mpr::Settings,
    // REGISTER: settings of other features.
}

impl Settings {
    /// Defaults for whatever is missing or cannot be read. A damaged part does not harm the
    /// others.
    pub fn load(library: &Path) -> Self {
        fn part<T: DeserializeOwned + Default>(value: &Value) -> T {
            T::deserialize(value).unwrap_or_default()
        }
        let text = std::fs::read(library.join(FILE)).unwrap_or_default();
        let all: Value = serde_json::from_slice(&text).unwrap_or_default();
        // The first version had the values of the viewer only, without a name for the part.
        let first = all.get("viewer").is_none() && all.get("browser").is_none();
        Self {
            viewer: part(if first { &all } else { &all["viewer"] }),
            browser: part(&all["browser"]),
            pacs: part(&all["pacs"]),
            mpr: part(&all["mpr"]),
        }
    }

    /// Never leaves half a file behind.
    pub fn save(&self, library: &Path) -> std::io::Result<()> {
        let text = serde_json::to_vec_pretty(self)?;
        let new = library.join(NEW_FILE);
        let mut file = std::fs::File::create(&new)?;
        file.write_all(&text)?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(new, library.join(FILE))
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
        let mut changed = Settings::default();
        changed.viewer.hide_identity = true;
        // Over an older file, and with the rest of a write that was cut off.
        std::fs::write(dir.path().join(NEW_FILE), "{\"vie").unwrap();
        Settings::default().save(dir.path()).unwrap();
        changed.save(dir.path()).unwrap();
        assert_eq!(Settings::load(dir.path()), changed);
        assert!(!dir.path().join(NEW_FILE).exists());
        std::fs::write(dir.path().join(FILE), "{").unwrap();
        assert_eq!(Settings::load(dir.path()), Settings::default());
    }

    #[test]
    fn older_and_partly_damaged_files_are_read() {
        let dir = tempfile::tempdir().unwrap();
        let load = |text: &str| {
            std::fs::write(dir.path().join(FILE), text).unwrap();
            Settings::load(dir.path()).viewer
        };
        let first = load(r#"{ "annotations": false, "hide_identity": true }"#);
        assert!(!first.annotations && first.hide_identity);
        // What is missing gets its default, what is unknown is left out.
        let some = load(r#"{ "viewer": { "hide_identity": true, "later": 1 }, "more": {} }"#);
        assert!(some.annotations && some.hide_identity);
        let other_damaged = load(r#"{ "viewer": { "hide_identity": true }, "browser": 7 }"#);
        assert!(other_damaged.hide_identity);
        assert_eq!(load(r#"{ "viewer": 7 }"#), viewer::Settings::default());
        assert_eq!(load("[1]"), viewer::Settings::default());
    }
}
