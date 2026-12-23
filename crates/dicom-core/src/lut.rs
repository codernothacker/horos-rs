//! Lookup tables: palette colour (PS3.3 C.7.6.3.1.5, C.7.6.3.1.6, C.7.9.2),
//! modality (C.11.1) and values of interest (C.11.2).

use dicom_core::Tag;
use viewer_types::VoiLut;

use crate::attrs::{self, Attr, Obj, items, numbers, text};
use crate::error::Result;

const DESCRIPTORS: [Attr; 3] = [
    Attr(Tag(0x0028, 0x1101), "RedPaletteColorLookupTableDescriptor"),
    Attr(
        Tag(0x0028, 0x1102),
        "GreenPaletteColorLookupTableDescriptor",
    ),
    Attr(Tag(0x0028, 0x1103), "BluePaletteColorLookupTableDescriptor"),
];
const DATA: [Attr; 3] = [
    Attr(Tag(0x0028, 0x1201), "RedPaletteColorLookupTableData"),
    Attr(Tag(0x0028, 0x1202), "GreenPaletteColorLookupTableData"),
    Attr(Tag(0x0028, 0x1203), "BluePaletteColorLookupTableData"),
];
const SEGMENTED: [Attr; 3] = [
    Attr(
        Tag(0x0028, 0x1221),
        "SegmentedRedPaletteColorLookupTableData",
    ),
    Attr(
        Tag(0x0028, 0x1222),
        "SegmentedGreenPaletteColorLookupTableData",
    ),
    Attr(
        Tag(0x0028, 0x1223),
        "SegmentedBluePaletteColorLookupTableData",
    ),
];

pub(crate) struct Palette {
    channels: [Channel; 3],
}

struct Channel {
    first: i64,
    /// Never empty.
    table: Vec<u8>,
}

impl Palette {
    pub fn read(obj: &Obj, signed: bool) -> Result<Self> {
        let [r, g, b] = [0, 1, 2].map(|i| channel(obj, i, signed));
        Ok(Self {
            channels: [r?, g?, b?],
        })
    }

    /// Values outside the table take its first or last colour.
    pub fn color(&self, value: i64) -> [u8; 3] {
        [0, 1, 2].map(|i| {
            let c: &Channel = &self.channels[i];
            let at = (value - c.first).clamp(0, c.table.len() as i64 - 1);
            c.table[at as usize]
        })
    }
}

/// Number of entries, first value mapped and bits per entry.
fn descriptor(obj: &Obj, a: Attr, signed: bool) -> Result<(usize, i64, i32)> {
    let values = numbers(obj, a)?.ok_or_else(|| a.missing())?;
    let &[entries, first, bits] = values.as_slice() else {
        return Err(a.invalid(format!("{values:?}")));
    };
    // The numbers are 16-bit, but the VR in the file may have the wrong sign.
    let entries = match entries as i32 as u16 {
        0 => 65_536,
        n => usize::from(n),
    };
    let first = first as i32 as u16;
    let first = if signed {
        i64::from(first as i16)
    } else {
        i64::from(first)
    };
    Ok((entries, first, bits as i32))
}

/// Entries kept as 16-bit words, or as bytes when they have at most 8 bits.
fn entries_of(data: &[u8], entries: usize, wide: bool) -> Option<Vec<u16>> {
    if data.len() >= entries * 2 {
        Some(words(data).take(entries).collect())
    } else if !wide && data.len() >= entries {
        Some(data[..entries].iter().map(|b| u16::from(*b)).collect())
    } else {
        None
    }
}

const LUT_DESCRIPTOR: Attr = Attr(Tag(0x0028, 0x3002), "LUTDescriptor");
const LUT_EXPLANATION: Attr = Attr(Tag(0x0028, 0x3003), "LUTExplanation");
const LUT_DATA: Attr = Attr(Tag(0x0028, 0x3006), "LUTData");

/// Descriptor and entries of an item of a modality or VOI LUT sequence. The
/// entries take at most twice the space of the data in the file.
fn table(item: &Obj, signed: bool) -> Result<(i64, Vec<u16>, i32)> {
    let (entries, first, bits) = descriptor(item, LUT_DESCRIPTOR, signed)?;
    let data = item
        .get(LUT_DATA.0)
        .and_then(|e| e.to_bytes().ok())
        .ok_or_else(|| LUT_DATA.missing())?;
    let table = entries_of(&data, entries, bits > 8)
        .ok_or_else(|| LUT_DATA.invalid(format!("{} bytes for {entries} entries", data.len())))?;
    Ok((first, table, bits))
}

/// One item of the VOI LUT Sequence. `signed` says whether its input can be
/// negative, which decides how the first mapped value is read.
pub(crate) fn voi_lut(item: &Obj, signed: bool) -> Result<VoiLut> {
    let (first, entries, bits) = table(item, signed)?;
    let explanation = text(item, LUT_EXPLANATION);
    u32::try_from(bits)
        .ok()
        .and_then(|bits| VoiLut::new(first as i32, entries, bits, explanation))
        .ok_or_else(|| LUT_DESCRIPTOR.invalid(format!("{bits} bits per entry")))
}

