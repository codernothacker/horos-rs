//! The values of a curved image, on the CPU.

use std::num::NonZeroUsize;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;

use viewer_mpr::{Grid, MAX_SLAB_SAMPLES, SlabMode};
use viewer_types::{Vec3, Volume};

use crate::math::{along, sub};
use crate::view::CurvedView;

/// More threads gain little, because they wait for memory.
const MAX_THREADS: usize = 16;
/// Of a slab in a draft, unless the full image has fewer.
const FEWEST_SAMPLES: u32 = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ComputeError {
    #[error("cancelled")]
    Cancelled,
    #[error("the volume has no usable geometry, or not as many values as its size says")]
    BadVolume,
    #[error("not enough memory for the image")]
    OutOfMemory,
}

/// Values of the volume (not grey levels) with the view that they belong to, which says where
/// every pixel is in the patient and what can be measured. The type of the view is part of
/// the type of the image.
#[derive(Clone, Debug)]
pub struct CurvedImage<V> {
    view: V,
    values: Vec<f32>,
    covered: Vec<bool>,
    outside: usize,
    samples: u32,
}

impl<V: CurvedView> CurvedImage<V> {
    pub fn view(&self) -> &V {
        &self.view
    }

    /// Row by row. Pixels without a value hold the `outside` given to [`compute`].
    pub fn values(&self) -> &[f32] {
        &self.values
    }

    /// `None` where the volume does not reach, and out of the image.
    pub fn value(&self, column: u32, row: u32) -> Option<f32> {
        let [columns, rows] = self.view.size();
        if column >= columns || row >= rows {
            return None;
        }
        let i = row as usize * columns as usize + column as usize;
        self.covered[i].then(|| self.values[i])
    }

    /// Pixels where the volume does not reach. When it is all of them, the path is not in the
    /// volume.
    pub fn pixels_outside(&self) -> usize {
        self.outside
    }

    /// Samples through the slab of every pixel.
    pub fn slab_samples(&self) -> u32 {
        self.samples
    }
}

/// Trilinear, with the same support as the reslicer: up to half a voxel beyond the outermost
/// centres.
pub(crate) struct Sampler<'a> {
    pub voxels: &'a [f32],
    dims: [usize; 3],
    /// Highest index on every axis.
    last: [f64; 3],
}

impl<'a> Sampler<'a> {
    /// `None` when the volume has not as many values as its size says.
    pub fn new(volume: &'a Volume) -> Option<Self> {
        let dims = volume.dims.map(|n| n as usize);
        let expected = dims.iter().try_fold(1usize, |n, d| n.checked_mul(*d));
        (expected == Some(volume.voxels.len()) && !dims.contains(&0)).then(|| Self {
            voxels: &volume.voxels,
            dims,
            last: dims.map(|n| n as f64 - 1.0),
        })
    }

    /// `v` is in voxels. `None` out of the volume.
    pub fn at(&self, v: Vec3) -> Option<f64> {
        let mut low = [0usize; 3];
        let mut high = [0usize; 3];
        let mut part = [0.0; 3];
        for i in 0..3 {
            // Also false for NaN.
            if !(v[i] >= -0.5 && v[i] <= self.last[i] + 0.5) {
                return None;
            }
            let at = v[i].clamp(0.0, self.last[i]);
            low[i] = at as usize;
            high[i] = (low[i] + 1).min(self.dims[i] - 1);
            part[i] = at - low[i] as f64;
        }
        let row = |y: usize, z: usize| {
            let start = self.dims[0] * (y + self.dims[1] * z);
            let a = f64::from(self.voxels[start + low[0]]);
            a + (f64::from(self.voxels[start + high[0]]) - a) * part[0]
        };
        let slice = |z: usize| {
            let a = row(low[1], z);
            a + (row(high[1], z) - a) * part[1]
        };
        let a = slice(low[2]);
        Some(a + (slice(high[2]) - a) * part[2])
    }
}

/// So many that no voxel is skipped, up to a limit of 1024.
fn slab_samples(grid: &Grid, thickness: f64, reduced: bool) -> u32 {
    if thickness <= 0.0 {
        return 1;
    }
    let steps = (thickness / grid.smallest_voxel_side() - 1e-9).ceil();
    let full = (steps.max(1.0) as u32)
        .saturating_add(1)
        .min(MAX_SLAB_SAMPLES);
    if reduced {
        (full / 2).max(full.min(FEWEST_SAMPLES))
    } else {
        full
    }
}

