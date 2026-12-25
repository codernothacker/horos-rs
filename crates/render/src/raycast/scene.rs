//! Where the viewer is and what is cut away, in patient space.

use crate::{RenderError, VolumeShape};
use viewer_types::{Vec3, cross, dot};

pub(crate) fn combine<const N: usize>(from: Vec3, parts: [(f64, Vec3); N]) -> Vec3 {
    parts.iter().fold(from, |sum, (n, v)| {
        std::array::from_fn(|i| sum[i] + n * v[i])
    })
}

pub(crate) fn minus(a: Vec3, b: Vec3) -> Vec3 {
    combine(a, [(-1.0, b)])
}

pub(crate) fn unit(v: Vec3) -> Option<Vec3> {
    let n = dot(v, v).sqrt();
    (n.is_finite() && n > 1e-12).then(|| v.map(|x| x / n))
}

/// The side of the patient that faces the viewer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ViewFrom {
    Anterior,
    Posterior,
    /// The patient's left.
    Left,
    /// The patient's right.
    Right,
    Head,
    /// As axial slices are shown: the patient's left on the right of the picture.
    Feet,
}

impl ViewFrom {
    /// Viewing direction, and the direction that is up in the picture.
    pub fn axes(self) -> [Vec3; 2] {
        const HEAD: Vec3 = [0.0, 0.0, 1.0];
        const ANTERIOR: Vec3 = [0.0, -1.0, 0.0];
        match self {
            Self::Anterior => [[0.0, 1.0, 0.0], HEAD],
            Self::Posterior => [ANTERIOR, HEAD],
            Self::Left => [[-1.0, 0.0, 0.0], HEAD],
            Self::Right => [[1.0, 0.0, 0.0], HEAD],
            Self::Head => [[0.0, 0.0, -1.0], ANTERIOR],
            Self::Feet => [HEAD, ANTERIOR],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Projection {
    /// Parallel rays. Everything in the direction of the viewer is seen, however near.
    Orthographic,
    /// Rays from an eye this many mm before the focus. Only what is before the eye is seen,
    /// and the eye may be inside the volume.
    Perspective { distance: f64 },
    /// One eye of a stereo pair. The eye is beside that of a perspective by `shift` mm to the
    /// right of the picture, and both look through the same window at the focus: what lies
    /// there is at the same place for both eyes, and nothing is out of true in height.
    OffAxis { distance: f64, shift: f64 },
}

impl Projection {
    /// How far the eye is before the focus, and to the right of its middle. `None` for
    /// parallel rays.
    pub fn eye(self) -> Option<[f64; 2]> {
        match self {
            Self::Orthographic => None,
            Self::Perspective { distance } => Some([distance, 0.0]),
            Self::OffAxis { distance, shift } => Some([distance, shift]),
        }
    }
}

/// A viewer in patient space: LPS, mm. The picture is never mirrored: its right is
/// `direction` x `up`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Camera {
    /// The point in the middle of the picture.
    pub focus: Vec3,
    /// From the viewer to the focus. Need not have length 1.
    pub direction: Vec3,
    /// Roughly up in the picture. Must not be parallel to `direction`.
    pub up: Vec3,
    /// Width and height in mm of what the whole picture shows at the focus. Smaller is
    /// closer. It does not depend on the number of pixels, so that a draft shows the same as
    /// the full picture; for square pixels it needs the proportions of the picture.
    pub field: [f64; 2],
    pub projection: Projection,
}

/// A line in patient space. `direction` has length 1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ray {
    pub origin: Vec3,
    pub direction: Vec3,
}

/// Rays of all pixels. Those of pixel centres have whole numbers.
pub(crate) struct Rays {
    pub(crate) origin: [Vec3; 3],
    pub(crate) direction: [Vec3; 3],
}

impl Camera {
    /// Shows all of the volume, from any side: turning the camera keeps it in the picture.
    /// `size` is that of the picture in pixels.
    pub fn fit(
        shape: &VolumeShape,
        from: ViewFrom,
        projection: Projection,
        size: [u32; 2],
    ) -> Self {
        let [direction, up] = from.axes();
        let whole = CropBox::whole(shape);
        let radius = whole.longest() / 2.0;
        let radius = match projection {
            Projection::Perspective { distance } | Projection::OffAxis { distance, .. }
                if distance > radius =>
            {
                radius * distance / (distance * distance - radius * radius).sqrt()
            }
            _ => radius,
        };
        let [w, h] = size.map(|n| f64::from(n.max(1)));
        let pixel = 2.0 * radius / w.min(h);
        Self {
            focus: whole.center,
            direction,
            up,
            field: [w * pixel, h * pixel],
            projection,
        }
    }

