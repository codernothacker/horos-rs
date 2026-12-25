//! Cuts through the volume beside the endoscope, to see where it is.

use crate::lumen::value;
use crate::math::add;
use viewer_mpr::Grid;
use viewer_types::{PlaneGeometry, Vec3, Volume, dot};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Axial,
    Coronal,
    Sagittal,
}

impl Side {
    pub const ALL: [Self; 3] = [Self::Axial, Self::Coronal, Self::Sagittal];

    pub fn name(self) -> &'static str {
        match self {
            Self::Axial => "Axial",
            Self::Coronal => "Coronal",
            Self::Sagittal => "Sagittal",
        }
    }

    /// To the right and to the bottom of the picture, as radiologists look at it.
    fn axes(self) -> [Vec3; 2] {
        const LEFT: Vec3 = [1.0, 0.0, 0.0];
        const BACK: Vec3 = [0.0, 1.0, 0.0];
        const FEET: Vec3 = [0.0, 0.0, -1.0];
        match self {
            Self::Axial => [LEFT, BACK],
            Self::Coronal => [LEFT, FEET],
            Self::Sagittal => [BACK, FEET],
        }
    }

    /// The letters at the left, right, top and bottom.
    pub fn letters(self) -> [&'static str; 4] {
        match self {
            Self::Axial => ["R", "L", "A", "P"],
            Self::Coronal => ["R", "L", "H", "F"],
            Self::Sagittal => ["A", "P", "H", "F"],
        }
    }
}

/// All of the volume in one plane, with square pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Plane {
    pub geometry: PlaneGeometry,
    pub size: [u32; 2],
}

impl Plane {
    /// Through a point. The longer side has `most` pixels.
    pub fn through(grid: &Grid, side: Side, point: Vec3, most: u32) -> Self {
        let [right, down] = side.axes();
        let corners = grid.corners();
        let reach = |axis: Vec3| {
            let all = corners.map(|c| dot(c, axis));
            let low = all.iter().copied().fold(f64::INFINITY, f64::min);
            [low, all.iter().copied().fold(f64::NEG_INFINITY, f64::max)]
        };
        let [x, y] = [reach(right), reach(down)];
        let mm = (x[1] - x[0]).max(y[1] - y[0]) / f64::from(most.max(1));
        let count = |r: [f64; 2]| (((r[1] - r[0]) / mm).round() as u32).max(1);
        let origin = add(point, x[0] + mm / 2.0 - dot(point, right), right);
        let origin = add(origin, y[0] + mm / 2.0 - dot(point, down), down);
        Self {
            geometry: PlaneGeometry {
                origin,
                row_dir: right,
                col_dir: down,
                col_spacing: mm,
                row_spacing: mm,
            },
            size: [count(x), count(y)],
        }
    }

    /// Row by row. `None` beside the volume.
    pub fn values(&self, volume: &Volume) -> Vec<Option<f32>> {
        let Some(grid) = Grid::of(volume) else {
            return vec![None; self.size[0] as usize * self.size[1] as usize];
        };
        let at = |col: u32, row: u32| {
            let p = self
                .geometry
                .pixel_to_patient(f64::from(col), f64::from(row));
            value(volume, grid.to_voxel(p)).map(|v| v as f32)
        };
        (0..self.size[1])
            .flat_map(|row| (0..self.size[0]).map(move |col| at(col, row)))
            .collect()
    }
}
