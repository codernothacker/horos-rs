//! wgpu rendering of decoded frames and volumes.
//!
//! Pixels are uploaded once as modality values. Windowing, inversion, colour lookup,
//! interpolation and geometry all happen in the fragment shader from a small uniform, so
//! dragging the window never touches pixel data: [`Renderer::prepare`] is not even given it.
//!
//! Interpolation is done by hand with `textureLoad`. That needs no `FLOAT32_FILTERABLE`
//! feature, gives the same answer on every adapter (hardware filtering has only about 8 bits
//! of sub-pixel weight), and lets oversized images be tiled without seams.

mod display;
mod error;
pub mod headless;
pub mod reference;
mod reslice;
mod support;
mod upload;
mod view;

pub use display::{
    Clut, DisplayParams, GpuClut, Interpolation, Layer, Overlay, Renderer, ViewSlot,
};
pub use error::RenderError;
pub use reslice::{
    HALF_TOLERANCE, MAX_SLAB_SAMPLES, ReslicePlane, ResliceTarget, Reslicer, Slab, SlabMode,
};
pub use support::Support;
pub use upload::{GpuImage, GpuVolume, ScalarFormat, UploadOptions};
pub use view::{Affine2, ViewTransform, plane_pixel_map};

/// The wgpu version this crate is built against, for callers that need to share a device.
pub use wgpu;