    /// Unit vectors to the right and to the bottom of the picture, and away from the viewer.
    pub fn axes(&self) -> Result<[Vec3; 3], RenderError> {
        let axes = || {
            let forward = unit(self.direction)?;
            let right = unit(cross(forward, unit(self.up)?))?;
            Some([right, cross(forward, right), forward])
        };
        let positive = |n: f64| n.is_finite() && n > 0.0;
        let good = self.focus.iter().all(|v| v.is_finite())
            && self.field.iter().all(|&n| positive(n))
            && self
                .projection
                .eye()
                .is_none_or(|[distance, shift]| positive(distance) && shift.is_finite());
        axes().filter(|_| good).ok_or(RenderError::InvalidRaycast(
            "the camera needs a direction, another direction up, and positive sizes",
        ))
    }

    pub(crate) fn rays(&self, size: [u32; 2]) -> Result<Rays, RenderError> {
        if size.contains(&0) {
            return Err(RenderError::Empty([size[0], size[1], 1]));
        }
        let [right, down, forward] = self.axes()?;
        let pixel: [f64; 2] = std::array::from_fn(|i| self.field[i] / f64::from(size[i]));
        let half: [f64; 2] = std::array::from_fn(|i| -0.5 * f64::from(size[i] - 1) * pixel[i]);
        let corner = combine([0.0; 3], [(half[0], right), (half[1], down)]);
        let steps = [right.map(|v| v * pixel[0]), down.map(|v| v * pixel[1])];
        let still = [0.0; 3];
        Ok(match self.projection.eye() {
            None => Rays {
                origin: [combine(self.focus, [(1.0, corner)]), steps[0], steps[1]],
                direction: [forward, still, still],
            },
            Some([distance, shift]) => Rays {
                origin: [
                    combine(self.focus, [(-distance, forward), (shift, right)]),
                    still,
                    still,
                ],
                // Divided by the distance, for numbers near 1.
                direction: [
                    combine(
                        forward,
                        [(1.0 / distance, corner), (-shift / distance, right)],
                    ),
                    steps[0].map(|v| v / distance),
                    steps[1].map(|v| v / distance),
                ],
            },
        })
    }

    /// The line that a pixel shows, starting at the eye, or beside the focus for parallel
    /// rays. The centre of the first pixel is `[0.0, 0.0]`.
    pub fn ray(&self, size: [u32; 2], pixel: [f64; 2]) -> Result<Ray, RenderError> {
        let rays = self.rays(size)?;
        let at = |[v, col, row]: [Vec3; 3]| combine(v, [(pixel[0], col), (pixel[1], row)]);
        Ok(Ray {
            origin: at(rays.origin),
            direction: unit(at(rays.direction)).ok_or(RenderError::InvalidRaycast(
                "the pixel is not a finite number",
            ))?,
        })
    }

