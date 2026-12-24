use crate::bits::{for_each_bit, get, measure, widen, zeros};
use crate::grow::{Field, GrowError, Options, Region, grow};
use crate::work::{Callback, Stage, each_part, report};
use crate::{Change, EditError, VolumeEdit, VoxelBox};
use std::ops::ControlFlow;
use viewer_types::Volume;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// Bone removal.
    Remove,
    /// Hides everything else.
    KeepOnly,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PickOptions {
    /// `max_bytes` is for the whole call without the [`Change`]. When something is hidden,
    /// the shown part of the volume is copied, with 4 bytes per voxel.
    pub grow: Options,
    /// Voxels to add on both sides along columns, rows and slices, together also diagonally.
    /// The picture interpolates between a shown voxel and hidden neighbours, so with less than
    /// one voxel a bright rim stays around removed bone.
    pub widen: [u32; 3],
    /// Leaves voxels out of the margin that satisfy the criterion but are not connected, such
    /// as a contrast vessel beside the bone. Specks of noise in the margin then stay, too.
    pub spare_others: bool,
    /// Stops with [`EditError::OverLimit`] when the connected part, without the margin, gets
    /// larger: the usual sign that it has grown from bone into vessels.
    pub max_ml: Option<f64>,
    pub action: Action,
}

impl PickOptions {
    /// Removes what is found and one voxel around it, with at most 2 GiB and no limit in ml.
    pub fn new(criterion: crate::grow::Criterion) -> Self {
        Self {
            grow: Options {
                max_bytes: 2 << 30,
                ..Options::new(criterion)
            },
            widen: [1; 3],
            spare_others: false,
            max_ml: None,
            action: Action::Remove,
        }
    }
}

/// What [`VolumeEdit::pick`] found. Show it before applying the change.
#[derive(Debug)]
pub struct Picked {
    pub change: Change,
    /// The connected part, without the margin.
    pub voxels: u64,
    pub ml: f64,
    /// The smallest and largest value that was accepted.
    pub range: [f64; 2],
    /// Shown voxels in the margin that satisfy the criterion but are not connected. More than
    /// a few are a sign that the margin reaches another bone or a vessel.
    pub others: u64,
}

impl VolumeEdit {
    /// Finds what is connected to a voxel. Hidden voxels do not connect.
    pub fn pick(
        &self,
        volume: &Volume,
        seed: [u32; 3],
        options: &PickOptions,
        progress: Callback<'_>,
    ) -> Result<Picked, EditError> {
        self.expect(volume)?;
        let grid = self.grid;
        if !grid.contains(seed) {
            return Err(GrowError::SeedOutside.into());
        }
        if !self.is_shown(seed) {
            return Err(EditError::SeedHidden);
        }
        if options.max_ml.is_some_and(|v| v.is_nan() || v < 0.0) {
            return Err(EditError::InvalidLimit);
        }
        report(progress, Stage::Preparing, 0, 1)?;
        // Two more sets of bits are needed after growing.
        let limit = options.grow.max_bytes;
        let too_large = EditError::Grow(GrowError::TooLarge { limit });
        let sets = 2 * 8 * grid.words as u64;
        let mut left = limit.checked_sub(sets).ok_or(too_large.clone())?;

        let copy;
        let (field, first) = if self.hidden_voxels() == 0 {
            (Field::of_volume(volume)?, [0; 3])
        } else {
            let (_, around) = measure(&grid, &self.shown);
            let size = 4 * around.iter().map(|r| r.len() as u64).product::<u64>();
            left = left.checked_sub(size).ok_or(too_large)?;
            copy = self.shown_values(volume, &around, progress)?;
            let dims = around.clone().map(|r| r.end - r.start);
            (Field::new(dims, &copy)?, around.map(|r| r.start))
        };

        let max = options.max_ml.map(|ml| (ml / self.voxel_ml) as u64);
        let mut over = false;
        let from: [u32; 3] = std::array::from_fn(|i| seed[i] - first[i]);
        let grow_options = Options {
            max_bytes: left,
            ..options.grow
        };
        let found = grow(field, from, &grow_options, &mut |p| {
            over = max.is_some_and(|max| p.found > max);
            if over {
                return ControlFlow::Break(());
            }
            report(progress, Stage::Growing, p.found, p.total)
                .map_or(ControlFlow::Break(()), ControlFlow::Continue)
        });
        let region = match found {
            Err(GrowError::Cancelled) if over => {
                return Err(EditError::OverLimit {
                    ml: options.max_ml.unwrap_or_default(),
                });
            }
            Err(GrowError::Cancelled) => return Err(EditError::Cancelled),
            Err(GrowError::TooLarge { .. }) => return Err(GrowError::TooLarge { limit }.into()),
            other => other?,
        };
        self.picked(volume, &region, first, options, progress)
    }

