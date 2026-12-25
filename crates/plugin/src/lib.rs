//! Plug-ins, with the kinds of Horos: Image Filters, ROI Tools, Database and Others.
//!
//! The plug-ins of Horos are bundles for macOS with Objective-C classes. They cannot run on
//! Windows, and they may do everything that the program may. Here a plug-in is a WebAssembly
//! module. It computes, and has no other way out than the few functions of [`HOST`]: no files,
//! no network, no clock, no environment, no processes.
//!
//! # Why wasmi
//!
//! Measured in December 2026 on an Apple M4, a median over 3x3 pixels of 512x512x300 values, with
//! the same result from both:
//!
//! |                                 | wasmtime 52              | wasmi 2.0          |
//! |---------------------------------|--------------------------|--------------------|
//! | Licence                         | Apache-2.0 WITH LLVM     | MIT or Apache-2.0  |
//! | Windows x64, Arm64              | tier 1, tier 3           | the same code      |
//! | Crates                          | about 98                 | about 10           |
//! | Clean release build             | 56 s                     | 17 s               |
//! | Size of a small program         | 6.7 MB                   | 1.7 MB             |
//! | 1 thread, 4 threads             | 0.43 s, 0.11 s           | 3.8 s, 1.15 s      |
//!
//! wasmtime makes machine code and is about ten times as fast. It needs memory that can be
//! written and executed, and nobody tests it for Windows on Arm64. wasmi interprets, and behaves
//! the same everywhere. On small Windows machines of GitHub with four threads the example
//! `median-filter` takes 7 to 14 s for as many images, and 38 to 57 s with 5x5 pixels. That is
//! slow, but it is work in the background that can be stopped, and a preview is one image. The
//! modules are plain WebAssembly, so the runtime can be changed without changing a plug-in.
//!
//! # What is checked
//!
//! Everything that comes from a plug-in: the package and its manifest before installation
//! ([`Package`]), and every number, length and text of a run ([`output`]). A run has limits for
//! memory and time, and ends within a moment when the user stops it ([`run`]).

mod check;
mod input;
mod manifest;
mod output;
mod package;
mod run;
mod sandbox;
mod store;

pub use check::clean;
pub use input::{Direction, ImageInfo, Input, Patient, RoiInfo, SeriesInfo, VolumeInfo, scrub};
pub use manifest::{
    Choice, Gives, INTERFACE, Kind, Manifest, ManifestError, Parameter, ParameterKind, Value,
    Values, WorksOn,
};
pub use output::{Cell, Column, NewRoi, Output, OutputError, ROIS_OF_AN_IMAGE, Table, too_many};
pub use package::{Package, PackageError, pack};
pub use run::{Control, Ended, Images, Job, Limits, run};
pub use sandbox::{HOST, Module, ModuleError};
pub use store::{Entry, Installed, Store, StoreError, read_file};