    /// Where a point of the patient is in the picture, for drawing over it. `None` when it is
    /// not before the eye.
    pub fn pixel_of(&self, size: [u32; 2], point: Vec3) -> Result<Option<[f64; 2]>, RenderError> {
        let [right, down, forward] = self.axes()?;
        let d = minus(point, self.focus);
        let (grow, shift) = match self.projection.eye() {
            None => (1.0, 0.0),
            Some([distance, shift]) => {
                let depth = distance + dot(d, forward);
                if depth <= distance * 1e-9 {
                    return Ok(None);
                }
                (distance / depth, shift)
            }
        };
        let place = |at: f64, i: usize| (at / self.field[i] + 0.5) * f64::from(size[i]) - 0.5;
        Ok(Some([
            place((dot(d, right) - shift) * grow + shift, 0),
            place(dot(d, down) * grow, 1),
        ]))
    }

    /// This camera for the eye at a distance in mm to the right of its middle, or to the left
    /// for a negative one. Parallel rays have no eye.
    pub fn for_eye(&self, shift: f64) -> Self {
        let projection = match self.projection.eye() {
            None => self.projection,
            Some([distance, _]) => Projection::OffAxis { distance, shift },
        };
        Self {
            projection,
            ..*self
        }
    }

    /// Turned around the focus by angles in radians, as if the front of the patient were
    /// dragged to the right and down.
    pub fn orbited(&self, right: f64, down: f64) -> Result<Self, RenderError> {
        let [x, y, z] = self.axes()?;
        let (s, c) = right.sin_cos();
        let forward = combine([0.0; 3], [(c, z), (s, x)]);
        let (s, c) = down.sin_cos();
        Ok(Self {
            direction: combine([0.0; 3], [(c, forward), (s, y)]),
            up: combine([0.0; 3], [(s, forward), (-c, y)]),
            ..*self
        })
    }
}

/// A box, in any position, outside of which nothing is shown. Its sides need not be at right
/// angles, so that it can follow the slices of a tilted gantry.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CropBox {
    pub center: Vec3,
    /// From the centre to the middle of three sides, in mm.
    pub half_axes: [Vec3; 3],
}

impl CropBox {
    /// The volume with the outer halves of its outermost voxels.
    pub fn whole(shape: &VolumeShape) -> Self {
        Self::voxels(shape, [0; 3], shape.dims.map(|n| n.saturating_sub(1)))
    }

    /// Column, row and slice from `first` to `last`, both included.
    pub fn voxels(shape: &VolumeShape, first: [u32; 3], last: [u32; 3]) -> Self {
        let g = &shape.first_slice;
        let middle: Vec3 =
            std::array::from_fn(|i| (f64::from(first[i]) + f64::from(last[i])) / 2.0);
        let half: Vec3 =
            std::array::from_fn(|i| (f64::from(last[i]) - f64::from(first[i]) + 1.0) / 2.0);
        let in_plane = g.pixel_to_patient(middle[0], middle[1]);
        Self {
            center: combine(in_plane, [(middle[2], shape.slice_step)]),
            half_axes: [
                g.row_dir.map(|v| v * g.col_spacing * half[0]),
                g.col_dir.map(|v| v * g.row_spacing * half[1]),
                shape.slice_step.map(|v| v * half[2]),
            ],
        }
    }

    /// Between opposite corners, in mm. No ray has a longer part inside.
    pub(crate) fn longest(&self) -> f64 {
        let [a, b, c] = self.half_axes;
        [(1.0, 1.0), (1.0, -1.0), (-1.0, 1.0), (-1.0, -1.0)]
            .map(|(m, n)| combine(a, [(m, b), (n, c)]))
            .map(|v| 2.0 * dot(v, v).sqrt())
            .into_iter()
            .fold(0.0, f64::max)
    }
}

