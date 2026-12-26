//! Everything the 2D viewer computes: series loading and cache, viewport state,
//! synchronisation, reference lines, cine, layout and annotation text. No UI and no GPU.
//!
//! How the parts fit together in a viewer:
//!
//! 1. One [`FrameLoader`] for the application, one [`Series`] per open series.
//! 2. One [`Viewport`] per pane. Input becomes [`Command`]s. After the current frame
//!    changes, call [`Series::set_focus`], and when [`Series::get`] says
//!    [`FrameStatus::Ready`], call [`Viewport::set_image`] and draw.
//! 3. When a viewport changed, call [`sync_viewport`] for each of the others, and
//!    [`reference_lines`] or [`locate_point`] for what is drawn on top.
//!
//! Screen coordinates are physical pixels from the top-left corner of the viewport. Image
//! coordinates are `(column, row)` with integers at pixel centres, so an image covers
//! `-0.5..=width - 0.5`. Patient space is DICOM LPS in millimetres.

mod acquisition;
mod adjust;
mod annotation;
mod cine;
mod color_table;
mod cover;
mod dimension;
mod edits;
mod filter;
mod fit;
mod layout;
mod less;
mod loader;
mod mix;
mod order;
mod own;
mod pair;
mod parts;
mod phases;
mod protocol;
mod reference;
mod slab;
mod source;
mod spatial;
mod subtract;
mod sync;
mod true_size;
mod unit;
mod usual;
mod view;
mod viewport;

pub use acquisition::AcquisitionInfo;
pub use adjust::{
    AdjustedSource, Adjustment, CHANGED, HandSpacing, Place as ValuePlace, Region, ValueChange,
    Work, with_change,
};
pub use viewer_types::person_name;

pub use annotation::{
    AnnotationField, AnnotationInput, AnnotationLayout, AnnotationLine, Annotations, EdgeLabels,
    Identity, Probe, ProbeValue, ScaleBar, annotate, annotation_field, annotation_lines,
    direction_label, edge_labels, header_edge_labels, probe, scale_bar, slice_words,
};
pub use cine::{Cine, CineMode, CineTiming, Direction, RateMeter};
pub use color_table::{ColorTable, color_table, color_table_names, named_color_table};
pub use cover::{COVERED, COVERED_BY_FILE, Cover, Covering};
pub use dimension::{Dimension, DimensionKind, Split, split_positions};
pub use edits::{Channel, Edits, Mask, Tint, edited, in_grey, moved_plane};
pub use filter::{Kernel, LARGEST_WEIGHT, filtered};
pub use fit::{Corner, FitLine, Fitted, fit_text};
pub use layout::{Grid, Rect, Tiling};
pub use less::{Limits, OUTSIDE, less_series};
pub use loader::{Focus, FrameLoader, FrameStatus, LoaderConfig, LoaderStats, Series};
pub use mix::{Primary, Steps, series_as_colour, times_series};
pub use order::{SortBy, SortKey, sorted};
pub use own::{
    ColorStop, LONGEST_NAME, MOST_OWN, Own, OwnColorTable, OwnOpacityTable, OwnWindow, Texts,
    clean_name, find_opacity_table, opacity_table, opacity_tables, own, own_color_tables,
    own_windows,
};
pub use pair::{HandMatch, PairSettings, Place, Relation, check_size, follow_pair, pair_lines};
pub use parts::{Part, PartsBy, PartsError, parts};
pub use phases::{PhaseError, Phases, split_repeated};
pub use protocol::{
    Hanging, HangingProtocol, LayoutRule, MOST_ROWS, MOST_SERIES, OpeningWindow, Placement,
    PlaneKind, Previous, SeriesRule, SeriesSummary, StudySummary, fitting_protocols, hang,
    select_protocol,
};
pub use reference::{
    CursorHit, Line, ReferenceLines, locate_point, reference_line, reference_lines,
};
pub use slab::{SlabFacts, SlabKind, thick_image};
pub use source::{
    CancelToken, DicomSource, FileHeader, FilmFacts, FrameHeader, FrameMaker, FrameSource, Joined,
    JoinedHow, LoadError, LoadedFrame, PixelUnit,
};
pub use spatial::{Refusal, SeriesGeometry, Slice, SpaceRules};
pub use subtract::{Gray, MOST_SHIFT, Subtraction, find_shift, subtracted, subtraction_window};
pub use sync::{FrameSync, SyncOutcome, SyncPeer, SyncSettings, sync_frame, sync_viewport};
pub use true_size::{
    Cable, MonitorDoubt, NoTrueSize, Reported, RulerDoubt, pixel_by_ruler, pixel_of_monitor,
    true_scale,
};
pub use unit::{DisplayUnit, usual_presets};
pub use usual::usual_range;
pub use view::{Affine2, ViewTransform};
pub use viewer_dicom_core::{ImageSides, Overlay, Shutter, ShutterShape};
pub use viewport::{
    Clut, Command, ImageInfo, Interpolation, ViewState, Viewport, WindowChoice, WindowPreset,
    Windowing, Zoom,
};