    /// The values in a box, NaN where hidden.
    fn shown_values(
        &self,
        volume: &Volume,
        [xs, ys, zs]: &VoxelBox,
        progress: Callback<'_>,
    ) -> Result<Vec<f32>, EditError> {
        let mut values = zeros::<f32>(xs.len() * ys.len() * zs.len())?;
        let stage = Stage::Preparing;
        each_part(
            &mut values,
            xs.len() * ys.len(),
            stage,
            progress,
            |z, out| {
                for (y, out) in out.chunks_exact_mut(xs.len()).enumerate() {
                    let (y, z) = (ys.start + y as u32, zs.start + z as u32);
                    let row = self.value_row(y, z);
                    out.copy_from_slice(
                        &volume.voxels[row + xs.start as usize..row + xs.end as usize],
                    );
                    let shown = self.row(y, z);
                    for (x, v) in xs.clone().zip(out) {
                        if !get(shown, x) {
                            *v = f32::NAN;
                        }
                    }
                }
            },
        )?;
        Ok(values)
    }

    fn picked(
        &self,
        volume: &Volume,
        region: &Region,
        first: [u32; 3],
        options: &PickOptions,
        progress: Callback<'_>,
    ) -> Result<Picked, EditError> {
        let grid = self.grid;
        let found = |x: u32, y: u32, z: u32| {
            let inside = |v: u32, i: usize| v.checked_sub(first[i]);
            matches!(
                (inside(x, 0), inside(y, 1), inside(z, 2)),
                (Some(x), Some(y), Some(z)) if region.contains(x, y, z)
            )
        };
        let [xs, ys, zs]: VoxelBox = std::array::from_fn(|i| {
            let [low, high] = region.bounds()[i];
            first[i] + low..first[i] + high + 1
        });
        let mut bits = self.empty_bits()?;
        let stage = Stage::Marking;
        each_part(&mut bits, grid.slice_words, stage, progress, |z, out| {
            let z = z as u32;
            if !zs.contains(&z) {
                return;
            }
            for y in ys.clone() {
                let row = &mut out[grid.row_words * y as usize..];
                for x in xs.clone() {
                    row[x as usize / 64] |= u64::from(found(x, y, z)) << (x % 64);
                }
            }
        })?;

        // More than the size of the volume has no further effect.
        let widen_by: [u32; 3] = std::array::from_fn(|i| options.widen[i].min(grid.dims[i] - 1));
        let total = widen_by.iter().copied().map(u64::from).sum();
        let mut done = 0;
        for (axis, n) in widen_by.into_iter().enumerate() {
            for _ in 0..n {
                report(progress, Stage::Widening, done, total)?;
                widen(&grid, &mut bits, axis)?;
                done += 1;
            }
        }

        let [low, high] = region.range();
        let others = std::sync::atomic::AtomicU64::new(0);
        each_part(&mut bits, grid.slice_words, stage, progress, |z, out| {
            let mut count = 0;
            for (y, out) in out.chunks_exact_mut(grid.row_words).enumerate() {
                let (y, z) = (y as u32, z as u32);
                let shown = self.row(y, z);
                out.iter_mut().zip(shown).for_each(|(o, s)| *o &= s);
                if total > 0 {
                    let values = self.value_row(y, z);
                    let mut spared = out.to_vec();
                    for_each_bit(out, |x| {
                        let v = f64::from(volume.voxels[values + x]);
                        if low <= v && v <= high && v.is_finite() && !found(x as u32, y, z) {
                            count += 1;
                            spared[x / 64] &= !(1 << (x % 64));
                        }
                    });
                    if options.spare_others {
                        out.copy_from_slice(&spared);
                    }
                }
                if options.action == Action::KeepOnly {
                    out.iter_mut().zip(shown).for_each(|(o, s)| *o = s & !*o);
                }
            }
            others.fetch_add(count, std::sync::atomic::Ordering::Relaxed);
        })?;
        Ok(Picked {
            change: self.change(&bits, true)?,
            voxels: region.count(),
            ml: region.count() as f64 * self.voxel_ml,
            range: region.range(),
            others: others.into_inner(),
        })
    }
}
