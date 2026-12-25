//! Where a camera is and where it looks.

use crate::math::{across, add, length, unit};
use serde::{Deserialize, Serialize};
use viewer_types::{Vec3, cross, dot};

/// Of a camera outside, `at` is what it turns around, and `size` the millimetres that it shows
/// there. Of one inside, `at` is the eye and `size` its angle of view in degrees.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Pose {
    pub at: Vec3,
    pub direction: Vec3,
    /// Roughly up in the picture.
    pub up: Vec3,
    pub size: f64,
}

impl Pose {
    pub fn is_usable(&self) -> bool {
        let near = self.at.iter().all(|v| v.abs() <= 1e5);
        self.axes().is_some() && near && self.size.is_finite() && self.size > 0.0
    }

    /// Unit vectors to the right and to the bottom of the picture, and forward.
    pub fn axes(&self) -> Option<[Vec3; 3]> {
        let forward = unit(self.direction)?;
        let up = across(unit(self.up)?, forward)?;
        let right = cross(forward, up);
        Some([right, cross(forward, right), forward])
    }

    /// Moved by millimetres to the right, to the bottom and forward.
    pub fn moved(&self, by: Vec3) -> Self {
        let Some(axes) = self.axes() else {
            return *self;
        };
        let at = (0..3).fold(self.at, |at, i| add(at, by[i], axes[i]));
        Self { at, ..*self }
    }

    /// Looks further to the right and to the bottom, by angles in radians, from the same place.
    pub fn looking(&self, right: f64, down: f64) -> Self {
        let Some([x, y, z]) = self.axes() else {
            return *self;
        };
        let (s, c) = right.sin_cos();
        let (x, z) = (add(x.map(|v| v * c), -s, z), add(z.map(|v| v * c), s, x));
        let (s, c) = down.sin_cos();
        let (y, z) = (add(y.map(|v| v * c), -s, z), add(z.map(|v| v * c), s, y));
        debug_assert!(dot(x, y).abs() < 1e-6);
        Self {
            direction: z,
            up: y.map(|v| -v),
            ..*self
        }
    }

    /// The head leans to the right by an angle in radians.
    pub fn rolled(&self, by: f64) -> Self {
        let Some([x, y, z]) = self.axes() else {
            return *self;
        };
        let (s, c) = by.sin_cos();
        Self {
            direction: z,
            up: add(y.map(|v| -v * c), s, x),
            ..*self
        }
    }

    /// Looks from the same place to a point, with `up` as it was as far as possible.
    pub fn toward(&self, point: Vec3) -> Self {
        let Some(direction) = unit(std::array::from_fn(|i| point[i] - self.at[i])) else {
            return *self;
        };
        let now = self.axes();
        // Straight up or down: the old forward or backward takes its place.
        let spare = now.map_or([0.0, 0.0, 1.0], |[_, _, forward]| {
            let lifts = dot(direction, self.up) > 0.0;
            forward.map(|v| if lifts { -v } else { v })
        });
        let up = unit(self.up).and_then(|up| across(up, direction));
        let up = up.or_else(|| across(spare, direction));
        Self {
            direction,
            up: up.unwrap_or(self.up),
            ..*self
        }
    }

    /// As a unit quaternion: how the axes of the patient have to be turned.
    pub(crate) fn quaternion(&self) -> Option<[f64; 4]> {
        // Columns of the matrix are the axes of the camera.
        let [a, b, c] = self.axes()?;
        let m = |row: usize, col: usize| [a, b, c][col][row];
        let trace = m(0, 0) + m(1, 1) + m(2, 2);
        let q = if trace > 0.0 {
            let s = (trace + 1.0).sqrt() * 2.0;
            [
                s / 4.0,
                (m(2, 1) - m(1, 2)) / s,
                (m(0, 2) - m(2, 0)) / s,
                (m(1, 0) - m(0, 1)) / s,
            ]
        } else {
            let i = (0..3).max_by(|i, j| m(*i, *i).total_cmp(&m(*j, *j)))?;
            let (j, k) = ((i + 1) % 3, (i + 2) % 3);
            let s = (1.0 + m(i, i) - m(j, j) - m(k, k)).sqrt() * 2.0;
            let mut q = [(m(k, j) - m(j, k)) / s, 0.0, 0.0, 0.0];
            q[i + 1] = s / 4.0;
            q[j + 1] = (m(j, i) + m(i, j)) / s;
            q[k + 1] = (m(k, i) + m(i, k)) / s;
            q
        };
        q.iter().all(|v| v.is_finite()).then_some(q)
    }

    pub(crate) fn turned_to(self, [w, x, y, z]: [f64; 4]) -> Self {
        let up: Vec3 = [
            2.0 * (x * y - w * z),
            1.0 - 2.0 * (x * x + z * z),
            2.0 * (y * z + w * x),
        ];
        Self {
            direction: [
                2.0 * (x * z + w * y),
                2.0 * (y * z - w * x),
                1.0 - 2.0 * (x * x + y * y),
            ],
            up: up.map(|v| -v),
            ..self
        }
    }

    /// Millimetres between two places.
    pub fn from(&self, point: Vec3) -> f64 {
        length(crate::math::sub(self.at, point))
    }
}
