//! A path between two points in a vessel that is brighter than what surrounds it.
//!
//! 1. The brightness at the two points and in their surroundings gives the limits of the lumen;
//!    halfway to the surroundings is the wall.
//! 2. All voxels within the limits that hang together with the first point, face to face, are
//!    the vessel. The second point must be among them.
//! 3. The cheapest way through these voxels, where a step far from the wall costs less, is a
//!    rough centreline.
//! 4. Some places on it are moved to the middle of the lumen across the path, and a smooth
//!    [`Path`] is laid through them. If that leaves the lumen anywhere, there is no result.

use std::cmp::Reverse;
use std::collections::{BinaryHeap, VecDeque};

use viewer_mpr::Grid;
use viewer_types::{Vec3, Volume, cross, dot};

use crate::compute::Sampler;
use crate::math::{along, finite, length, scale, sub, unit};
use crate::path::{MAX_POINTS, Path, PathError};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CentrelineOptions {
    /// Values that belong to the lumen, lowest and highest. `None` finds them from the
    /// surroundings of the two points.
    pub range: Option<[f32; 2]>,
    /// The lumen is darker than its surroundings, such as air in the windpipe or in the bowel.
    /// Only for finding the range.
    pub dark: bool,
    /// Voxels of the vessel, with all its branches, at most. This limits the time, and the
    /// memory: 15 bytes for each in a solid region and 37 in a sponge (tested: under 60), so
    /// less than 500 MB by default, and 1.5 bits for every voxel of the volume.
    pub max_voxels: u32,
}

impl Default for CentrelineOptions {
    fn default() -> Self {
        Self {
            range: None,
            dark: false,
            max_voxels: 8_000_000,
        }
    }
}

/// Why there is no centreline. The user can set the points by hand, or more of them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum CentrelineError {
    #[error("cancelled")]
    Cancelled,
    #[error("the volume has no usable geometry, or not as many values as its size says")]
    BadVolume,
    #[error("a point is not in the volume")]
    PointOutside,
    #[error("the two points are at the same place")]
    SamePlace,
    #[error("a point is not in a vessel that is brighter than its surroundings")]
    NotInVessel,
    #[error("the vessel is interrupted between the two points, or too faint")]
    NotConnected,
    #[error("the bright region is too large: it runs into other organs")]
    TooLarge,
    #[error("no smooth path stays inside the vessel")]
    LeavesVessel,
    #[error("not enough memory")]
    OutOfMemory,
}

/// An automatic centreline. It is a proposal: where vessels or bone of the same brightness
/// touch, it can take a short cut from one to the other, so a person must check it.
#[derive(Clone, Debug)]
pub struct Centreline {
    /// Points for a [`crate::PathEditor`], from the first point to the second.
    pub points: Vec<Vec3>,
    /// Through these points. All of it is in the lumen.
    pub path: Path,
    /// The values that were taken for the lumen.
    pub range: [f32; 2],
}

/// Surroundings of a point that are looked at, mm.
const SURROUNDINGS: f64 = 15.0;
/// Steps between checks for cancelling.
const CHECK_EVERY: usize = 4096;
/// Rays across the vessel to find its middle.
const RAYS: usize = 24;

fn reserve<T: Clone>(count: usize, value: T) -> Result<Vec<T>, CentrelineError> {
    let mut v = Vec::new();
    v.try_reserve_exact(count)
        .map_err(|_| CentrelineError::OutOfMemory)?;
    v.resize(count, value);
    Ok(v)
}

/// The voxels of the vessel: one bit per voxel of the volume, and a running number for those
/// that are set.
struct Region {
    bits: Vec<u64>,
    before: Vec<u32>,
    count: usize,
}

impl Region {
    fn has(&self, voxel: usize) -> bool {
        self.bits[voxel / 64] >> (voxel % 64) & 1 == 1
    }

    /// Number of a voxel that is in the region.
    fn number(&self, voxel: usize) -> usize {
        let below = self.bits[voxel / 64] & ((1u64 << (voxel % 64)) - 1);
        self.before[voxel / 64] as usize + below.count_ones() as usize
    }
}

