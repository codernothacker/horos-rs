use crate::bits::{for_each_bit, get, widen};
use crate::crop::Seen;
use crate::grow::{Criterion, Field, GrowError, Options, Region, grow};
use crate::work::{Callback, Stage, each_part, report};
use crate::{Change, Crop, EditError, VolumeEdit};
use std::ops::ControlFlow;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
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
    /// `max_bytes` is for the whole call without the [`Change`].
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
    /// Give the crop box of the picture whenever it has one. What it does not show is then not
    /// there: nothing grows through it, and it does not change.
    pub crop: Option<Crop>,
}

impl PickOptions {
    /// Removes what is found and one voxel around it, with at most 1 GiB and no limit in ml.
    pub fn new(criterion: Criterion, crop: Option<Crop>) -> Self {
        Self {
            grow: Options::new(criterion),
            widen: [1; 3],
            spare_others: false,
            max_ml: None,
            action: Action::Remove,
            crop,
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
        if options.max_ml.is_some_and(|v| v.is_nan() || v < 0.0) {
            return Err(EditError::InvalidLimit);
        }
        // Two more sets of bits are needed after growing, and one for what can be seen.
        let limit = options.grow.max_bytes;
        let sets = (2 + u64::from(options.crop.is_some())) * 8 * grid.words as u64;
        let left = limit.checked_sub(sets);
        let left = left.ok_or(EditError::Grow(GrowError::TooLarge { limit }))?;

        let limited;
        let shown = match &options.crop {
            None => &self.shown[..],
            Some(crop) => {
                let seen = Seen::new(self, crop)?;
                let mut bits = self.empty_bits()?;
                let (stage, voxels) = (Stage::Marking, self.voxels());
                each_part(
                    &mut bits,
                    grid.slice_words,
                    voxels,
                    stage,
                    progress,
                    |z, out| {
                        for (y, out) in out.chunks_exact_mut(grid.row_words).enumerate() {
                            let (y, z) = (y as u32, z as u32);
                            out.copy_from_slice(self.row(y, z));
                            seen.limit(grid.dims[0], y, z, out);
                        }
                    },
                )?;
                limited = bits;
                &limited
            }
        };
        if !get(&shown[grid.row(seed[1], seed[2])..], seed[0]) {
            return Err(EditError::SeedHidden);
        }
        let mut field = Field::of_volume(volume)?;
        if self.hidden_voxels() > 0 || options.crop.is_some() {
            field = field.within(shown)?;
        }

        let max = options.max_ml.map(|ml| (ml / self.voxel_ml) as u64);
        let mut over = false;
        let grow_options = Options {
            max_bytes: left,
            ..options.grow
        };
        let found = grow(field, seed, &grow_options, &mut |p| {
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
        self.picked(volume, &region, shown, options, progress)
    }

    fn picked(
        &self,
        volume: &Volume,
        region: &Region,
        shown: &[u64],
        options: &PickOptions,
        progress: Callback<'_>,
    ) -> Result<Picked, EditError> {
        let grid = self.grid;
        let mut bits = self.empty_bits()?;
        for (i, row) in bits.chunks_exact_mut(grid.row_words).enumerate() {
            row.copy_from_slice(region.row(i as u32 % grid.dims[1], i as u32 / grid.dims[1]));
        }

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
        let others = AtomicU64::new(0);
        let (stage, voxels) = (Stage::Marking, self.voxels());
        each_part(
            &mut bits,
            grid.slice_words,
            voxels,
            stage,
            progress,
            |z, out| {
                let mut count = 0;
                for (y, out) in out.chunks_exact_mut(grid.row_words).enumerate() {
                    let (y, z) = (y as u32, z as u32);
                    let (shown, found) = (&shown[grid.row(y, z)..], region.row(y, z));
                    let values = &volume.voxels[self.value_row(y, z)..];
                    for (i, out) in out.iter_mut().enumerate() {
                        *out &= shown[i];
                        let mut others = 0;
                        for_each_bit(&[*out & !found[i]], |bit| {
                            let v = f64::from(values[i * 64 + bit]);
                            let other = low <= v && v <= high && v.is_finite();
                            others |= u64::from(other) << bit;
                        });
                        count += u64::from(others.count_ones());
                        if options.spare_others {
                            *out &= !others;
                        }
                        if options.action == Action::KeepOnly {
                            *out = shown[i] & !*out;
                        }
                    }
                }
                others.fetch_add(count, Relaxed);
            },
        )?;
        Ok(Picked {
            change: self.change(&bits, true)?,
            voxels: region.count(),
            ml: region.count() as f64 * self.voxel_ml,
            range: region.range(),
            others: others.into_inner(),
        })
    }
}
