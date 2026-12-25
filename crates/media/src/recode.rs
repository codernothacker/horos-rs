//! One file with other pixel data and the same content: compressed without loss, or
//! uncompressed again.

use std::fs::File;
use std::io::{self, Read, Write};
use std::path::Path;

use dicom_core::Tag;
use dicom_dictionary_std::uids;
use viewer_dicom_core::bounded::{Encoding, Reader};
use viewer_dicom_core::{DicomFile, is_video};

use crate::{convert, wire};

/// Larger ones are left alone: the file, its pixels and the new file are in memory together.
const MOST: u64 = 1 << 30;

/// What becomes of the pixel data.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Recode {
    /// JPEG 2000 without loss, 1.2.840.10008.1.2.4.90.
    Compress,
    /// Explicit VR Little Endian.
    Decompress,
}

/// Why a file is left as it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, thiserror::Error)]
#[non_exhaustive]
pub enum Unsuitable {
    #[error("compressed already")]
    Already,
    #[error("not compressed")]
    NotCompressed,
    #[error("no images in it")]
    NoImage,
    #[error("compressed with loss")]
    Lossy,
    #[error("a video")]
    Video,
    #[error("signed digitally, which only holds for the file as it is")]
    Signed,
    #[error("too large")]
    TooLarge,
    #[error("pixels of a kind that this cannot be done for without a loss")]
    Kind,
    #[error("it would not get smaller")]
    NotSmaller,
}

/// Compressed in a way that can give back every value.
const LOSSLESS: [&str; 7] = [
    uids::JPEG_LOSSLESS,
    uids::JPEG_LOSSLESS_SV1,
    uids::JPEGLS_LOSSLESS,
    uids::JPEG2000_LOSSLESS,
    uids::HTJ2K_LOSSLESS,
    uids::HTJ2K_LOSSLESS_RPCL,
    uids::RLE_LOSSLESS,
];

impl Recode {
    /// How large the new file can get, if there is a point in making it. Reads the header.
    pub fn space(self, from: &Path) -> io::Result<Result<u64, Unsuitable>> {
        let size = from.metadata()?.len();
        let Ok(file) = DicomFile::open(from) else {
            return Ok(Err(Unsuitable::Kind));
        };
        Ok(self.of(&file, size))
    }

    fn of(self, file: &DicomFile, size: u64) -> Result<u64, Unsuitable> {
        let syntax = file.metadata().transfer_syntax_uid.as_str();
        let plain = !convert::is_compressed(syntax) && syntax != wire::DEFLATED;
        if is_video(syntax) {
            return Err(Unsuitable::Video);
        }
        let lossless = plain || syntax == wire::DEFLATED || LOSSLESS.contains(&syntax);
        match self {
            Self::Compress if !lossless => return Err(Unsuitable::Lossy),
            Self::Compress if !plain => return Err(Unsuitable::Already),
            Self::Decompress if plain => return Err(Unsuitable::NotCompressed),
            Self::Decompress if !lossless => return Err(Unsuitable::Lossy),
            _ => {}
        }
        // Of a report nothing would become smaller.
        if file.image().is_err() && file.metadata().image.is_none() {
            return Err(Unsuitable::NoImage);
        }
        let pixels = convert::pixel_bytes(file).ok_or(Unsuitable::Kind)?;
        if pixels.max(size) > MOST {
            return Err(Unsuitable::TooLarge);
        }
        Ok(match self {
            // A little more than before in the worst case, for noise.
            Self::Compress => size + size / 4 + (1 << 16),
            Self::Decompress => pixels.saturating_add(size),
        })
    }

    /// Writes the new file. That it holds the same is for the caller to check, with a reader
    /// that knows nothing of this.
    pub fn write(self, from: &Path, to: &mut File) -> io::Result<Result<(), Unsuitable>> {
        let mut bytes = Vec::new();
        let source = File::open(from)?;
        let size = source.metadata()?.len();
        if size > MOST {
            return Ok(Err(Unsuitable::TooLarge));
        }
        source.take(MOST + 1).read_to_end(&mut bytes)?;
        let Ok(file) = DicomFile::open(from) else {
            return Ok(Err(Unsuitable::Kind));
        };
        if let Err(why) = self.of(&file, size) {
            return Ok(Err(why));
        }
        let head = wire::head(io::Cursor::new(&bytes), size).ok();
        let set = head.and_then(|head| bytes.get(usize::try_from(head.data).ok()?..));
        let syntax = &file.metadata().transfer_syntax_uid;
        if set.is_some_and(|set| is_signed(set, Encoding::of(syntax))) {
            return Ok(Err(Unsuitable::Signed));
        }
        let made = set.and_then(|set| {
            let (syntax, new) = match self {
                Self::Compress => (uids::JPEG2000_LOSSLESS, convert::to_jpeg_2000(set, &file)?),
                Self::Decompress => (wire::EXPLICIT_LE, convert::to_explicit(set, &file)?),
            };
            Some((new_head(&bytes, &file, syntax)?, new))
        });
        let Some((head, new)) = made else {
            return Ok(Err(Unsuitable::Kind));
        };
        if self == Self::Compress && (head.len() + new.len()) as u64 >= size {
            return Ok(Err(Unsuitable::NotSmaller));
        }
        to.write_all(&head)?;
        to.write_all(&new)?;
        Ok(Ok(()))
    }
}

/// Has a Digital Signatures or a MAC Parameters Sequence, also after the pixel data, where
/// `DicomFile` does not look. As far as it can be read: the rest is refused later.
fn is_signed(set: &[u8], encoding: Encoding) -> bool {
    let limit = set.len() as u64;
    let Ok(mut reader) = Reader::new(io::Cursor::new(set), 0..limit) else {
        return false;
    };
    while reader.left(limit) >= 8 {
        let Ok(header) = reader.header(encoding, limit) else {
            return false;
        };
        if matches!(header.tag, Tag(0xFFFA, 0xFFFA) | Tag(0x4FFE, 0x0001)) {
            return true;
        }
        if wire::skip(&mut reader, encoding, &header, limit, 0).is_err() {
            return false;
        }
    }
    false
}

/// The file meta group with another transfer syntax, written by this program. What else is in
/// it stays, as the name of the station that sent the file.
fn new_head(bytes: &[u8], file: &DicomFile, syntax: &str) -> Option<Vec<u8>> {
    let data = file.data_set();
    let uid = |tag| wire::uid_text(data.element(tag).ok()?.to_bytes().ok()?.as_ref());
    let class = uid(Tag(0x0008, 0x0016))?;
    let instance = uid(Tag(0x0008, 0x0018))?;
    let mut kept = Vec::new();
    let len = bytes.len() as u64;
    let mut reader = Reader::new(io::Cursor::new(bytes), 0..len).ok()?;
    if bytes.get(128..132) == Some(b"DICM") {
        reader.go_to(132).ok()?;
        while reader.left(len) >= 8 {
            let header = reader.header(Encoding::ExplicitLe, len).ok()?;
            if header.tag.0 != 2 {
                break;
            }
            let value = reader.value(header.len.into(), len).ok()?;
            // Source, Sending and Receiving Application Entity Title, and private information.
            if matches!(header.tag.1, 0x0016..=0x0018 | 0x0100 | 0x0102) {
                wire::put(&mut kept, header.tag, header.code?, &value);
            }
        }
    }
    let mut head = wire::new_head(&class, &instance, syntax);
    head.extend(kept);
    let group = (head.len() - wire::GROUP_AT) as u32;
    head[wire::GROUP_AT - 4..wire::GROUP_AT].copy_from_slice(&group.to_le_bytes());
    Some(head)
}
