//! A path in a file of its own, as JSON: its points, and to which images they belong.
//!
//! There is no name and nothing else about the patient in it, only the UIDs that say where the
//! points are true. A file comes from anywhere, so nothing in it is believed: it is small, the
//! points are those of a path that can be drawn, and it is refused when it was made on images
//! of another space. Horos opens any path on any series.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use viewer_types::{Vec3, dot};

use crate::math::finite;
use crate::path::{MAX_POINTS, Path, PathError};

/// Without the dot.
pub const EXTENSION: &str = "cprpath";
/// More than a path with [`MAX_POINTS`] points takes. Larger files are not read.
pub const MAX_FILE_BYTES: u64 = 256 * 1024;
const FORMAT: &str = "curved MPR path";
const VERSION: u64 = 1;
/// PS3.5 9.1, and some for writers that are not strict.
const MAX_UID: usize = 128;
const MAX_UIDS: usize = 16;

/// No message holds a UID or a coordinate.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum FileError {
    #[error("the file is too large for a path")]
    TooLarge,
    #[error("this is no file with a path of this program, or it is damaged")]
    NotAPath,
    #[error("the file comes from a newer version of this program")]
    TooNew,
    #[error("the file does not hold a path that can be followed: {0}")]
    Path(#[from] PathError),
    #[error("the path was made on other images, so it is not in its place here")]
    OtherImages,
    #[error("the images do not say to which series they belong, so the path would fit nowhere")]
    NoSeries,
}

/// The images on which a path is drawn.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Images {
    pub study: Option<String>,
    /// Series Instance UIDs. One series on the screen can come from several.
    pub series: Vec<String>,
    pub frame_of_reference: Option<String>,
}

/// To what a path that was read belongs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fit {
    /// To these images.
    Same,
    /// To another series of this study with the same Frame of Reference: it is in its place.
    SameSpace,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SavedPath {
    pub points: Vec<Vec3>,
    /// The direction across the path at its start, see [`Path::new`].
    pub across: Option<Vec3>,
    /// Of the curved view about the path, radians.
    pub turn: f64,
    pub slab_mm: f64,
    /// Between the cross sections, mm.
    pub apart_mm: f64,
    /// Found by the program, and nobody has said that it is right.
    pub unchecked: bool,
}

#[derive(Serialize, Deserialize)]
struct Content {
    format: String,
    version: u64,
    #[serde(default)]
    study: Option<String>,
    series: Vec<String>,
    #[serde(default)]
    frame_of_reference: Option<String>,
    points: Vec<Vec3>,
    #[serde(default)]
    across: Option<Vec3>,
    #[serde(default)]
    turn: f64,
    #[serde(default)]
    slab_mm: f64,
    #[serde(default)]
    apart_mm: f64,
    #[serde(default)]
    unchecked: bool,
}

/// Only what [`read`] accepts.
pub fn write(path: &SavedPath, images: &Images) -> Result<Vec<u8>, FileError> {
    if !images.series.iter().any(|u| is_uid(u)) {
        return Err(FileError::NoSeries);
    }
    Path::new(&path.points, path.across)?;
    let own = |uid: &Option<String>| uid.clone().filter(|u| is_uid(u));
    let content = Content {
        format: FORMAT.into(),
        version: VERSION,
        study: own(&images.study),
        series: images
            .series
            .iter()
            .filter(|u| is_uid(u))
            .take(MAX_UIDS)
            .cloned()
            .collect(),
        frame_of_reference: own(&images.frame_of_reference),
        points: path.points.clone(),
        across: path.across,
        turn: path.turn,
        slab_mm: path.slab_mm,
        apart_mm: path.apart_mm,
        unchecked: path.unchecked,
    };
    serde_json::to_vec_pretty(&content).map_err(|_| FileError::NotAPath)
}

/// `images` are those on the screen.
pub fn read(bytes: &[u8], images: &Images) -> Result<(SavedPath, Fit), FileError> {
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return Err(FileError::TooLarge);
    }
    let value: Value = serde_json::from_slice(bytes).map_err(|_| FileError::NotAPath)?;
    if value.get("format").and_then(Value::as_str) != Some(FORMAT) {
        return Err(FileError::NotAPath);
    }
    match value.get("version").and_then(Value::as_u64) {
        Some(VERSION) => {}
        Some(newer) if newer > VERSION => return Err(FileError::TooNew),
        _ => return Err(FileError::NotAPath),
    }
    let content: Content = serde_json::from_value(value).map_err(|_| FileError::NotAPath)?;
    let numbers = [content.turn, content.slab_mm, content.apart_mm];
    let good = numbers.iter().all(|n| n.is_finite())
        && content.series.len() <= MAX_UIDS
        && content.series.iter().all(|u| is_uid(u))
        && content
            .across
            .is_none_or(|a| finite(a) && dot(a, a).is_normal());
    if !good || content.series.is_empty() {
        return Err(FileError::NotAPath);
    }
    // Before the curve is computed: nobody waits for a path that is refused anyway.
    let fit = fits(&content, images).ok_or(FileError::OtherImages)?;
    if content.points.len() > MAX_POINTS {
        return Err(PathError::TooManyPoints.into());
    }
    Path::new(&content.points, content.across)?;
    let path = SavedPath {
        points: content.points,
        across: content.across,
        turn: content.turn,
        slab_mm: content.slab_mm,
        apart_mm: content.apart_mm,
        unchecked: content.unchecked,
    };
    Ok((path, fit))
}

fn is_uid(uid: &str) -> bool {
    !uid.is_empty() && uid.len() <= MAX_UID && uid.chars().all(|c| c.is_ascii_graphic())
}

fn fits(file: &Content, images: &Images) -> Option<Fit> {
    let same_space = file.frame_of_reference == images.frame_of_reference;
    let same_series = file.series.iter().any(|u| images.series.contains(u));
    // One series can have parts in several spaces.
    match (same_series, same_space) {
        (true, true) => Some(Fit::Same),
        (false, true) => {
            let known = file.frame_of_reference.is_some() && file.study.is_some();
            (known && file.study == images.study).then_some(Fit::SameSpace)
        }
        _ => None,
    }
}