struct Search<'a> {
    grid: Grid,
    sampler: Sampler<'a>,
    dims: [usize; 3],
    low: f64,
    high: f64,
    cancelled: &'a (dyn Fn() -> bool + Sync),
}

impl Search<'_> {
    fn check(&self, step: usize) -> Result<(), CentrelineError> {
        if step.is_multiple_of(CHECK_EVERY) && (self.cancelled)() {
            Err(CentrelineError::Cancelled)
        } else {
            Ok(())
        }
    }

    fn voxel_of(&self, index: usize) -> [usize; 3] {
        let [nx, ny, _] = self.dims;
        [index % nx, index / nx % ny, index / nx / ny]
    }

    fn index_of(&self, v: [usize; 3]) -> usize {
        v[0] + self.dims[0] * (v[1] + self.dims[1] * v[2])
    }

    fn neighbour(&self, v: [usize; 3], step: [i32; 3]) -> Option<usize> {
        let mut to = [0; 3];
        for i in 0..3 {
            to[i] = v[i].checked_add_signed(step[i] as isize)?;
            if to[i] >= self.dims[i] {
                return None;
            }
        }
        Some(self.index_of(to))
    }

    fn patient(&self, index: usize) -> Vec3 {
        self.grid.to_patient(self.voxel_of(index).map(|n| n as f64))
    }

    fn nearest_voxel(&self, p: Vec3) -> usize {
        let v = self.grid.to_voxel(p);
        self.index_of(std::array::from_fn(|i| {
            // The conversion saturates.
            (v[i].round().max(0.0) as usize).min(self.dims[i] - 1)
        }))
    }

    /// Whether the interpolated value belongs to the lumen.
    fn in_lumen(&self, p: Vec3) -> bool {
        self.sampler
            .at(self.grid.to_voxel(p))
            .is_some_and(|v| v >= self.low && v <= self.high)
    }

    fn voxel_in_lumen(&self, index: usize) -> bool {
        let v = f64::from(self.sampler.voxels[index]);
        v >= self.low && v <= self.high
    }

    /// Everything that hangs together with `start`, face to face.
    fn region(&self, start: usize, most: usize) -> Result<Region, CentrelineError> {
        let words = self.sampler.voxels.len().div_ceil(64);
        let mut region = Region {
            bits: reserve(words, 0)?,
            before: reserve(words, 0)?,
            count: 1,
        };
        region.bits[start / 64] |= 1 << (start % 64);
        let mut waiting = VecDeque::from([start]);
        let mut step = 0;
        while let Some(index) = waiting.pop_front() {
            self.check(step)?;
            step += 1;
            let v = self.voxel_of(index);
            for axis in 0..3 {
                for side in [-1, 1] {
                    let mut d = [0; 3];
                    d[axis] = side;
                    let Some(to) = self.neighbour(v, d) else {
                        continue;
                    };
                    if region.has(to) || !self.voxel_in_lumen(to) {
                        continue;
                    }
                    if region.count >= most {
                        return Err(CentrelineError::TooLarge);
                    }
                    region.bits[to / 64] |= 1 << (to % 64);
                    region.count += 1;
                    waiting
                        .try_reserve(1)
                        .map_err(|_| CentrelineError::OutOfMemory)?;
                    waiting.push_back(to);
                }
            }
        }
        let mut sum = 0;
        for (bits, before) in region.bits.iter().zip(&mut region.before) {
            *before = sum;
            sum += bits.count_ones();
        }
        Ok(region)
    }

    /// Distances through the region from its `sources` with the given cost per millimetre,
    /// and for every voxel the step that led there. Ends early when it has reached `target`.
    fn spread(
        &self,
        region: &Region,
        sources: &[(usize, f32)],
        cost: impl Fn(usize) -> f32,
        target: Option<usize>,
    ) -> Result<(Vec<f32>, Vec<u8>), CentrelineError> {
        let steps: Vec<([i32; 3], f32)> = (0..27)
            .filter(|i| *i != 13)
            .map(|i| {
                let d = [i % 3 - 1, i / 3 % 3 - 1, i / 9 - 1];
                let there = self.grid.to_patient(d.map(f64::from));
                let long = length(sub(there, self.grid.first_slice().origin));
                (d, long as f32)
            })
            .collect();
        let mut best = reserve(region.count, f32::INFINITY)?;
        let mut from = reserve(region.count, u8::MAX)?;
        let mut heap = BinaryHeap::new();
        for (voxel, value) in sources {
            best[region.number(*voxel)] = *value;
            heap.push(Reverse((Cost(*value), *voxel)));
        }
        let mut step = 0;
        while let Some(Reverse((Cost(value), voxel))) = heap.pop() {
            self.check(step)?;
            step += 1;
            let here = region.number(voxel);
            if value > best[here] {
                continue;
            }
            if target == Some(voxel) {
                break;
            }
            let v = self.voxel_of(voxel);
            let own = cost(here);
            for (k, (d, long)) in steps.iter().enumerate() {
                let Some(to) = self.neighbour(v, *d).filter(|to| region.has(*to)) else {
                    continue;
                };
                let there = region.number(to);
                let next = value + long * (own + cost(there)) / 2.0;
                if next < best[there] {
                    best[there] = next;
                    from[there] = k as u8;
                    heap.try_reserve(1)
                        .map_err(|_| CentrelineError::OutOfMemory)?;
                    heap.push(Reverse((Cost(next), to)));
                }
            }
        }
        Ok((best, from))
    }

    /// Voxels of the cheapest way from `a` to `b`.
    fn way(&self, region: &Region, a: usize, b: usize) -> Result<Vec<usize>, CentrelineError> {
        let side = self.grid.smallest_voxel_side();
        let mut wall = Vec::new();
        let mut step = 0;
        for (word, bits) in region.bits.iter().enumerate() {
            let mut bits = *bits;
            while bits != 0 {
                self.check(step)?;
                step += 1;
                let voxel = word * 64 + bits.trailing_zeros() as usize;
                bits &= bits - 1;
                let v = self.voxel_of(voxel);
                let is_wall = (0..6).any(|i| {
                    let mut d = [0; 3];
                    d[i / 2] = if i % 2 == 0 { -1 } else { 1 };
                    // The edge of the volume is a wall, too.
                    self.neighbour(v, d).is_none_or(|to| !region.has(to))
                });
                if is_wall {
                    wall.try_reserve(1)
                        .map_err(|_| CentrelineError::OutOfMemory)?;
                    wall.push((voxel, (side / 2.0) as f32));
                }
            }
        }
        let (depth, _) = self.spread(region, &wall, |_| 1.0, None)?;
        drop(wall);
        let cost = |number: usize| 1.0 / (depth[number] * depth[number]);
        let (_, from) = self.spread(region, &[(a, 0.0)], cost, Some(b))?;
        let mut way = vec![b];
        let mut voxel = b;
        // Every step goes to a cheaper voxel, so none comes twice.
        while voxel != a {
            let k = i32::from(from[region.number(voxel)]);
            let k = if k >= 13 { k + 1 } else { k };
            let back = [1 - k % 3, 1 - k / 3 % 3, 1 - k / 9];
            voxel = self
                .neighbour(self.voxel_of(voxel), back)
                .filter(|_| k < 27)
                .ok_or(CentrelineError::NotConnected)?;
            way.push(voxel);
        }
        way.reverse();
        Ok(way)
    }

    /// Distance from a point in the lumen to its wall in a direction, up to `most`.
    fn wall(&self, from: Vec3, direction: Vec3, most: f64) -> f64 {
        let step = self.grid.smallest_voxel_side() / 2.0;
        let (mut inside, mut outside) = (0.0, step);
        while self.in_lumen(along(from, direction, outside)) {
            inside = outside;
            outside += step;
            if inside >= most {
                return most;
            }
        }
        for _ in 0..10 {
            let middle = (inside + outside) / 2.0;
            if self.in_lumen(along(from, direction, middle)) {
                inside = middle;
            } else {
                outside = middle;
            }
        }
        inside
    }

    /// The middle of the lumen in the plane across `tangent`, starting from a point in it, and
    /// its mean radius.
    fn middle(&self, start: Vec3, tangent: Vec3) -> (Vec3, f64) {
        let axis = (0..3)
            .min_by(|a, b| tangent[*a].abs().total_cmp(&tangent[*b].abs()))
            .unwrap_or(0);
        let mut e = [0.0; 3];
        e[axis] = 1.0;
        let u = unit(cross(tangent, e)).unwrap_or(e);
        let w = cross(tangent, u);
        let (mut at, mut radius) = (start, 0.0);
        for _ in 0..6 {
            let rays: [(Vec3, f64); RAYS] = std::array::from_fn(|i| {
                let (s, c) = (std::f64::consts::TAU * i as f64 / RAYS as f64).sin_cos();
                let d = along(scale(u, c), w, s);
                (d, self.wall(at, d, SURROUNDINGS * 2.0))
            });
            let mut sorted = rays.map(|r| r.1);
            sorted.sort_by(f64::total_cmp);
            radius = sorted[RAYS / 2];
            // A ray into a branch must not pull the middle over.
            let limit = 1.5 * radius;
            // The centroid of the polygon of the ends of the rays.
            let (mut area, mut moment) = (0.0, [0.0; 3]);
            for i in 0..RAYS {
                let (a, b) = (rays[i], rays[(i + 1) % RAYS]);
                let (la, lb) = (a.1.min(limit), b.1.min(limit));
                area += la * lb;
                moment = along(moment, along(scale(a.0, la), b.0, lb), la * lb / 3.0);
            }
            if area <= 0.0 {
                break;
            }
            let next = along(at, moment, 1.0 / area);
            if !self.in_lumen(next) {
                break;
            }
            let moved = length(sub(next, at));
            at = next;
            if moved < 0.01 {
                break;
            }
        }
        (at, radius)
    }
}

