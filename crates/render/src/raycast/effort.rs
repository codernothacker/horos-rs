//! How much work each part of a picture is, known before any of it is done.
//!
//! Rays that miss the volume, or go through parts of it that are clear, cost next to nothing. If
//! they counted like the others, the speed that an adapter shows would depend on where in a
//! picture it is, and would be wrong as soon as the curve or the crop box changes. So some rays
//! are followed through the blocks of the volume, on the processor.

use super::{Params, RayMode, RaycastJob, RenderError, SlabMode};
use crate::blocks::is_set;
use std::sync::Arc;

/// Parts of a picture from its top to its bottom, and rays in each. Blocks are 64 or fewer in a
/// slice of 512 by 512.
const BANDS: u32 = 64;
const RAYS: u32 = 24;

/// Of a ray through all of the volume with something everywhere: what a pixel costs that shows
/// nothing. More would make a nearly empty picture look like much work done in no time, and the
/// next one would get too much at once.
const LEAST: f64 = 0.01;

/// What passing through a clear block costs beside reading it.
const PASSING: f64 = 0.03;

/// What a ray for a maximum or minimum costs, compared with one that reads every sample as for a
/// mean: it leaves out the blocks that cannot change it. In a CT of the abdomen; there is no
/// other way to know it before. The speed that a maximum teaches is right for a mean by that.
const EXTREME: f64 = 0.4;

/// Of a picture of one job, whatever its size and the distance between its samples.
#[derive(Clone, Debug, PartialEq)]
pub struct Effort {
    /// Of the most that a ray can be, for each band. A guess: the rays between those that are
    /// followed can meet something else.
    shares: Arc<[f32]>,
    /// The same of the longest way that any ray of the picture has inside of the volume and of
    /// the crop box. No guess, so the limit of a submission is counted with it.
    longest: f64,
}

/// What a submission may have, in samples.
#[derive(Clone, Copy, Debug)]
pub(super) struct Most {
    /// As far as is known.
    pub(super) likely: u64,
    /// If something is everywhere that a ray can be.
    pub(super) surely: u64,
}

impl Effort {
    /// Samples of a pixel in this row, when there are `most` in the heaviest one.
    pub(super) fn of_row(&self, row: u32, height: u32, most: u64) -> f64 {
        let bands = self.shares.len();
        let band = (u64::from(row) * bands as u64 / u64::from(height.max(1))) as usize;
        most as f64 * f64::from(self.shares[band.min(bands - 1)])
    }

    /// So many of them have no more than `surely`, whatever their rays meet.
    pub(super) fn pixels(&self, most: u64, surely: u64) -> u32 {
        (surely as f64 / (most as f64 * self.longest).max(1e-3)) as u32
    }

    /// Of all rows from `from` on.
    pub(super) fn rest(&self, from: u32, [width, height]: [u32; 2], most: u64) -> f64 {
        let rows = (from..height).map(|row| self.of_row(row, height, most));
        rows.sum::<f64>() * f64::from(width)
    }

    /// The next `[x, y, width, height]` of a picture from the pixel at `next` on, with no more
    /// than it may have but at least one pixel: whole rows where possible. Also how many samples
    /// it is likely to have.
    pub(super) fn next_area(
        &self,
        size: [u32; 2],
        next: [u32; 2],
        most: u64,
        may: Most,
    ) -> ([u32; 4], u64) {
        let ([width, height], [x, y]) = (size, next);
        let surely = self.pixels(most, may.surely);
        let row = |y| self.of_row(y, height, most) * f64::from(width);
        let likely = may.likely as f64;
        if x == 0 && surely >= width && row(y) <= likely {
            let last = height.min(y.saturating_add(surely / width));
            let (mut sum, mut end) = (0.0, y);
            while end < last && sum + row(end) <= likely {
                sum += row(end);
                end += 1;
            }
            return ([0, y, width, end - y], sum as u64);
        }
        let each = self.of_row(y, height, most).max(1e-3);
        let pixels = ((likely / each) as u32).min(surely).clamp(1, width - x);
        ([x, y, pixels, 1], (each * f64::from(pixels)) as u64)
    }
}

fn plus(start: [f32; 3], t: f32, by: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|i| start[i] + t * by[i])
}

fn product(rows: &[[f32; 4]; 3], [x, y, z]: [f32; 3], w: f32) -> [f32; 3] {
    rows.map(|r| r[0] * x + r[1] * y + r[2] * z + r[3] * w)
}

