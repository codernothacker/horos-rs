use crate::probe::Codec;

/// Why a film, or one picture of it, cannot be shown. The texts are for the
/// user and hold no values from the file but numbers.
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
#[non_exhaustive]
pub enum VideoError {
    #[error("{0} video can be played only on Windows")]
    OnlyWindows(Codec),
    #[error(
        "Windows Media Foundation is missing, so video cannot be played. On Windows N install \
         the Media Feature Pack, on Windows Server the feature Media Foundation"
    )]
    NoMediaFoundation,
    #[error("Windows has no decoder for {0} video. {hint}", hint = hint(*.0))]
    NoDecoder(Codec),
    #[error("not a video, or a format that is not supported: {0}")]
    Unsupported(String),
    #[error("the video does not match the file header: {0}")]
    Mismatch(String),
    #[error("the video is damaged: {0}")]
    Damaged(String),
    /// Zero-based here, counted from 1 in the text.
    #[error("frame {} of the video cannot be decoded", .0 + 1)]
    Frame(u32),
    #[error("the video has {count} frames, there is no frame {}", .frame + 1)]
    OutOfRange { frame: u32, count: u32 },
    #[error("the video decoder of Windows did not answer")]
    TimedOut,
    #[error("the video decoder of Windows failed (0x{0:08X})")]
    System(u32),
    #[error("the video decoder failed unexpectedly")]
    Panicked,
    #[error("the DICOM file could not be read: {0}")]
    File(String),
    #[error(
        "this computer has no H.264 encoder. On Windows N install the Media Feature Pack, on \
         Windows Server the feature Media Foundation"
    )]
    NoEncoder,
    #[error("the video encoder of Windows failed (0x{0:08X})")]
    Encoder(u32),
    /// Nobody wants the picture any more. Never kept.
    #[error("cancelled")]
    Cancelled,
}

impl VideoError {
    /// Other pictures of the film can be all right.
    pub fn is_about_one_frame(&self) -> bool {
        matches!(self, Self::Frame(_) | Self::OutOfRange { .. })
    }
}

fn hint(codec: Codec) -> &'static str {
    match codec {
        Codec::H264 => {
            "On Windows N install the Media Feature Pack, on Windows Server the feature Media \
             Foundation"
        }
        Codec::Mpeg2 => "Install the MPEG-2 Video Extension from the Microsoft Store",
        Codec::Hevc => "Install the HEVC Video Extensions from the Microsoft Store",
    }
}
