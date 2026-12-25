//! The inside of a hollow organ or a vessel, and a flight through it.

use crate::math::{add, length, sub, unit};
use crate::pose::Pose;
use crate::route::{Flight, Key};
use viewer_cpr::{CentrelineError, CentrelineOptions, Path, find_centreline};
use viewer_mpr::Grid;
use viewer_types::{Vec3, Volume, cross};

/// What the organ is filled with.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Fill {
    /// Darker than the wall: windpipe, bowel, sinuses.
    #[default]
    Air,
    /// Brighter than the wall: vessels.
    Contrast,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum TubeError {
    #[error("stopped")]
    Cancelled,
    #[error("the volume cannot be used for this")]
    BadVolume,
    #[error("a point is outside the volume")]
    PointOutside,
    #[error("the two points are at the same place")]
    SamePlace,
    #[error("{}", match .0 {
        Fill::Air => "a point is not in air that is darker than its surroundings",
        Fill::Contrast => "a point is not in contrast that is brighter than its surroundings",
    })]
    NotInside(Fill),
    #[error("the way between the two points is interrupted")]
    NotConnected,
    #[error("the region is too large: it runs into other parts")]
    TooLarge,
    #[error("no smooth path stays inside")]
    LeavesLumen,
    #[error("not enough memory")]
    OutOfMemory,
}

/// Which voxels belong to the inside, by their values.
#[derive(Clone, Copy, Debug)]
pub struct Lumen<'a> {
    volume: &'a Volume,
    grid: Grid,
    range: [f64; 2],
}

/// The interpolated value at a voxel position. `None` out of the volume.
pub(crate) fn value(volume: &Volume, v: Vec3) -> Option<f64> {
    let dims = volume.dims.map(|n| n as usize);
    let (mut low, mut high, mut part) = ([0; 3], [0; 3], [0.0; 3]);
    for i in 0..3 {
        let last = dims[i] as f64 - 1.0;
        // Also false for NaN.
        if !(v[i] >= -0.5 && v[i] <= last + 0.5) {
            return None;
        }
        let at = v[i].clamp(0.0, last);
        low[i] = at as usize;
        high[i] = (low[i] + 1).min(dims[i] - 1);
        part[i] = at - low[i] as f64;
    }
    let row = |y: usize, z: usize| {
        let start = dims[0] * (y + dims[1] * z);
        let a = f64::from(*volume.voxels.get(start + low[0])?);
        Some(a + (f64::from(*volume.voxels.get(start + high[0])?) - a) * part[0])
    };
    let slice = |z: usize| {
        let a = row(low[1], z)?;
        Some(a + (row(high[1], z)? - a) * part[1])
    };
    let a = slice(low[2])?;
    Some(a + (slice(high[2])? - a) * part[2])
}

impl<'a> Lumen<'a> {
    pub fn new(volume: &'a Volume, range: [f32; 2]) -> Option<Self> {
        Some(Self {
            volume,
            grid: Grid::of(volume)?,
            range: range.map(f64::from),
        })
    }

    pub fn contains(&self, p: Vec3) -> bool {
        let value = value(self.volume, self.grid.to_voxel(p));
        value.is_some_and(|v| v >= self.range[0] && v <= self.range[1])
    }

    /// Millimetres to the wall in a direction, up to `most`.
    pub fn free(&self, from: Vec3, direction: Vec3, most: f64) -> f64 {
        let step = self.grid.smallest_voxel_side() / 2.0;
        let mut far = 0.0;
        while far < most && self.contains(add(from, far + step, direction)) {
            far += step;
        }
        far.min(most)
    }

    /// A place in a hollow part that has a wall around it, not far from `from`, and rather in its
    /// middle than at its wall. `None` when there is no such part.
    pub fn hollow_near(&self, from: Vec3) -> Option<Vec3> {
        /// A wall that is further away belongs to no organ.
        const FAR: f64 = 60.0;
        /// Places that are looked at, about.
        const PLACES: f64 = 200_000.0;
        let dims = self.volume.dims;
        let all: f64 = dims.map(f64::from).iter().product();
        let step = (all / PLACES).cbrt().ceil().max(1.0) as usize;
        let mut best: Option<(f64, Vec3)> = None;
        for z in (0..dims[2]).step_by(step) {
            for y in (0..dims[1]).step_by(step) {
                for x in (0..dims[0]).step_by(step) {
                    let p = self.grid.to_patient([x, y, z].map(f64::from));
                    // A wider place may be this much further away.
                    let far = length(sub(p, from));
                    let hopeless = best.is_some_and(|b| far - 30.0 >= b.0);
                    if hopeless || !self.contains(p) {
                        continue;
                    }
                    let mut free: [f64; 6] = std::array::from_fn(|i| {
                        let mut way = [0.0; 3];
                        way[i / 2] = if i % 2 == 0 { -1.0 } else { 1.0 };
                        let free = self.free(p, way, FAR);
                        let wall = add(p, free + self.grid.smallest_voxel_side(), way);
                        let there = value(self.volume, self.grid.to_voxel(wall)).is_some();
                        if there { free } else { FAR }
                    });
                    free.sort_by(f64::total_cmp);
                    // A tube can go on in two directions.
                    if free[3] >= FAR {
                        continue;
                    }
                    let score = far - 3.0 * free[0].min(10.0);
                    if best.is_none_or(|b| score < b.0) {
                        best = Some((score, p));
                    }
                }
            }
        }
        best.map(|b| b.1)
    }

