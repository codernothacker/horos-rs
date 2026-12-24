use crate::bits::for_each_bit;
use crate::crop::Seen;
use crate::work::{Callback, Stage, each_part};
use crate::{Change, Crop, EditError, VolumeEdit};
use viewer_types::{Vec3, dot};

/// A picture of the volume, as plain numbers.
///
/// Positions in the picture are `(column, row)` with whole numbers at the centres of its
/// pixels. The fields are those of the `Camera` of `viewer-render`, with `axes` from
/// `Camera::axes`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    /// The point in the middle of the picture, LPS in mm.
    pub focus: Vec3,
    /// Unit vectors to the right and to the bottom of the picture, and away from the viewer.
    pub axes: [Vec3; 3],
    /// Width and height in mm of what the picture shows at the focus.
    pub field: [f64; 2],
    /// Width and height of the picture in pixels.
    pub size: [u32; 2],
    /// How many mm the eye is before the focus. `None` for parallel rays.
    pub eye: Option<f64>,
}

impl View {
    /// How many mm a point is behind the focus, along the direction of view; negative before
    /// it. For [`Scissor::deepest`].
    pub fn depth_of(&self, point: Vec3) -> f64 {
        dot(
            std::array::from_fn(|i| point[i] - self.focus[i]),
            self.axes[2],
        )
    }

    fn is_valid(&self) -> bool {
        let numbers = self.focus.iter().chain(self.axes.iter().flatten());
        let square = (0..3).all(|i| {
            (0..=i).all(|j| {
                let expected = f64::from(u8::from(i == j));
                (dot(self.axes[i], self.axes[j]) - expected).abs() < 1e-6
            })
        });
        let positive = |v: f64| v.is_finite() && v > 0.0;
        numbers.copied().all(f64::is_finite)
            && square
            && self.field.iter().all(|&v| positive(v))
            && !self.size.contains(&0)
            && self.eye.is_none_or(positive)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cut {
    RemoveInside,
    /// Also removes what the picture does not show because it is beside it.
    RemoveOutside,
    /// Shows everything under the outline again.
    RestoreInside,
}

/// What [`VolumeEdit::cut`] does. Points behind the eye never change.
#[derive(Clone, Copy, Debug)]
pub struct Scissor<'a> {
    pub view: View,
    /// Corners in the picture, 3 to [`MAX_POINTS`]. The last one is joined to the first.
    /// The outline may cross itself, and leave the picture.
    pub outline: &'a [[f64; 2]],
    pub cut: Cut,
    /// Voxels whose centre is further behind the focus than this many mm do not change, see
    /// [`View::depth_of`]. `None` cuts through the whole depth.
    pub deepest: Option<f64>,
    /// Give the crop box of the picture whenever it has one: a user must not cut what cannot be
    /// seen.
    pub crop: Option<Crop>,
}

pub const MAX_POINTS: usize = 1 << 16;
/// Pixels from the first one. Far beyond any screen.
const MAX_PLACE: f64 = 1e9;

struct Edge {
    top: [f64; 2],
    bottom: f64,
    /// dx/dy.
    slope: f64,
}

/// An outline, prepared for many questions. The answers are exactly those of all edges.
struct Outline {
    edges: Vec<Edge>,
    /// Lowest and highest x and y.
    around: [[f64; 2]; 2],
    /// Bands of equal height, and the edges that touch each one.
    bands: Vec<Vec<u32>>,
    per_pixel: f64,
}

impl Outline {
    fn new(points: &[[f64; 2]]) -> Result<Self, EditError> {
        if !(3..=MAX_POINTS).contains(&points.len()) {
            return Err(EditError::InvalidOutline);
        }
        // Also refuses NaN.
        if !points.iter().flatten().all(|v| v.abs() <= MAX_PLACE) {
            return Err(EditError::InvalidOutline);
        }
        // The ends in order, as in `viewer-roi`: an edge that two outlines share is then at
        // the same place for both.
        let next = points.iter().cycle().skip(1);
        let edges: Vec<Edge> = points
            .iter()
            .zip(next)
            .filter(|(a, b)| a[1] != b[1])
            .map(|(&a, &b)| {
                let (top, end) = if a[1] < b[1] { (a, b) } else { (b, a) };
                Edge {
                    top,
                    bottom: end[1],
                    slope: (end[0] - top[0]) / (end[1] - top[1]),
                }
            })
            .collect();
        let around = [0, 1].map(|i| {
            let values = points.iter().map(|p| p[i]);
            values.fold([f64::INFINITY, f64::NEG_INFINITY], |[a, b], v| {
                [a.min(v), b.max(v)]
            })
        });
        // At most 4 million entries, whatever the shape.
        let count = ((1 << 22) / points.len()).min(1024);
        let height = around[1][1] - around[1][0];
        let mut outline = Self {
            edges,
            around,
            bands: vec![Vec::new(); count],
            per_pixel: if height > 0.0 {
                count as f64 / height
            } else {
                0.0
            },
        };
        for (i, edge) in outline.edges.iter().enumerate() {
            let touched = outline.band(edge.top[1])..=outline.band(edge.bottom);
            outline.bands[touched]
                .iter_mut()
                .for_each(|band| band.push(i as u32));
        }
        Ok(outline)
    }

