//! Data sets in Explicit VR Little Endian, uncompressed, for the media
//! profiles that allow nothing else.
//!
//! Elements are copied byte by byte and only headers change, so text in any
//! character set, private elements and damaged values stay as they are.

use std::collections::BTreeMap;
use std::io::Cursor;
use std::panic::{AssertUnwindSafe, catch_unwind};

use dicom_core::dictionary::{DataDictionary, DataDictionaryEntry, VirtualVr};
use dicom_core::{Tag, VR};
use dicom_dictionary_std::{StandardDataDictionary, tags, uids};
use viewer_dicom_core::bounded::{
    self, Encoding, Header, ITEM, ITEM_END, Reader, SEQUENCE_END, UNDEFINED, has_long_length,
};
use viewer_dicom_core::{DicomError, DicomFile};

use crate::wire;

/// Uncompressed pixels are built in memory.
const MAX_PIXELS: u64 = 2 << 30;

/// Elements to replace or add, or `None` to leave out.
type Changes = BTreeMap<Tag, Option<([u8; 2], Vec<u8>)>>;

/// Whether the pixels have to be decoded to write this without compression.
pub(crate) fn is_compressed(syntax: &str) -> bool {
    let plain = [
        wire::IMPLICIT_LE,
        wire::EXPLICIT_LE,
        wire::EXPLICIT_BE,
        wire::DEFLATED,
    ];
    !plain.contains(&syntax)
}

/// How many bytes the pixels have without compression.
pub(crate) fn pixel_bytes(file: &DicomFile) -> Option<u64> {
    let info = file.metadata().image?;
    u64::from(info.rows)
        .checked_mul(info.columns.into())?
        .checked_mul(info.samples_per_pixel.into())?
        .checked_mul(info.bits_allocated.max(8).div_ceil(8).into())?
        .checked_mul(info.frames.into())
}

/// The data set in Explicit VR Little Endian. `None` when that cannot be done
/// without a loss: Big Endian (retired), what `viewer_dicom_core` cannot
/// decode, more than 2 GiB of pixels, and overlays in unused bits of
/// compressed pixels.
pub(crate) fn to_explicit(data_set: &[u8], file: &DicomFile) -> Option<Vec<u8>> {
    // A fault in a decoder must not end the export.
    catch_unwind(AssertUnwindSafe(|| convert(data_set, file))).ok()?
}

fn convert(data_set: &[u8], file: &DicomFile) -> Option<Vec<u8>> {
    let syntax = file.metadata().transfer_syntax_uid.as_str();
    let inflated;
    let (data_set, encoding) = match syntax {
        wire::EXPLICIT_BE => return None,
        wire::DEFLATED => {
            inflated = bounded::inflate(data_set).ok()?;
            (&inflated[..], Encoding::ExplicitLe)
        }
        other => (data_set, Encoding::of(other)),
    };
    let changes = match is_compressed(syntax) {
        true => decoded(file)?,
        false => Changes::new(),
    };
    let len = data_set.len() as u64;
    let mut walk = Walk {
        data: data_set,
        reader: Reader::new(Cursor::new(data_set), 0..len).ok()?,
        signed: false,
    };
    let mut out = Vec::with_capacity(data_set.len());
    walk.main(&changes, encoding, &mut out)?;
    Some(out)
}

/// Decode the pixels, and describe them as they are now.
fn decoded(file: &DicomFile) -> Option<Changes> {
    let info = match file.image() {
        Ok(info) => info,
        // A report or the like that only uses the encoding.
        Err(DicomError::NoPixelData) => return Some(Changes::new()),
        Err(_) => return None,
    };
    let expected = pixel_bytes(file).filter(|n| *n <= MAX_PIXELS)?;
    let mut pixels = Vec::new();
    let mut image = None;
    for frame in 0..info.frames {
        let stored = file.decode_stored(frame).ok()?;
        // One header has to describe them all.
        if stored.drops_overlay || *image.get_or_insert(stored.image) != stored.image {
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
        v.resize(v.len().next_multiple_of(2), b' ');
        Some((*b"CS", v))
    };
    let planar = (image.samples_per_pixel > 1).then(|| us(0)).flatten();
    let interpretation = cs(image.photometric.defined_term()?);
    let vr = if image.bits_allocated > 8 {
        *b"OW"
    } else {
        *b"OB"
    };
    let mut changes = Changes::from([
        (tags::SAMPLES_PER_PIXEL, us(image.samples_per_pixel)),
        (tags::PHOTOMETRIC_INTERPRETATION, interpretation),
        (tags::PLANAR_CONFIGURATION, planar),
        (tags::BITS_ALLOCATED, us(image.bits_allocated)),
        (tags::BITS_STORED, us(image.bits_stored)),
        (tags::HIGH_BIT, us(image.high_bit)),
        (tags::PIXEL_REPRESENTATION, us(image.signed.into())),
        (tags::PIXEL_DATA, Some((vr, pixels))),
        (tags::EXTENDED_OFFSET_TABLE, None),
        (tags::EXTENDED_OFFSET_TABLE_LENGTHS, None),
        (tags::ENCAPSULATED_PIXEL_DATA_VALUE_TOTAL_LENGTH, None),
        // Signatures of the compressed object.
        (tags::MAC_PARAMETERS_SEQUENCE, None),
        (tags::DIGITAL_SIGNATURES_SEQUENCE, None),
    ]);
    let from = file.metadata().transfer_syntax_uid.as_str();
    if from == uids::JPEG_BASELINE8_BIT || from == uids::JPEG_EXTENDED12_BIT {
        changes.insert(tags::LOSSY_IMAGE_COMPRESSION, cs("01"));
    }
    Some(changes)
}

struct Walk<'a> {
    data: &'a [u8],
    reader: Reader<Cursor<&'a [u8]>>,
    /// Pixel Representation, which decides between US and SS.
    signed: bool,
}

