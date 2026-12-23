//! Reading and writing of encoded data sets.
//!
//! Values stay as the bytes of the source, so nothing that is kept is decoded
//! and encoded again. Lengths are checked against the data that is there.

use std::borrow::Cow;
use std::io::{self, Write};

use dicom_core::dictionary::{DataDictionary, DataDictionaryEntry, VirtualVr};
use dicom_core::{Tag, VR};
use dicom_dictionary_std::StandardDataDictionary;

use crate::error::{Error, Result};

const MAX_DEPTH: u32 = 64;
const UNDEFINED: u32 = u32::MAX;
const ITEM: Tag = Tag(0xFFFE, 0xE000);
const ITEM_END: Tag = Tag(0xFFFE, 0xE00D);
const SEQUENCE_END: Tag = Tag(0xFFFE, 0xE0DD);
pub(crate) const PIXEL_DATA: Tag = Tag(0x7FE0, 0x0010);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Syntax {
    ImplicitLe,
    ExplicitLe,
    ExplicitBe,
}

#[derive(Clone, Debug)]
pub(crate) enum Value<'a> {
    Bytes(Cow<'a, [u8]>),
    Items(Vec<Vec<Element<'a>>>),
    /// The items of encapsulated pixel data as encoded, without the delimiter
    /// that ends the sequence.
    Fragments(&'a [u8]),
}

#[derive(Clone, Debug)]
pub(crate) struct Element<'a> {
    pub tag: Tag,
    pub vr: VR,
    pub value: Value<'a>,
}

impl<'a> Element<'a> {
    pub fn text(tag: Tag, vr: VR, text: impl Into<Vec<u8>>) -> Self {
        Self {
            tag,
            vr,
            value: Value::Bytes(Cow::Owned(text.into())),
        }
    }

    /// Value bytes, empty for sequences and fragments.
    pub fn bytes(&self) -> &[u8] {
        match &self.value {
            Value::Bytes(b) => b,
            _ => &[],
        }
    }

    pub fn is_empty(&self) -> bool {
        match &self.value {
            Value::Bytes(b) => trim(b).is_empty(),
            Value::Items(i) => i.is_empty(),
            Value::Fragments(f) => f.is_empty(),
        }
    }
}

/// Without the padding that DICOM allows around text.
pub(crate) fn trim(mut bytes: &[u8]) -> &[u8] {
    while let [b' ', rest @ ..] = bytes {
        bytes = rest;
    }
    while let [rest @ .., b' ' | 0] = bytes {
        bytes = rest;
    }
    bytes
}

pub(crate) fn find<'e, 'a>(set: &'e [Element<'a>], tag: Tag) -> Option<&'e Element<'a>> {
    set.iter().find(|e| e.tag == tag)
}

/// The VR that the standard gives a tag, or `None` when it is not known.
pub(crate) fn dictionary_vr(tag: Tag) -> Option<VirtualVr> {
    if tag.0 % 2 == 1 {
        return None;
    }
    StandardDataDictionary.by_tag(tag).map(|e| e.vr())
}

pub(crate) fn is_text(vr: VR) -> bool {
    use VR::{AE, AS, CS, DA, DS, DT, IS, LO, LT, PN, SH, ST, TM, UC, UI, UR, UT};
    matches!(
        vr,
        AE | AS | CS | DA | DS | DT | IS | LO | LT | PN | SH | ST | TM | UC | UI | UR | UT
    )
}

fn has_long_header(vr: VR) -> bool {
    use VR::{OB, OD, OF, OL, OV, OW, SQ, SV, UC, UN, UR, UT, UV};
    matches!(
        vr,
        OB | OD | OF | OL | OV | OW | SQ | SV | UC | UN | UR | UT | UV
    )
}

struct Header {
    tag: Tag,
    vr: VR,
    len: u32,
}