#[derive(Clone, Copy, PartialEq)]
struct Cost(f32);

impl Eq for Cost {}

impl Ord for Cost {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.0.total_cmp(&other.0)
    }
}

impl PartialOrd for Cost {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

/// The most frequent value of the brightest kind of tissue that is darker than the lumen: the
/// first peak below it in the histogram. Not simply what is most frequent, because then a
/// vessel beside the lung would be anything brighter than lung. `values` are sorted.
fn next_darker(values: &[f64], lumen: f64) -> Option<f64> {
    const BINS: usize = 128;
    /// A peak has at least this part of all values in it, and twice as many as the valley
    /// between it and the lumen.
    const LEAST: f64 = 0.05;
    let darkest = *values.first()?;
    let width = (lumen - darkest) / BINS as f64;
    if !(width > 0.0 && width.is_finite()) {
        return None;
    }
    // Bin 0 is the brightest.
    let mut counts = [0.0f64; BINS];
    for v in values.iter().filter(|v| **v <= lumen) {
        counts[(((lumen - v) / width) as usize).min(BINS - 1)] += 1.0;
    }
    let around = |of: &[f64; BINS], bin: usize, reach: usize| {
        of[bin.saturating_sub(reach)..(bin + reach + 1).min(BINS)]
            .iter()
            .sum::<f64>()
    };
    let smooth: [f64; BINS] = std::array::from_fn(|i| around(&counts, i, 2) / 5.0);
    let smooth: [f64; BINS] = std::array::from_fn(|i| around(&smooth, i, 2) / 5.0);
    let mut valley = f64::INFINITY;
    let mut peak: Option<usize> = None;
    for bin in 0..BINS {
        let here = smooth[bin];
        match peak {
            Some(top) if here > smooth[top] => peak = Some(bin),
            Some(top) if here < 0.7 * smooth[top] => break,
            Some(_) => {}
            None => {
                valley = valley.min(here);
                let enough = around(&counts, bin, 4) >= LEAST * values.len() as f64;
                if here > 2.0 * valley && enough {
                    peak = Some(bin);
                }
            }
        }
    }
    peak.map(|bin| lumen - (bin as f64 + 0.5) * width)
}

/// Limits of the lumen from what is around two points: halfway down to the surroundings, and
/// as far up. A `dark` lumen is found in the negative.
fn find_range(
    grid: &Grid,
    sampler: &Sampler,
    ends: [Vec3; 2],
    dark: bool,
) -> Result<[f64; 2], CentrelineError> {
    let near = |p: Vec3, reach: f64, count: i32| {
        let mut values = Vec::new();
        for i in 0..count.pow(3) {
            let step = |k: i32| (f64::from(k) / f64::from(count - 1) * 2.0 - 1.0) * reach;
            let d = [
                step(i % count),
                step(i / count % count),
                step(i / count / count),
            ];
            let at = grid.to_voxel(along(p, d, 1.0));
            let value = sampler.at(at).filter(|v| v.is_finite());
            values.extend(value.map(|v| if dark { -v } else { v }));
        }
        values.sort_by(f64::total_cmp);
        values
    };
    let side = grid.smallest_voxel_side();
    let mut lumen = [0.0; 2];
    let mut around = f64::NEG_INFINITY;
    for (p, lumen) in ends.into_iter().zip(&mut lumen) {
        let middle = near(p, side, 3);
        *lumen = *middle
            .get(middle.len() / 2)
            .ok_or(CentrelineError::PointOutside)?;
        // Further away when the vessel fills everything near.
        let tissue = [1.0, 2.0, 4.0]
            .into_iter()
            .find_map(|far| next_darker(&near(p, SURROUNDINGS * far, 25), *lumen))
            .ok_or(CentrelineError::NotInVessel)?;
        around = around.max(tissue);
    }
    let (faint, bright) = (lumen[0].min(lumen[1]), lumen[0].max(lumen[1]));
    let low = (faint + around) / 2.0;
    let high = bright + (bright - around) / 2.0;
    if low < faint && low.is_finite() && high.is_finite() {
        Ok(if dark { [-high, -low] } else { [low, high] })
    } else {
        Err(CentrelineError::NotInVessel)
    }
}

/// Finds a path along the middle of a vessel filled with contrast, from `from` to `to`, which
/// are both in it but need not be in its middle.
///
/// It gives an error rather than a path that leaves the vessel: at a gap, at a narrowing that
/// is too thin for the voxels, or when a point is beside the vessel. `cancelled` is asked every
/// few thousand voxels. Runs on the thread that calls it.
pub fn find_centreline(
    volume: &Volume,
    from: Vec3,
    to: Vec3,
    options: &CentrelineOptions,
    cancelled: &(dyn Fn() -> bool + Sync),
) -> Result<Centreline, CentrelineError> {
    let grid = Grid::of(volume).ok_or(CentrelineError::BadVolume)?;
    let sampler = Sampler::new(volume).ok_or(CentrelineError::BadVolume)?;
    for p in [from, to] {
        if !finite(p) || sampler.at(grid.to_voxel(p)).is_none() {
            return Err(CentrelineError::PointOutside);
        }
    }
    let range = match options.range {
        Some(r) => r.map(f64::from),
        None => find_range(&grid, &sampler, [from, to], options.dark)?,
    };
    let search = Search {
        dims: volume.dims.map(|n| n as usize),
        grid,
        sampler,
        low: range[0],
        high: range[1],
        cancelled,
    };
    let (a, b) = (search.nearest_voxel(from), search.nearest_voxel(to));
    if a == b {
        return Err(CentrelineError::SamePlace);
    }
    let inside = |p: Vec3, voxel| search.in_lumen(p) && search.voxel_in_lumen(voxel);
    if !inside(from, a) || !inside(to, b) {
        return Err(CentrelineError::NotInVessel);
    }
    let way = {
        let region = search.region(a, options.max_voxels as usize)?;
        if !region.has(b) {
            return Err(CentrelineError::NotConnected);
        }
        search.way(&region, a, b)?
    };
    let rough: Vec<Vec3> = way.iter().map(|v| search.patient(*v)).collect();
    drop(way);

    let mut arcs = vec![0.0];
    for w in rough.windows(2) {
        arcs.push(arcs[arcs.len() - 1] + length(sub(w[1], w[0])));
    }
    let whole = arcs[arcs.len() - 1];
    // Direction over a few millimetres, because single steps go only 26 ways.
    let side = search.grid.smallest_voxel_side();
    let reach = (3.0 * side).max(3.0);
    let near = |arc: f64| {
        let i = arcs.partition_point(|a| *a < arc);
        rough[i.min(rough.len() - 1)]
    };
    let direction = |arc: f64| unit(sub(near(arc + reach), near(arc - reach)));
    let least_step = whole / (MAX_POINTS as f64 / 2.0);
    let (mut points, mut arc) = (Vec::new(), 0.0);
    loop {
        let start = near(arc);
        let (middle, radius) = match direction(arc) {
            Some(d) => search.middle(start, d),
            None => (start, side),
        };
        // Points that came to lie at one place would give a kink.
        let ahead = |last: &Vec3| length(sub(middle, *last)) > side;
        if points.last().is_none_or(ahead) {
            points.push(middle);
        }
        if arc >= whole {
            break;
        }
        // About a radius apart: close enough to follow a bend, far enough to be smooth.
        let step = radius.clamp(2.0, 6.0).max(least_step);
        arc += step;
        if arc + step / 2.0 > whole {
            arc = whole;
        }
        if (search.cancelled)() {
            return Err(CentrelineError::Cancelled);
        }
    }
    let smooth = |points: &[Vec3]| match Path::new(points, None) {
        Ok(path) => Ok(path),
        Err(PathError::TooFewPoints) => Err(CentrelineError::SamePlace),
        Err(_) => Err(CentrelineError::LeavesVessel),
    };
    let mut path = smooth(&points)?;
    // The rough way is not quite along the vessel, above all at the ends. The smooth path is
    // better, so it gives better planes across. The ends are always those through the points
    // of the user.
    let gap = side.max(1.0);
    for _ in 0..3 {
        let last = points.len() - 1;
        let mut placed = Vec::with_capacity(points.len());
        for (i, p) in points.iter().enumerate() {
            search.check(0)?;
            let tangent = path.at(path.arc_of_point(i).unwrap_or(0.0)).tangent;
            let start = match i {
                0 => from,
                i if i == last => to,
                _ => *p,
            };
            let middle = if search.in_lumen(start) {
                search.middle(start, tangent).0
            } else {
                start
            };
            placed.push((middle, tangent));
        }
        // Moving may have brought a point beside or behind its neighbour, or beyond an end,
        // which would be a kink. The ends stay.
        let (end, end_tangent) = placed[last];
        points.clear();
        points.push(placed[0].0);
        for (p, tangent) in &placed[1..last] {
            let before = points[points.len() - 1];
            if dot(sub(*p, before), *tangent) > gap {
                points.push(*p);
            }
        }
        while points.len() > 1 && dot(sub(end, points[points.len() - 1]), end_tangent) < gap {
            points.pop();
        }
        points.push(end);
        path = smooth(&points)?;
    }
    let checks = (path.end() / (side / 4.0)).ceil().max(1.0) as usize;
    for i in 0..=checks {
        search.check(i)?;
        let p = path.at(path.end() * i as f64 / checks as f64).point;
        if !search.in_lumen(p) {
            return Err(CentrelineError::LeavesVessel);
        }
    }
    Ok(Centreline {
        points,
        path,
        range: [search.low as f32, search.high as f32],
    })
}
