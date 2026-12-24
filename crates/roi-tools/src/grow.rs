//! Region growing from a seed, on one image or on a volume.
//!
//! The result is exactly the set of voxels that satisfy the criterion and are connected
//! to the seed by such voxels. Voxels that are not finite never belong to it.
//!
//! # Sets of voxels
//! [`Field::within`] and [`Region::row`] have one bit per voxel. Every row starts with a new
//! word and takes `dims[0].div_ceil(64)` of them; the lowest bit is the first column.
//!
//! Calls run until they are done; put them on a thread. The callback reports progress
//! and can stop the work.

use crate::transform::trimmed;
use std::ops::ControlFlow;
use viewer_roi::Mask;
use viewer_types::{Frame, Pixels, Volume};

/// Scalar values on a grid. Index = `x + dims[0] * (y + dims[1] * z)`.
#[derive(Clone, Copy, Debug)]
pub struct Field<'a> {
    dims: [u32; 3],
    values: &'a [f32],
    allowed: Option<&'a [u64]>,
}

/// A row of a [`Field`].
#[derive(Clone, Copy)]
struct Line<'a> {
    values: &'a [f32],
    allowed: Option<&'a [u64]>,
    /// Its first word in a set.
    word: usize,
}

impl<'a> Field<'a> {
    pub fn new(dims: [u32; 3], values: &'a [f32]) -> Result<Self, GrowError> {
        let count = dims
            .iter()
            .try_fold(1usize, |n, d| n.checked_mul(*d as usize));
        if count != Some(values.len()) {
            return Err(GrowError::BadSize);
        }
        Ok(Field {
            dims,
            values,
            allowed: None,
        })
    }

    /// Only the voxels of a set. The others are as if they were not finite.
    pub fn within(self, allowed: &'a [u64]) -> Result<Self, GrowError> {
        if words(self.dims) != Some(allowed.len()) {
            return Err(GrowError::BadSize);
        }
        Ok(Field {
            allowed: Some(allowed),
            ..self
        })
    }

    /// One image, as a volume of one slice.
    pub fn of_frame(frame: &'a Frame) -> Result<Self, GrowError> {
        match &frame.pixels {
            Pixels::Gray(p) => Self::new([frame.width, frame.height, 1], p),
            Pixels::Rgba8(_) => Err(GrowError::Colour),
        }
    }

    pub fn of_volume(volume: &'a Volume) -> Result<Self, GrowError> {
        Self::new(volume.dims, &volume.voxels)
    }

    fn line(&self, y: u32, z: u32) -> Line<'a> {
        let (width, size) = (self.dims[0] as usize, row_words(self.dims));
        let row = y as usize + self.dims[1] as usize * z as usize;
        Line {
            values: &self.values[row * width..(row + 1) * width],
            allowed: self.allowed.map(|a| &a[row * size..(row + 1) * size]),
            word: row * size,
        }
    }
}

impl Line<'_> {
    fn value(&self, x: u32) -> f64 {
        let allowed = self.allowed.is_none_or(|a| get(a, x));
        if allowed {
            f64::from(self.values[x as usize])
        } else {
            f64::NAN
        }
    }
}

fn row_words(dims: [u32; 3]) -> usize {
    dims[0].div_ceil(64) as usize
}

/// Of a set. `None` if that is more than fits.
fn words(dims: [u32; 3]) -> Option<usize> {
    row_words(dims)
        .checked_mul(dims[1] as usize)?
        .checked_mul(dims[2] as usize)
}

