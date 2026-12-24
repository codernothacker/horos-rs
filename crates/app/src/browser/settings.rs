use serde::{Deserialize, Serialize};

/// Remembered between starts. A value that is missing in the file gets its default.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {}