/// Replaces rescale slope and intercept in some files.
pub(crate) struct ModalityLut {
    first: i64,
    /// Never empty.
    table: Vec<f32>,
}

impl ModalityLut {
    pub fn read(obj: &Obj, signed: bool) -> Result<Option<Self>> {
        let Some(item) = items(obj, attrs::MODALITY_LUT).first() else {
            return Ok(None);
        };
        let (first, table, _) = table(item, signed)?;
        Ok(Some(Self {
            first,
            table: table.into_iter().map(f32::from).collect(),
        }))
    }

    pub fn value(&self, stored: i64) -> f32 {
        let at = (stored - self.first).clamp(0, self.table.len() as i64 - 1);
        self.table[at as usize]
    }
}

fn channel(obj: &Obj, i: usize, signed: bool) -> Result<Channel> {
    let (entries, first, bits) = descriptor(obj, DESCRIPTORS[i], signed)?;
    let wide = match bits {
        8 => false,
        16 => true,
        other => return Err(DESCRIPTORS[i].invalid(format!("{other} bits per entry"))),
    };

    let bytes = |a: Attr| obj.get(a.0).and_then(|e| e.to_bytes().ok());
    let table: Vec<u16> = if let Some(data) = bytes(DATA[i]) {
        entries_of(&data, entries, wide)
            .ok_or_else(|| DATA[i].invalid(format!("{} bytes for {entries} entries", data.len())))?
    } else if let Some(data) = bytes(SEGMENTED[i]) {
        let source: Vec<u16> = if wide {
            words(&data).collect()
        } else {
            data.iter().map(|b| u16::from(*b)).collect()
        };
        let table = expand_segments(&source, entries, wide)
            .ok_or_else(|| SEGMENTED[i].invalid("damaged segment"))?;
        if table.len() != entries {
            return Err(SEGMENTED[i].invalid(format!("{} of {entries} entries", table.len())));
        }
        table
    } else {
        return Err(DATA[i].missing());
    };
    // Some writers declare 16 bits but only fill the low byte.
    let shift = if wide && table.iter().any(|v| *v > 255) {
        8
    } else {
        0
    };
    let table = table.into_iter().map(|v| (v >> shift) as u8).collect();
    Ok(Channel { first, table })
}

fn words(data: &[u8]) -> impl Iterator<Item = u16> + '_ {
    data.as_chunks::<2>()
        .0
        .iter()
        .map(|b| u16::from_le_bytes(*b))
}

/// `None` when the segments are damaged. Output is limited to `limit`.
fn expand_segments(source: &[u16], limit: usize, wide: bool) -> Option<Vec<u16>> {
    /// Read one discrete or linear segment; returns the position after it.
    fn segment(source: &[u16], at: usize, limit: usize, out: &mut Vec<u16>) -> Option<usize> {
        let (kind, length) = (*source.get(at)?, usize::from(*source.get(at + 1)?));
        if out.len() + length > limit {
            return None;
        }
        let at = at + 2;
        match kind {
            0 => {
                out.extend_from_slice(source.get(at..at + length)?);
                Some(at + length)
            }
            1 => {
                let start = i64::from(*out.last()?);
                let end = i64::from(*source.get(at)?);
                for i in 1..=length as i64 {
                    out.push((start + (end - start) * i / length as i64) as u16);
                }
                Some(at + 1)
            }
            _ => None,
        }
    }
    let mut out = Vec::new();
    let mut at = 0;
    while at < source.len() && out.len() < limit {
        if source[at] != 2 {
            at = segment(source, at, limit, &mut out)?;
            continue;
        }
        // Indirect: repeat earlier segments, found by byte offset.
        let count = *source.get(at + 1)?;
        let low = u32::from(*source.get(at + 2)?);
        let (offset, next) = if wide {
            (low | u32::from(*source.get(at + 3)?) << 16, at + 4)
        } else {
            let mut offset = low;
            for i in 1..4 {
                offset |= u32::from(*source.get(at + 2 + i)?) << (8 * i);
            }
            (offset, at + 6)
        };
        let mut from = offset as usize / if wide { 2 } else { 1 };
        for _ in 0..count {
            from = segment(source, from, limit, &mut out)?;
        }
        at = next;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn segmented_table() {
        // Discrete 0, linear up to 100 in 4 steps, then both again.
        let source = [0, 1, 0, 1, 4, 100, 2, 2, 0, 0];
        let out = expand_segments(&source, 10, true).unwrap();
        assert_eq!(out, [0, 25, 50, 75, 100, 0, 25, 50, 75, 100]);
        // An indirect segment may not refer to itself or grow past the limit.
        assert!(expand_segments(&[2, 1, 0, 0], 10, true).is_none());
        assert!(expand_segments(&source, 8, true).is_none());
        // Zero-length linear segments must not divide by zero.
        assert_eq!(expand_segments(&[0, 1, 7, 1, 0, 9], 1, true).unwrap(), [7]);
    }
}