pub(crate) struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    pub fn new(data: &'a [u8], pos: usize) -> Self {
        Self { data, pos }
    }

    fn malformed<T>(&self, reason: &'static str) -> Result<T> {
        Err(Error::Malformed {
            offset: self.pos,
            reason,
        })
    }

    fn take(&mut self, len: usize, limit: usize) -> Result<&'a [u8]> {
        let end = self.pos.checked_add(len).filter(|e| *e <= limit);
        match end.and_then(|e| self.data.get(self.pos..e)) {
            Some(bytes) => {
                self.pos += len;
                Ok(bytes)
            }
            None => self.malformed("an element is longer than the data that holds it"),
        }
    }

    fn array<const N: usize>(&mut self, limit: usize) -> Result<[u8; N]> {
        let mut out = [0; N];
        out.copy_from_slice(self.take(N, limit)?);
        Ok(out)
    }

    fn u16(&mut self, syntax: Syntax, limit: usize) -> Result<u16> {
        let b = self.array(limit)?;
        Ok(match syntax {
            Syntax::ExplicitBe => u16::from_be_bytes(b),
            _ => u16::from_le_bytes(b),
        })
    }

    fn u32(&mut self, syntax: Syntax, limit: usize) -> Result<u32> {
        let b = self.array(limit)?;
        Ok(match syntax {
            Syntax::ExplicitBe => u32::from_be_bytes(b),
            _ => u32::from_le_bytes(b),
        })
    }

    fn header(&mut self, syntax: Syntax, limit: usize) -> Result<Header> {
        let tag = Tag(self.u16(syntax, limit)?, self.u16(syntax, limit)?);
        if tag.0 == 0xFFFE || syntax == Syntax::ImplicitLe {
            let len = self.u32(syntax, limit)?;
            let vr = dictionary_vr(tag).map_or(VR::UN, VirtualVr::relaxed);
            return Ok(Header { tag, vr, len });
        }
        // Unknown codes have a 32-bit length, as all VRs added later do.
        let vr = VR::from_binary(self.array(limit)?).unwrap_or(VR::UN);
        let len = if has_long_header(vr) {
            self.take(2, limit)?;
            self.u32(syntax, limit)?
        } else {
            u32::from(self.u16(syntax, limit)?)
        };
        Ok(Header { tag, vr, len })
    }

    fn value(
        &mut self,
        h: &mut Header,
        syntax: Syntax,
        limit: usize,
        depth: u32,
    ) -> Result<Value<'a>> {
        if h.len == UNDEFINED {
            if h.tag == PIXEL_DATA {
                return self.fragments(syntax, limit);
            }
            if h.vr == VR::UN && syntax != Syntax::ImplicitLe {
                // PS3.5 6.2.2: the content is implicit VR little endian. Some
                // writers use the syntax of the file instead.
                let start = self.pos;
                let items = self
                    .items(limit, None, Syntax::ImplicitLe, depth + 1)
                    .or_else(|_| {
                        self.pos = start;
                        self.items(limit, None, syntax, depth + 1)
                    })?;
                // Numbers in it may have the wrong byte order for this file.
                if syntax == Syntax::ExplicitLe && dictionary_vr(h.tag).is_some() {
                    h.vr = VR::SQ;
                    return Ok(Value::Items(items));
                }
                return Ok(Value::Bytes(Cow::Borrowed(&[])));
            }
            h.vr = VR::SQ;
            return self.items(limit, None, syntax, depth + 1).map(Value::Items);
        }
        let start = self.pos;
        let bytes = self.take(h.len as usize, limit)?;
        if h.tag.0 % 2 == 1 {
            return Ok(Value::Bytes(Cow::Borrowed(bytes))); // private: never kept
        }
        if h.vr == VR::SQ {
            let end = self.pos;
            self.pos = start;
            return self
                .items(end, Some(end), syntax, depth + 1)
                .map(Value::Items);
        }
        // A standard attribute stored as UN: use the VR it should have.
        if h.vr == VR::UN
            && syntax != Syntax::ImplicitLe
            && let Some(known) = dictionary_vr(h.tag).map(VirtualVr::relaxed)
        {
            if known == VR::SQ && syntax == Syntax::ExplicitLe {
                let end = self.pos;
                self.pos = start;
                let items = self.items(end, Some(end), Syntax::ImplicitLe, depth + 1);
                self.pos = end;
                if let Ok(items) = items {
                    h.vr = VR::SQ;
                    return Ok(Value::Items(items));
                }
            } else if syntax == Syntax::ExplicitLe || is_text(known) {
                h.vr = known;
            }
        }
        Ok(Value::Bytes(Cow::Borrowed(bytes)))
    }

    fn items(
        &mut self,
        limit: usize,
        end: Option<usize>,
        syntax: Syntax,
        depth: u32,
    ) -> Result<Vec<Vec<Element<'a>>>> {
        if depth > MAX_DEPTH {
            return self.malformed("sequences are nested too deeply");
        }
        let mut items = Vec::new();
        loop {
            if end.is_some_and(|e| self.pos >= e) {
                return Ok(items);
            }
            let item = self.header(syntax, limit)?;
            match item.tag {
                SEQUENCE_END => return Ok(items),
                ITEM => {}
                _ => return self.malformed("a sequence holds something other than items"),
            }
            let item_end = if item.len == UNDEFINED {
                None
            } else {
                match self.pos.checked_add(item.len as usize) {
                    Some(e) if e <= limit => Some(e),
                    _ => return self.malformed("an item is longer than its sequence"),
                }
            };
            let inner = item_end.unwrap_or(limit);
            let mut set = Vec::new();
            while item_end.is_none_or(|e| self.pos < e) {
                let mut h = self.header(syntax, inner)?;
                if h.tag == ITEM_END {
                    break;
                }
                if h.tag.0 == 0xFFFE {
                    return self.malformed("an item has no end");
                }
                let value = self.value(&mut h, syntax, inner, depth)?;
                set.push(Element {
                    tag: h.tag,
                    vr: h.vr,
                    value,
                });
            }
            items.push(set);
        }
    }

    fn fragments(&mut self, syntax: Syntax, limit: usize) -> Result<Value<'a>> {
        let start = self.pos;
        loop {
            let end = self.pos;
            if end == limit {
                // Only the delimiter is missing; the writer adds it.
                return Ok(Value::Fragments(&self.data[start..end]));
            }
            let h = self.header(syntax, limit)?;
            match h.tag {
                SEQUENCE_END => return Ok(Value::Fragments(&self.data[start..end])),
                ITEM if h.len != UNDEFINED => self.take(h.len as usize, limit)?,
                _ => return self.malformed("pixel data holds something other than fragments"),
            };
        }
    }

    /// Read a whole data set. Data after the pixel data that cannot be read is
    /// left out; anywhere else it is an error.
    pub fn data_set(mut self, syntax: Syntax) -> Result<Vec<Element<'a>>> {
        let limit = self.data.len();
        let mut set = Vec::new();
        let mut after_pixels = false;
        while limit - self.pos >= 8 {
            if self.data[self.pos..].starts_with(&[0; 4]) {
                break; // zero padding after the data set
            }
            let element = self.header(syntax, limit).and_then(|mut h| {
                if h.tag.0 == 0xFFFE {
                    return Ok(None);
                }
                let value = self.value(&mut h, syntax, limit, 0)?;
                Ok(Some(Element {
                    tag: h.tag,
                    vr: h.vr,
                    value,
                }))
            });
            match element {
                Ok(Some(e)) => {
                    after_pixels |= e.tag == PIXEL_DATA;
                    set.push(e);
                }
                Ok(None) => {} // stray delimiter
                Err(_) if after_pixels => break,
                Err(e) => return Err(e),
            }
        }
        Ok(set)
    }

    /// Read group 0002, which is always explicit VR little endian. Returns
    /// the elements and where the data set starts.
    pub fn file_meta(mut self) -> Result<(Vec<Element<'a>>, usize)> {
        let limit = self.data.len();
        let mut set = Vec::new();
        while self.data.get(self.pos..self.pos + 2) == Some(&[2, 0]) {
            let mut h = self.header(Syntax::ExplicitLe, limit)?;
            let value = self.value(&mut h, Syntax::ExplicitLe, limit, 0)?;
            set.push(Element {
                tag: h.tag,
                vr: h.vr,
                value,
            });
        }
        Ok((set, self.pos))
    }
}

