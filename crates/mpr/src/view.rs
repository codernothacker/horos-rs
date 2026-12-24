//! What to draw in one view.

use viewer_engine::{EdgeLabels, Line, ViewTransform, edge_labels};
use viewer_types::slab::{Projection, Samples};
use viewer_types::{PlaneGeometry, Vec3, cross, dot};

use crate::grid::Grid;
use crate::math::{length, scale, sub, unit};
use crate::planes::View;

/// Planes closer to parallel than this have no common line, as in the 2D viewer. Radians.
const PARALLEL: f64 = 0.01;
/// The reduced level takes at most one sample in this many.
const REDUCTION: f64 = 10.0;
/// Below this a slab loses pixels rather than samples.
const FEWEST_SAMPLES: u32 = 8;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SlabMode {
    #[default]
    Mean,
    /// Maximum intensity projection.
    Max,
    /// Minimum intensity projection.
    Min,
}

impl From<SlabMode> for Projection {
    fn from(mode: SlabMode) -> Self {
        match mode {
            SlabMode::Mean => Self::Mean,
            SlabMode::Max => Self::Max,
            SlabMode::Min => Self::Min,
        }
    }
}

/// The same fields and meaning as `viewer_render::Slab`: planes centred on the view plane,
/// the outermost two `thickness` mm apart.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Slab {
    pub mode: SlabMode,
    pub thickness: f64,
    pub samples: Samples,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Quality {
    /// All samples through the slab.
    #[default]
    Full,
    /// For dragging: at least ten times fewer samples in all, from fewer pixels and a thinner
    /// sampling of the slab. A thin plane loses pixels only and is cheap at full quality.
    Reduced,
}

/// The plane to reslice. It covers the same area as the view, with fewer pixels at reduced
/// quality; these may then differ a little in width and height.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DrawPlane {
    pub geometry: PlaneGeometry,
    pub size: [u32; 2],
    pub slab: Slab,
}

impl DrawPlane {
    /// Volume samples to compute it.
    pub fn samples(&self) -> u64 {
        u64::from(self.size[0]) * u64::from(self.size[1]) * u64::from(self.slab.samples.count())
    }
}

/// Another plane as a line in a view, clipped to the view, in pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlaneLine {
    pub view: View,
    /// `None` when the planes are nearly parallel, or the line is out of sight.
    pub center: Option<Line>,
    /// The faces of its slab. `None` for a thin one, too.
    pub slab_edges: [Option<Line>; 2],
}

#[derive(Clone, Debug, PartialEq)]
pub struct ViewOutput {
    pub view: View,
    /// One pixel of it is one pixel of the view, with equal spacing in both directions.
    pub plane: PlaneGeometry,
    pub size: [u32; 2],
    pub draw: DrawPlane,
    /// The crosshair, which may be out of sight.
    pub crosshair: [f64; 2],
    pub lines: [PlaneLine; 2],
    /// Patient directions at the edges.
    pub labels: EdgeLabels,
}

/// The samples through a slab: see [`Samples::of`]. The same for every picture of it, except
/// while it is dragged.
pub fn slab_samples(grid: &Grid, normal: Vec3, thickness: f64) -> Samples {
    Samples::of(grid.dims(), grid.voxels_along(normal), thickness)
}

pub(crate) fn draw_plane(
    plane: &PlaneGeometry,
    size: [u32; 2],
    slab: Slab,
    quality: Quality,
) -> DrawPlane {
    let full = DrawPlane {
        geometry: *plane,
        size,
        slab,
    };
    if quality == Quality::Full {
        return full;
    }
    let budget = full.samples() as f64 / REDUCTION;
    let mut divisor = 2;
    let (size, samples) = loop {
        let size = size.map(|n| n.div_ceil(divisor));
        let pixels = u64::from(size[0]) * u64::from(size[1]);
        let samples = (budget / pixels as f64)
            .floor()
            .min(f64::from(slab.samples.count())) as u32;
        if samples >= slab.samples.count().min(FEWEST_SAMPLES) || size == [1, 1] {
            break (size, samples.max(1));
        }
        divisor += 1;
    };
    // The same outer edges with other pixels.
    let ratio: [f64; 2] = std::array::from_fn(|i| f64::from(full.size[i]) / f64::from(size[i]));
    let geometry = PlaneGeometry {
        origin: plane.pixel_to_patient(ratio[0] / 2.0 - 0.5, ratio[1] / 2.0 - 0.5),
        col_spacing: plane.col_spacing * ratio[0],
        row_spacing: plane.row_spacing * ratio[1],
        ..*plane
    };
    DrawPlane {
        geometry,
        size,
        slab: Slab {
            samples: match samples {
                n if n >= slab.samples.count() => slab.samples,
                n => Samples::Even(n),
            },
            ..slab
        },
    }
}

/// Where a plane, given by a point and its unit normal, cuts the view.
fn cut(plane: &PlaneGeometry, size: [u32; 2], point: Vec3, normal: Vec3) -> Option<Line> {
    let n = plane.normal();
    if length(cross(n, normal)) < PARALLEL {
        return None;
    }
    // In pixels the line is a * column + b * row = c.
    let a = dot(plane.row_dir, normal) * plane.col_spacing;
    let b = dot(plane.col_dir, normal) * plane.row_spacing;
    let c = dot(sub(point, plane.origin), normal);
    let square = a * a + b * b;
    let start = [a * c / square, b * c / square];
    let direction = [-b / square.sqrt(), a / square.sqrt()];
    let (mut low, mut high) = (f64::NEG_INFINITY, f64::INFINITY);
    for i in 0..2 {
        let (min, max) = (-0.5, f64::from(size[i]) - 0.5);
        if direction[i].abs() < 1e-12 {
            if start[i] < min || start[i] > max {
                return None;
            }
            continue;
        }
        let (p, q) = (
            (min - start[i]) / direction[i],
            (max - start[i]) / direction[i],
        );
        low = low.max(p.min(q));
        high = high.min(p.max(q));
    }
    // Also false for values that are not finite.
    if !(high - low > 1e-9 && (high - low).is_finite()) {
        return None;
    }
    let at = |t: f64| std::array::from_fn(|i| start[i] + t * direction[i]);
    Some(Line {
        from: at(low),
        to: at(high),
    })
}

/// `thickness` is that of the slab of the other plane.
pub(crate) fn plane_line(
    on: &PlaneGeometry,
    size: [u32; 2],
    view: View,
    center: Vec3,
    normal: Vec3,
    thickness: f64,
) -> PlaneLine {
    let normal = unit(normal);
    let face = |side: f64| {
        let shift = scale(normal, side * thickness / 2.0);
        let point = std::array::from_fn(|i| center[i] + shift[i]);
        (thickness > 0.0)
            .then(|| cut(on, size, point, normal))
            .flatten()
    };
    PlaneLine {
        view,
        center: cut(on, size, center, normal),
        slab_edges: [face(-1.0), face(1.0)],
    }
}

pub(crate) fn labels(plane: &PlaneGeometry) -> EdgeLabels {
    let view = ViewTransform {
        center: [0.0; 2],
        zoom: 1.0,
        rotation: 0.0,
        flip_h: false,
        flip_v: false,
        pixel_aspect: 1.0,
    };
    edge_labels(plane, &view)
}
