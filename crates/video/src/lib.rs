//! Films in DICOM files: MPEG-2, H.264 and HEVC, decoded by Windows.
//!
//! No codec is part of the program. Windows Media Foundation decodes, and
//! where it is missing the user is told which part to install. On other
//! systems films cannot be played.
//!
//! [`VideoSource`] stands in front of the engine's own source and answers for
//! files that hold a film. [`Film`] gives single pictures by number, from a
//! thread of its own, and keeps only a few. The part that talks to Windows is
//! `mf.rs`; it is behind [`decoder::Decoder`], so all else is tested without.
//!
//! The stream is untrusted input for a decoder of the system. It is checked
//! for its container, codec and size first, and a call that does not come back
//! makes the film fail and not the program. A crash inside the decoder would
//! end the program: only a process of its own could prevent that.

pub mod decoder;
#[cfg(any(windows, test, feature = "fuzzing"))]
mod demux;
pub mod encode;
mod error;
mod film;
#[cfg(windows)]
mod mf;
#[cfg(windows)]
mod mf_encode;
#[cfg(any(windows, test, feature = "fuzzing"))]
mod mp4;
mod picture;
mod probe;
mod source;
#[cfg(any(windows, test, feature = "fuzzing"))]
mod units;

pub use error::VideoError;
pub use film::{Film, FilmInfo, Limits};
/// For `fuzz/`, which has no decoder.
#[cfg(feature = "fuzzing")]
pub use mp4::FilmStream;
pub use picture::{Layout, Matrix, Picture};
pub use probe::{Codec, Container};
pub use source::{Films, VideoSource};

pub type Result<T, E = VideoError> = std::result::Result<T, E>;
