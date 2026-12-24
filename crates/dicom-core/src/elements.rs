//! Every element of a file as it is written there, for a person who wants to look at it.
//!
//! [`DicomFile`](crate::DicomFile) repairs what it reads and refuses what it cannot
//! understand. Here nothing is repaired: a damaged file gives what can be read, and
//! [`Elements::faults`] says what cannot. The file is only read.

use std::borrow::Cow;
use std::fs::File;
use std::io::{self, Cursor, Read, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use dicom_core::dictionary::{DataDictionary, DataDictionaryEntry};
use dicom_core::{Tag, VR};
use dicom_dictionary_std::StandardDataDictionary;

use crate::bounded::{self, BoundedError, Encoding, Header, ITEM, ITEM_END, Reader, SEQUENCE_END};
use crate::bounded::{UNDEFINED, inflate_file, inflated_limit};
use crate::error::{DicomError, Result};
use crate::file::DEFLATED;
use crate::layout::ReadSeek;
use crate::text::decode_bytes;

/// More lines than this are of no use to a person, and each needs memory.
pub const MAX_ROWS: usize = 400_000;
/// Bytes of a value that are kept with its line.
const KEPT: u64 = 1024;
/// Bytes without a meaning of their own, as many as are shown.
const HEX: usize = 48;
const PIXELS: Tag = Tag(0x7FE0, 0x0010);
const CHARACTER_SET: Tag = Tag(0x0008, 0x0005);
/// GE private: Implicit VR, with pixels in Big Endian.
const GE_IMPLICIT: &str = "1.2.840.113619.5.2";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Value,
    Sequence,
    /// Of a sequence, from 1.
    Item(u32),
    /// Of encapsulated pixels, from 1. The offset table is 0.
    Fragment(u32),
}

/// One line. Those that belong to it follow it.
#[derive(Clone, Debug)]
pub struct Element {
    pub kind: Kind,
    pub depth: u8,
    /// Group and element.
    pub tag: (u16, u16),
    /// As in the file, or that of the standard where the file does not say it.
    pub vr: Option<[u8; 2]>,
    /// The file says it.
    pub vr_is_stated: bool,
    /// What the file claims. None when it ends with a mark.
    pub len: Option<u32>,
    /// The value, or the beginning of it.
    pub text: Box<str>,
    /// `text` is not all of it.
    pub is_cut: bool,
    /// Who defined a private element.
    owner: Option<Arc<str>>,
    /// The line after the last one that belongs to this.
    pub end: u32,
    place: Place,
}

#[derive(Clone, Debug)]
struct Place {
    at: u64,
    encoding: Encoding,
    character_set: Option<Arc<str>>,
    /// In front of the data set, which is the only part that can be deflated.
    in_file: bool,
}

/// What cannot be read. The text holds no values.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fault {
    /// The line that it is about, if there is one.
    pub row: Option<usize>,
    pub text: String,
}

#[derive(Clone)]
enum Source {
    Path(PathBuf),
    Memory(Arc<[u8]>),
}

pub struct Elements {
    pub rows: Vec<Element>,
    pub faults: Vec<Fault>,
    pub transfer_syntax: String,
    /// Bytes of the file.
    pub size: u64,
    source: Source,
    inflated: Option<Arc<Vec<u8>>>,
}

/// The dictionary's name for a tag, as a keyword of the standard.
fn standard_name(tag: Tag) -> Option<&'static str> {
    if tag.1 == 0 {
        return Some("GroupLength");
    }
    StandardDataDictionary.by_tag(tag).map(|e| e.alias())
}

