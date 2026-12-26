//! Files for the network in another transfer syntax than their own.

use std::io::{Read, Seek};
use std::path::Path;

use viewer_media::Recode;
use viewer_net::{TranscodeError, TranscodeRequest, Transcoder};

use crate::transcode::Decompress;

/// Without loss.
pub(crate) const JPEG_2000: &str = dicom_dictionary_std::uids::JPEG2000_LOSSLESS;

/// Compresses for nodes that are set up so, and decompresses for those that take nothing else.
pub(crate) struct Convert;

impl Transcoder for Convert {
    fn transcode(&self, request: &TranscodeRequest) -> Result<Vec<u8>, TranscodeError> {
        if request.to_transfer_syntax != JPEG_2000 {
            return Decompress.transcode(request);
        }
        let compress = || compressed(&request.path);
        // A fault in the encoder must not end the queue.
        let done = std::panic::catch_unwind(compress);
        done.ok().flatten().ok_or(TranscodeError)
    }
}

/// The data set in JPEG 2000 without loss. `None` for what has no images or cannot be compressed
/// that way, and when it would not get smaller.
fn compressed(path: &Path) -> Option<Vec<u8>> {
    let mut file = tempfile::tempfile().ok()?;
    Recode::Compress.write(path, &mut file).ok()?.ok()?;
    file.rewind().ok()?;
    let mut head = [0; 144];
    file.read_exact(&mut head).ok()?;
    // The length of the group of File Meta Information, which is written always.
    let group = u32::from_le_bytes(head[140..].try_into().ok()?);
    std::io::copy(&mut file.by_ref().take(group.into()), &mut std::io::sink()).ok()?;
    let mut data = Vec::new();
    file.read_to_end(&mut data).ok()?;
    Some(data)
}
