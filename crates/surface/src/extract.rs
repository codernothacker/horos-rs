use std::ops::Range;

use viewer_types::{Volume, cross, dot};

use crate::table::{CASES, EDGE_CORNER};
use crate::{Control, DEFAULT_MAX_MEMORY, Error, Mesh, filled, reserved};

/// Which voxels are inside the surface. A voxel equal to the value is inside.
/// NaN never is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Above,
    Below,
}

#[derive(Clone, Debug)]
pub struct Options<'a> {
    pub value: f32,
    pub side: Side,
    /// Voxels to use on each axis; all when `None`.
    pub region: Option<[Range<u32>; 3]>,
    /// One byte per voxel in the order of the volume, zero = not used.
    pub mask: Option<&'a [u8]>,
    /// Closes objects where they reach the end of the volume, the region or the
    /// mask, half a voxel beyond the last voxel centre, which is where that voxel
    /// ends. Without it the surface has holes there.
    pub close_edges: bool,
    /// Bytes for the mesh and the working memory together, without the volume.
    pub max_memory: u64,
}

impl Options<'_> {
    pub fn new(value: f32, side: Side) -> Self {
        Self {
            value,
            side,
            region: None,
            mask: None,
            close_edges: true,
            max_memory: DEFAULT_MAX_MEMORY,
        }
    }
}

const INSIDE: u8 = 1;
const UNUSED: u8 = 2;
/// Closest that a vertex comes to a voxel centre, as a part of the voxel
/// distance. Keeps the vertices of an STL file apart, which has no indices.
const MARGIN: f64 = 0.01;

/// The used voxels with a border of one unused voxel on every side. Grid
/// positions count from that border.
struct Grid<'a> {
    voxels: &'a [f32],
    dims: [usize; 3],
    first: [usize; 3],
    /// Used voxels plus two.
    size: [usize; 3],
    options: &'a Options<'a>,
}

impl Grid<'_> {
    /// Only for positions inside the border.
    fn index(&self, p: [usize; 3]) -> usize {
        let v: [usize; 3] = std::array::from_fn(|i| self.first[i] + p[i] - 1);
        v[0] + self.dims[0] * (v[1] + self.dims[1] * v[2])
    }

    fn flags(&self, z: usize, out: &mut [u8]) {
        out.fill(UNUSED);
        if z == 0 || z + 1 == self.size[2] {
            return;
        }
        let (width, value) = (self.size[0], self.options.value);
        for y in 1..self.size[1] - 1 {
            let start = self.index([1, y, z]);
            let used = start..start + width - 2;
            let row = &mut out[y * width + 1..(y + 1) * width - 1];
            let voxels = &self.voxels[used.clone()];
            match self.options.side {
                Side::Above => {
                    for (f, v) in row.iter_mut().zip(voxels) {
                        *f = u8::from(*v >= value);
                    }
                }
                Side::Below => {
                    for (f, v) in row.iter_mut().zip(voxels) {
                        *f = u8::from(*v <= value);
                    }
                }
            }
            if let Some(mask) = self.options.mask {
                for (f, m) in row.iter_mut().zip(&mask[used]) {
                    if *m == 0 {
                        *f = UNUSED;
                    }
                }
            }
        }
    }

    /// Calls `f(x, y, case, open)` for every cube that the surface crosses.
    /// `open`: the cube gets no triangles because it has an unused corner.
    fn slab(&self, low: &[u8], high: &[u8], mut f: impl FnMut(usize, usize, usize, bool)) {
        let width = self.size[0];
        for y in 0..self.size[1] - 1 {
            let rows = [
                &low[y * width..(y + 1) * width],
                &low[(y + 1) * width..(y + 2) * width],
                &high[y * width..(y + 1) * width],
                &high[(y + 1) * width..(y + 2) * width],
            ];
            let column = |x: usize| {
                usize::from(rows[0][x] & INSIDE)
                    | usize::from(rows[1][x] & INSIDE) << 2
                    | usize::from(rows[2][x] & INSIDE) << 4
                    | usize::from(rows[3][x] & INSIDE) << 6
            };
            let mut left = column(0);
            for x in 0..width - 1 {
                let right = column(x + 1);
                let case = left | right << 1;
                left = right;
                if case != 0 && case != 255 {
                    let open = !self.options.close_edges
                        && rows.iter().any(|r| (r[x] | r[x + 1]) & UNUSED != 0);
                    f(x, y, case, open);
                }
            }
        }
    }
}