/// Computes the image of a view, on all processors, and returns when it is done. Call it on a
/// thread of your own.
///
/// `outside` is the value of pixels that the volume does not reach. `cancelled` is asked from
/// several threads before every row.
///
/// The image takes 5 bytes per pixel, with [`crate::MAX_PIXELS`] as the limit; other than that
/// only a few numbers per thread are held. Voxels that are not finite give pixels that are not;
/// a [`viewer_mpr::SeriesVolume`] has none.
pub fn compute<V: CurvedView + Clone>(
    view: &V,
    volume: &Volume,
    outside: f32,
    cancelled: &(dyn Fn() -> bool + Sync),
) -> Result<CurvedImage<V>, ComputeError> {
    let grid = Grid::of(volume).ok_or(ComputeError::BadVolume)?;
    let sampler = Sampler::new(volume).ok_or(ComputeError::BadVolume)?;
    let slab = view.slab();
    let samples = slab_samples(&grid, slab.thickness, view.sheet().reduced);
    let [columns, rows] = view.size().map(|n| n as usize);
    let pixels = columns * rows;
    let mut values = Vec::new();
    let mut covered = Vec::new();
    values
        .try_reserve_exact(pixels)
        .map_err(|_| ComputeError::OutOfMemory)?;
    covered
        .try_reserve_exact(pixels)
        .map_err(|_| ComputeError::OutOfMemory)?;
    values.resize(pixels, outside);
    covered.resize(pixels, false);

    let pixel = view.mm_per_pixel();
    let origin = grid.to_voxel([0.0; 3]);
    let direction = |v: Vec3, k: f64| sub(grid.to_voxel(v.map(|x| x * k)), origin);
    let fill = |row: usize, values: &mut [f32], covered: &mut [bool]| {
        let line = view.line(row as f64);
        let step = direction(line.across, pixel);
        let (first, through) = if samples > 1 {
            let gap = slab.thickness / f64::from(samples - 1);
            (-slab.thickness / 2.0, direction(line.depth, gap))
        } else {
            (0.0, [0.0; 3])
        };
        let start = grid.to_voxel(along(line.origin, line.depth, first));
        for (column, (value, covered)) in values.iter_mut().zip(covered).enumerate() {
            let at = along(start, step, column as f64);
            let inside = (0..samples).filter_map(|k| sampler.at(along(at, through, f64::from(k))));
            let (mut count, mut result) = (0u32, 0.0f64);
            for v in inside {
                result = match slab.mode {
                    _ if count == 0 => v,
                    SlabMode::Mean => result + v,
                    SlabMode::Max => result.max(v),
                    SlabMode::Min => result.min(v),
                };
                count += 1;
            }
            if count > 0 {
                if slab.mode == SlabMode::Mean {
                    result /= f64::from(count);
                }
                *value = result as f32;
                *covered = true;
            }
        }
    };

    let stopped = AtomicBool::new(false);
    let work = Mutex::new(
        values
            .chunks_mut(columns)
            .zip(covered.chunks_mut(columns))
            .enumerate(),
    );
    let run = || {
        loop {
            if stopped.load(Ordering::Relaxed) || cancelled() {
                stopped.store(true, Ordering::Relaxed);
                return;
            }
            let next = match work.lock() {
                Ok(mut work) => work.next(),
                Err(_) => return,
            };
            let Some((row, (values, covered))) = next else {
                return;
            };
            fill(row, values, covered);
        }
    };
    let threads = thread::available_parallelism()
        .map_or(1, NonZeroUsize::get)
        .min(MAX_THREADS)
        .min(rows);
    thread::scope(|scope| {
        for _ in 1..threads {
            // Without another thread this one does the work.
            let _ = thread::Builder::new()
                .name("cpr".into())
                .spawn_scoped(scope, run);
        }
        run();
    });
    if stopped.load(Ordering::Relaxed) {
        return Err(ComputeError::Cancelled);
    }
    Ok(CurvedImage {
        view: view.clone(),
        outside: covered.iter().filter(|c| !**c).count(),
        values,
        covered,
        samples,
    })
}
