//! 3D Endoscopy: the eye is inside the volume. No widgets.

use super::curve::Curve;
use super::eye::{Body, length, plus, sub};
use serde::{Deserialize, Serialize};
use viewer_flight::{Fill, Lumen, Pose};
use viewer_mpr::SeriesVolume;
use viewer_render::{Camera, Projection, ViewFrom};
use viewer_types::{Vec3, Window};

/// The plane of the picture is so far from the eye, mm. Without stereo it says nothing.
const FOCUS: f64 = 25.0;
/// Of view, in degrees.
pub const ANGLES: [f64; 2] = [20.0, 140.0];
const ANGLE: f64 = 90.0;
/// A step of the wheel, as a part of the free way ahead, and at most in mm.
const PART: f64 = 0.15;
const LONGEST: f64 = 8.0;
/// Of 1 mm. Where it is more the eye sees nothing but the wall.
const DENSE: f64 = 0.1;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Endo {
    /// Its size is the angle over the shorter side of the picture.
    pub pose: Pose,
    pub fill: Fill,
}

/// Where the eye is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Spot {
    Free,
    Wall,
    Outside,
}

/// The value halfway between what is inside and the wall, and how wide the change is.
pub fn first_wall(fill: Fill, hounsfield: bool, images: Window) -> Window {
    match (hounsfield, fill) {
        (true, Fill::Air) => Window {
            center: -500.0,
            width: 400.0,
        },
        (true, Fill::Contrast) => Window {
            center: 170.0,
            width: 100.0,
        },
        // Without a known scale by what the images are looked at with.
        (false, Fill::Air) => Window {
            center: images.center - images.width * 0.25,
            width: images.width * 0.2,
        },
        (false, Fill::Contrast) => Window {
            center: images.center + images.width * 0.1,
            width: images.width * 0.2,
        },
    }
}

/// What is inside, by the middle of the curve.
pub fn lumen<'a>(volume: &'a SeriesVolume, curve: &Curve, fill: Fill) -> Option<Lumen<'a>> {
    let wall = curve.window().center as f32;
    let range = match fill {
        Fill::Air => [f32::MIN, wall],
        Fill::Contrast => [wall, f32::MAX],
    };
    Lumen::new(volume.volume(), range)
}

impl Endo {
    /// In the middle of the volume, from the feet, as axial slices are looked at.
    pub fn new(fill: Fill, body: &Body) -> Self {
        let [direction, up] = ViewFrom::Feet.axes();
        Self {
            pose: Pose {
                at: body.center,
                direction,
                up,
                size: ANGLE,
            },
            fill,
        }
    }

    /// In the nearest hollow part, with the longest free way before the eye, if there is one.
    pub fn inside(mut self, volume: &SeriesVolume, curve: &Curve) -> Option<Self> {
        let lumen = lumen(volume, curve, self.fill)?;
        self.pose.at = lumen.hollow_near(self.pose.at)?;
        self.look_along(&lumen);
        Some(self)
    }

    /// Turns to where the way is free for longest.
    pub fn look_along(&mut self, lumen: &Lumen) {
        // Directions spread evenly over a sphere, in a spiral.
        const COUNT: usize = 400;
        let turn = std::f64::consts::PI * (3.0 - 5f64.sqrt());
        let ways = (0..COUNT).map(|i| {
            let z = 1.0 - (2.0 * i as f64 + 1.0) / COUNT as f64;
            let r = (1.0 - z * z).sqrt();
            let (s, c) = (turn * i as f64).sin_cos();
            [r * c, r * s, z]
        });
        let far = |way: &Vec3| lumen.free(self.pose.at, *way, 150.0);
        let best = ways.max_by(|a, b| far(a).total_cmp(&far(b)));
        if let Some(way) = best.filter(|w| far(w) > 0.0) {
            self.pose = self.pose.toward(plus(self.pose.at, 1.0, way));
        }
    }

