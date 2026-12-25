//! `plugin.json`: what a plug-in is, what it needs, and which values the user can set.

use crate::check;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// The version of everything between the program and a plug-in. Raised when a plug-in for the
/// one before would no longer work.
pub const INTERFACE: u32 = 1;

const LARGEST_MEMORY: u32 = 1024;
const LONGEST_RUN: u32 = 3600;
const PARAMETERS: usize = 24;
const CHOICES: usize = 50;

/// The menus of Horos.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    ImageFilter,
    RoiTool,
    Database,
    Other,
}

impl Kind {
    pub const ALL: [Self; 4] = [
        Self::ImageFilter,
        Self::RoiTool,
        Self::Database,
        Self::Other,
    ];

    /// As the menus are called in Horos.
    pub fn name(self) -> &'static str {
        match self {
            Self::ImageFilter => "Image Filters",
            Self::RoiTool => "ROI Tools",
            Self::Database => "Database",
            Self::Other => "Others",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WorksOn {
    /// The one that is shown.
    Image,
    Series,
    Study,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Gives {
    /// Changed images, as a new series.
    Images,
    Rois,
    Table,
    Message,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub interface: u32,
    /// Letters, digits, points and hyphens. A plug-in replaces another one with the same id.
    pub id: String,
    pub name: String,
    pub version: String,
    pub author: String,
    #[serde(default)]
    pub description: String,
    pub kind: Kind,
    pub works_on: WorksOn,
    /// Anything else that it gives is refused.
    pub gives: Vec<Gives>,
    /// It asks for the name, ID, birth date and sex of the patient.
    #[serde(default)]
    pub patient: bool,
    /// The most memory of one instance.
    #[serde(default = "usual_memory")]
    pub memory_mb: u32,
    /// The longest run.
    #[serde(default = "usual_time")]
    pub seconds: u32,
    /// Each image can be computed on its own, so several instances share the work.
    #[serde(default)]
    pub parallel: bool,
    #[serde(default)]
    pub parameters: Vec<Parameter>,
}

fn usual_memory() -> u32 {
    256
}

fn usual_time() -> u32 {
    120
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Parameter {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub hint: String,
    pub kind: ParameterKind,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub enum ParameterKind {
    Number {
        default: f64,
        min: f64,
        max: f64,
        #[serde(default)]
        decimals: u8,
        #[serde(default)]
        unit: String,
    },
    Choice {
        default: String,
        options: Vec<Choice>,
    },
    Switch {
        default: bool,
    },
    Text {
        #[serde(default)]
        default: String,
        longest: u32,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Choice {
    pub id: String,
    pub name: String,
}

/// What the user has set.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Value {
    Switch(bool),
    Number(f64),
    Text(String),
}

pub type Values = BTreeMap<String, Value>;

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ManifestError {
    #[error("plugin.json cannot be read: {0}")]
    Unreadable(String),
    #[error("it needs version {0} of the plug-in interface, and this program has {INTERFACE}")]
    Interface(u64),
    #[error("plugin.json: {0}")]
    Wrong(String),
}

fn wrong<T>(what: impl Into<String>) -> Result<T, ManifestError> {
    Err(ManifestError::Wrong(what.into()))
}

/// Refused when it is empty, too long, or not what the user would see.
fn plain(what: &str, text: &str, longest: usize, may_be_empty: bool) -> Result<(), ManifestError> {
    if check::clean(text, longest) != text {
        return wrong(format!(
            "{what} is longer than {longest} characters or has characters that are not shown"
        ));
    }
    if text.is_empty() && !may_be_empty {
        return wrong(format!("{what} is empty"));
    }
    Ok(())
}

fn id(what: &str, text: &str) -> Result<(), ManifestError> {
    let usual = |c: char| c.is_ascii_alphanumeric() || "-_.".contains(c);
    if text.is_empty() || text.len() > 64 || !text.chars().all(usual) {
        return wrong(format!(
            "{what} may have 1 to 64 letters, digits, points, hyphens and underscores"
        ));
    }
    Ok(())
}

impl Manifest {
    pub fn read(json: &[u8]) -> Result<Self, ManifestError> {
        #[derive(Deserialize)]
        struct Version {
            interface: u64,
        }
        let failed =
            |e: serde_json::Error| ManifestError::Unreadable(check::clean(&place(&e), 200));
        // First, because a later version may have other fields.
        let version: Version = serde_json::from_slice(json).map_err(failed)?;
        if version.interface != u64::from(INTERFACE) {
            return Err(ManifestError::Interface(version.interface));
        }
        let manifest: Self = serde_json::from_slice(json).map_err(failed)?;
        manifest.check()?;
        Ok(manifest)
    }

    fn check(&self) -> Result<(), ManifestError> {
        id("id", &self.id)?;
        plain("name", &self.name, 40, false)?;
        plain("version", &self.version, 16, false)?;
        plain("author", &self.author, 100, false)?;
        plain("description", &self.description, 1000, true)?;
        if self.gives.is_empty() {
            return wrong("gives is empty");
        }
        if self.gives(Gives::Images) && self.works_on == WorksOn::Study {
            return wrong("a plug-in for a whole study cannot give images");
        }
        if self.parallel && self.gives != [Gives::Images] {
            return wrong("only a plug-in that gives nothing but images can be parallel");
        }
        if !(1..=LARGEST_MEMORY).contains(&self.memory_mb) {
            return wrong(format!("memory_mb is not from 1 to {LARGEST_MEMORY}"));
        }
        if !(1..=LONGEST_RUN).contains(&self.seconds) {
            return wrong(format!("seconds is not from 1 to {LONGEST_RUN}"));
        }
        if self.parameters.len() > PARAMETERS {
            return wrong(format!("more than {PARAMETERS} parameters"));
        }
        for (n, p) in self.parameters.iter().enumerate() {
            p.check()?;
            if self.parameters[..n].iter().any(|q| q.id == p.id) {
                return wrong(format!("two parameters are called {}", p.id));
            }
        }
        Ok(())
    }

    pub fn gives(&self, what: Gives) -> bool {
        self.gives.contains(&what)
    }

    /// Name and version, as they are written on results.
    pub fn title(&self) -> String {
        format!("{} {}", self.name, self.version)
    }

    pub fn defaults(&self) -> Values {
        let value = |p: &Parameter| (p.id.clone(), p.kind.default());
        self.parameters.iter().map(value).collect()
    }

    /// All parameters and nothing else, each within its limits. What is missing or of another
    /// kind has its default.
    pub fn settle(&self, values: &Values) -> Values {
        let value = |p: &Parameter| {
            let value = values.get(&p.id).and_then(|v| p.kind.settle(v));
            (p.id.clone(), value.unwrap_or_else(|| p.kind.default()))
        };
        self.parameters.iter().map(value).collect()
    }
}

/// Only what is wrong and where: the text of serde repeats parts of the file.
fn place(e: &serde_json::Error) -> String {
    use serde_json::error::Category;
    let what = match e.classify() {
        Category::Io | Category::Eof => "it ends too early",
        Category::Syntax => "it is not JSON",
        Category::Data => return e.to_string(),
    };
    format!("{what} at line {}", e.line())
}

impl Parameter {
    fn check(&self) -> Result<(), ManifestError> {
        id("the id of a parameter", &self.id)?;
        let name = &self.id;
        plain(&format!("the name of {name}"), &self.name, 40, false)?;
        plain(&format!("the hint of {name}"), &self.hint, 200, true)?;
        match &self.kind {
            ParameterKind::Number {
                default,
                min,
                max,
                decimals,
                unit,
            } => {
                plain(&format!("the unit of {name}"), unit, 12, true)?;
                let fine = |v: &f64| v.is_finite() && v.abs() <= 1e12;
                if ![default, min, max].into_iter().all(fine) || min >= max {
                    return wrong(format!("the limits of {name} are not usable"));
                }
                let value = Value::Number(*default);
                if *decimals > 6 || self.kind.settle(&value) != Some(value) {
                    return wrong(format!("the default or the decimals of {name}"));
                }
            }
            ParameterKind::Choice { default, options } => {
                if options.is_empty() || options.len() > CHOICES {
                    return wrong(format!("{name} needs 1 to {CHOICES} options"));
                }
                for (n, option) in options.iter().enumerate() {
                    id(&format!("an option of {name}"), &option.id)?;
                    plain(&format!("an option of {name}"), &option.name, 40, false)?;
                    if options[..n].iter().any(|o| o.id == option.id) {
                        return wrong(format!("two options of {name} are called {}", option.id));
                    }
                }
                if !options.iter().any(|o| o.id == *default) {
                    return wrong(format!("the default of {name} is none of its options"));
                }
            }
            ParameterKind::Switch { .. } => {}
            ParameterKind::Text { default, longest } => {
                if !(1..=1000).contains(longest) {
                    return wrong(format!("longest of {name} is not from 1 to 1000"));
                }
                plain(name, default, *longest as usize, true)?;
            }
        }
        Ok(())
    }
}

impl ParameterKind {
    pub fn default(&self) -> Value {
        match self {
            Self::Number { default, .. } => Value::Number(*default),
            Self::Choice { default, .. } | Self::Text { default, .. } => {
                Value::Text(default.clone())
            }
            Self::Switch { default } => Value::Switch(*default),
        }
    }

    fn settle(&self, value: &Value) -> Option<Value> {
        match (self, value) {
            (
                Self::Number {
                    min, max, decimals, ..
                },
                Value::Number(v),
            ) if v.is_finite() => {
                let scale = 10f64.powi(i32::from(*decimals));
                Some(Value::Number(
                    ((v * scale).round() / scale).clamp(*min, *max),
                ))
            }
            (Self::Choice { options, .. }, Value::Text(v)) => options
                .iter()
                .any(|o| o.id == *v)
                .then(|| Value::Text(v.clone())),
            (Self::Switch { .. }, Value::Switch(v)) => Some(Value::Switch(*v)),
            (Self::Text { longest, .. }, Value::Text(v)) => {
                Some(Value::Text(check::clean(v, *longest as usize)))
            }
            _ => None,
        }
    }
}
