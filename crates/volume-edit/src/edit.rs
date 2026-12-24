use crate::VoxelBox;
use crate::bits::{Grid, for_each_bit, get, measure, zeros};
use crate::grow::GrowError;
use crate::packed::Packed;
use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use viewer_types::{PlaneGeometry, Vec3, Volume, cross, dot};

#[derive(Clone, Debug, PartialEq, thiserror::Error)]
#[non_exhaustive]
pub enum EditError {
    #[error("Cancelled.")]
    Cancelled,
    #[error("The volume has no voxels, a wrong size, or no usable position and spacing.")]
    InvalidVolume,
    #[error("This is another volume.")]
    OtherVolume,
    #[error("The camera is not valid.")]
    InvalidView,
    #[error(
        "The outline needs 3 to {} points at usable positions.",
        crate::MAX_POINTS
    )]
    InvalidOutline,
    #[error("The limit is not valid.")]
    InvalidLimit,
    #[error("The list of bytes or the box does not have the size of the volume.")]
    BadSize,
    #[error("The start point is hidden.")]
    SeedHidden,
    /// Nothing was changed.
    #[error("The connected part is larger than {ml} ml.")]
    OverLimit { ml: f64 },
    #[error(transparent)]
    Grow(#[from] GrowError),
    /// The volume was edited after the change was found.
    #[error("The change belongs to an earlier state.")]
    Outdated,
    /// Nothing was changed. [`VolumeEdit::apply_without_undo`] does it all the same.
    #[error("To undo this needs {needed} bytes of the {limit} allowed.")]
    TooLargeToUndo { needed: u64, limit: u64 },
    #[error("There is not enough free memory.")]
    OutOfMemory,
}

/// The voxels that an action would hide or show, in little memory.
#[derive(Debug)]
pub struct Change {
    bits: Packed,
    hides: bool,
    voxels: u64,
    ml: f64,
    bounds: VoxelBox,
    /// The state that it was found for.
    revision: u64,
}

impl Change {
    /// How many voxels change. Those that are hidden or shown already do not count.
    pub fn voxels(&self) -> u64 {
        self.voxels
    }

    pub fn ml(&self) -> f64 {
        self.ml
    }

    /// The box around the voxels that change.
    pub fn bounds(&self) -> &VoxelBox {
        &self.bounds
    }

    /// `false` if it shows voxels again.
    pub fn hides(&self) -> bool {
        self.hides
    }

    /// Memory that it takes as a step to undo.
    pub fn bytes(&self) -> u64 {
        self.bits.bytes() + size_of::<Self>() as u64
    }
}

/// What it means for undo to apply a change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UndoCost {
    /// Memory for the step.
    pub bytes: u64,
    /// `false`: [`VolumeEdit::apply`] refuses, as the step alone is over the limit.
    pub fits: bool,
    /// This many of the oldest steps can then no longer be undone.
    pub forgets: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Applied {
    /// The only part where [`VolumeEdit::visible`] is now different.
    pub bounds: VoxelBox,
    /// This many of the oldest steps can no longer be undone.
    pub forgotten: usize,
}

/// Which voxels of a volume are shown, with undo and redo.
///
/// Takes one bit per voxel (rows are filled up to 64 bits) and the steps to undo.
#[derive(Debug)]
pub struct VolumeEdit {
    pub(crate) grid: Grid,
    pub(crate) first_slice: PlaneGeometry,
    slice_step: Vec3,
    pub(crate) voxel_ml: f64,
    pub(crate) shown: Vec<u64>,
    hidden: u64,
    limit: u64,
    /// Oldest first.
    undo: VecDeque<Change>,
    /// The next one to redo is last.
    redo: Vec<Change>,
    /// Of both lists.
    bytes: u64,
    revision: u64,
}

/// No two states have the same number, also not those of different volumes.
fn next_revision() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Relaxed)
}