    pub fn camera(&self, size: [u32; 2]) -> Camera {
        let [w, h] = size.map(|n| f64::from(n.max(1)));
        let shorter = 2.0 * FOCUS * (self.pose.size.to_radians() / 2.0).tan();
        let pixel = shorter / w.min(h);
        let forward = self.pose.axes().map_or(self.pose.direction, |a| a[2]);
        Camera {
            focus: plus(self.pose.at, FOCUS, forward),
            direction: self.pose.direction,
            up: self.pose.up,
            field: [w * pixel, h * pixel],
            projection: Projection::Perspective { distance: FOCUS },
        }
    }

    /// Dragged by this many pixels: what is seen follows the pointer.
    pub fn look(&mut self, by: [f64; 2], size: [u32; 2]) {
        let side = f64::from(size[0].min(size[1]).max(1));
        let [x, y] = by.map(|v| -v / side * self.pose.size.to_radians());
        self.pose = self.pose.looking(x, y);
    }

    /// Moves with the pointer, as if what is seen was [`FOCUS`] away.
    pub fn shift(&mut self, by: [f64; 2], size: [u32; 2], body: &Body) {
        let camera = self.camera(size);
        let [x, y]: [f64; 2] =
            std::array::from_fn(|i| -by[i] * camera.field[i] / f64::from(size[i].max(1)));
        // Less than the focus: walls are near.
        self.move_to(self.pose.moved([x * 0.3, y * 0.3, 0.0]).at, body);
    }

    /// Flies ahead by so many steps, or back. A step is short before a wall.
    pub fn fly(&mut self, steps: f64, volume: &SeriesVolume, curve: &Curve, body: &Body) {
        let Some(lumen) = lumen(volume, curve, self.fill) else {
            return;
        };
        let least = volume.grid().smallest_voxel_side();
        let [_, _, forward] = self.pose.axes().unwrap_or([[0.0; 3]; 3]);
        let sign = steps.signum();
        let mut left = steps.abs().min(50.0);
        while left > 0.0 {
            let way = forward.map(|v| v * sign);
            let free = lumen.free(self.pose.at, way, LONGEST / PART);
            let step = (free * PART).clamp(least, LONGEST.max(least)) * left.min(1.0);
            self.move_to(plus(self.pose.at, step, way), body);
            left -= 1.0;
        }
    }

    /// Never so far away that the volume cannot be found again.
    pub fn move_to(&mut self, at: Vec3, body: &Body) {
        if length(sub(at, body.center)) <= 1.5 * body.radius {
            self.pose.at = at;
        }
    }

    pub fn set_angle(&mut self, degrees: f64) {
        if degrees.is_finite() {
            self.pose.size = degrees.clamp(ANGLES[0], ANGLES[1]);
        }
    }

    /// What is at the eye. `dense` when the picture has walls.
    pub fn spot(&self, volume: &SeriesVolume, curve: Option<&Curve>) -> Spot {
        let Some(sample) = volume.sample(self.pose.at) else {
            return Spot::Outside;
        };
        let look = curve.and_then(|c| c.look().ok());
        match look.map(|l| l.transfer.at(sample.value)[3]) {
            Some(opacity) if opacity > DENSE => Spot::Wall,
            _ => Spot::Free,
        }
    }

    /// For saved values, which can be anything.
    pub fn is_usable(&self, body: &Body) -> bool {
        is_usable(&self.pose, body)
    }
}

pub fn is_usable(pose: &Pose, body: &Body) -> bool {
    pose.is_usable()
        && (ANGLES[0]..=ANGLES[1]).contains(&pose.size)
        && length(sub(pose.at, body.center)) <= 1.5 * body.radius
}

/// Where it looks to, in letters.
pub fn looks_to(camera: &Camera) -> String {
    let forward = camera.axes().map_or([0.0; 3], |a| a[2]);
    format!("Looking to {}", viewer_engine::direction_label(forward))
}
