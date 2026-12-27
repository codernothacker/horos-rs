//! Which parts of a volume a volume rendering can leave out, because nothing in them is seen.
//!
//! A volume is cut into blocks, and for each the smallest and the largest value that a sample in
//! it can have are kept in main memory. With the opacities of a picture that gives one bit for
//! each block. They are in a uniform buffer, as every place for a texture can be taken.

use crate::{ScalarFormat, VolumeShape};
use std::sync::{Arc, Mutex, PoisonError};

/// Of the buffer, which every adapter allows.
pub(crate) const WORDS: usize = 16384;
const MOST: u64 = 32 * WORDS as u64;

/// Voxels of the smallest blocks per axis, as a power of two.
const SMALLEST: u32 = 3;

#[derive(Debug)]
pub(crate) struct Blocks {
    dims: [u32; 3],
    /// Voxels of a block per axis, as a power of two.
    pub(crate) shift: u32,
    pub(crate) grid: [u32; 3],
    /// The smallest and largest value, x first. That of a voxel at a border counts on both
    /// sides, as samples between two voxels belong to the block of the first one.
    ranges: Vec<[f32; 2]>,
    /// The smallest and the largest value of each column of voxels in the slices of the present
    /// blocks: the rows of one block after those of the other. Whole rows are done at once.
    low: Vec<f32>,
    high: Vec<f32>,
    /// For the last curve, as a volume is mostly turned with the same one.
    last: Mutex<Option<(Curve, Arc<Vec<u32>>)>>,
}

/// All of a table that decides about the bits: what of it is clear, and where it is.
#[derive(Debug, PartialEq)]
struct Curve {
    before: Vec<u32>,
    first: f32,
    scale: f32,
}

const NOTHING: [f32; 2] = [f32::INFINITY, f32::NEG_INFINITY];

fn joined(a: [f32; 2], b: [f32; 2]) -> [f32; 2] {
    [a[0].min(b[0]), a[1].max(b[1])]
}

impl Blocks {
    pub(crate) fn new(shape: &VolumeShape) -> Self {
        let dims = shape.dims;
        let grid = |shift: u32| dims.map(|n| n.div_ceil(1 << shift));
        let count = |shift| grid(shift).iter().map(|n| u64::from(*n)).product::<u64>();
        let shift = (SMALLEST..32).find(|s| count(*s) <= MOST).unwrap_or(31);
        Self {
            dims,
            shift,
            grid: grid(shift),
            ranges: vec![NOTHING; count(shift) as usize],
            low: Vec::new(),
            high: Vec::new(),
            last: Mutex::default(),
        }
    }

    /// Whole slices from `first` on, which have to come in their order.
    pub(crate) fn add(&mut self, first: u32, voxels: &[f32]) {
        let [nx, ny, nz] = self.dims.map(|n| n as usize);
        let side = 1usize << self.shift;
        for (z, slice) in (first as usize..).zip(voxels.chunks_exact(nx * ny)) {
            if z > 0 && z.is_multiple_of(side) {
                self.take(slice);
                self.close(z / side - 1);
            }
            self.take(slice);
            if z + 1 == nz {
                self.close(z / side);
                (self.low, self.high) = Default::default();
            }
        }
    }

    fn take(&mut self, slice: &[f32]) {
        let nx = self.dims[0] as usize;
        let all = nx * self.grid[1] as usize;
        self.low.resize(all, NOTHING[0]);
        self.high.resize(all, NOTHING[1]);
        for (y, row) in slice.chunks_exact(nx).enumerate() {
            for block in sharing(y, 1 << self.shift) {
                let place = block * nx..(block + 1) * nx;
                let both = self.low[place.clone()]
                    .iter_mut()
                    .zip(&mut self.high[place]);
                for ((low, high), v) in both.zip(row) {
                    // Written so that several are done at once.
                    *low = if *v < *low { *v } else { *low };
                    *high = if *v > *high { *v } else { *high };
                }
            }
        }
    }

    /// All slices of these blocks have come.
    fn close(&mut self, z: usize) {
        let [nx, gx, gy] = [self.dims[0], self.grid[0], self.grid[1]].map(|n| n as usize);
        let side = 1usize << self.shift;
        let ranges = &mut self.ranges[z * gx * gy..][..gx * gy];
        for (i, range) in ranges.iter_mut().enumerate() {
            let (x, row) = (i % gx * side, i / gx * nx);
            let place = row + x..row + (x + side + 1).min(nx);
            let low = self.low[place.clone()].iter();
            let high = self.high[place].iter();
            *range = [
                low.copied().fold(NOTHING[0], f32::min),
                high.copied().fold(NOTHING[1], f32::max),
            ];
        }
        self.low.fill(NOTHING[0]);
        self.high.fill(NOTHING[1]);
    }