fn axes(first: &PlaneGeometry, slice_step: Vec3) -> [Vec3; 3] {
    [
        first.row_dir.map(|v| v * first.col_spacing),
        first.col_dir.map(|v| v * first.row_spacing),
        slice_step,
    ]
}

impl VolumeEdit {
    /// 256 MiB for undo and redo together. A step never takes much more than one bit per
    /// voxel, and a cut through a CT about a megabyte.
    pub const DEFAULT_UNDO_BYTES: u64 = 256 << 20;

    /// Shows everything.
    pub fn new(volume: &Volume, undo_bytes: u64) -> Result<Self, EditError> {
        let count = volume
            .dims
            .iter()
            .try_fold(1usize, |n, d| n.checked_mul(*d as usize));
        let grid = Grid::new(volume.dims)
            .filter(|_| count == Some(volume.voxels.len()) && !volume.voxels.is_empty())
            .ok_or(EditError::InvalidVolume)?;
        let [x, y, z] = axes(&volume.first_slice, volume.slice_step);
        // Of the slanted box of a voxel, so that it is also right for a tilted gantry.
        let voxel_ml = dot(cross(x, y), z).abs() / 1000.0;
        let placed = volume.first_slice.origin.iter().all(|v| v.is_finite());
        if !(placed && voxel_ml.is_finite() && voxel_ml > 0.0) {
            return Err(EditError::InvalidVolume);
        }
        let mut edit = Self {
            grid,
            first_slice: volume.first_slice,
            slice_step: volume.slice_step,
            voxel_ml,
            shown: zeros(grid.words)?,
            hidden: 0,
            limit: undo_bytes,
            undo: VecDeque::new(),
            redo: Vec::new(),
            bytes: 0,
            revision: next_revision(),
        };
        edit.shown.fill(u64::MAX);
        let ends = edit.shown.iter_mut().skip(grid.row_words - 1);
        ends.step_by(grid.row_words).for_each(|w| *w = grid.last);
        Ok(edit)
    }

    pub fn dims(&self) -> [u32; 3] {
        self.grid.dims
    }

    /// Changes with every edit, undo and redo.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// If this is not 0, tell the user that parts are hidden.
    pub fn hidden_voxels(&self) -> u64 {
        self.hidden
    }

    pub fn hidden_ml(&self) -> f64 {
        self.hidden as f64 * self.voxel_ml
    }

    /// `false` outside the volume.
    pub fn is_shown(&self, voxel: [u32; 3]) -> bool {
        self.grid.contains(voxel) && get(self.row(voxel[1], voxel[2]), voxel[0])
    }

    /// Finds what is hidden, to show it again.
    pub fn restore_all(&self) -> Result<Change, EditError> {
        let mut changed = self.empty_bits()?;
        for (i, out) in changed.chunks_exact_mut(self.grid.row_words).enumerate() {
            let [_, height, _] = self.grid.dims;
            self.candidates(i as u32 % height, i as u32 / height, false, out);
        }
        self.change(&changed, false)
    }

    // Undo.

    pub fn undo_cost(&self, change: &Change) -> UndoCost {
        let bytes = change.bytes();
        // Nothing is left to redo then.
        let mut used = self.undo.iter().map(Change::bytes).sum::<u64>();
        let mut forgets = 0;
        for step in &self.undo {
            if used.saturating_add(bytes) <= self.limit {
                break;
            }
            used -= step.bytes();
            forgets += 1;
        }
        let fits = bytes <= self.limit;
        UndoCost {
            bytes,
            fits,
            forgets: if fits { forgets } else { 0 },
        }
    }

