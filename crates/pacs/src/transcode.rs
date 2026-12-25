//! Compressed files as uncompressed data sets, for nodes that accept nothing
//! else.
//!
//! Compressed files always use Explicit VR Little Endian. Their elements are
//! copied byte by byte, and only the headers change for Implicit VR. So text
//! in any character set, private elements and damaged values stay as they are.

use std::collections::BTreeMap;
use std::io::Cursor;
use std::panic::catch_unwind;
use std::path::Path;

use dicom_core::Tag;
use dicom_dictionary_std::{tags, uids};
use viewer_dicom_core::DicomFile;
use viewer_dicom_core::bounded::{
    Encoding, ITEM, ITEM_END, Reader, SEQUENCE_END, UNDEFINED, has_long_length,
};
use viewer_net::{TranscodeError, TranscodeRequest, Transcoder, uid};

/// Uncompressed pixels are built in memory.
const MAX_PIXELS: u64 = 2 << 30;

/// Decodes with `viewer_dicom_core`.
///
/// Refused as "cannot be transcoded": what that crate cannot decode, floating
/// point pixels, files with an overlay in unused bits of the pixels, which
/// would be lost, and more than 2 GiB of pixels.
pub(crate) struct Decompress;

impl Transcoder for Decompress {
    fn transcode(&self, request: &TranscodeRequest) -> Result<Vec<u8>, TranscodeError> {
        let implicit = match request.to_transfer_syntax.as_str() {
            uid::IMPLICIT_VR_LE => true,
            uid::EXPLICIT_VR_LE => false,
            _ => return Err(TranscodeError),
        };
        // A fault in a decoder must not end the queue.
        let done = catch_unwind(|| {
            transcode(&request.path, &request.from_transfer_syntax, implicit).ok_or(TranscodeError)
        });
        done.unwrap_or(Err(TranscodeError))
    }
}

/// Elements to replace or add, or `None` to leave out.
type Changes = BTreeMap<Tag, Option<([u8; 2], Vec<u8>)>>;

/// The data set of a compressed file in Explicit VR Little Endian, without the header of the
/// file. `from` is its transfer syntax. `None` where [`Decompress`] refuses.
pub fn uncompressed(path: &Path, from: &str) -> Option<Vec<u8>> {
    catch_unwind(|| transcode(path, from, false)).ok().flatten()
}

pub(crate) fn transcode(path: &Path, from: &str, implicit: bool) -> Option<Vec<u8>> {
    if from == uid::DEFLATED_EXPLICIT_VR_LE || from == uid::EXPLICIT_VR_BE {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    let changes = decoded(path, from)?;
    let mut walk = Walk::new(&bytes, implicit)?;
    let mut out = Vec::new();
    walk.elements(Some(&changes), None, bytes.len() as u64, 0, &mut out)?;
    Some(out)
}

/// Decode the pixels, and describe them as they are now.
fn decoded(path: &Path, from: &str) -> Option<Changes> {
    let file = DicomFile::open(path).ok()?;
    let info = file.image().ok()?;
    let expected = u64::from(info.rows)
        .checked_mul(info.columns.into())?
        .checked_mul(info.samples_per_pixel.into())?
        .checked_mul(info.bits_allocated.max(8).div_ceil(8).into())?
        .checked_mul(info.frames.into())?;
    if expected > MAX_PIXELS {
        return None;
    }
    // That is only what the header says.
    let mut pixels = Vec::new();
    let mut image = None;
    for frame in 0..info.frames {
        let stored = file.decode_stored(frame).ok()?;
        if stored.drops_overlay {
            return None;
        }
        // One header has to describe them all.
        if *image.get_or_insert(stored.image) != stored.image {
            return None;
        }
        pixels.extend(stored.data);
    }
    let image = image?;
    if pixels.len() as u64 != expected {
        return None;
    }
    if pixels.len() % 2 == 1 {
        pixels.push(0);
    }
    let us = |v: u32| Some((*b"US", (v as u16).to_le_bytes().to_vec()));
    let cs = |v: &str| {
        let mut v = v.as_bytes().to_vec();
        if v.len() % 2 == 1 {
            v.push(b' ');
        }
        Some((*b"CS", v))
    };
    let mut changes = Changes::from([
        (tags::SAMPLES_PER_PIXEL, us(image.samples_per_pixel)),
        (
            tags::PHOTOMETRIC_INTERPRETATION,
            cs(image.photometric.defined_term()?),
        ),
        (
            tags::PLANAR_CONFIGURATION,
            (image.samples_per_pixel > 1).then(|| us(0)).flatten(),
        ),
        (tags::BITS_ALLOCATED, us(image.bits_allocated)),
        (tags::BITS_STORED, us(image.bits_stored)),
        (tags::HIGH_BIT, us(image.high_bit)),
        (tags::PIXEL_REPRESENTATION, us(image.signed.into())),
        (tags::EXTENDED_OFFSET_TABLE, None),
        (tags::EXTENDED_OFFSET_TABLE_LENGTHS, None),
        (tags::ENCAPSULATED_PIXEL_DATA_VALUE_TOTAL_LENGTH, None),
        // Signatures of the compressed object.
        (tags::MAC_PARAMETERS_SEQUENCE, None),
        (tags::DIGITAL_SIGNATURES_SEQUENCE, None),
    ]);
    // 8-bit pixels are OB, but Implicit VR knows OW only.
    let vr = if image.bits_allocated > 8 {
        b"OW"
    } else {
        b"OB"
    };
    changes.insert(tags::PIXEL_DATA, Some((*vr, pixels)));
    // The ratio and method in the file are kept. Other methods than these
    // can be lossless as well, so nothing is claimed for them.
    if from == uids::JPEG_BASELINE8_BIT || from == uids::JPEG_EXTENDED12_BIT {
        changes.insert(tags::LOSSY_IMAGE_COMPRESSION, cs("01"));
    }
    Some(changes)
}

/// Goes through the data set of a file in Explicit VR Little Endian.
struct Walk<'a> {
    file: &'a [u8],
    reader: Reader<Cursor<&'a [u8]>>,
    implicit: bool,
}