    fn band(&self, y: f64) -> usize {
        (((y - self.around[1][0]) * self.per_pixel) as usize).min(self.bands.len() - 1)
    }

    /// Also `false` for NaN.
    fn contains(&self, [x, y]: [f64; 2]) -> bool {
        let [[left, right], [top, bottom]] = self.around;
        if !(x >= left && x <= right && y >= top && y < bottom) {
            return false;
        }
        let mut inside = false;
        for &i in &self.bands[self.band(y)] {
            let edge = &self.edges[i as usize];
            let crosses = edge.top[1] <= y && y < edge.bottom;
            inside ^= crosses && edge.top[0] + (y - edge.top[1]) * edge.slope <= x;
        }
        inside
    }

    /// Whether a line between two points surely misses it.
    fn misses(&self, a: [f64; 2], b: [f64; 2]) -> bool {
        (0..2).any(|i| {
            let room = 1e-6 * (1.0 + a[i].abs().max(b[i].abs()));
            let [low, high] = self.around[i];
            a[i].max(b[i]) + room < low || a[i].min(b[i]) - room > high
        })
    }
}

/// Column, row, distance from the eye as a part of its distance from the focus, and depth of a
/// voxel, all but the last times that part.
#[derive(Clone, Copy)]
struct Place([f64; 4]);

impl Place {
    fn plus(self, n: u32, step: Self) -> Self {
        Self(std::array::from_fn(|i| {
            self.0[i] + f64::from(n) * step.0[i]
        }))
    }
}

/// From voxels to the picture.
struct Projection {
    first: Place,
    steps: [Place; 3],
    middle: [f64; 2],
    deepest: f64,
}

impl Projection {
    fn new(edit: &VolumeEdit, scissor: &Scissor<'_>) -> Self {
        let view = &scissor.view;
        let scale: [f64; 2] = std::array::from_fn(|i| f64::from(view.size[i]) / view.field[i]);
        // Of a distance from the focus.
        let turned = |d: Vec3| {
            let [x, y, depth] = view.axes.map(|axis| dot(d, axis));
            let part = view.eye.map_or(0.0, |eye| depth / eye);
            Place([x * scale[0], y * scale[1], part, depth])
        };
        let origin = edit.first_slice.origin;
        let mut first = turned(std::array::from_fn(|i| origin[i] - view.focus[i]));
        first.0[2] += 1.0;
        Self {
            first,
            steps: edit.voxel_axes().map(turned),
            middle: view.size.map(|n| f64::from(n) / 2.0 - 0.5),
            deepest: scissor.deepest.unwrap_or(f64::INFINITY),
        }
    }