    /// As the texture has them.
    pub(crate) fn stored(mut self, format: ScalarFormat) -> Self {
        if format == ScalarFormat::R16Float {
            // More than the distance to the next number: the graphics card may round either way.
            let step = |v: f32| {
                v.abs() * f32::from(half::f16::EPSILON) + f32::from(half::f16::MIN_POSITIVE)
            };
            for [low, high] in &mut self.ranges {
                *low -= step(*low);
                *high += step(*high);
            }
        }
        self
    }

    /// Smallest and largest value of all.
    pub(crate) fn range(&self) -> [f32; 2] {
        self.ranges.iter().copied().fold(NOTHING, joined)
    }

    /// One bit for each block, which is 0 where the table is clear for all values that a sample
    /// in it can have. The table is that of the shader, with its first value and its entries per
    /// value.
    pub(crate) fn seen(&self, table: &[[f32; 4]], first: f32, scale: f32) -> Arc<Vec<u32>> {
        // How many entries before each one are not clear.
        let mut before = vec![0u32; table.len() + 1];
        for (i, entry) in table.iter().enumerate() {
            before[i + 1] = before[i] + u32::from(entry[3] > 0.0);
        }
        let curve = Curve {
            before,
            first,
            scale,
        };
        let mut kept = self.last.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((_, bits)) = kept.as_ref().filter(|(c, _)| *c == curve) {
            return Arc::clone(bits);
        }
        let bits = Arc::new(self.bits(&curve));
        *kept = Some((curve, Arc::clone(&bits)));
        bits
    }

    fn bits(&self, curve: &Curve) -> Vec<u32> {
        let Curve {
            before,
            first,
            scale,
        } = curve;
        let last = before.len() - 2;
        let mut bits = everything();
        for (i, [low, high]) in self.ranges.iter().enumerate() {
            // Whatever is rounded, in a value mixed from eight, and then in its place.
            let error = low.abs().max(high.abs()) * 2e-6;
            let at = |v: f32| (v - *first) * *scale;
            let (from, to) = (at(low - error) - 0.01, at(high + error) + 0.01);
            // A sample is mixed from two entries, or is the first or the last one.
            let from = (from.max(0.0) as usize).min(last);
            let to = if to <= 0.0 {
                0
            } else {
                (to as usize + 1).min(last)
            };
            // Also where a value is no number.
            let clear = low <= high && before[to + 1] == before[from];
            if clear {
                bits[i / 32] &= !(1 << (i % 32));
            }
        }
        bits
    }
}

/// The blocks that a voxel counts for.
fn sharing(at: usize, side: usize) -> std::ops::RangeInclusive<usize> {
    let block = at / side;
    let before = block - usize::from(block > 0 && at.is_multiple_of(side));
    before..=block
}

/// Whether a block shows something.
pub(crate) fn is_set(bits: &[u32], block: usize) -> bool {
    bits[block / 32] >> (block % 32) & 1 == 1
}

/// For a picture that leaves out nothing.
pub(crate) fn everything() -> Vec<u32> {
    vec![u32::MAX; WORDS]
}

#[cfg(test)]
mod tests {
    use super::*;
    use viewer_types::PlaneGeometry;

    fn shape(dims: [u32; 3]) -> VolumeShape {
        VolumeShape {
            dims,
            first_slice: PlaneGeometry {
                origin: [0.0; 3],
                row_dir: [1.0, 0.0, 0.0],
                col_dir: [0.0, 1.0, 0.0],
                col_spacing: 1.0,
                row_spacing: 1.0,
            },
            slice_step: [0.0, 0.0, 1.0],
        }
    }

    /// From one seed, always the same ones.
    fn values(count: usize) -> Vec<f32> {
        let mut state = 7u32;
        let mut next = || {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (state >> 16) as f32 / 16.0 - 2048.0
        };
        (0..count).map(|_| next()).collect()
    }