struct Element {
    tag: Tag,
    vr: [u8; 2],
    length: u32,
}

impl<'a> Walk<'a> {
    /// Starts after the File Meta group.
    fn new(file: &'a [u8], implicit: bool) -> Option<Self> {
        if file.get(128..132)? != b"DICM" {
            return None;
        }
        let end = file.len() as u64;
        let reader = Reader::new(Cursor::new(file), 132..end).ok()?;
        let mut walk = Self {
            file,
            reader,
            implicit,
        };
        while file[walk.reader.position() as usize..].starts_with(&[2, 0]) {
            let element = walk.element(end)?;
            walk.take(element.length, end)?;
        }
        Some(walk)
    }

    fn take(&mut self, length: u32, limit: u64) -> Option<&'a [u8]> {
        let start = self.reader.position();
        self.reader.skip(length.into(), limit).ok()?;
        Some(&self.file[start as usize..self.reader.position() as usize])
    }

    fn element(&mut self, limit: u64) -> Option<Element> {
        let header = self.reader.header(Encoding::ExplicitLe, limit).ok()?;
        let vr = header.code.unwrap_or(*b"  ");
        let valid = header.code.is_none() || vr.iter().all(u8::is_ascii_uppercase);
        valid.then_some(Element {
            tag: header.tag,
            vr,
            length: header.len,
        })
    }

    fn write_header(&self, out: &mut Vec<u8>, tag: Tag, vr: [u8; 2], length: u32) -> Option<()> {
        out.extend(tag.0.to_le_bytes());
        out.extend(tag.1.to_le_bytes());
        if self.implicit || tag.0 == ITEM.0 {
            out.extend(length.to_le_bytes());
        } else if has_long_length(vr) {
            out.extend(vr);
            out.extend([0, 0]);
            out.extend(length.to_le_bytes());
        } else {
            out.extend(vr);
            out.extend(u16::try_from(length).ok()?.to_le_bytes());
        }
        Some(())
    }

    /// Copy elements up to `limit`, or up to the tag `until`, which is read as
    /// well.
    fn elements(
        &mut self,
        changes: Option<&Changes>,
        until: Option<Tag>,
        limit: u64,
        depth: u32,
        out: &mut Vec<u8>,
    ) -> Option<()> {
        self.reader.check_depth(depth).ok()?;
        let mut new = changes.into_iter().flatten().peekable();
        loop {
            let element = if self.reader.left(limit) == 0 {
                None
            } else {
                Some(self.element(limit)?)
            };
            // Changes that come before this element, in order of tags.
            let here = element.as_ref().map(|e| e.tag);
            while let Some((tag, value)) =
                new.next_if(|(tag, _)| here.is_none_or(|here| **tag <= here))
            {
                if let Some((vr, value)) = value {
                    let length = u32::try_from(value.len()).ok().filter(|n| *n != UNDEFINED);
                    self.write_header(out, *tag, *vr, length?)?;
                    out.extend(value);
                }
            }
            let Some(element) = element else {
                return until.is_none().then_some(());
            };
            if Some(element.tag) == until {
                return Some(());
            }
            if element.tag.0 == ITEM.0 {
                return None;
            }
            let replaced = changes.is_some_and(|c| c.contains_key(&element.tag));
            // The lengths of groups are retired, and may be wrong now.
            if replaced || element.tag.1 == 0 {
                self.skip(&element, limit)?;
                continue;
            }
            let start = out.len();
            let before = self.reader.position();
            if self.value(&element, limit, depth, out).is_none() {
                // A compressed icon. It may be left out, anything else not.
                if depth > 0 || element.tag != tags::ICON_IMAGE_SEQUENCE {
                    return None;
                }
                self.reader.go_to(before).ok()?;
                out.truncate(start);
                self.skip(&element, limit)?;
            }
        }
    }

    fn value(&mut self, e: &Element, limit: u64, depth: u32, out: &mut Vec<u8>) -> Option<()> {
        if e.vr != *b"SQ" {
            if e.length != UNDEFINED {
                self.write_header(out, e.tag, e.vr, e.length)?;
                out.extend(self.take(e.length, limit)?);
                return Some(());
            }
            // Pixels cannot be compressed any more.
            if e.vr != *b"UN" {
                return None;
            }
            // A sequence that is in Implicit VR already, PS3.5 6.2.2.
            let start = self.reader.position() as usize;
            self.skip_items(true, limit, depth + 1)?;
            self.write_header(out, e.tag, e.vr, UNDEFINED)?;
            out.extend(&self.file[start..self.reader.position() as usize]);
            return Some(());
        }
        let end = match e.length {
            UNDEFINED => None,
            length => Some(self.end_of(length, limit)?),
        };
        let limit = end.unwrap_or(limit);
        self.write_header(out, e.tag, e.vr, UNDEFINED)?;
        while end.is_none_or(|end| self.reader.position() < end) {
            let item = self.element(limit)?;
            if item.tag == SEQUENCE_END {
                break;
            }
            if item.tag != ITEM {
                return None;
            }
            self.write_header(out, ITEM, item.vr, UNDEFINED)?;
            if item.length == UNDEFINED {
                self.elements(None, Some(ITEM_END), limit, depth + 1, out)?;
            } else {
                let end = self.end_of(item.length, limit)?;
                self.elements(None, None, end, depth + 1, out)?;
            }
            self.write_header(out, ITEM_END, item.vr, 0)?;
        }
        self.write_header(out, SEQUENCE_END, *b"  ", 0)?;
        if let Some(end) = end {
            self.reader.go_to(end).ok()?;
        }
        Some(())
    }

    /// Where a value ends that has `length` bytes from here on.
    fn end_of(&self, length: u32, limit: u64) -> Option<u64> {
        let length = u64::from(length);
        (length <= self.reader.left(limit)).then_some(self.reader.position() + length)
    }

    fn skip(&mut self, e: &Element, limit: u64) -> Option<()> {
        if e.length != UNDEFINED {
            return self.take(e.length, limit).map(drop);
        }
        if e.vr == *b"SQ" || e.vr == *b"UN" {
            return self.skip_items(e.vr == *b"UN", limit, 1);
        }
        // Fragments.
        loop {
            let item = self.element(limit)?;
            match item.tag {
                SEQUENCE_END => return Some(()),
                ITEM if item.length != UNDEFINED => self.take(item.length, limit)?,
                _ => return None,
            };
        }
    }

    /// Up to the end of a sequence of undefined length.
    fn skip_items(&mut self, implicit: bool, limit: u64, depth: u32) -> Option<()> {
        self.reader.check_depth(depth).ok()?;
        loop {
            let item = self.element(limit)?;
            match item.tag {
                SEQUENCE_END => return Some(()),
                ITEM if item.length != UNDEFINED => {
                    self.take(item.length, limit)?;
                }
                ITEM => loop {
                    let element = if implicit {
                        let header = self.reader.header(Encoding::ImplicitLe, limit).ok()?;
                        Element {
                            tag: header.tag,
                            vr: *b"UN",
                            length: header.len,
                        }
                    } else {
                        self.element(limit)?
                    };
                    if element.tag == ITEM_END {
                        break;
                    }
                    if element.length != UNDEFINED {
                        self.take(element.length, limit)?;
                    } else if element.vr == *b"SQ" || element.vr == *b"UN" {
                        let implicit = implicit || element.vr == *b"UN";
                        self.skip_items(implicit, limit, depth + 1)?;
                    } else {
                        self.skip(&element, limit)?;
                    }
                },
                _ => return None,
            }
        }
    }
}