/// As in the shader.
fn clip(start: [f32; 3], by: [f32; 3], low: [f32; 3], high: [f32; 3], part: &mut [f32; 2]) {
    for i in 0..3 {
        if by[i].abs() < 1e-7 {
            if start[i] < low[i] || start[i] > high[i] {
                *part = [1.0, 0.0];
                return;
            }
            continue;
        }
        let (a, b) = ((low[i] - start[i]) / by[i], (high[i] - start[i]) / by[i]);
        *part = [part[0].max(a.min(b)), part[1].min(a.max(b))];
    }
}

/// Of one ray, in mm.
#[derive(Clone, Copy, Default)]
struct Way {
    /// How long it is inside of the volume and of the crop box, and in blocks with something.
    inside: f32,
    found: f32,
    /// How long one in this direction can be inside.
    longest: f32,
}

fn follow(params: &Params, seen: &[u32], x: f32, y: f32) -> Way {
    let at = |[v, col, row]: [[f32; 4]; 3]| [0, 1, 2].map(|i| v[i] + x * col[i] + y * row[i]);
    let (start, direction) = (at(params.origin), at(params.ray));
    let size = direction.iter().map(|v| v * v).sum::<f32>().sqrt();
    let by = product(&params.inverse, direction.map(|v| v / size), 0.0);
    let box_by = product(&params.crop, by, 0.0);
    let across = |size: f32, by: f32| size / by.abs().max(1e-9);
    let longest = (0..3)
        .map(|i| across(params.dims[i] as f32, by[i]).min(across(2.0, box_by[i])))
        .fold(f32::INFINITY, f32::min);
    let mut part = [params.near, 1e9];
    let last = params.dims.map(|n| n as f32 - 0.5);
    clip(start, by, [-0.5; 3], last, &mut part);
    let box_start = product(&params.crop, start, 1.0);
    clip(box_start, box_by, [-1.0; 3], [1.0; 3], &mut part);
    let inside = part[1] - part[0];
    if inside.is_nan() || inside <= 0.0 {
        return Way {
            longest,
            ..Way::default()
        };
    }
    // From block to block along the axis on which it is fastest.
    let fastest = by.iter().fold(0.0, |a: f32, v| a.max(v.abs())).max(1e-7);
    let steps = (inside * fastest / (1u32 << params.block_shift) as f32).ceil();
    let steps = steps.clamp(1.0, 1024.0) as u32;
    let step = inside / steps as f32;
    let [gx, gy, _] = params.blocks;
    let mut found = 0;
    for i in 0..steps {
        let v = plus(start, part[0] + (i as f32 + 0.5) * step, by);
        let block: [i32; 3] = std::array::from_fn(|k| {
            (v[k].floor() as i32).clamp(0, params.dims[k] - 1) >> params.block_shift
        });
        let n = block[0] + gx * (block[1] + gy * block[2]);
        found += u32::from(is_set(seen, n as usize));
    }
    Way {
        inside,
        found: found as f32 * step,
        longest,
    }
}

impl RaycastJob<'_> {
    /// Takes some tenths of a millisecond. It stays the same for another [`super::Quality`].
    pub fn effort(&self) -> Result<Effort, RenderError> {
        let (params, table) = self.params([RAYS, BANDS], None)?;
        let seen = self.seen(&params, &table);
        let longest = self.longest().max(1e-9);
        let all = f64::from(self.cost());
        // The volume on top is read wherever it is, and bodies in all of the volume.
        let top = 2.0 * f64::from(u8::from(self.top.is_some())) / all;
        let solids = 2.0 * f64::from(u8::from(self.solids.is_some())) / all;
        let own = 1.0 - top - solids;
        let skips = matches!(self.mode, RayMode::Volume(_));
        let all_read = match self.mode {
            RayMode::Projection {
                mode: SlabMode::Max | SlabMode::Min,
                ..
            } => EXTREME,
            _ => 1.0,
        };
        let mut furthest = 0.0f64;
        let mut share = |band: u32| {
            let mut sum = [0.0; 2];
            for x in 0..RAYS {
                let way = follow(&params, &seen, x as f32, band as f32);
                sum = [sum[0] + way.inside, sum[1] + way.found];
                furthest = furthest.max(f64::from(way.longest));
            }
            let [inside, found] = sum.map(|v| f64::from(v) / f64::from(RAYS) / longest);
            let read = match skips {
                true => found + PASSING * (inside - found).max(0.0),
                false => inside * all_read,
            };
            (own * read + solids * inside + top).clamp(LEAST, 1.0) as f32
        };
        let shares = (0..BANDS).map(&mut share).collect();
        // With perspective the directions between those of the rays are nearly the same. The
        // volume on top can be longer than this one.
        let longest = match self.top {
            Some(_) => 1.0,
            None => (furthest / longest * 1.05).clamp(LEAST, 1.0),
        };
        Ok(Effort { shares, longest })
    }

    /// Of a picture of this size, as [`super::RaycastPasses`] counts them.
    pub fn samples(&self, size: [u32; 2], effort: &Effort) -> u64 {
        effort.rest(0, size, self.heaviest()) as u64
    }

    /// Samples of a pixel at most.
    pub(super) fn heaviest(&self) -> u64 {
        ((self.longest() / self.gap).ceil() as u64 + 1) * u64::from(self.cost())
    }
}

