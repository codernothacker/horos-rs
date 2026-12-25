//! Flights as files: JSON with a version. What is read is checked before it is used, as a file
//! can come from anywhere.

use crate::pose::Pose;
use crate::route::{Flight, Key};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use viewer_mpr::Grid;
use viewer_types::Vec3;

const FORMAT: &str = "viewer-flight";
/// Files with a higher number are refused.
const VERSION: u32 = 1;
/// Longer files are refused, before they are read.
pub const MAX_BYTES: u64 = 32 << 20;

/// The camera is outside of the body, as in a 3D picture, or inside, as an endoscope.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Outside,
    Inside,
}

/// Where the voxels of the volume are for which the flight was made. No number in it tells
/// whose volume that is.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Place {
    dims: [u32; 3],
    first: Vec3,
    last: Vec3,
}

impl Place {
    pub fn of(grid: &Grid) -> Self {
        Self {
            dims: grid.dims(),
            first: grid.to_patient([0.0; 3]),
            last: grid.to_patient(grid.dims().map(|n| f64::from(n) - 1.0)),
        }
    }

    fn is(&self, other: &Self) -> bool {
        let near = |a: Vec3, b: Vec3| (0..3).all(|i| (a[i] - b[i]).abs() < 1e-3);
        self.dims == other.dims && near(self.first, other.first) && near(self.last, other.last)
    }
}

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum FileError {
    #[error("this is no path file")]
    Other,
    #[error("the path file is damaged")]
    Damaged,
    #[error("the path file is from a newer version of this program")]
    Newer,
    #[error("{}", match .0 {
        Kind::Inside => "the path is one of an endoscopy: open it there",
        Kind::Outside => "the path is one around a volume, not one of an endoscopy",
    })]
    Kind(Kind),
    #[error("the path file is too large")]
    TooLarge,
}

#[derive(Serialize, Deserialize)]
struct Head {
    format: String,
    version: u32,
}

#[derive(Serialize)]
struct Out<'a, S> {
    format: &'a str,
    version: u32,
    kind: Kind,
    volume: Place,
    smooth: bool,
    closed: bool,
    frames: u32,
    keys: &'a [Key<S>],
}

#[derive(Deserialize)]
struct In<S> {
    kind: Kind,
    volume: Place,
    smooth: bool,
    closed: bool,
    frames: u32,
    keys: Vec<Key<S>>,
}

pub fn write<S: Serialize>(
    flight: &Flight<S>,
    kind: Kind,
    volume: Place,
) -> Result<Vec<u8>, FileError> {
    let out = Out {
        format: FORMAT,
        version: VERSION,
        kind,
        volume,
        smooth: flight.smooth,
        closed: flight.closed,
        frames: flight.frames,
        keys: &flight.keys,
    };
    serde_json::to_vec_pretty(&out).map_err(|_| FileError::Damaged)
}

/// The flight, and whether it was made for a volume at this place. `usable` checks the part of
/// a key that this crate knows nothing about.
pub fn read<S: DeserializeOwned>(
    bytes: &[u8],
    kind: Kind,
    volume: Place,
    usable: impl Fn(&Pose, &S) -> bool,
) -> Result<(Flight<S>, bool), FileError> {
    if bytes.len() as u64 > MAX_BYTES {
        return Err(FileError::TooLarge);
    }
    let head: Head = serde_json::from_slice(bytes).map_err(|_| FileError::Other)?;
    match (head.format == FORMAT, head.version) {
        (false, _) => return Err(FileError::Other),
        (_, 0) => return Err(FileError::Damaged),
        (_, version) if version > VERSION => return Err(FileError::Newer),
        _ => {}
    }
    let file: In<S> = serde_json::from_slice(bytes).map_err(|_| FileError::Damaged)?;
    if file.kind != kind {
        return Err(FileError::Kind(file.kind));
    }
    let flight = Flight {
        keys: file.keys,
        smooth: file.smooth,
        closed: file.closed,
        frames: file.frames,
    };
    if flight.keys.is_empty() || !flight.is_usable(usable) {
        return Err(FileError::Damaged);
    }
    Ok((flight, file.volume.is(&volume)))
}