impl Element {
    pub fn name(&self) -> Cow<'static, str> {
        match self.kind {
            Kind::Item(n) => return format!("Item {n}").into(),
            Kind::Fragment(0) => return "Offset table".into(),
            Kind::Fragment(n) => return format!("Fragment {n}").into(),
            Kind::Value | Kind::Sequence => {}
        }
        let (group, element) = self.tag;
        if group % 2 == 1 && element != 0 {
            return match &self.owner {
                _ if (0x10..=0xFF).contains(&element) => "PrivateCreator".into(),
                Some(owner) => format!("Private ({owner})").into(),
                None => "Private".into(),
            };
        }
        standard_name(Tag(group, element)).map_or("Unknown".into(), Cow::Borrowed)
    }

    /// Group and element in hexadecimal digits. Empty for items.
    pub fn tag_text(&self) -> String {
        match self.kind {
            Kind::Item(_) | Kind::Fragment(_) => String::new(),
            _ => format!("{:04X},{:04X}", self.tag.0, self.tag.1),
        }
    }

    pub fn vr_text(&self) -> Cow<'_, str> {
        self.vr.as_ref().map_or("".into(), |v| {
            let ok = v.iter().all(u8::is_ascii_graphic);
            if ok {
                String::from_utf8_lossy(v)
            } else {
                "??".into()
            }
        })
    }

    fn known_vr(&self) -> Option<VR> {
        self.vr.map(|v| VR::from_binary(v).unwrap_or(VR::UN))
    }
}

impl Elements {
    /// `stop` is asked now and then. When it says so, the error is one of input and output
    /// with the kind [`io::ErrorKind::Interrupted`].
    pub fn open(path: impl AsRef<Path>, stop: &dyn Fn() -> bool) -> Result<Self> {
        let path = path.as_ref();
        let mut file = File::open(path)?;
        let size = file.metadata()?.len();
        Self::read(&mut file, size, Source::Path(path.to_owned()), stop)
    }

    pub fn from_bytes(bytes: impl Into<Arc<[u8]>>, stop: &dyn Fn() -> bool) -> Result<Self> {
        let bytes: Arc<[u8]> = bytes.into();
        let mut cursor = Cursor::new(Arc::clone(&bytes));
        Self::read(&mut cursor, bytes.len() as u64, Source::Memory(bytes), stop)
    }

    fn read(
        source: &mut dyn ReadSeek,
        size: u64,
        from: Source,
        stop: &dyn Fn() -> bool,
    ) -> Result<Self> {
        let mut head = Vec::new();
        source.seek(SeekFrom::Start(0))?;
        (&mut *source).take(132).read_to_end(&mut head)?;
        let start = match &head[..] {
            h if h.get(128..132) == Some(b"DICM") => 132,
            h if h.starts_with(b"DICM") => 4,
            [2 | 8, 0, _, 0, ..] => 0,
            _ => return Err(DicomError::NotDicom),
        };
        let mut found = Self {
            rows: Vec::new(),
            faults: Vec::new(),
            transfer_syntax: String::new(),
            size,
            source: from,
            inflated: None,
        };
        let mut walk = Walk::new(source, start, size, true, &mut found, stop)?;
        let is_whole = walk.top(Encoding::ExplicitLe, true)?;
        let data = walk.reader.position();
        if !is_whole {
            return Ok(found);
        }
        let stated = found.rows.iter().find(|r| r.tag == (2, 0x10));
        let stated = stated.map_or(String::new(), |r| r.text.to_string());
        let encoding = if stated == GE_IMPLICIT {
            Encoding::ImplicitLe
        } else if !stated.is_empty() {
            Encoding::of(&stated)
        } else {
            let mut first = Vec::new();
            source.seek(SeekFrom::Start(data))?;
            (&mut *source).take(6).read_to_end(&mut first)?;
            let explicit = first.len() == 6 && first[4..].iter().all(u8::is_ascii_uppercase);
            let text = "The file does not say its transfer syntax, so it is a guess.";
            found.faults.push(Fault {
                row: None,
                text: text.into(),
            });
            if explicit {
                Encoding::ExplicitLe
            } else {
                Encoding::ImplicitLe
            }
        };
        if DEFLATED.contains(&stated.as_str()) {
            source.seek(SeekFrom::Start(data))?;
            let limit = inflated_limit(size.saturating_sub(data));
            match inflate_file(&mut *source, limit) {
                Ok(bytes) => {
                    let bytes = Arc::new(bytes);
                    found.inflated = Some(Arc::clone(&bytes));
                    let len = bytes.len() as u64;
                    let mut cursor = Cursor::new(&bytes[..]);
                    Walk::new(&mut cursor, 0, len, false, &mut found, stop)?
                        .top(encoding, false)?;
                }
                Err(e) => found.faults.push(Fault {
                    row: None,
                    text: format!("The deflated part cannot be read: {e}."),
                }),
            }
        } else {
            Walk::new(source, data, size, true, &mut found, stop)?.top(encoding, false)?;
        }
        found.transfer_syntax = stated;
        Ok(found)
    }