    /// Does it, as one step to undo. A change of nothing is no step. The steps to redo are
    /// dropped, and the oldest ones to undo as far as the memory needs it.
    pub fn apply(&mut self, change: Change) -> Result<Applied, EditError> {
        self.expect_current(&change)?;
        let cost = self.undo_cost(&change);
        let bounds = change.bounds.clone();
        if change.voxels == 0 {
            return Ok(Applied {
                bounds,
                forgotten: 0,
            });
        }
        if !cost.fits {
            return Err(EditError::TooLargeToUndo {
                needed: cost.bytes,
                limit: self.limit,
            });
        }
        self.undo
            .try_reserve(1)
            .map_err(|_| EditError::OutOfMemory)?;
        self.redo.clear();
        self.undo.drain(..cost.forgets);
        self.bytes = self.undo.iter().map(Change::bytes).sum::<u64>() + cost.bytes;
        self.flip(&change, change.hides);
        self.undo.push_back(change);
        Ok(Applied {
            bounds,
            forgotten: cost.forgets,
        })
    }

    /// Does it although it cannot be undone. The steps before it cannot either.
    pub fn apply_without_undo(&mut self, change: Change) -> Result<Applied, EditError> {
        self.expect_current(&change)?;
        let mut forgotten = 0;
        if change.voxels > 0 {
            forgotten = self.undo.len();
            self.undo.clear();
            self.redo.clear();
            self.bytes = 0;
            self.flip(&change, change.hides);
        }
        Ok(Applied {
            bounds: change.bounds,
            forgotten,
        })
    }

    /// Gives the box that is now different, or `None` if there is nothing to undo.
    pub fn undo(&mut self) -> Option<VoxelBox> {
        let step = self.undo.pop_back()?;
        self.flip(&step, !step.hides);
        let bounds = step.bounds.clone();
        self.redo.push(step);
        Some(bounds)
    }

    pub fn redo(&mut self) -> Option<VoxelBox> {
        let step = self.redo.pop()?;
        self.flip(&step, step.hides);
        let bounds = step.bounds.clone();
        self.undo.push_back(step);
        Some(bounds)
    }

    pub fn undo_steps(&self) -> usize {
        self.undo.len()
    }

    pub fn redo_steps(&self) -> usize {
        self.redo.len()
    }

    /// Memory of the steps to undo and redo.
    pub fn undo_bytes(&self) -> u64 {
        self.bytes
    }

    // For others.

    /// One byte per voxel in the order of the volume, 1 = shown: for `VolumeMask::upload` of
    /// `viewer-render` and `Options::mask` of `viewer-surface`.
    pub fn visible(&self) -> Result<Vec<u8>, EditError> {
        let [x, y, z] = self.grid.dims;
        self.visible_box(&[0..x, 0..y, 0..z])
    }

    /// The same for a box, with its rows and slices close together.
    pub fn visible_box(&self, part: &VoxelBox) -> Result<Vec<u8>, EditError> {
        self.expect_box(part)?;
        let [xs, ys, zs] = part;
        let mut bytes = zeros(xs.len() * ys.len() * zs.len())?;
        let rows = zs.clone().flat_map(|z| ys.clone().map(move |y| (y, z)));
        for ((y, z), out) in rows.zip(bytes.chunks_exact_mut(xs.len().max(1))) {
            self.write_row(y, z, xs.start, out);
        }
        Ok(bytes)
    }

    /// Brings the bytes of [`VolumeEdit::visible`] up to date within a box, such as that of
    /// [`Applied`].
    pub fn update_visible(&self, bytes: &mut [u8], part: &VoxelBox) -> Result<(), EditError> {
        self.expect_box(part)?;
        let [width, height, depth] = self.grid.dims.map(|n| n as usize);
        if bytes.len() != width * height * depth {
            return Err(EditError::BadSize);
        }
        let [xs, ys, zs] = part;
        for z in zs.clone() {
            for y in ys.clone() {
                let start = self.value_row(y, z) + xs.start as usize;
                self.write_row(y, z, xs.start, &mut bytes[start..start + xs.len()]);
            }
        }
        Ok(())
    }

    /// The bits of a row, the lowest for the first column; 1 = shown. Those after the last
    /// column are 0. Panics outside the volume.
    pub fn row(&self, y: u32, z: u32) -> &[u64] {
        assert!(self.grid.contains([0, y, z]), "no such row");
        let start = self.grid.row(y, z);
        &self.shown[start..start + self.grid.row_words]
    }