#[cfg(test)]
impl Effort {
    pub(super) fn longest_way(&self) -> f64 {
        self.longest
    }
}

/// The longest way in the volume of every ray of a picture, in mm.
#[cfg(test)]
pub(super) fn longest_of(job: &RaycastJob, size: [u32; 2]) -> f64 {
    let (params, table) = job.params(size, None).unwrap();
    let seen = job.seen(&params, &table);
    let pixels = (0..size[1]).flat_map(|y| (0..size[0]).map(move |x| (x, y)));
    let ways = pixels.map(|(x, y)| follow(&params, &seen, x as f32, y as f32).inside);
    f64::from(ways.fold(0.0, f32::max))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Areas cover every pixel once, have no more than they may, and add up to the whole.
    #[test]
    fn areas_have_equal_work_and_not_equal_size() {
        let shares: Vec<f32> = (0..64)
            .map(|i| if (20..40).contains(&i) { 0.5 } else { 0.05 })
            .collect();
        let effort = Effort {
            shares: shares.into(),
            longest: 0.8,
        };
        let size = [300, 200];
        for (likely, surely) in [
            (1, 1),
            (5_000, u64::MAX),
            (100_000, u64::MAX),
            (100_000, 200_000),
            (u64::MAX, 3_000_000),
            (u64::MAX, u64::MAX),
        ] {
            let (mut next, mut pixels, mut sum) = ([0, 0], 0, 0);
            let mut largest = 0;
            while next[1] < size[1] {
                let may = Most { likely, surely };
                let ([x, y, w, h], now) = effort.next_area(size, next, 100, may);
                assert_eq!([x, y], next);
                assert!(w * h == 1 || now <= likely, "{now} {likely}");
                assert!(w * h == 1 || u64::from(w * h) * 80 <= surely);
                assert!(w == size[0] || h == 1);
                pixels += w * h;
                sum += now;
                largest = largest.max(w * h);
                next = match x + w == size[0] {
                    true => [0, y + h],
                    false => [x + w, y],
                };
            }
            assert_eq!(pixels, size[0] * size[1]);
            let all = effort.rest(0, size, 100);
            if likely > 5_000 {
                assert!((sum as f64 / all - 1.0).abs() < 1e-2, "{sum} {all}");
            }
            // 100 000 samples are 66 light rows of 1500, and there are only 63 before the heavy
            // ones. But all of them could be heavy: then it is 8 rows of 24 000 at most.
            match surely {
                200_000 => assert_eq!(largest, 300 * 8),
                _ if likely == 100_000 => assert_eq!(largest, 300 * 63),
                _ => {}
            }
        }
    }

    /// As the program has it at most: blocks on every axis, all rays through the whole volume.
    #[test]
    #[ignore = "prints times; run alone"]
    fn what_following_rays_costs() {
        for (name, blocks) in [
            ("512 x 512 x 1024", [64, 64, 128]),
            ("largest", [81, 81, 79]),
        ] {
            let mut params: Params = bytemuck::Zeroable::zeroed();
            params.dims = blocks.map(|n| n * 8);
            (params.blocks, params.block_shift) = (blocks, 3);
            // From a corner to the other one, a little apart.
            params.origin[0] = [0.0; 4];
            params.origin[1] = [1.0, 0.0, 0.0, 0.0];
            params.ray[0] = [
                params.dims[0] as f32,
                params.dims[1] as f32,
                params.dims[2] as f32,
                0.0,
            ];
            params.ray[2] = [0.0, -1.0, 0.0, 0.0];
            for (i, row) in params.inverse.iter_mut().enumerate() {
                row[i] = 1.0;
            }
            params.near = 0.0;
            let seen = crate::blocks::everything();
            let started = std::time::Instant::now();
            let mut sum = 0.0;
            for _ in 0..100 {
                for (x, y) in (0..RAYS).flat_map(|x| (0..BANDS).map(move |y| (x, y))) {
                    sum += follow(&params, &seen, x as f32, y as f32).found;
                }
            }
            eprintln!(
                "{name}: {:.2?} for a picture ({sum:.0})",
                started.elapsed() / 100
            );
        }
    }
}