impl<'a> Walk<'a> {
    fn take(&mut self, len: u32, limit: u64) -> Option<&'a [u8]> {
        let start = self.reader.position();
        self.reader.skip(len.into(), limit).ok()?;
        self.data
            .get(start as usize..self.reader.position() as usize)
    }

    /// The top level, with the padding and stray delimiters that `DicomFile`
    /// accepts there.
    fn main(&mut self, changes: &Changes, encoding: Encoding, out: &mut Vec<u8>) -> Option<()> {
        let limit = self.reader.end();
        let mut new = changes.iter().peekable();
        loop {
            let header = match self.reader.left(limit) >= 8 {
                true => Some(self.reader.header(encoding, limit).ok()?),
                false => None,
            };
            let header = header.filter(|h| h.tag != Tag(0, 0));
            // Changes that come before this element, in order of tags.
            let here = header.as_ref().map(|h| h.tag);
            if here == Some(ITEM_END) {
                continue;
            }
            while let Some((tag, value)) =
                new.next_if(|(tag, _)| here.is_none_or(|here| **tag <= here))
            {
                if let Some((vr, value)) = value {
                    wire::put(out, *tag, *vr, value);
                }
            }
            let Some(header) = header else {
                return Some(());
            };
            if changes.contains_key(&header.tag) {
                wire::skip(&mut self.reader, encoding, &header, limit, 0).ok()?;
                continue;
            }
            let (start, before) = (out.len(), self.reader.position());
            if self.element(encoding, &header, limit, 0, out).is_none() {
                // A compressed icon. It may be left out, anything else not.
                if header.tag != tags::ICON_IMAGE_SEQUENCE {
                    return None;
                }
                out.truncate(start);
                self.reader.go_to(before).ok()?;
                wire::skip(&mut self.reader, encoding, &header, limit, 0).ok()?;
            }
        }
    }

    fn vr(&self, header: &Header) -> [u8; 2] {
        if let Some(code) = header.code {
            return code;
        }
        // Private creators are the only private elements with a known VR.
        if header.tag.0 % 2 == 1 && matches!(header.tag.1, 0x10..=0xFF) {
            return *b"LO";
        }
        let vr = match StandardDataDictionary.by_tag(header.tag).map(|e| e.vr()) {
            Some(VirtualVr::Xs) if self.signed => VR::SS,
            Some(vr) => vr.relaxed(),
            None => VR::UN,
        };
        vr.to_bytes()
    }

    fn element(
        &mut self,
        encoding: Encoding,
        header: &Header,
        limit: u64,
        depth: u32,
        out: &mut Vec<u8>,
    ) -> Option<()> {
        if header.tag.0 == ITEM.0 {
            return None;
        }
        let vr = self.vr(header);
        // The lengths of groups are retired, and may be wrong now.
        if header.tag.1 == 0 {
            return wire::skip(&mut self.reader, encoding, header, limit, depth).ok();
        }
        if vr == *b"SQ" {
            return self.sequence(encoding, header, limit, depth, out);
        }
        if header.len != UNDEFINED {
            let value = self.take(header.len, limit)?;
            if header.tag == tags::PIXEL_REPRESENTATION {
                self.signed = value.first() == Some(&1);
            }
            let long = value.len() > usize::from(u16::MAX);
            let vr = if long && !has_long_length(vr) {
                *b"UN"
            } else {
                vr
            };
            wire::put_header(out, header.tag, vr, header.len);
            out.extend(value);
            return Some(());
        }
        // Compressed pixels cannot stay.
        if vr != *b"UN" {
            return None;
        }
        // Implicit VR stays inside UN without a length, PS3.5 6.2.2.
        let start = self.reader.position() as usize;
        wire::skip(&mut self.reader, encoding, header, limit, depth).ok()?;
        wire::put_header(out, header.tag, vr, UNDEFINED);
        out.extend(self.data.get(start..self.reader.position() as usize)?);
        Some(())
    }

    fn end_of(&self, len: u32, limit: u64) -> Option<Option<u64>> {
        if len == UNDEFINED {
            return Some(None);
        }
        let fits = u64::from(len) <= self.reader.left(limit);
        fits.then(|| Some(self.reader.position() + u64::from(len)))
    }

    fn sequence(
        &mut self,
        encoding: Encoding,
        header: &Header,
        limit: u64,
        depth: u32,
        out: &mut Vec<u8>,
    ) -> Option<()> {
        self.reader.check_depth(depth + 1).ok()?;
        let end = self.end_of(header.len, limit)?;
        let limit = end.unwrap_or(limit);
        wire::put_header(out, header.tag, *b"SQ", UNDEFINED);
        while end.is_none_or(|end| self.reader.position() < end) {
            let item = self.reader.header(encoding, limit).ok()?;
            if item.tag == SEQUENCE_END {
                break;
            }
            if item.tag != ITEM {
                return None;
            }
            wire::put_header(out, ITEM, *b"  ", UNDEFINED);
            let item_end = self.end_of(item.len, limit)?;
            let limit = item_end.unwrap_or(limit);
            while item_end.is_none_or(|end| self.reader.position() < end) {
                let inner = self.reader.header(encoding, limit).ok()?;
                if inner.tag == ITEM_END {
                    break;
                }
                self.element(encoding, &inner, limit, depth + 1, out)?;
            }
            if let Some(end) = item_end {
                self.reader.go_to(end).ok()?;
            }
            wire::put_header(out, ITEM_END, *b"  ", 0);
        }
        if let Some(end) = end {
            self.reader.go_to(end).ok()?;
        }
        wire::put_header(out, SEQUENCE_END, *b"  ", 0);
        Some(())
    }
}
