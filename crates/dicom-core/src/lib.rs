//! DICOM parsing, codecs, pixel values and SUV.
//!
//! [`DicomFile::open`] reads the header and leaves the pixel data on disk.
//! [`DicomFile::decode_frame`] then gives one [`viewer_types::Frame`] at a
//! time, and [`build_volume`] sorts frames into a [`viewer_types::Volume`].
//!
//! Damaged input gives an error, never a panic. Sizes in a file are checked
//! against the file length, or against fixed limits for compressed data,
//! before memory is allocated for them.

mod attrs;
pub mod bounded;
mod codec;
mod document;
mod elements;
mod encode;
mod error;
mod file;
mod image;
mod jpeg12;
mod layout;
mod lut;
mod orientation;
mod overlay;
mod pixel;
mod raw;
mod raw_header;
mod shutter;
mod stream;
mod suv;
mod text;
mod ultrasound;
mod volume;

pub use codec::is_video;
pub use dicom_object;
pub use document::{HIDDEN, Line, LineKind, Link, MOST_LINES, NOBODY, Report, Whose, is_report};
pub use elements::{Element, Elements, Fault, Kind as ElementKind, MAX_ROWS};
pub use encode::encode_jpeg_2000;
pub use error::{DicomError, Result};
pub use file::{DicomFile, Metadata};
pub use image::{
    FrameInfo, GeometryError, ImageInfo, Photometric, PixelSpacing, Rescale, SpacingSource,
    VoiLutFunction,
};
pub use orientation::ImageSides;
pub use overlay::Overlay;
pub use pixel::StoredFrame;
pub use raw::{
    FloatImage, RawAbout, RawError, RawFit, RawFormat, RawKind, RawPreview, SIDES_UNKNOWN,
    put_parametric_map, raw_preview, raw_to_dicom, sides_are_unknown,
};
pub use raw_header::{
    RAW_HEADER_MAX, RawDescription, RawHeaderError, RawOrder, RawPlace, raw_values,
};
pub use shutter::{Cover, Shutter, ShutterShape};
pub use stream::EncodedStream;
pub use suv::{LocalTime, SuvBasis, SuvError, SuvFactor};
pub use text::decode_bytes;
pub use ultrasound::{UsBounds, UsRegion, UsSpatialFormat, UsUnit, us_region_at};
pub use volume::{SliceStack, VolumeError, build_volume, stack_slices};