/// Which voxels belong together.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Criterion {
    /// Both ends included. They may be infinite.
    Range { low: f64, high: f64 },
    /// From `below` under the value of the seed to `above` over it.
    AroundSeed { below: f64, above: f64 },
    /// Mean plus and minus `factor` standard deviations: first of the box of `radius`
    /// voxels around the seed, then `repeats` times of the region found so far. The
    /// range always includes the seed.
    Confidence {
        factor: f64,
        radius: u32,
        repeats: u32,
    },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Connectivity {
    /// Over faces: 4 neighbours in an image, 6 in a volume.
    #[default]
    Faces,
    /// Also over edges and corners: 8 and 26 neighbours.
    Corners,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Options {
    pub criterion: Criterion,
    pub connectivity: Connectivity,
    /// Limit for the memory of the call, the result included, in bytes. A set
    /// of the voxels of the grid is always needed; the rest depends on the shape.
    pub max_bytes: u64,
}

impl Options {
    /// Connected over faces, at most 1 GiB.
    pub fn new(criterion: Criterion) -> Self {
        Options {
            criterion,
            connectivity: Connectivity::default(),
            max_bytes: 1 << 30,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum GrowError {
    #[error("Cancelled.")]
    Cancelled,
    #[error("The number of values does not match the size.")]
    BadSize,
    #[error("Region growing needs a grey image.")]
    Colour,
    #[error("The start point lies outside the image.")]
    SeedOutside,
    #[error("The start point does not satisfy the criterion.")]
    SeedNotIncluded,
    #[error("The criterion is not valid.")]
    BadCriterion,
    #[error("Region growing needs more than the {} MB it may use.", .limit >> 20)]
    TooLarge { limit: u64 },
    #[error("There is not enough free memory.")]
    OutOfMemory,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Progress {
    /// Voxels found so far. Starts again with each repeat.
    pub found: u64,
    /// Voxels of the grid. `found` rarely gets there.
    pub total: u64,
}

/// The voxels that were found.
#[derive(Clone, Debug, PartialEq)]
pub struct Region {
    dims: [u32; 3],
    bits: Vec<u64>,
    count: u64,
    /// First and last voxel in each direction.
    bounds: [[u32; 2]; 3],
    range: [f64; 2],
}

impl Region {
    pub fn dims(&self) -> [u32; 3] {
        self.dims
    }

    pub fn count(&self) -> u64 {
        self.count
    }

    /// First and last voxel in x, y and z.
    pub fn bounds(&self) -> [[u32; 2]; 3] {
        self.bounds
    }

    /// The smallest and largest value that was accepted by the criterion.
    pub fn range(&self) -> [f64; 2] {
        self.range
    }

    pub fn contains(&self, x: u32, y: u32, z: u32) -> bool {
        let [w, h, d] = self.dims;
        x < w && y < h && z < d && get(self.row(y, z), x)
    }

    /// The bits of a row. Panics outside the grid.
    pub fn row(&self, y: u32, z: u32) -> &[u64] {
        assert!(y < self.dims[1] && z < self.dims[2], "no such row");
        let size = row_words(self.dims);
        let start = size * (y as usize + self.dims[1] as usize * z as usize);
        &self.bits[start..start + size]
    }

    /// The part on one slice. `None` if there is nothing.
    pub fn mask(&self, z: u32) -> Option<Mask> {
        let [[x0, x1], [y0, y1], [z0, z1]] = self.bounds;
        if !(z0..=z1).contains(&z) {
            return None;
        }
        let row = |y| (x0..=x1).map(move |x| if self.contains(x, y, z) { 0xFF } else { 0 });
        let (x, y) = (i32::try_from(x0).ok()?, i32::try_from(y0).ok()?);
        let data = (y0..=y1).flat_map(row).collect();
        let mask = trimmed(&Mask::new(x, y, x1 - x0 + 1, y1 - y0 + 1, data)?);
        (!mask.data().is_empty()).then_some(mask)
    }
}

/// A row of found voxels whose neighbours were not looked at yet.
struct Run {
    first: u32,
    last: u32,
    y: u32,
    z: u32,
}

/// The callback is called now and then, first before the work starts. If it returns
/// [`ControlFlow::Break`], the call ends with [`GrowError::Cancelled`].
pub fn grow(
    field: Field<'_>,
    seed: [u32; 3],
    options: &Options,
    progress: &mut dyn FnMut(Progress) -> ControlFlow<()>,
) -> Result<Region, GrowError> {
    if (0..3).any(|i| seed[i] >= field.dims[i]) {
        return Err(GrowError::SeedOutside);
    }
    let value = field.line(seed[1], seed[2]).value(seed[0]);
    if !value.is_finite() {
        return Err(GrowError::SeedNotIncluded);
    }
    let mut work = Work::new(field, seed, options, progress)?;
    match options.criterion {
        Criterion::Range { low, high } => work.region([low, high])?,
        Criterion::AroundSeed { below, above } => {
            if !(below >= 0.0 && above >= 0.0) {
                return Err(GrowError::BadCriterion);
            }
            work.region([value - below, value + above])?;
        }
        Criterion::Confidence {
            factor,
            radius,
            repeats,
        } => {
            if !(factor >= 0.0 && factor.is_finite()) {
                return Err(GrowError::BadCriterion);
            }
            let range = |s: Sums| {
                let (mean, sd) = s.mean_and_sd();
                [
                    (mean - factor * sd).min(value),
                    (mean + factor * sd).max(value),
                ]
            };
            let mut now = range(work.around_seed(radius)?);
            work.region(now)?;
            for _ in 0..repeats {
                let next = range(work.sums()?);
                if next == now {
                    break;
                }
                now = next;
                work.region(now)?;
            }
        }
    }
    Ok(work.region)
}

struct Work<'a> {
    field: Field<'a>,
    seed: [u32; 3],
    corners: bool,
    limit: u64,
    progress: &'a mut dyn FnMut(Progress) -> ControlFlow<()>,
    /// Voxels looked at since the last call of `progress`.
    since: u64,
    region: Region,
    open: Vec<Run>,
}

/// Voxels between two calls of the callback, about a millisecond.
const PAUSE: u64 = 1 << 18;

impl<'a> Work<'a> {
    fn new(
        field: Field<'a>,
        seed: [u32; 3],
        options: &Options,
        progress: &'a mut dyn FnMut(Progress) -> ControlFlow<()>,
    ) -> Result<Self, GrowError> {
        let words = words(field.dims).ok_or(GrowError::OutOfMemory)?;
        let limit = options.max_bytes;
        if words as u64 * 8 > limit {
            return Err(GrowError::TooLarge { limit });
        }
        let mut bits = Vec::new();
        bits.try_reserve_exact(words)
            .map_err(|_| GrowError::OutOfMemory)?;
        bits.resize(words, 0);
        let mut work = Work {
            field,
            seed,
            corners: options.connectivity == Connectivity::Corners,
            limit,
            progress,
            since: 0,
            region: Region {
                dims: field.dims,
                bits,
                count: 0,
                bounds: [[0; 2]; 3],
                range: [0.0; 2],
            },
            open: Vec::new(),
        };
        work.report()?;
        Ok(work)
    }

    fn report(&mut self) -> Result<(), GrowError> {
        self.since = 0;
        let progress = Progress {
            found: self.region.count,
            total: self.field.values.len() as u64,
        };
        match (self.progress)(progress) {
            ControlFlow::Continue(()) => Ok(()),
            ControlFlow::Break(()) => Err(GrowError::Cancelled),
        }
    }

    fn looked_at(&mut self, voxels: u64) -> Result<(), GrowError> {
        self.since += voxels;
        if self.since < PAUSE {
            return Ok(());
        }
        self.report()
    }

    /// Finds the region for a range of values, from scratch.
    fn region(&mut self, range: [f64; 2]) -> Result<(), GrowError> {
        if range.iter().any(|v| v.is_nan()) || range[0] > range[1] {
            return Err(GrowError::BadCriterion);
        }
        self.region.bits.fill(0);
        self.region.count = 0;
        self.region.range = range;
        self.region.bounds = self.seed.map(|s| [s, s]);
        let [x, y, z] = self.seed;
        if !self.accepts(self.field.line(y, z), x) {
            return Err(GrowError::SeedNotIncluded);
        }
        self.add_run(x, y, z)?;
        let [w, h, d] = self.field.dims;
        while let Some(run) = self.open.pop() {
            let near = |v: u32, size: u32| v.saturating_sub(1)..=(v + 1).min(size - 1);
            for z in near(run.z, d) {
                for y in near(run.y, h) {
                    let steps = y.abs_diff(run.y) + z.abs_diff(run.z);
                    if steps == 0 || (steps > 1 && !self.corners) {
                        continue;
                    }
                    let (mut x, last) = if self.corners {
                        let end = run.last.saturating_add(1).min(w - 1);
                        (run.first.saturating_sub(1), end)
                    } else {
                        (run.first, run.last)
                    };
                    let line = self.field.line(y, z);
                    while x <= last {
                        self.looked_at(1)?;
                        if !self.accepts(line, x) {
                            x += 1;
                        } else if get(&self.region.bits[line.word..], x) {
                            // Runs are added whole, so the rest of this one is there too.
                            while x <= last && self.accepts(line, x) {
                                x += 1;
                                self.looked_at(1)?;
                            }
                        } else {
                            x = self.add_run(x, y, z)?.saturating_add(1);
                        }
                    }
                }
            }
        }
        self.report()
    }

    fn accepts(&self, line: Line<'_>, x: u32) -> bool {
        let v = line.value(x);
        let [low, high] = self.region.range;
        v.is_finite() && low <= v && v <= high
    }

    /// Adds all accepted voxels that are connected to `x` within its row, and returns
    /// the last one.
    fn add_run(&mut self, x: u32, y: u32, z: u32) -> Result<u32, GrowError> {
        let line = self.field.line(y, z);
        let (mut first, mut last) = (x, x);
        while first > 0 && self.accepts(line, first - 1) {
            first -= 1;
        }
        while last + 1 < self.field.dims[0] && self.accepts(line, last + 1) {
            last += 1;
        }
        let bits = &mut self.region.bits[line.word..];
        for x in first..=last {
            bits[x as usize / 64] |= 1 << (x % 64);
        }
        let found = u64::from(last - first) + 1;
        self.region.count += found;
        for (b, [low, high]) in self
            .region
            .bounds
            .iter_mut()
            .zip([[first, last], [y, y], [z, z]])
        {
            *b = [b[0].min(low), b[1].max(high)];
        }
        if self.open.len() == self.open.capacity() {
            let more = self.open.len().max(64);
            let size = |runs: usize| (runs * size_of::<Run>()) as u64;
            // While the list grows, the old and the new one exist together.
            let needed = size(2 * self.open.len() + more) + self.region.bits.len() as u64 * 8;
            if needed > self.limit {
                return Err(GrowError::TooLarge { limit: self.limit });
            }
            let more = self.open.try_reserve_exact(more);
            more.map_err(|_| GrowError::OutOfMemory)?;
        }
        self.open.push(Run { first, last, y, z });
        self.looked_at(found)?;
        Ok(last)
    }

    fn around_seed(&mut self, radius: u32) -> Result<Sums, GrowError> {
        let near = |i: usize| {
            let (s, size) = (self.seed[i], self.field.dims[i]);
            s.saturating_sub(radius)..=s.saturating_add(radius).min(size - 1)
        };
        let (xs, ys, zs) = (near(0), near(1), near(2));
        let mut sums = Sums::default();
        for z in zs {
            for y in ys.clone() {
                let line = self.field.line(y, z);
                xs.clone().for_each(|x| sums.add(line.value(x)));
                self.looked_at(u64::from(xs.end() - xs.start()) + 1)?;
            }
        }
        Ok(sums)
    }

    /// Of the region found last.
    fn sums(&mut self) -> Result<Sums, GrowError> {
        let mut sums = Sums::default();
        let [_, [y0, y1], [z0, z1]] = self.region.bounds;
        for z in z0..=z1 {
            for y in y0..=y1 {
                let line = self.field.line(y, z);
                for word in 0..row_words(self.field.dims) {
                    let mut bits = self.region.bits[line.word + word];
                    while bits != 0 {
                        sums.add(line.value(word as u32 * 64 + bits.trailing_zeros()));
                        bits &= bits - 1;
                    }
                }
                self.looked_at(u64::from(self.field.dims[0]))?;
            }
        }
        Ok(sums)
    }
}

fn get(row: &[u64], x: u32) -> bool {
    row[x as usize / 64] >> (x % 64) & 1 != 0
}

/// Mean and squared distances from it, updated value by value.
#[derive(Clone, Copy, Default)]
struct Sums {
    count: f64,
    mean: f64,
    squares: f64,
}

impl Sums {
    fn add(&mut self, v: f64) {
        if !v.is_finite() {
            return;
        }
        self.count += 1.0;
        let before = v - self.mean;
        self.mean += before / self.count;
        self.squares += before * (v - self.mean);
    }

    /// Sample standard deviation, 0 for one value.
    fn mean_and_sd(self) -> (f64, f64) {
        let sd = (self.squares / (self.count - 1.0).max(1.0)).sqrt();
        (self.mean, sd)
    }
}
