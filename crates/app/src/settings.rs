//! Where the library is, and the few things that are remembered between starts.

pub mod file;

use crate::{
    browser, control, cpr, keys, length, media, metadata, migrate, movie, mpr, pacs, print, report,
    viewer, volume3d,
};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::{Path, PathBuf};
pub use viewer_library::write_whole;

/// In the library folder, so that `--library` separates everything.
const FILE: &str = "viewer-settings.json";
#[cfg(test)]
const NEW_FILE: &str = "viewer-settings.new";

/// What belongs to no feature.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Program {
    /// Megabytes of graphics memory for images and volumes. Without it the program chooses by
    /// the kind of the adapter.
    pub graphics_memory_mb: Option<u32>,
    /// The menu bar is always there, and not only after Alt.
    pub menu_bar: bool,
    /// Of lengths on images, in all windows.
    pub length: length::Unit,
}

/// Each feature defines its own part, with a default for every value. [`file`] decides about each
/// of them whether it goes into a file for others.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub program: Program,
    pub viewer: viewer::Settings,
    pub browser: browser::Settings,
    pub pacs: pacs::Settings,
    pub mpr: mpr::Settings,
    pub volume3d: volume3d::Settings,
    pub cpr: cpr::Settings,
    pub print: print::Settings,
    pub media: media::Settings,
    pub report: report::Settings,
    pub migrate: migrate::Settings,
    pub meta_data: metadata::Settings,
    pub movie: movie::Settings,
    /// Pictures as files.
    pub images: movie::Settings,
    /// Pictures as DICOM images.
    pub captures: movie::Captures,
    pub control: control::Settings,
    /// Those that the user has changed.
    pub keys: keys::Settings,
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
            program: part(&all["program"]),
            viewer: part(if first { &all } else { &all["viewer"] }),
            browser: part(&all["browser"]),
            pacs: part(&all["pacs"]),
            mpr: part(&all["mpr"]),
            volume3d: part(&all["volume3d"]),
            cpr: part(&all["cpr"]),
            print: part(&all["print"]),
            media: part(&all["media"]),
            report: part(&all["report"]),
            migrate: part(&all["migrate"]),
            meta_data: part(&all["meta_data"]),
            movie: part(&all["movie"]),
            images: part(&all["images"]),
            captures: part(&all["captures"]),
            control: part(&all["control"]),
            keys: part(&all["keys"]),
        }
    }

    /// Viewer and MPR each have a switch for the text on images, but it is one for the user.
    /// `before` is the common value; whichever differs was changed. Returns the new one.
    pub fn share_text(&mut self, before: bool) -> bool {
        let viewer = self.viewer.annotations;
        let now = if viewer == before {
            self.mpr.text
        } else {
            viewer
        };
        (self.viewer.annotations, self.mpr.text) = (now, now);
        now
    }

    /// For a library that is made now: how the program looks and is used, but nothing about
    /// other computers and programs.
    pub fn for_new_library(&self) -> Self {
        Self {
            pacs: Default::default(),
            migrate: Default::default(),
            control: Default::default(),
            print: print::Settings {
                dicom_printers: Vec::new(),
                dicom: None,
                ..self.print.clone()
            },
            ..self.clone()
        }
    }

    /// Never leaves half a file behind.
    pub fn save(&self, library: &Path) -> std::io::Result<()> {
        let text = serde_json::to_vec_pretty(self)?;
        write_whole(&library.join(FILE), &text)
    }
}

/// `%LOCALAPPDATA%\Viewer\Library`, or the like on macOS.
pub fn default_library() -> Result<PathBuf, String> {
    Ok(computer_folder()?.join("Library"))
}

/// For what belongs to this computer, whatever library is open.
pub fn computer_folder() -> Result<PathBuf, String> {
    let base = if cfg!(windows) {
        std::env::var_os("LOCALAPPDATA").map(PathBuf::from)
    } else {
        std::env::var_os("HOME").map(|h| Path::new(&h).join("Library/Application Support"))
    };
    let base = base.filter(|b| b.is_absolute());
    let base = base.ok_or("The folder for application data is not known. Use --library.")?;
    Ok(base.join("Viewer"))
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
        // Over an older file.
        std::fs::write(dir.path().join(NEW_FILE), "{\"vie").unwrap();
        Settings::default().save(dir.path()).unwrap();
        changed.save(dir.path()).unwrap();
        assert_eq!(Settings::load(dir.path()), changed);
        // Another file of that name is none of ours.
        assert!(dir.path().join(NEW_FILE).exists());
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

    #[test]
    fn the_text_on_images_has_one_switch() {
        let mut s = Settings::default();
        s.mpr.text = false;
        assert!(!s.share_text(true) && !s.viewer.annotations);
        assert!(!s.share_text(false));
        s.viewer.annotations = true;
        assert!(s.share_text(false) && s.mpr.text);
    }
}