/// Rows of the inverse of the matrix whose columns are `axes`.
pub(crate) fn inverse([x, y, z]: [Vec3; 3]) -> Result<[Vec3; 3], RenderError> {
    let det = dot(x, cross(y, z));
    let scale = [x, y, z]
        .iter()
        .map(|v| dot(*v, *v).sqrt())
        .product::<f64>();
    if !det.is_finite() || det.abs() <= scale * 1e-9 {
        return Err(RenderError::DegenerateGeometry);
    }
    Ok([cross(y, z), cross(z, x), cross(x, y)].map(|row| row.map(|v| v / det)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: &[f64], b: &[f64]) -> bool {
        a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-9)
    }

    fn camera(from: ViewFrom, projection: Projection) -> Camera {
        let [direction, up] = from.axes();
        Camera {
            focus: [10.0, 20.0, 30.0],
            direction,
            up,
            field: [40.0, 20.0],
            projection,
        }
    }

    /// Written out from the meaning of LPS, not calculated.
    #[test]
    fn standard_views_have_the_right_sides() {
        const L: Vec3 = [1.0, 0.0, 0.0];
        const R: Vec3 = [-1.0, 0.0, 0.0];
        const P: Vec3 = [0.0, 1.0, 0.0];
        const A: Vec3 = [0.0, -1.0, 0.0];
        const F: Vec3 = [0.0, 0.0, -1.0];
        for (from, right, down) in [
            (ViewFrom::Anterior, L, F),
            (ViewFrom::Posterior, R, F),
            (ViewFrom::Left, P, F),
            (ViewFrom::Right, A, F),
            (ViewFrom::Head, R, P),
            (ViewFrom::Feet, L, P),
        ] {
            let axes = camera(from, Projection::Orthographic).axes().unwrap();
            assert!(
                close(&axes[0], &right) && close(&axes[1], &down),
                "{from:?}"
            );
        }
    }

    #[test]
    fn pixels_and_points_agree_both_ways() {
        let size = [80, 40];
        for projection in [
            Projection::Orthographic,
            Projection::Perspective { distance: 100.0 },
            Projection::OffAxis {
                distance: 100.0,
                shift: -3.0,
            },
        ] {
            let camera = camera(ViewFrom::Left, projection)
                .orbited(0.4, -0.7)
                .unwrap();
            for pixel in [[0.0, 0.0], [79.0, 39.0], [39.5, 19.5], [12.3, 30.1]] {
                let ray = camera.ray(size, pixel).unwrap();
                let point = combine(ray.origin, [(93.0, ray.direction)]);
                let back = camera.pixel_of(size, point).unwrap().unwrap();
                assert!(close(&back, &pixel), "{projection:?} {pixel:?} {back:?}");
            }
            let middle = camera.pixel_of(size, camera.focus).unwrap().unwrap();
            assert!(close(&middle, &[39.5, 19.5]));
        }
        let camera = camera(
            ViewFrom::Anterior,
            Projection::Perspective { distance: 5.0 },
        );
        assert_eq!(camera.pixel_of(size, [10.0, 14.0, 30.0]), Ok(None));
    }

    /// Against matrices written by hand, as every textbook of computer graphics has them: the
    /// patient from the front goes into the space of the eye, that through a frustum into a cube
    /// from -1 to 1, and that onto 200 x 100 pixels.
    #[test]
    fn perspective_is_that_of_the_textbooks() {
        type Matrix = [[f64; 4]; 4];
        let apply = |m: &Matrix, v: [f64; 4]| -> [f64; 4] {
            std::array::from_fn(|i| (0..4).map(|k| m[i][k] * v[k]).sum())
        };
        let size = [200, 100];
        // The focus is (10, 20, 30), the eye 50 mm before it, so at y = -30. The window at the
        // focus is 40 x 20 mm. A near plane 1 mm from the eye has a fiftieth of that.
        for shift in [0.0, 5.0, -5.0] {
            let view: Matrix = [
                [1.0, 0.0, 0.0, -(10.0 + shift)],
                [0.0, 0.0, 1.0, -30.0],
                [0.0, -1.0, 0.0, -30.0],
                [0.0, 0.0, 0.0, 1.0],
            ];
            let (left, right) = ((-20.0 - shift) / 50.0, (20.0 - shift) / 50.0);
            let (low, high) = (-10.0 / 50.0, 10.0 / 50.0);
            let (near, far) = (1.0, 1000.0);
            let frustum: Matrix = [
                [
                    2.0 * near / (right - left),
                    0.0,
                    (right + left) / (right - left),
                    0.0,
                ],
                [
                    0.0,
                    2.0 * near / (high - low),
                    (high + low) / (high - low),
                    0.0,
                ],
                [
                    0.0,
                    0.0,
                    -(far + near) / (far - near),
                    -2.0 * far * near / (far - near),
                ],
                [0.0, 0.0, -1.0, 0.0],
            ];
            let camera = camera(
                ViewFrom::Anterior,
                Projection::Perspective { distance: 50.0 },
            );
            let camera = camera.for_eye(shift);
            for p in [
                [10.0, 20.0, 30.0],
                [25.0, 20.0, 36.0],
                [3.0, 70.0, 22.0],
                [12.0, -20.0, 29.0],
                [-40.0, 400.0, 80.0],
            ] {
                let [x, y, _, w] = apply(&frustum, apply(&view, [p[0], p[1], p[2], 1.0]));
                // Pixel centres are whole numbers, and rows go down.
                let expected = [(x / w + 1.0) * 100.0 - 0.5, (1.0 - y / w) * 50.0 - 0.5];
                let found = camera.pixel_of(size, p).unwrap().unwrap();
                assert!(
                    close(&found, &expected),
                    "{shift} {p:?} {found:?} {expected:?}"
                );
            }
        }
    }

    /// The left and the right eye see a point apart by the distance of the eyes times what lies
    /// between it and the window, by its distance from the eyes: two similar triangles.
    #[test]
    fn eyes_have_the_calculated_disparity() {
        let (size, eyes) = ([400, 200], 6.0);
        let both = Projection::Perspective { distance: 100.0 };
        let camera = camera(ViewFrom::Anterior, both);
        let [left, right] = [-eyes / 2.0, eyes / 2.0].map(|s| camera.for_eye(s));
        // Behind the window, on it, and before it. 40 mm are 400 pixels.
        for (depth, pixels) in [(200.0, 30.0), (100.0, 0.0), (50.0, -60.0), (400.0, 45.0)] {
            let p = [15.0, 20.0 - 100.0 + depth, 33.0];
            let [l, r] = [left, right].map(|c| c.pixel_of(size, p).unwrap().unwrap());
            assert!((r[0] - l[0] - pixels).abs() < 1e-9, "{depth} {l:?} {r:?}");
            assert!((r[1] - l[1]).abs() < 1e-9);
        }
        let parallel = Camera {
            projection: Projection::Orthographic,
            ..camera
        };
        assert_eq!(parallel.for_eye(3.0), parallel);
    }

    #[test]
    fn dragging_moves_the_front_with_the_pointer() {
        let size = [100, 100];
        let before = camera(ViewFrom::Anterior, Projection::Orthographic);
        let front = [10.0, 15.0, 30.0];
        let at = |c: Camera| c.pixel_of(size, front).unwrap().unwrap();
        let [x, y] = at(before.orbited(0.2, 0.0).unwrap());
        assert!(x > 50.0 && (y - 49.5).abs() < 1e-9);
        let [x, y] = at(before.orbited(0.0, 0.2).unwrap());
        assert!(y > 50.0 && (x - 49.5).abs() < 1e-9);
    }

    #[test]
    fn unusable_cameras_are_refused() {
        let good = camera(ViewFrom::Anterior, Projection::Orthographic);
        for bad in [
            Camera {
                up: [0.0, -2.0, 0.0],
                ..good
            },
            Camera {
                direction: [0.0; 3],
                ..good
            },
            Camera {
                field: [0.0, 1.0],
                ..good
            },
            Camera {
                focus: [f64::NAN; 3],
                ..good
            },
            Camera {
                projection: Projection::Perspective { distance: 0.0 },
                ..good
            },
            Camera {
                projection: Projection::OffAxis {
                    distance: 5.0,
                    shift: f64::NAN,
                },
                ..good
            },
        ] {
            assert!(matches!(bad.axes(), Err(RenderError::InvalidRaycast(_))));
        }
    }
}