/// Write elements in the given order. Sequences get undefined lengths.
pub(crate) fn write_set(out: &mut dyn Write, set: &[Element], syntax: Syntax) -> io::Result<()> {
    set.iter().try_for_each(|e| write_element(out, e, syntax))
}

fn write_element(out: &mut dyn Write, e: &Element, syntax: Syntax) -> io::Result<()> {
    match &e.value {
        Value::Bytes(bytes) => {
            let odd = bytes.len() % 2;
            let len = u32::try_from(bytes.len() + odd)
                .ok()
                .filter(|l| *l != UNDEFINED)
                .ok_or(io::ErrorKind::InvalidData)?;
            write_header(out, e.tag, Some(e.vr), len, syntax)?;
            out.write_all(bytes)?;
            if odd == 1 {
                let text = is_text(e.vr) && e.vr != VR::UI;
                out.write_all(if text { b" " } else { b"\0" })?;
            }
            Ok(())
        }
        Value::Items(items) => {
            write_header(out, e.tag, Some(VR::SQ), UNDEFINED, syntax)?;
            for item in items {
                write_header(out, ITEM, None, UNDEFINED, syntax)?;
                write_set(out, item, syntax)?;
                write_header(out, ITEM_END, None, 0, syntax)?;
            }
            write_header(out, SEQUENCE_END, None, 0, syntax)
        }
        Value::Fragments(bytes) => {
            write_header(out, e.tag, Some(VR::OB), UNDEFINED, syntax)?;
            out.write_all(bytes)?;
            write_header(out, SEQUENCE_END, None, 0, syntax)
        }
    }
}

fn write_header(
    out: &mut dyn Write,
    tag: Tag,
    vr: Option<VR>,
    len: u32,
    syntax: Syntax,
) -> io::Result<()> {
    let big = syntax == Syntax::ExplicitBe;
    let two = |v: u16| {
        if big {
            v.to_be_bytes()
        } else {
            v.to_le_bytes()
        }
    };
    let four = |v: u32| {
        if big {
            v.to_be_bytes()
        } else {
            v.to_le_bytes()
        }
    };
    out.write_all(&two(tag.0))?;
    out.write_all(&two(tag.1))?;
    let Some(vr) = vr.filter(|_| syntax != Syntax::ImplicitLe) else {
        return out.write_all(&four(len));
    };
    if !has_long_header(vr) {
        if let Ok(short) = u16::try_from(len) {
            out.write_all(vr.to_string().as_bytes())?;
            return out.write_all(&two(short));
        }
        // PS3.5 6.2.2: a value that is too long for its VR is stored as UN.
        out.write_all(b"UN\0\0")?;
        return out.write_all(&four(len));
    }
    out.write_all(vr.to_string().as_bytes())?;
    out.write_all(&[0, 0])?;
    out.write_all(&four(len))
}

/// Order by tag, as DICOM requires. Of repeated tags the first stays.
pub(crate) fn sort(set: &mut Vec<Element>) {
    set.sort_by_key(|e| e.tag);
    set.dedup_by_key(|e| e.tag);
}