    /// A copy of the volume with `hidden` in place of the voxels that are not shown. With NaN,
    /// statistics leave them out, and no surface contains them.
    pub fn masked(&self, volume: &Volume, hidden: f32) -> Result<Volume, EditError> {
        self.expect(volume)?;
        // An `Arc` cannot be asked for without aborting when memory is short.
        let mut test = Vec::<f32>::new();
        test.try_reserve_exact(volume.voxels.len())
            .map_err(|_| EditError::OutOfMemory)?;
        drop(test);
        let mut voxels: Arc<[f32]> = Arc::from(&volume.voxels[..]);
        // The only owner.
        let values = Arc::get_mut(&mut voxels).ok_or(EditError::OutOfMemory)?;
        let mut row = vec![0; self.grid.row_words];
        for z in 0..self.grid.dims[2] {
            for y in 0..self.grid.dims[1] {
                self.candidates(y, z, false, &mut row);
                let start = self.value_row(y, z);
                for_each_bit(&row, |x| values[start + x] = hidden);
            }
        }
        Ok(Volume {
            voxels,
            ..volume.clone()
        })
    }

    // Within the crate.

    pub(crate) fn voxel_axes(&self) -> [Vec3; 3] {
        axes(&self.first_slice, self.slice_step)
    }

    /// The first voxel of a row in the volume.
    pub(crate) fn value_row(&self, y: u32, z: u32) -> usize {
        let [width, height, _] = self.grid.dims.map(|n| n as usize);
        width * (y as usize + height * z as usize)
    }

    pub(crate) fn expect(&self, volume: &Volume) -> Result<(), EditError> {
        let same = volume.dims == self.grid.dims
            && volume.first_slice == self.first_slice
            && volume.slice_step == self.slice_step;
        let [width, height, depth] = self.grid.dims.map(|n| n as usize);
        if same && volume.voxels.len() == width * height * depth {
            Ok(())
        } else {
            Err(EditError::OtherVolume)
        }
    }

    pub(crate) fn empty_bits(&self) -> Result<Vec<u64>, EditError> {
        zeros(self.grid.words)
    }

    /// The voxels of a row that can be hidden, or shown.
    pub(crate) fn candidates(&self, y: u32, z: u32, hides: bool, out: &mut [u64]) {
        out.copy_from_slice(self.row(y, z));
        if !hides {
            out.iter_mut().for_each(|w| *w = !*w);
            out[self.grid.row_words - 1] &= self.grid.last;
        }
    }

    pub(crate) fn change(&self, bits: &[u64], hides: bool) -> Result<Change, EditError> {
        let (voxels, bounds) = measure(&self.grid, bits);
        Ok(Change {
            bits: Packed::new(bits)?,
            hides,
            voxels,
            ml: voxels as f64 * self.voxel_ml,
            bounds,
            revision: self.revision,
        })
    }

    fn expect_current(&self, change: &Change) -> Result<(), EditError> {
        if change.revision == self.revision {
            Ok(())
        } else {
            Err(EditError::Outdated)
        }
    }

    fn expect_box(&self, part: &VoxelBox) -> Result<(), EditError> {
        let good = (0..3).all(|i| part[i].start <= part[i].end && part[i].end <= self.grid.dims[i]);
        good.then_some(()).ok_or(EditError::BadSize)
    }

    fn write_row(&self, y: u32, z: u32, first: u32, out: &mut [u8]) {
        let row = self.row(y, z);
        for (x, v) in (first..).zip(out) {
            *v = u8::from(get(row, x));
        }
    }

    fn flip(&mut self, change: &Change, hides: bool) {
        change.bits.flip(&mut self.shown);
        if hides {
            self.hidden += change.voxels;
        } else {
            self.hidden -= change.voxels;
        }
        self.revision = next_revision();
    }
}
