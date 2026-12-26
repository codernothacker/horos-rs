//! Volumes, linked planes, time and fusion for multiplanar reconstruction. No UI and no GPU.
//!
//! 1. Open the series once more on the application's [`viewer_engine::FrameLoader`], wrap it
//!    in [`SeriesFrames`] and start [`Job::volume`]. The result is a [`SeriesVolume`], or a
//!    [`BuildError`] that says why the series cannot be shown as a volume. Show
//!    [`SeriesVolume::warnings`] to the reader.
//! 2. One [`MprPlanes`] per window turns [`Command`]s into three [`ViewOutput`]s. Reslice
//!    [`ViewOutput::draw`] and stretch it over the view; everything else is in pixels of the
//!    view.
//! 3. A time series is a [`TimePlan`] and a [`PhaseStore`]. The planes do not depend on the
//!    phase. Only time and cardiac phase are accepted; for echoes and b-values
//!    [`split_repeated`] gives stacks to open one by one with a [`Selection`].
//! 4. [`Fusion`] relates two volumes, and reads both at one patient point.
//!
//! Patient space is DICOM LPS in millimetres. Pixel and voxel coordinates are integers at
//! centres, so an axis of `n` covers `-0.5..=n - 0.5`.
//!
//! # Memory
//!
//! A volume takes 4 bytes per voxel. Building needs that and two slices, all of it checked
//! against [`BuildOptions::max_bytes`] before the volume is allocated. The frame cache comes on
//! top and has its own limit, [`viewer_engine::LoaderConfig::cache_bytes`]. All phases that
//! are kept of a time series, the one being loaded included, share one limit.

mod fusion;
mod grid;
mod job;
mod math;
mod overlay;
mod place;
mod planes;
mod slab;
mod source;
mod time;
mod view;
mod volume;

pub use fusion::{Fusion, PointPair, Reading, RegistrationError, Residuals, Rigid, fit_rigid};
pub use grid::Grid;
pub use job::{Job, Progress};
pub use overlay::slice_for;
pub use place::{OnImage, distances};
pub use planes::{Command, Moment, MprPlanes, Start, View};
pub use slab::{SlabError, slab_facts, slab_reach};
pub use source::{Frames, Selection, SeriesFrames, SourceFrames};
pub use time::{PhaseStatus, PhaseStore, TimeError, TimePlan, split_repeated};
pub use view::{DrawPlane, PlaneLine, Quality, Slab, SlabMode, ViewOutput, slab_samples};
/// The recognition of phases is the same as in the 2D viewer.
pub use viewer_engine::{Dimension, DimensionKind, Split};
pub use viewer_types::slab::{MAX_SLAB_SAMPLES, Samples};
pub use volume::{
    BuildError, BuildOptions, InterpolatedSlice, Replaced, Sample, SeriesVolume, Spacing,
    StackPlan, Warning, build_volume,
};