/// The surface of `volume` at a value. An empty mesh when nothing crosses it.
///
/// Memory: 12 bytes per vertex and per triangle, about 18 bytes per triangle in
/// all, and 22 bytes per voxel of one slice. The mesh is counted before it
/// is allocated, so a volume that would exceed `max_memory` fails early.
pub fn extract(
    volume: &Volume,
    options: &Options<'_>,
    control: &Control<'_>,
) -> Result<Mesh, Error> {
    let dims = volume.dims.map(|d| d as usize);
    let total = dims[0]
        .checked_mul(dims[1])
        .and_then(|n| n.checked_mul(dims[2]))
        .filter(|&n| n > 0 && n == volume.voxels.len())
        .ok_or(Error::InvalidVolume)?;
    if !options.value.is_finite() {
        return Err(Error::InvalidArgument("the value is not finite"));
    }
    if options.mask.is_some_and(|m| m.len() != total) {
        return Err(Error::InvalidArgument("the mask has another size"));
    }
    let region = options
        .region
        .clone()
        .unwrap_or_else(|| volume.dims.map(|d| 0..d));
    if (0..3).any(|i| region[i].is_empty() || region[i].end > volume.dims[i]) {
        return Err(Error::InvalidArgument(
            "the region is empty or outside the volume",
        ));
    }
    let first = [0, 1, 2].map(|i| region[i].start as usize);
    let place = Placement::new(volume, &region)?;
    let grid = Grid {
        voxels: &volume.voxels,
        dims,
        first,
        size: [0, 1, 2].map(|i| region[i].len() + 2),
        options,
    };

    let [width, height, depth] = grid.size;
    let area = width.checked_mul(height).ok_or(Error::OutOfMemory)?;
    let work = 22 * area as u64;
    let check = |triangles: u64, vertices: u64| {
        let needed = work + 12 * (triangles + vertices);
        let too_many = triangles > u64::from(u32::MAX / 3) || vertices > u64::from(u32::MAX >> 1);
        if needed > options.max_memory || too_many {
            return Err(Error::MemoryLimit {
                needed,
                limit: options.max_memory,
                triangles,
            });
        }
        Ok(())
    };
    check(0, 0)?;
    let mut low: Vec<u8> = filled(area, UNUSED)?;
    let mut high: Vec<u8> = filled(area, UNUSED)?;

    let cases = &*CASES;
    let (mut triangles, mut vertices) = (0u64, 0u64);
    let slabs = (depth - 1) as f64;
    for z in 0..depth - 1 {
        control.step(0.4 * z as f64 / slabs)?;
        grid.flags(z + 1, &mut high);
        grid.slab(&low, &high, |_, _, case, open| {
            let case = &cases[case];
            vertices += u64::from(case.owned);
            if !open {
                triangles += case.triangles.len() as u64;
            }
        });
        check(triangles, vertices)?;
        std::mem::swap(&mut low, &mut high);
    }

    let mut mesh = Mesh {
        vertices: reserved(vertices as usize)?,
        triangles: reserved(triangles as usize)?,
    };
    // Vertex on the edge that starts at a grid position, for x and y edges in the
    // lower and upper layer and the z edges between them.
    const NONE: u32 = u32::MAX;
    let mut cache: [Vec<u32>; 5] = [
        filled(area, NONE)?,
        filled(area, NONE)?,
        filled(area, NONE)?,
        filled(area, NONE)?,
        filled(area, NONE)?,
    ];
    low.fill(UNUSED);
    let value = f64::from(options.value);
    for z in 0..depth - 1 {
        control.step(0.4 + 0.6 * z as f64 / slabs)?;
        grid.flags(z + 1, &mut high);
        grid.slab(&low, &high, |x, y, case, open| {
            if open {
                return;
            }
            let mut on_edge = |edge: u8, mesh: &mut Mesh| {
                let (axis, corner) = (edge as usize / 4, EDGE_CORNER[edge as usize]);
                let p = [x + (corner & 1), y + (corner >> 1 & 1), z + (corner >> 2)];
                let list = if axis == 2 {
                    4
                } else {
                    axis + 2 * (corner >> 2)
                };
                let slot = &mut cache[list][p[0] + width * p[1]];
                if *slot != NONE {
                    return *slot;
                }
                let mut q = p;
                q[axis] += 1;
                let unused = |p: [usize; 3]| {
                    let layer = if p[2] == z { &low } else { &high };
                    layer[p[0] + width * p[1]] & UNUSED != 0
                };
                let t = if unused(p) || unused(q) {
                    0.5
                } else {
                    let a = f64::from(grid.voxels[grid.index(p)]);
                    let b = f64::from(grid.voxels[grid.index(q)]);
                    let t = (value - a) / (b - a);
                    // An infinite voxel gives 0, 1 or NaN.
                    if a.is_finite() && b.is_finite() {
                        t.clamp(MARGIN, 1.0 - MARGIN)
                    } else {
                        0.5
                    }
                };
                let mut position = p.map(|c| c as f64);
                position[axis] += t;
                *slot = mesh.vertices.len() as u32;
                mesh.vertices.push(place.patient(position));
                *slot
            };
            for t in &cases[case].triangles {
                let [a, b, c] = t.map(|e| on_edge(e, &mut mesh));
                mesh.triangles
                    .push(if place.mirrored { [a, c, b] } else { [a, b, c] });
            }
        });
        std::mem::swap(&mut low, &mut high);
        cache.swap(0, 2);
        cache.swap(1, 3);
        for list in &mut cache[2..] {
            list.fill(NONE);
        }
    }
    control.step(1.0)?;
    Ok(mesh)
}