    /// The value of a line, up to `most` bytes of it, and whether that is all.
    pub fn value(&self, row: usize, most: u64) -> Result<(String, bool)> {
        let missing = || io::Error::from(io::ErrorKind::NotFound);
        let row = self.rows.get(row).ok_or_else(missing)?;
        let len = match (row.kind, row.len) {
            (Kind::Value | Kind::Fragment(_), Some(len)) => u64::from(len),
            _ => return Ok((row.text.to_string(), true)),
        };
        let mut bytes = Vec::new();
        let mut take = |source: &mut dyn ReadSeek| -> io::Result<()> {
            source.seek(SeekFrom::Start(row.place.at))?;
            source.take(len.min(most)).read_to_end(&mut bytes).map(drop)
        };
        match (&self.inflated, &self.source) {
            (Some(b), _) if !row.place.in_file => take(&mut Cursor::new(&b[..]))?,
            (_, Source::Path(path)) => take(&mut File::open(path)?)?,
            (_, Source::Memory(b)) => take(&mut Cursor::new(&b[..]))?,
        }
        let is_all = bytes.len() as u64 == len;
        let (text, whole) = show(&bytes, is_all, row, most as usize);
        Ok((text, whole))
    }

    /// The line that a line belongs to.
    pub fn parent(&self, row: usize) -> Option<usize> {
        let depth = self.rows.get(row)?.depth;
        (0..row).rev().find(|r| self.rows[*r].depth < depth)
    }

    /// Whether other lines belong to it.
    pub fn is_open_to_more(&self, row: usize) -> bool {
        self.rows.get(row).is_some_and(|r| r.end as usize > row + 1)
    }
}

/// Bytes as a person can read them, and whether that is all.
fn show(bytes: &[u8], is_all: bool, row: &Element, most: usize) -> (String, bool) {
    let vr = match (row.known_vr(), row.kind) {
        (_, Kind::Fragment(_)) => VR::OB,
        (vr, _) => vr.unwrap_or(VR::UN),
    };
    let e = row.place.encoding;
    let numbers = |size: usize, one: &dyn Fn(&[u8]) -> String| {
        let texts: Vec<String> = bytes.chunks_exact(size).map(one).collect();
        // A part of a number at the end is told as well.
        let rest = !bytes.len().is_multiple_of(size) && is_all;
        let end = if rest { "\\?" } else { "" };
        (texts.join("\\") + end, is_all)
    };
    let u16 = |b: &[u8]| e.u16([b[0], b[1]]);
    let u32 = |b: &[u8]| e.u32([b[0], b[1], b[2], b[3]]);
    let u64 = |b: &[u8]| {
        let (a, b) = (u64::from(u32(b)), u64::from(u32(&b[4..])));
        let big = e == Encoding::ExplicitBe;
        if big { a << 32 | b } else { b << 32 | a }
    };
    match vr {
        VR::US => numbers(2, &|b| u16(b).to_string()),
        VR::SS => numbers(2, &|b| (u16(b) as i16).to_string()),
        VR::UL => numbers(4, &|b| u32(b).to_string()),
        VR::SL => numbers(4, &|b| (u32(b) as i32).to_string()),
        VR::UV => numbers(8, &|b| u64(b).to_string()),
        VR::SV => numbers(8, &|b| (u64(b) as i64).to_string()),
        VR::FL => numbers(4, &|b| f32::from_bits(u32(b)).to_string()),
        VR::FD => numbers(8, &|b| f64::from_bits(u64(b)).to_string()),
        VR::AT => numbers(4, &|b| format!("({:04X},{:04X})", u16(b), u16(&b[2..]))),
        VR::OB | VR::OW | VR::OD | VR::OF | VR::OL | VR::OV | VR::UN => {
            let end = bytes.iter().rposition(|b| *b != 0 && *b != b' ');
            let used = &bytes[..end.map_or(0, |i| i + 1)];
            let is_text = |b: &u8| matches!(b, b' '..=b'~' | b'\r' | b'\n' | b'\t');
            if !used.is_empty() && matches!(vr, VR::UN | VR::OB) && used.iter().all(is_text) {
                return (String::from_utf8_lossy(used).into_owned(), is_all);
            }
            let few = &bytes[..bytes.len().min(HEX.min(most))];
            let hex: Vec<String> = few.iter().map(|b| format!("{b:02X}")).collect();
            (hex.join(" "), is_all && few.len() == bytes.len())
        }
        _ => {
            let set = row.place.character_set.as_deref().unwrap_or("");
            let set = if vr_has_character_set(vr) { set } else { "" };
            let text = decode_bytes(bytes, set, vr == VR::PN);
            let mut text = text.trim_end_matches(['\0', ' ']);
            if !is_all {
                // Half of a letter.
                text = text.trim_end_matches('\u{FFFD}');
            }
            (text.to_owned(), is_all)
        }
    }
}

