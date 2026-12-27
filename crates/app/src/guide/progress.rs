//! How far the user has come. It belongs to this computer and not to a library, so that the
//! tour goes on where it was, and is offered only once.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

const FILE: &str = "viewer-tour.json";

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Reached {
    /// The step to go on with, from 0.
    pub step: usize,
    /// It was gone through to its end once.
    pub done: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Progress {
    pub offered: bool,
    /// What a new start of the tour asks for, as it can be running already. Empty for the list
    /// of all chapters.
    pub wanted: String,
    pub chapters: BTreeMap<String, Reached>,
}

/// A script and a test have none.
pub fn file(unattended: bool) -> Option<PathBuf> {
    let folder = crate::settings::computer_folder().ok()?;
    (!unattended && !cfg!(test)).then(|| folder.join(FILE))
}

impl Progress {
    /// Empty when there is none, or when it cannot be read.
    pub fn load(file: &Path) -> Self {
        let text = std::fs::read(file).unwrap_or_default();
        serde_json::from_slice(&text).unwrap_or_default()
    }

    /// It is small. Without it the tour works all the same.
    pub fn save(&self, file: &Path) {
        let folder = file.parent().unwrap_or(file);
        let saved = std::fs::create_dir_all(folder)
            .map_err(|e| e.to_string())
            .and_then(|()| serde_json::to_vec_pretty(self).map_err(|e| e.to_string()))
            .and_then(|text| crate::settings::write_whole(file, &text).map_err(|e| e.to_string()));
        if let Err(e) = saved {
            eprintln!("the progress of the tour: {e}");
        }
    }
}