/// Grid positions to patient space.
struct Placement {
    origin: [f64; 3],
    axes: [[f64; 3]; 3],
    /// The volume's axes are left-handed.
    mirrored: bool,
}

impl Placement {
    fn new(volume: &Volume, region: &[Range<u32>; 3]) -> Result<Self, Error> {
        let g = &volume.first_slice;
        let axes = [
            g.row_dir.map(|c| c * g.col_spacing),
            g.col_dir.map(|c| c * g.row_spacing),
            volume.slice_step,
        ];
        let length = axes.map(|a| dot(a, a).sqrt());
        let det = dot(cross(axes[0], axes[1]), axes[2]);
        // Written so that NaN fails.
        let solid = det.abs() > 1e-6 * length[0] * length[1] * length[2] && det.is_finite();
        if !solid {
            return Err(Error::InvalidGeometry);
        }
        let mut place = Self {
            origin: g.origin,
            axes,
            mirrored: det < 0.0,
        };
        // The grid starts one voxel before the region.
        place.origin = place.point(region.each_ref().map(|r| f64::from(r.start) - 1.0));
        let size = region.each_ref().map(|r| r.len() as f64 + 1.0);
        let far = (0..8)
            .flat_map(|c| place.point([0, 1, 2].map(|i| size[i] * f64::from(c >> i & 1))))
            .fold(0.0, |m: f64, c| if c.abs() <= m { m } else { c.abs() });
        // Single precision must resolve half of the smallest vertex distance.
        let step = far * f64::from(f32::EPSILON);
        let fine = step <= 0.5 * MARGIN * length.iter().fold(f64::MAX, |m, l| m.min(*l));
        if fine {
            Ok(place)
        } else {
            Err(Error::InvalidGeometry)
        }
    }

    fn point(&self, p: [f64; 3]) -> [f64; 3] {
        std::array::from_fn(|i| {
            self.origin[i]
                + p[0] * self.axes[0][i]
                + p[1] * self.axes[1][i]
                + p[2] * self.axes[2][i]
        })
    }

    fn patient(&self, p: [f64; 3]) -> [f32; 3] {
        self.point(p).map(|c| c as f32)
    }
}
