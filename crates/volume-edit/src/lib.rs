//! Hiding parts of a volume: scissor, bone removal, undo. No GPU and no UI.
//!
//! The voxels never change. [`VolumeEdit`] holds one bit per voxel, "shown", and everything
//! that shows or measures the volume takes it from there: [`VolumeEdit::visible`] for the mask
//! of a surface, [`VolumeEdit::bits`] for that of the ray caster, [`VolumeEdit::masked`] for
//! statistics. [`VolumeEdit::save`] keeps it for later.
//!
//! # A change in two steps
//! [`VolumeEdit::cut`], [`VolumeEdit::pick`] and [`VolumeEdit::restore_all`] only find out what
//! would change. The [`Change`] says how many voxels and ml that are and what it costs to undo.
//! [`VolumeEdit::apply`] then does it. So a call that is cancelled or fails leaves everything
//! as it was.
//!
//! Calls run until they are done; put them on a worker thread. The callback is called on the
//! thread of the caller, first before the work starts, and can stop it.
//!
//! # Which voxels
//! A voxel is cut when its centre is under the outline. For outlines the rule of `viewer-roi`
//! holds: even-odd, and a centre exactly on a left or top edge is in, on a right or bottom edge
//! out. Hidden voxels do not exist for bone removal: it does not grow through them, so a cut
//! with the scissor can separate a vessel from bone first.
//!
//! What a [`Crop`] box hides from the user must not change behind their back, so give every cut
//! the box of the picture.

mod bits;
mod crop;
mod edit;
mod packed;
mod pick;
mod saved;
mod scissor;
mod work;

pub use crop::Crop;
pub use edit::{Applied, Change, EditError, UndoCost, VolumeEdit};
pub use pick::{Action, PickOptions, Picked};
pub use scissor::{Cut, MAX_POINTS, Scissor, View};
/// How [`VolumeEdit::pick`] grows.
pub use viewer_roi_tools::grow;
pub use work::{Progress, Stage};

/// Columns, rows and slices. Empty ranges when there is nothing.
pub type VoxelBox = [std::ops::Range<u32>; 3];