    /// Against every voxel that a sample in a block can touch, one after the other.
    #[test]
    fn a_block_knows_all_values_of_its_samples() {
        for dims in [[1, 1, 1], [8, 9, 17], [21, 16, 3], [40, 7, 25]] {
            let [nx, ny, nz] = dims.map(|n| n as usize);
            let voxels = values(nx * ny * nz);
            let mut blocks = Blocks::new(&shape(dims));
            // In parts, as they are read.
            for (i, slices) in voxels.chunks(3 * nx * ny).enumerate() {
                blocks.add(3 * i as u32, slices);
            }
            for (i, range) in blocks.ranges.iter().enumerate() {
                let [gx, gy, _] = blocks.grid.map(|n| n as usize);
                let at = [i % gx, i / gx % gy, i / (gx * gy)];
                let inside = |k: usize, v: usize| (at[k] * 8..=at[k] * 8 + 8).contains(&v);
                let mine = voxels.iter().enumerate().filter(|(j, _)| {
                    inside(0, j % nx) && inside(1, j / nx % ny) && inside(2, j / (nx * ny))
                });
                let mine: Vec<f32> = mine.map(|(_, v)| *v).collect();
                let low = mine.iter().copied().fold(f32::INFINITY, f32::min);
                let high = mine.iter().copied().fold(f32::NEG_INFINITY, f32::max);
                assert_eq!(*range, [low, high], "{dims:?} {at:?}");
            }
            let all = voxels.iter().copied();
            let low = all.clone().fold(f32::INFINITY, f32::min);
            assert_eq!(blocks.range(), [low, all.fold(f32::NEG_INFINITY, f32::max)]);
        }
    }

    #[test]
    #[ignore = "prints times; run alone"]
    fn what_blocks_cost() {
        let dims = [512, 512, 323];
        let voxels = values(dims.iter().product::<u32>() as usize);
        let mut blocks = Blocks::new(&shape(dims));
        let started = std::time::Instant::now();
        blocks.add(0, &voxels);
        let made = started.elapsed();
        let table: Vec<_> = (0..1024)
            .map(|i| [0.0, 0.0, 0.0, i as f32 - 500.0])
            .collect();
        let started = std::time::Instant::now();
        let seen: u32 = (0..100)
            .map(|i| blocks.seen(&table, i as f32, 0.3)[0])
            .fold(0, |a, b| a ^ b);
        let bits = started.elapsed() / 100;
        eprintln!("made in {made:.1?}, looked at in {bits:.1?} ({seen})");
    }

    #[test]
    fn large_volumes_have_larger_blocks() {
        let of = |dims| {
            let blocks = Blocks::new(&shape(dims));
            assert!(blocks.ranges.len() <= 32 * WORDS);
            (blocks.shift, blocks.grid)
        };
        assert_eq!(of([512, 512, 600]), (3, [64, 64, 75]));
        assert_eq!(of([512, 512, 1024]), (3, [64, 64, 128]));
        assert_eq!(of([512, 512, 1025]), (4, [32, 32, 65]));
        assert_eq!(of([2048, 2048, 2048]), (5, [64, 64, 64]));
    }

    /// Opacity from the entry 512 on, which is at 512: so a sample shows something from 511 on.
    /// What rounding could do counts, and what is beyond the table has the value of its end.
    #[test]
    fn a_block_is_left_out_only_when_all_of_it_is_clear() {
        let table: Vec<_> = (0..1024)
            .map(|i| [1.0, 1.0, 1.0, if i < 512 { 0.0 } else { 0.5 }])
            .collect();
        let seen = |low: f32, high: f32| {
            let mut blocks = Blocks::new(&shape([16, 8, 8]));
            blocks.ranges = vec![[low, high], [0.0, 0.0]];
            let bits = blocks.seen(&table, 0.0, 1.0);
            assert_eq!(bits.len(), WORDS);
            assert_eq!(bits[0] & 2, 0, "the other one is clear");
            bits[0] & 1 == 1
        };
        // The bits are kept for the last curve, and for no other one.
        let blocks = Blocks::new(&shape([8; 3]));
        let blocks = Blocks {
            ranges: vec![[0.0, 600.0]],
            ..blocks
        };
        let bit = |first, scale| blocks.seen(&table, first, scale)[0] & 1;
        assert_eq!([bit(0.0, 1.0), bit(0.0, 1.0), bit(200.0, 1.0)], [1, 1, 0]);
        assert_eq!([bit(0.0, 0.5), bit(0.0, 1.0)], [0, 1]);
        assert!(!seen(-1000.0, 510.9));
        assert!(!seen(-1000.0, -5.0));
        assert!(seen(-1000.0, 510.995));
        assert!(seen(-1000.0, 511.0));
        assert!(seen(-1000.0, 511.1));
        assert!(seen(600.0, 5000.0));
        assert!(seen(5000.0, 6000.0));
        // A sudden change: the table has no width, and what is below it is clear.
        let step = [[1.0, 1.0, 1.0, 0.0], [1.0; 4]];
        let mut blocks = Blocks::new(&shape([16, 8, 8]));
        blocks.ranges = vec![[0.0, 499.0], [0.0, 500.0]];
        assert_eq!(blocks.seen(&step, 500.0, 2e6)[0] & 3, 2);
        // No number says nothing.
        assert!(seen(f32::INFINITY, f32::NEG_INFINITY));
    }
}