fn vr_has_character_set(vr: VR) -> bool {
    use VR::*;
    matches!(vr, LO | LT | PN | SH | ST | UC | UT)
}

struct Walk<'a> {
    reader: Reader<&'a mut dyn ReadSeek>,
    found: &'a mut Elements,
    in_file: bool,
    stop: &'a dyn Fn() -> bool,
    is_full: bool,
}

type Step<T = ()> = std::result::Result<T, BoundedError>;

/// What the elements of one data set share.
#[derive(Clone)]
struct Scope {
    encoding: Encoding,
    character_set: Option<Arc<str>>,
    depth: u8,
    limit: u64,
    /// Group, block and name of those who define private elements.
    owners: Vec<(u16, u16, Arc<str>)>,
}

impl<'a> Walk<'a> {
    fn new(
        source: &'a mut dyn ReadSeek,
        start: u64,
        end: u64,
        in_file: bool,
        found: &'a mut Elements,
        stop: &'a dyn Fn() -> bool,
    ) -> Result<Self> {
        Ok(Self {
            reader: Reader::new(source, start.min(end)..end)?,
            found,
            in_file,
            stop,
            is_full: false,
        })
    }

    fn fault(&mut self, row: Option<usize>, text: String) {
        self.found.faults.push(Fault { row, text });
    }

    /// Elements in front of the data set or those of it. False when the rest cannot be read.
    fn top(&mut self, encoding: Encoding, is_meta: bool) -> Result<bool> {
        let mut scope = Scope {
            encoding,
            character_set: None,
            depth: 0,
            limit: self.reader.end(),
            owners: Vec::new(),
        };
        let mut last = self.found.rows.len().checked_sub(1);
        loop {
            let start = self.reader.position();
            let left = self.reader.left(u64::MAX);
            if left == 0 {
                return Ok(true);
            }
            if is_meta && self.reader.left(u64::MAX) >= 2 {
                let group = self.reader.array::<2>(u64::MAX)?;
                self.reader.go_to(start)?;
                if group != [2, 0] {
                    return Ok(true);
                }
            }
            match self.element(&mut scope) {
                Ok(true) => last = self.found.rows.len().checked_sub(1),
                // Zeros that fill up the end.
                Ok(false) => return Ok(true),
                Err(BoundedError::Io(e)) => return Err(e.into()),
                Err(e) => {
                    if !self.is_full {
                        let rest = self.reader.end() - start;
                        let row = (self.found.rows.len().checked_sub(1) != last)
                            .then(|| last.map_or(0, |l| l + 1));
                        let text = format!(
                            "The file is damaged: {e}. The last {rest} bytes of it are not shown."
                        );
                        self.fault(row, text);
                    }
                    return Ok(false);
                }
            }
        }
    }

    fn add(&mut self, row: Element) -> Step<usize> {
        let rows = &mut self.found.rows;
        if rows.len() >= MAX_ROWS {
            if !std::mem::replace(&mut self.is_full, true) {
                let text = format!(
                    "The file has more than {MAX_ROWS} elements. The others are not shown."
                );
                self.fault(None, text);
            }
            let offset = self.reader.position();
            return Err(BoundedError::TooMany { offset });
        }
        if rows.len().is_multiple_of(512) && (self.stop)() {
            return Err(io::Error::from(io::ErrorKind::Interrupted).into());
        }
        rows.push(row);
        Ok(rows.len() - 1)
    }

    fn end(&mut self, row: usize) {
        self.found.rows[row].end = self.found.rows.len() as u32;
    }

