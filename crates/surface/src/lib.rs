//! Surfaces of a volume: extraction, clean-up, reduction and export. No UI and
//! no GPU; every call blocks, so run it on a worker thread.
//!
//! Mesh coordinates are patient space (DICOM LPS) in millimetres. Triangles are
//! counter-clockwise seen from outside, so their normals point outward.
//!
//! The extraction is marching cubes with a generated table. On a cube face with
//! two diagonal inside corners these are always kept apart, which both cubes at
//! that face decide alike, so there are no holes: every edge of a closed surface
//! has exactly two triangles, also in noise. Vertices are shared, not repeated.
//!
//! Every operation that fails or is cancelled leaves the mesh as it was.

mod clean;
mod export;
mod extract;
mod reduce;
mod table;

use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};

pub use clean::{Keep, PartsReport, Smoothing};
pub use export::{Axes, Format};
pub use extract::{Options, Side, extract};
pub use reduce::{Reduction, ReductionReport};

/// Memory that one call may use unless told otherwise: 1 GiB, which holds an
/// extracted surface of about 59 million triangles.
pub const DEFAULT_MAX_MEMORY: u64 = 1 << 30;

#[derive(Debug)]
pub enum Error {
    Cancelled,
    /// No voxels, or their number does not match the dimensions.
    InvalidVolume,
    /// Spacing or directions that do not span three dimensions, or positions too
    /// far from the origin for the spacing.
    InvalidGeometry,
    /// What is wrong with the arguments.
    InvalidArgument(&'static str),
    /// A triangle refers to a missing vertex or a coordinate is not finite.
    InvalidMesh,
    /// The call would use more than allowed. When extracting, counting stops at
    /// the limit, so the real need may be larger.
    MemoryLimit {
        needed: u64,
        limit: u64,
        triangles: u64,
    },
    OutOfMemory,
    /// Nothing to export.
    Empty,
    Io(std::io::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Cancelled => f.write_str("cancelled"),
            Self::InvalidVolume => f.write_str("the volume has no voxels or a wrong size"),
            Self::InvalidGeometry => f.write_str("the volume has no usable position or spacing"),
            Self::InvalidArgument(what) => write!(f, "invalid argument: {what}"),
            Self::InvalidMesh => f.write_str("the mesh is damaged"),
            Self::MemoryLimit {
                needed,
                limit,
                triangles,
            } => write!(
                f,
                "too many triangles: at least {triangles}, which needs {} MiB of the {} MiB allowed",
                needed.div_ceil(1 << 20),
                limit >> 20
            ),
            Self::OutOfMemory => f.write_str("out of memory"),
            Self::Empty => f.write_str("the surface is empty"),
            Self::Io(e) => write!(f, "cannot write the file: {e}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(e) => Some(e),
            _ => None,
        }
    }
}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}

/// Cancel flag and progress callback of a long call. The default has neither.
#[derive(Clone, Copy, Default)]
pub struct Control<'a> {
    pub cancel: Option<&'a AtomicBool>,
    /// Called with a fraction in 0..=1 that never decreases.
    pub progress: Option<&'a dyn Fn(f32)>,
}

impl Control<'_> {
    pub(crate) fn step(&self, done: f64) -> Result<(), Error> {
        if self.cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            return Err(Error::Cancelled);
        }
        if let Some(progress) = self.progress {
            progress(done.clamp(0.0, 1.0) as f32);
        }
        Ok(())
    }
}

/// Triangles with shared vertices. Indices below `vertices.len()` are expected;
/// the operations return [`Error::InvalidMesh`] otherwise.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Mesh {
    /// Patient space, mm.
    pub vertices: Vec<[f32; 3]>,
    /// Counter-clockwise seen from outside.
    pub triangles: Vec<[u32; 3]>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stats {
    pub triangles: usize,
    pub vertices: usize,
    pub area_mm2: f64,
    /// `None` unless the mesh is closed. Cavities are subtracted.
    pub volume_mm3: Option<f64>,
    /// Every edge has exactly two triangles, which run along it in opposite
    /// directions, and there is at least one triangle.
    pub closed: bool,
    /// Edges with one triangle.
    pub open_edges: usize,
    /// Edges with more than two triangles, or two of opposite orientation.
    pub bad_edges: usize,
}

