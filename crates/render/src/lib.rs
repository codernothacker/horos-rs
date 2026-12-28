//! wgpu rendering of decoded frames and volumes.
//!
//! Pixels are uploaded once as modality values. Windowing, inversion, colour lookup,
//! interpolation and geometry all happen in the fragment shader from a small uniform, so
//! dragging the window never touches pixel data: [`Renderer::prepare`] is not even given it.
//!
//! Interpolation is done by hand with `textureLoad`. That needs no `FLOAT32_FILTERABLE`
//! feature, gives the same answer on every adapter (hardware filtering has only about 8 bits
//! of sub-pixel weight), and lets oversized images and volumes be cut without seams.
//!
//! # After a lost device
//!
//! A driver update, a reset by the operating system or a removed graphics card makes the
//! device and everything on it useless. Functions of this crate then return
//! [`RenderError::DeviceLost`] and do not panic; [`is_lost`] asks at any time. wgpu itself
//! panics when the application calls `Device::poll` while the driver reports the loss.
//!
//! There is no repair. Every object of this crate belongs to the device it was made with. To
//! go on:
//!
//! 1. Drop them all: images, volumes, masks, colour tables, targets, view slots,
//!    [`Renderer`], [`Reslicer`], [`Raycaster`] and unfinished [`RaycastPasses`]. That also gives their share of [`memory::budget`] back.
//! 2. Request an adapter again, as it may be another one, and a new device.
//! 3. Make everything again from the frames and volumes in main memory. If a volume was
//!    uploaded with [`GpuVolume::from_slices`] and not kept, its files have to be read again.
//!
//! Window, view, slab and camera settings are plain data and stay valid.

mod blocks;
mod device;
mod display;
mod error;
pub mod headless;
pub mod memory;
mod raycast;
pub mod reference;
mod reslice;
mod sight;
mod support;
mod upload;
mod view;
mod volume;

pub use device::{is_lost, occupy, wait};
pub use display::{
    Clut, DisplayParams, Glass, GpuClut, Interpolation, Layer, Overlay, Renderer, ViewSlot,
};
pub use error::RenderError;
pub use raycast::{
    Bodies, Camera, CropBox, DRAFT, Effort, FULL, Isosurface, MAX_RAY_SAMPLES, MOST_BODIES,
    MOST_SURFACES, Paint, Pick, Preparation, Preset, Projection, Quality, Ray, RayMode, RaycastJob,
    RaycastPasses, RaycastTarget, Raycaster, Shading, Solids, Top, TransferFunction, TransferPoint,
    Tried, VISIBLE_OPACITY, ViewFrom, VolumeLook, VolumeMask,
};
pub use reslice::{
    HALF_TOLERANCE, MAX_SLAB_SAMPLES, PASS_SAMPLES, ResliceJob, ReslicePlane, ResliceTarget,
    Reslicer, SOFTWARE_PASS_SAMPLES, Slab, SlabMode,
};
pub use sight::{Depth, Seeing, Sight, look_along};
pub use support::Support;
pub use upload::{GpuImage, ScalarFormat, UploadOptions};
pub use view::{Affine2, ViewTransform, plane_pixel_map};
pub use volume::{GpuVolume, UploadProgress, VolumeOptions, VolumeShape};

/// The wgpu version this crate is built against, for callers that need to share a device.
pub use wgpu;
