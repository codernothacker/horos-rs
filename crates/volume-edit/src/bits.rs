use crate::{EditError, VoxelBox};

/// Where the voxels of a volume are in a list of words. Every row starts with a new word, so
/// that rows and slices can be worked on by themselves.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Grid {
    pub dims: [u32; 3],
    pub row_words: usize,
    pub slice_words: usize,
    pub words: usize,
    /// The bits in use of the last word of a row.
    pub last: u64,
}

impl Grid {
    pub fn new(dims: [u32; 3]) -> Option<Self> {
        let row_words = dims[0].div_ceil(64) as usize;
        let slice_words = row_words.checked_mul(dims[1] as usize)?;
        let words = slice_words.checked_mul(dims[2] as usize)?;
        // So that the number of a bit fits, too.
        words.checked_mul(64)?;
        Some(Self {
            dims,
            row_words,
            slice_words,
            words,
            last: u64::MAX >> ((64 - dims[0] % 64) % 64),
        })
    }

    pub fn row(&self, y: u32, z: u32) -> usize {
        self.slice_words * z as usize + self.row_words * y as usize
    }

    pub fn contains(&self, [x, y, z]: [u32; 3]) -> bool {
        x < self.dims[0] && y < self.dims[1] && z < self.dims[2]
    }
}

/// `vec![0; n]` that returns an error instead of aborting.
pub(crate) fn zeros<T: Clone + Default>(n: usize) -> Result<Vec<T>, EditError> {
    let mut v = Vec::new();
    v.try_reserve_exact(n).map_err(|_| EditError::OutOfMemory)?;
    v.resize(n, T::default());
    Ok(v)
}

pub(crate) fn get(row: &[u64], x: u32) -> bool {
    row[x as usize / 64] >> (x % 64) & 1 != 0
}

/// Calls `f` with the number of every bit that is set.
pub(crate) fn for_each_bit(row: &[u64], mut f: impl FnMut(usize)) {
    for (i, &word) in row.iter().enumerate() {
        let mut word = word;
        while word != 0 {
            f(i * 64 + word.trailing_zeros() as usize);
            word &= word - 1;
        }
    }
}

/// How many bits are set, and the box around them.
pub(crate) fn measure(grid: &Grid, words: &[u64]) -> (u64, VoxelBox) {
    let mut count = 0;
    let mut around: Option<VoxelBox> = None;
    for (i, row) in words.chunks_exact(grid.row_words.max(1)).enumerate() {
        let Some(first) = row.iter().position(|w| *w != 0) else {
            continue;
        };
        let last = row.iter().rposition(|w| *w != 0).unwrap_or(first);
        count += row.iter().map(|w| u64::from(w.count_ones())).sum::<u64>();
        let x0 = first as u32 * 64 + row[first].trailing_zeros();
        let x1 = last as u32 * 64 + 64 - row[last].leading_zeros();
        let (y, z) = (i as u32 % grid.dims[1], i as u32 / grid.dims[1]);
        around = Some(match around {
            None => [x0..x1, y..y + 1, z..z + 1],
            Some([x, ys, zs]) => [
                x.start.min(x0)..x.end.max(x1),
                ys.start.min(y)..ys.end.max(y + 1),
                zs.start..z + 1,
            ],
        });
    }
    (count, around.unwrap_or([0..0, 0..0, 0..0]))
}

/// Adds the neighbours on both sides along an axis.
pub(crate) fn widen(grid: &Grid, words: &mut [u64], axis: usize) -> Result<(), EditError> {
    match axis {
        0 => {
            for row in words.chunks_exact_mut(grid.row_words) {
                let mut before = 0;
                for i in 0..row.len() {
                    let now = row[i];
                    let after = row.get(i + 1).copied().unwrap_or(0);
                    row[i] |= now << 1 | now >> 1 | before >> 63 | after << 63;
                    before = now;
                }
                row[grid.row_words - 1] &= grid.last;
            }
        }
        1 => {
            let mut buffers = [zeros(grid.row_words)?, zeros(grid.row_words)?];
            for slice in words.chunks_exact_mut(grid.slice_words) {
                spread(slice, grid.row_words, &mut buffers);
            }
        }
        _ => {
            let mut buffers = [zeros(grid.slice_words)?, zeros(grid.slice_words)?];
            spread(words, grid.slice_words, &mut buffers);
        }
    }
    Ok(())
}

/// Adds to every part of `size` words the one before and the one after it.
fn spread(words: &mut [u64], size: usize, [before, now]: &mut [Vec<u64>; 2]) {
    before.fill(0);
    for start in (0..words.len()).step_by(size) {
        now.copy_from_slice(&words[start..start + size]);
        for i in 0..size {
            let after = words.get(start + size + i).copied().unwrap_or(0);
            words[start + i] |= before[i] | after;
        }
        std::mem::swap(before, now);
    }
}