impl Mesh {
    /// Measures the mesh. Takes 14 bytes per triangle of extra memory.
    pub fn stats(&self) -> Result<Stats, Error> {
        self.validate()?;
        let (open_edges, bad_edges) = self.count_edges()?;
        let closed = open_edges == 0 && bad_edges == 0 && !self.triangles.is_empty();
        let base = self.vertices.first().map_or([0.0; 3], |v| v.map(f64::from));
        let (mut area, mut volume) = (0.0, 0.0);
        for &t in &self.triangles {
            let (a, v) = self.measure(t, base);
            area += a;
            volume += v;
        }
        Ok(Stats {
            triangles: self.triangles.len(),
            vertices: self.vertices.len(),
            area_mm2: area,
            volume_mm3: closed.then_some(volume),
            closed,
            open_edges,
            bad_edges,
        })
    }

    /// Lowest and highest corner in mm, `None` without vertices.
    pub fn bounds(&self) -> Option<[[f32; 3]; 2]> {
        let first = *self.vertices.first()?;
        Some(self.vertices.iter().fold([first; 2], |[lo, hi], v| {
            [
                std::array::from_fn(|i| lo[i].min(v[i])),
                std::array::from_fn(|i| hi[i].max(v[i])),
            ]
        }))
    }

    pub(crate) fn validate(&self) -> Result<(), Error> {
        let n = self.vertices.len();
        // Half of the range of u32 is needed for flags.
        if n > (u32::MAX >> 1) as usize || self.triangles.len() > (u32::MAX / 3) as usize {
            return Err(Error::InvalidMesh);
        }
        let good = self
            .triangles
            .iter()
            .all(|t| t.iter().all(|&v| (v as usize) < n))
            && self.vertices.iter().flatten().all(|c| c.is_finite());
        if good {
            Ok(())
        } else {
            Err(Error::InvalidMesh)
        }
    }

    pub(crate) fn corners(&self, t: [u32; 3]) -> [[f64; 3]; 3] {
        t.map(|v| self.vertices[v as usize].map(f64::from))
    }

    /// Area, and the signed volume of the tetrahedron with `base`.
    pub(crate) fn measure(&self, t: [u32; 3], base: [f64; 3]) -> (f64, f64) {
        let [a, b, c] = self.corners(t);
        let n = viewer_types::cross(sub(b, a), sub(c, a));
        (
            viewer_types::dot(n, n).sqrt() / 2.0,
            viewer_types::dot(n, sub(a, base)) / 6.0,
        )
    }

    /// Open and bad edges. Sorts the edges by their lower vertex.
    fn count_edges(&self) -> Result<(usize, usize), Error> {
        let mut start: Vec<u32> = filled(self.vertices.len() + 2, 0)?;
        let edges = |t: &[u32; 3]| [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])];
        for (a, b) in self.triangles.iter().flat_map(edges) {
            start[a.min(b) as usize + 2] += 1;
        }
        for i in 2..start.len() {
            start[i] += start[i - 1];
        }
        let mut other: Vec<u32> = filled(self.triangles.len() * 3, 0)?;
        for (a, b) in self.triangles.iter().flat_map(edges) {
            let slot = &mut start[a.min(b) as usize + 1];
            other[*slot as usize] = a.max(b) << 1 | u32::from(a > b);
            *slot += 1;
        }
        let (mut open, mut bad) = (0, 0);
        for v in 0..self.vertices.len() {
            let list = &mut other[start[v] as usize..start[v + 1] as usize];
            list.sort_unstable();
            for edge in list.chunk_by(|a, b| a >> 1 == b >> 1) {
                match edge {
                    [e] if e >> 1 != v as u32 => open += 1,
                    [a, b] if a != b => {}
                    _ => bad += 1,
                }
            }
        }
        Ok((open, bad))
    }

    /// Drops the vertices that no triangle uses and keeps the order of the rest.
    /// `map` is any buffer with one entry per vertex.
    pub(crate) fn compact(&mut self, mut map: Vec<u32>) {
        map.fill(u32::MAX);
        for &v in self.triangles.iter().flatten() {
            map[v as usize] = 0;
        }
        let mut n = 0;
        for (old, new) in map.iter_mut().enumerate() {
            if *new == 0 {
                *new = n;
                self.vertices[n as usize] = self.vertices[old];
                n += 1;
            }
        }
        self.vertices.truncate(n as usize);
        for v in self.triangles.iter_mut().flatten() {
            *v = map[*v as usize];
        }
        self.vertices.shrink_to_fit();
        self.triangles.shrink_to_fit();
    }
}

pub(crate) fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

/// `vec![value; n]` that returns an error instead of aborting.
pub(crate) fn filled<T: Clone>(n: usize, value: T) -> Result<Vec<T>, Error> {
    let mut v = reserved(n)?;
    v.resize(n, value);
    Ok(v)
}

pub(crate) fn reserved<T>(n: usize) -> Result<Vec<T>, Error> {
    let mut v = Vec::new();
    v.try_reserve_exact(n).map_err(|_| Error::OutOfMemory)?;
    Ok(v)
}