    /// Half the usual width across `tangent`.
    fn radius(&self, at: Vec3, tangent: Vec3) -> f64 {
        const RAYS: usize = 12;
        let axis = (0..3).min_by(|a, b| tangent[*a].abs().total_cmp(&tangent[*b].abs()));
        let mut e = [0.0; 3];
        e[axis.unwrap_or(0)] = 1.0;
        let u = unit(cross(tangent, e)).unwrap_or(e);
        let w = cross(tangent, u);
        let mut all: [f64; RAYS] = std::array::from_fn(|i| {
            let (s, c) = (std::f64::consts::TAU * i as f64 / RAYS as f64).sin_cos();
            self.free(at, add(u.map(|v| v * c), s, w), 40.0)
        });
        all.sort_by(f64::total_cmp);
        all[RAYS / 2].max(self.grid.smallest_voxel_side() / 2.0)
    }
}

/// A path through the middle of a hollow organ. It is a proposal that a person has to look at.
#[derive(Clone, Debug)]
pub struct Tube {
    pub path: Path,
    /// Lowest and highest value of the inside.
    pub range: [f32; 2],
}

/// How to fly along a tube.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Way {
    /// Looks to where it came from.
    pub back: bool,
    /// The angle of view in degrees.
    pub angle: f64,
}

/// Finds the way through an organ from one point in it to another. They need not be in its
/// middle. An error is better than a path that leaves the organ. Takes seconds, and memory as
/// [`CentrelineOptions::max_voxels`] says.
pub fn find(
    volume: &Volume,
    [from, to]: [Vec3; 2],
    fill: Fill,
    cancelled: &(dyn Fn() -> bool + Sync),
) -> Result<Tube, TubeError> {
    let options = CentrelineOptions {
        dark: fill == Fill::Air,
        ..Default::default()
    };
    let found = find_centreline(volume, from, to, &options, cancelled);
    let found = found.map_err(|e| match e {
        CentrelineError::Cancelled => TubeError::Cancelled,
        CentrelineError::BadVolume => TubeError::BadVolume,
        CentrelineError::PointOutside => TubeError::PointOutside,
        CentrelineError::SamePlace => TubeError::SamePlace,
        CentrelineError::NotInVessel => TubeError::NotInside(fill),
        CentrelineError::NotConnected => TubeError::NotConnected,
        CentrelineError::TooLarge => TubeError::TooLarge,
        CentrelineError::LeavesVessel => TubeError::LeavesLumen,
        CentrelineError::OutOfMemory => TubeError::OutOfMemory,
    })?;
    Ok(Tube {
        path: found.path,
        range: found.range,
    })
}

impl Tube {
    /// Millimetres along the path.
    pub fn length(&self) -> f64 {
        self.path.length().mm()
    }

    /// The camera at a place of the path, given in millimetres from its start. It looks a
    /// little ahead, so that bends come into sight early and the picture stays calm.
    fn pose(&self, lumen: &Lumen, arc: f64, way: &Way) -> Pose {
        let here = self.path.at(arc);
        let ahead = 2.0 * lumen.radius(here.point, here.tangent);
        let (sign, end) = if way.back {
            (-1.0, 0.0)
        } else {
            (1.0, self.length())
        };
        let left = (sign * (end - arc)).max(0.0);
        let far = self.path.at(arc + sign * ahead.min(left));
        // Beyond the end it goes straight on.
        let to = add(far.point, sign * (ahead - left).max(0.0), far.tangent);
        let along = here.tangent.map(|v| v * sign);
        Pose {
            at: here.point,
            direction: unit(sub(to, here.point)).unwrap_or(along),
            // It does not turn about the path.
            up: here.normal,
            size: way.angle,
        }
    }

    /// Keys of a flight from one end to the other. The smooth flight through them, and not
    /// only the keys, stays inside.
    pub fn poses(&self, volume: &Volume, way: &Way) -> Result<Vec<Pose>, TubeError> {
        let lumen = Lumen::new(volume, self.range).ok_or(TubeError::BadVolume)?;
        // About a centimetre apart, and closer where that is not enough.
        let mut count = (self.length() / 10.0).ceil().clamp(4.0, 256.0) as usize;
        while count <= 1000 {
            let arc = |i: usize| self.length() * i as f64 / (count - 1) as f64;
            let keys = (0..count).map(|i| Key {
                pose: self.pose(&lumen, arc(i), way),
                state: (),
            });
            let flight = Flight {
                keys: keys.collect(),
                ..Default::default()
            };
            if (0..count - 1).all(|key| self.follows(&lumen, &flight, key)) {
                return Ok(flight.keys.into_iter().map(|k| k.pose).collect());
            }
            count = count * 3 / 2 + 1;
        }
        Err(TubeError::LeavesLumen)
    }

    /// The flight from a key to the next is near the path and inside.
    fn follows(&self, lumen: &Lumen, flight: &Flight<()>, key: usize) -> bool {
        let gap = length(sub(flight.keys[key + 1].pose.at, flight.keys[key].pose.at));
        let steps = (gap / lumen.grid.smallest_voxel_side() * 2.0)
            .ceil()
            .max(8.0) as u32;
        (0..=steps).all(|i| {
            let at = flight.pose_at(key, f64::from(i) / f64::from(steps)).at;
            lumen.contains(at)
        })
    }
}