    /// False at a tag of zeros, which is no element.
    fn element(&mut self, scope: &mut Scope) -> Step<bool> {
        let h = self.reader.header(scope.encoding, scope.limit)?;
        if h.tag == Tag(0, 0) && h.len == 0 {
            return Ok(false);
        }
        if h.tag == ITEM_END || h.tag == SEQUENCE_END {
            return Ok(true);
        }
        self.value(&h, scope)?;
        Ok(true)
    }

    fn value(&mut self, h: &Header, scope: &mut Scope) -> Step {
        let at = self.reader.position();
        let len = (h.len != UNDEFINED).then_some(h.len);
        let vr = match h.code {
            Some(code) => Some(code),
            None => h.vr().map(VR::to_bytes),
        };
        let unknown = vr.is_none_or(|v| VR::from_binary(v).unwrap_or(VR::UN) == VR::UN);
        let known = StandardDataDictionary.by_tag(h.tag);
        let is_really_sequence =
            unknown && h.tag.1 != 0 && known.is_some_and(|k| k.vr().relaxed() == VR::SQ);
        let is_sequence = vr == Some(*b"SQ") || is_really_sequence || len.is_none();
        let owner = (h.tag.0 % 2 == 1).then(|| {
            let mut owners = scope.owners.iter();
            let mine = |o: &&(u16, u16, Arc<str>)| (o.0, o.1) == (h.tag.0, h.tag.1 >> 8);
            owners.find(mine).map(|o| Arc::clone(&o.2))
        });
        let row = self.add(Element {
            kind: if is_sequence {
                Kind::Sequence
            } else {
                Kind::Value
            },
            depth: scope.depth,
            tag: (h.tag.0, h.tag.1),
            vr,
            vr_is_stated: h.code.is_some(),
            len,
            text: "".into(),
            is_cut: false,
            owner: owner.flatten(),
            end: 0,
            place: Place {
                at,
                encoding: scope.encoding,
                character_set: scope.character_set.clone(),
                in_file: self.in_file,
            },
        })?;
        self.end(row);
        if h.tag == PIXELS && len.is_none() {
            let result = self.fragments(scope, row);
            self.end(row);
            return result;
        }
        if is_sequence {
            // PS3.5 6.2.2: what is in there when the VR is unknown.
            let encoding = if unknown && scope.encoding != Encoding::ExplicitBe {
                Encoding::ImplicitLe
            } else {
                scope.encoding
            };
            return self.sequence(row, len, encoding, scope);
        }
        let len = u64::from(h.len);
        let there = len.min(self.reader.left(scope.limit));
        let bytes = self.reader.value(there.min(KEPT), scope.limit)?;
        let is_all = bytes.len() as u64 == len;
        let (text, whole) = show(&bytes, is_all, &self.found.rows[row], KEPT as usize);
        if h.tag == CHARACTER_SET {
            scope.character_set = Some(text.as_str().into());
        }
        if h.tag.0 % 2 == 1 && (0x10..=0xFF).contains(&h.tag.1) {
            scope.owners.push((h.tag.0, h.tag.1, text.trim().into()));
        }
        let element = &mut self.found.rows[row];
        element.text = text.into();
        element.is_cut = !whole;
        if there < len {
            return Err(BoundedError::TooLong { offset: at });
        }
        self.reader.skip(len - bytes.len() as u64, scope.limit)
    }

    /// Items up to the end that the length says, or a mark.
    fn sequence(
        &mut self,
        row: usize,
        len: Option<u32>,
        encoding: Encoding,
        scope: &Scope,
    ) -> Step {
        let at = self.reader.position();
        let left = self.reader.left(scope.limit);
        let end = match len.map(u64::from) {
            Some(len) if len > left => return Err(BoundedError::TooLong { offset: at }),
            len => len.map(|l| at + l),
        };
        let inner = Scope {
            encoding,
            depth: scope.depth + 1,
            limit: end.unwrap_or(scope.limit),
            owners: Vec::new(),
            ..scope.clone()
        };
        let mut items = 0;
        let mut result = self.reader.check_depth(u32::from(inner.depth) / 2);
        while result.is_ok() && end.is_none_or(|e| self.reader.position() < e) {
            match self.item(items + 1, &inner) {
                Ok(true) => items += 1,
                Ok(false) => break,
                Err(e) => result = Err(e),
            }
        }
        self.end(row);
        let words = if items == 1 { "item" } else { "items" };
        self.found.rows[row].text = format!("{items} {words}").into();
        match (result, end) {
            // What is behind it can be read all the same.
            (Err(e), Some(end)) if !self.is_full && !matches!(e, BoundedError::Io(_)) => {
                let text = format!("A sequence is damaged: {e}. The rest of it is not shown.");
                self.fault(Some(row), text);
                self.reader.go_to(end)
            }
            (result, _) => result,
        }
    }

