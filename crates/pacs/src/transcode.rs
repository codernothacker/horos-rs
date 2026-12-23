//! Compressed files as uncompressed data sets, for nodes that accept nothing
//! else.
//!
//! Compressed files always use Explicit VR Little Endian. Their elements are
//! copied byte by byte, and only the headers change for Implicit VR. So text
//! in any character set, private elements and damaged values stay as they are.

use std::collections::BTreeMap;
use std::panic::catch_unwind;
use std::path::Path;

use dicom_core::Tag;
use dicom_dictionary_std::{tags, uids};
use viewer_dicom_core::DicomFile;
use viewer_net::{TranscodeError, TranscodeRequest, Transcoder, uid};

/// Uncompressed pixels are built in memory.
const MAX_PIXELS: u64 = 2 << 30;
/// Sequences in sequences.
const MAX_DEPTH: u32 = 64;
const UNDEFINED: u32 = u32::MAX;

const ITEM: Tag = Tag(0xFFFE, 0xE000);
const ITEM_END: Tag = Tag(0xFFFE, 0xE00D);
const SEQUENCE_END: Tag = Tag(0xFFFE, 0xE0DD);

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

pub(crate) fn transcode(path: &Path, from: &str, implicit: bool) -> Option<Vec<u8>> {
    if from == uid::DEFLATED_EXPLICIT_VR_LE || from == uid::EXPLICIT_VR_BE {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    let data = data_set(&bytes)?;
    let changes = decoded(path, from)?;
    let mut out = Vec::with_capacity(data.len());
    let mut walk = Walk { data, implicit };
    walk.elements(Some(&changes), None, 0, &mut out)?;
    walk.data.is_empty().then_some(out)
}

/// What follows the File Meta group. `FileMetaTable` would allocate whatever
/// length a damaged file claims, up to 4 GiB.
fn data_set(file: &[u8]) -> Option<&[u8]> {
    let data = file.get(128..)?.strip_prefix(b"DICM")?;
    let implicit = false;
    let mut walk = Walk { data, implicit };
    while walk.data.starts_with(&[2, 0]) {
        let element = walk.element()?;
        walk.take(element.length as usize)?;
    }
    Some(walk.data)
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
    let mut pixels = Vec::with_capacity(expected as usize);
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

/// Goes through a data set in Explicit VR Little Endian.
#[derive(Clone, Copy)]
struct Walk<'a> {
    data: &'a [u8],
    implicit: bool,
}

struct Element {
    tag: Tag,
    vr: [u8; 2],
    length: u32,
}

fn is_long(vr: [u8; 2]) -> bool {
    matches!(
        &vr,
        b"OB"
            | b"OD"
            | b"OF"
            | b"OL"
            | b"OV"
            | b"OW"
            | b"SQ"
            | b"SV"
            | b"UC"
            | b"UN"
            | b"UR"
            | b"UT"
            | b"UV"
    )
}

impl<'a> Walk<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (head, rest) = self.data.split_at_checked(n)?;
        self.data = rest;
        Some(head)
    }

    fn u16(&mut self) -> Option<u16> {
        self.take(2)?.try_into().ok().map(u16::from_le_bytes)
    }

    fn u32(&mut self) -> Option<u32> {
        self.take(4)?.try_into().ok().map(u32::from_le_bytes)
    }

    fn tag(&mut self) -> Option<Tag> {
        Some(Tag(self.u16()?, self.u16()?))
    }

    fn element(&mut self) -> Option<Element> {
        let tag = self.tag()?;
        if tag.0 == ITEM.0 {
            let length = self.u32()?;
            return Some(Element {
                tag,
                vr: *b"  ",
                length,
            });
        }
        let vr: [u8; 2] = self.take(2)?.try_into().ok()?;
        if !vr.iter().all(u8::is_ascii_uppercase) {
            return None;
        }
        let length = if is_long(vr) {
            self.take(2)?;
            self.u32()?
        } else {
            self.u16()?.into()
        };
        Some(Element { tag, vr, length })
    }

    fn write_header(&self, out: &mut Vec<u8>, tag: Tag, vr: [u8; 2], length: u32) -> Option<()> {
        out.extend(tag.0.to_le_bytes());
        out.extend(tag.1.to_le_bytes());
        if self.implicit || tag.0 == ITEM.0 {
            out.extend(length.to_le_bytes());
        } else if is_long(vr) {
            out.extend(vr);
            out.extend([0, 0]);
            out.extend(length.to_le_bytes());
        } else {
            out.extend(vr);
            out.extend(u16::try_from(length).ok()?.to_le_bytes());
        }
        Some(())
    }

    /// Copy elements up to the end of the data, or up to the tag `until`,
    /// which is read as well.
    fn elements(
        &mut self,
        changes: Option<&Changes>,
        until: Option<Tag>,
        depth: u32,
        out: &mut Vec<u8>,
    ) -> Option<()> {
        if depth > MAX_DEPTH {
            return None;
        }
        let mut new = changes.into_iter().flatten().peekable();
        loop {
            let element = if self.data.is_empty() {
                None
            } else {
                Some(self.element()?)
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
                self.skip(&element)?;
                continue;
            }
            let start = out.len();
            let before = *self;
            if self.value(&element, depth, out).is_none() {
                // A compressed icon. It may be left out, anything else not.
                if depth > 0 || element.tag != tags::ICON_IMAGE_SEQUENCE {
                    return None;
                }
                *self = before;
                out.truncate(start);
                self.skip(&element)?;
            }
        }
    }

    fn value(&mut self, e: &Element, depth: u32, out: &mut Vec<u8>) -> Option<()> {
        if e.vr != *b"SQ" {
            if e.length != UNDEFINED {
                self.write_header(out, e.tag, e.vr, e.length)?;
                out.extend(self.take(e.length as usize)?);
                return Some(());
            }
            // Pixels cannot be compressed any more.
            if e.vr != *b"UN" {
                return None;
            }
            // A sequence that is in Implicit VR already, PS3.5 6.2.2.
            let start = self.data;
            self.skip_items(true, depth + 1)?;
            self.write_header(out, e.tag, e.vr, UNDEFINED)?;
            out.extend(&start[..start.len() - self.data.len()]);
            return Some(());
        }
        let mut items = *self;
        if e.length != UNDEFINED {
            items.data = self.take(e.length as usize)?;
        }
        self.write_header(out, e.tag, e.vr, UNDEFINED)?;
        loop {
            if items.data.is_empty() {
                if e.length == UNDEFINED {
                    return None;
                }
                break;
            }
            let item = items.element()?;
            if item.tag == SEQUENCE_END {
                break;
            }
            if item.tag != ITEM {
                return None;
            }
            self.write_header(out, ITEM, item.vr, UNDEFINED)?;
            if item.length == UNDEFINED {
                items.elements(None, Some(ITEM_END), depth + 1, out)?;
            } else {
                let mut inner = items;
                inner.data = items.take(item.length as usize)?;
                inner.elements(None, None, depth + 1, out)?;
            }
            self.write_header(out, ITEM_END, item.vr, 0)?;
        }
        self.write_header(out, SEQUENCE_END, *b"  ", 0)?;
        if e.length == UNDEFINED {
            self.data = items.data;
        }
        Some(())
    }

    fn skip(&mut self, e: &Element) -> Option<()> {
        if e.length != UNDEFINED {
            return self.take(e.length as usize).map(drop);
        }
        if e.vr == *b"SQ" || e.vr == *b"UN" {
            return self.skip_items(e.vr == *b"UN", 1);
        }
        // Fragments.
        loop {
            let item = self.element()?;
            match item.tag {
                SEQUENCE_END => return Some(()),
                ITEM if item.length != UNDEFINED => self.take(item.length as usize)?,
                _ => return None,
            };
        }
    }

    /// Up to the end of a sequence of undefined length.
    fn skip_items(&mut self, implicit: bool, depth: u32) -> Option<()> {
        if depth > MAX_DEPTH {
            return None;
        }
        loop {
            let item = self.element()?;
            match item.tag {
                SEQUENCE_END => return Some(()),
                ITEM if item.length != UNDEFINED => {
                    self.take(item.length as usize)?;
                }
                ITEM => loop {
                    let element = if implicit {
                        Element {
                            tag: self.tag()?,
                            vr: *b"UN",
                            length: self.u32()?,
                        }
                    } else {
                        self.element()?
                    };
                    if element.tag == ITEM_END {
                        break;
                    }
                    if element.length != UNDEFINED {
                        self.take(element.length as usize)?;
                    } else if element.vr == *b"SQ" || element.vr == *b"UN" {
                        self.skip_items(implicit || element.vr == *b"UN", depth + 1)?;
                    } else {
                        self.skip(&element)?;
                    }
                },
                _ => return None,
            }
        }
    }
}