    /// `None` for what is behind the eye or too deep.
    fn pixel(&self, Place([x, y, part, depth]): Place) -> Option<[f64; 2]> {
        (part > 1e-9 && depth <= self.deepest)
            .then(|| [x / part + self.middle[0], y / part + self.middle[1]])
    }
}

impl VolumeEdit {
    /// Finds what a scissor would change.
    pub fn cut(&self, scissor: &Scissor<'_>, progress: Callback<'_>) -> Result<Change, EditError> {
        if !scissor.view.is_valid() || scissor.deepest.is_some_and(f64::is_nan) {
            return Err(EditError::InvalidView);
        }
        let outline = Outline::new(scissor.outline)?;
        let projection = Projection::new(self, scissor);
        let seen = scissor.crop.map(|c| Seen::new(self, &c)).transpose()?;
        let inside = scissor.cut != Cut::RemoveOutside;
        let hides = scissor.cut != Cut::RestoreInside;
        let grid = self.grid;
        let [last_x, ..] = grid.dims.map(|n| n - 1);

        let mut changed = self.empty_bits()?;
        let (stage, voxels) = (Stage::Marking, self.voxels());
        each_part(
            &mut changed,
            grid.slice_words,
            voxels,
            stage,
            progress,
            |z, out| {
                let slice = projection.first.plus(z as u32, projection.steps[2]);
                for (y, out) in out.chunks_exact_mut(grid.row_words).enumerate() {
                    let start = slice.plus(y as u32, projection.steps[1]);
                    self.candidates(y as u32, z as u32, hides, out);
                    if let Some(seen) = &seen {
                        seen.limit(grid.dims[0], y as u32, z as u32, out);
                    }
                    if out.iter().all(|w| *w == 0) {
                        continue;
                    }
                    // A row is a straight line in the picture, and most of them miss the outline.
                    let ends =
                        [0, last_x].map(|x| projection.pixel(start.plus(x, projection.steps[0])));
                    if let [Some(a), Some(b)] = ends
                        && outline.misses(a, b)
                    {
                        if inside {
                            out.fill(0);
                        }
                        continue;
                    }
                    for (i, word) in out.iter_mut().enumerate() {
                        let mut changes = 0;
                        for_each_bit(&[*word], |bit| {
                            let x = (i * 64 + bit) as u32;
                            let pixel = projection.pixel(start.plus(x, projection.steps[0]));
                            let hit = pixel.is_some_and(|p| outline.contains(p) == inside);
                            changes |= u64::from(hit) << bit;
                        });
                        *word = changes;
                    }
                }
            },
        )?;
        self.change(&changed, hides)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use viewer_roi::{Mask, Point, Shape};

    /// Whole numbers and halves, so that many centres lie exactly on edges and corners.
    #[test]
    fn the_same_rule_as_for_rois() {
        let mut seed = 7u64;
        let mut random = |n: u64| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            (seed >> 33) % n
        };
        let mut inside = 0;
        for _ in 0..300 {
            let points: Vec<[f64; 2]> = (0..3 + random(9))
                .map(|_| [random(60), random(60)].map(|v| v as f64 / 2.0 - 3.0))
                .collect();
            let shape =
                Shape::ClosedPolygon(points.iter().map(|p| Point::new(p[0], p[1])).collect());
            let mask = Mask::from_shape(&shape, 30, 30).unwrap();
            let outline = Outline::new(&points).unwrap();
            for y in 0..30 {
                for x in 0..30 {
                    let expected = mask.contains(x, y);
                    assert_eq!(
                        outline.contains([x as f64, y as f64]),
                        expected,
                        "{x} {y} {points:?}"
                    );
                    inside += u32::from(expected);
                }
            }
        }
        assert!(inside > 30_000, "{inside}");
    }

    #[test]
    fn outlines_that_make_no_sense() {
        let good = [0.0, 0.0];
        for points in [
            vec![],
            vec![good; 2],
            vec![good, good, [f64::NAN, 0.0]],
            vec![good, good, [0.0, f64::INFINITY]],
            vec![good, good, [2e9, 0.0]],
            vec![good; MAX_POINTS + 1],
        ] {
            assert!(Outline::new(&points).is_err(), "{}", points.len());
        }
        // No area, but no error either.
        let flat = Outline::new(&[[0.0, 5.0], [9.0, 5.0], [4.0, 5.0]]).unwrap();
        assert!(!flat.contains([4.0, 5.0]));
        // The largest one stays small in memory.
        let zigzag: Vec<_> = (0..MAX_POINTS)
            .map(|i| [i as f64, if i % 2 == 0 { 0.0 } else { 1e6 }])
            .collect();
        let entries: usize = Outline::new(&zigzag)
            .unwrap()
            .bands
            .iter()
            .map(Vec::len)
            .sum();
        assert!(entries <= 1 << 22);
    }
}