    /// False at the end of the sequence.
    fn item(&mut self, number: u32, scope: &Scope) -> Step<bool> {
        let h = self.reader.header(scope.encoding, scope.limit)?;
        if h.tag == SEQUENCE_END {
            return Ok(false);
        }
        let at = self.reader.position();
        if h.tag != ITEM {
            let text = format!("no item where one has to be, at byte {at}");
            return Err(BoundedError::Syntax(text));
        }
        let row = self.child(Kind::Item(number), &h, at, scope)?;
        let end = (h.len != UNDEFINED).then(|| at + u64::from(h.len));
        if end.is_some_and(|e| e > scope.limit) {
            return Err(BoundedError::TooLong { offset: at });
        }
        let mut inner = Scope {
            depth: scope.depth + 1,
            limit: end.unwrap_or(scope.limit),
            ..scope.clone()
        };
        loop {
            if end.is_some_and(|e| self.reader.position() >= e) {
                break;
            }
            let h = match self.reader.header(inner.encoding, inner.limit) {
                Ok(h) => h,
                Err(e) => {
                    self.end(row);
                    return Err(e);
                }
            };
            if h.tag == ITEM_END {
                break;
            }
            let result = self.value(&h, &mut inner);
            self.end(row);
            result?;
        }
        self.end(row);
        Ok(true)
    }

    fn child(&mut self, kind: Kind, h: &Header, at: u64, scope: &Scope) -> Step<usize> {
        let row = self.add(Element {
            kind,
            depth: scope.depth,
            tag: (h.tag.0, h.tag.1),
            vr: None,
            vr_is_stated: false,
            len: (h.len != UNDEFINED).then_some(h.len),
            text: "".into(),
            is_cut: false,
            owner: None,
            end: 0,
            place: Place {
                at,
                encoding: scope.encoding,
                character_set: None,
                in_file: self.in_file,
            },
        })?;
        self.end(row);
        Ok(row)
    }

    fn fragments(&mut self, scope: &Scope, parent: usize) -> Step {
        let inner = Scope {
            depth: scope.depth + 1,
            ..scope.clone()
        };
        let mut number = 0;
        let result = loop {
            let h = match self.reader.header(scope.encoding, scope.limit) {
                Ok(h) => h,
                Err(e) => break Err(e),
            };
            if h.tag == SEQUENCE_END {
                break Ok(());
            }
            let at = self.reader.position();
            if h.tag != ITEM || h.len == UNDEFINED {
                let text = format!("no fragment where one has to be, at byte {at}");
                break Err(BoundedError::Syntax(text));
            }
            let row = match self.child(Kind::Fragment(number), &h, at, &inner) {
                Ok(row) => row,
                Err(e) => break Err(e),
            };
            let len = u64::from(h.len);
            let few = len.min(HEX as u64).min(self.reader.left(scope.limit));
            let step = self.reader.value(few, scope.limit).and_then(|bytes| {
                let is_all = few == len;
                let (text, whole) = show(&bytes, is_all, &self.found.rows[row], HEX);
                let element = &mut self.found.rows[row];
                (element.text, element.is_cut) = (text.into(), !whole);
                self.reader.skip(len - few, scope.limit)
            });
            if let Err(e) = step {
                break Err(e);
            }
            number += 1;
        };
        let fragments = number.saturating_sub(1);
        self.found.rows[parent].text = match fragments {
            1 => "1 fragment".into(),
            n => format!("{n} fragments").into(),
        };
        result
    }
}

/// Each sequence has two levels of lines.
const _: () = assert!(bounded::MAX_DEPTH * 2 < u8::MAX as u32);
