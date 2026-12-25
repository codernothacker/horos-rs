//! Flights of a camera around or through a volume. No UI and no GPU.
//!
//! 1. A [`Flight`] holds key positions: a [`Pose`] and whatever else belongs to a picture
//!    ([`Between`]). [`Flight::at`] gives any image of it. At a key it is exactly that key.
//! 2. [`file`] writes flights to files and checks what it reads.
//! 3. A [`Lumen`] is the inside of a hollow organ or a vessel. [`find`] lays a path through it
//!    from one point to another, and [`Tube::poses`] are the keys of a flight along it.
//! 4. A [`Plane`] is a cut through the volume that shows where the camera is.
//!
//! Patient space is DICOM LPS in millimetres.

pub mod file;
mod lumen;
mod math;
mod plane;
mod pose;
mod route;

pub use lumen::{Fill, Lumen, Tube, TubeError, Way, find};
pub use plane::{Plane, Side};
pub use pose::Pose;
pub use route::{Between, Flight, Key, MAX_FRAMES, MAX_KEYS, Step};
