//! Whether two files with one SOP Instance UID hold the same data.
//!
//! The encoded data sets are compared here, not the ones `viewer_dicom_core`
//! has parsed: those lack what follows the pixel data and some private
//! sequences, and text in them is already converted. Whatever this module does
//! not understand is an error, and an error never means "the same".

use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{self, BufReader, Cursor, Read, Seek, SeekFrom};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use dicom_core::VR;
use dicom_core::dictionary::{DataDictionary, DataDictionaryEntry};
use viewer_dicom_core::DicomFile;
use viewer_dicom_core::dicom_object::{InMemDicomObject, StandardDataDictionary, Tag};

use crate::model::{AttributeDifference, ConflictKind, Differences};

const DEFLATED: &str = "1.2.840.10008.1.2.1.99";
/// Transfer syntaxes that keep every pixel value.
const LOSSLESS: [&str; 12] = [
    "1.2.840.10008.1.2",
    "1.2.840.10008.1.2.1",
    "1.2.840.10008.1.2.1.98",
    DEFLATED,
    "1.2.840.10008.1.2.2",
    "1.2.840.10008.1.2.4.57",
    "1.2.840.10008.1.2.4.70",
    "1.2.840.10008.1.2.4.80",
    "1.2.840.10008.1.2.4.90",
    "1.2.840.10008.1.2.4.201",
    "1.2.840.10008.1.2.4.202",
    "1.2.840.10008.1.2.5",
];
/// As in `viewer_dicom_core`.
const MAX_INFLATED: u64 = 1 << 30;
const MAX_DEPTH: u32 = 64;
const UNDEFINED: u32 = u32::MAX;
const BUFFER: usize = 1 << 17;

const ITEM: Tag = Tag(0xFFFE, 0xE000);
const ITEM_END: Tag = Tag(0xFFFE, 0xE00D);
const SEQUENCE_END: Tag = Tag(0xFFFE, 0xE0DD);
const PADDING: Tag = Tag(0xFFFC, 0xFFFC);
const PIXEL_DATA: Tag = Tag(0x7FE0, 0x0010);

/// Set by whoever sends the file: Retrieve AE Title, Instance Availability.
const OF_THE_SENDER: [Tag; 2] = [Tag(0x0008, 0x0054), Tag(0x0008, 0x0056)];
/// Extended Offset Table and its lengths: where the frames are in the file.
const OFFSETS: [Tag; 2] = [Tag(0x7FE0, 0x0001), Tag(0x7FE0, 0x0002)];
/// Photometric Interpretation and Planar Configuration change when a file is
/// decompressed. Then they are compared as part of the decoded frames.
const OF_THE_ENCODING: [Tag; 2] = [Tag(0x0028, 0x0004), Tag(0x0028, 0x0006)];

const IDENTITY: [Tag; 10] = [
    Tag(0x0008, 0x0020), // Study Date
    Tag(0x0008, 0x0030), // Study Time
    Tag(0x0008, 0x0050), // Accession Number
    Tag(0x0010, 0x0010), // Patient's Name
    Tag(0x0010, 0x0020), // Patient ID
    Tag(0x0010, 0x0021), // Issuer of Patient ID
    Tag(0x0010, 0x0030), // Patient's Birth Date
    Tag(0x0010, 0x0040), // Patient's Sex
    Tag(0x0020, 0x000D), // Study Instance UID
    Tag(0x0020, 0x0010), // Study ID
];

/// `None` when they hold the same data.
pub(crate) fn difference(kept: &Path, new: &Path) -> Option<ConflictKind> {
    // A fault in a parser must not end the import.
    std::panic::catch_unwind(|| {
        let Ok(found) = compare(kept, new) else {
            return Some(ConflictKind::Unknown);
        };
        let identity = |p: &Place| p.len() == 1 && IDENTITY.contains(&p[0].0);
        if found.changed.iter().any(identity) {
            return Some(ConflictKind::Identity);
        }
        match found.pixels {
            Pixels::Different | Pixels::Lossy => Some(ConflictKind::Pixels),
            Pixels::Unknown => Some(ConflictKind::Unknown),
            Pixels::Same | Pixels::SameDecoded => {
                (!found.changed.is_empty()).then_some(ConflictKind::Attributes)
            }
        }
    })
    .unwrap_or(Some(ConflictKind::Unknown))
}

/// For display. `None` when a file cannot be read.
pub(crate) fn differences(kept: &Path, new: &Path) -> Option<Differences> {
    std::panic::catch_unwind(|| {
        let found = compare(kept, new).ok()?;
        let attributes = found.changed.iter().map(|place| AttributeDifference {
            tag: place.last().map_or((0, 0), |s| (s.0.0, s.0.1)),
            name: name(place),
            kept: found.kept.describe(place),
            new: found.new.describe(place),
        });
        Some(Differences {
            attributes: attributes.collect(),
            same_pixels: match found.pixels {
                Pixels::Same | Pixels::SameDecoded => Some(true),
                Pixels::Different => Some(false),
                Pixels::Lossy | Pixels::Unknown => None,
            },
        })
    })
    .ok()
    .flatten()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Pixels {
    /// The same bytes.
    Same,
    /// The same values in another encoding.
    SameDecoded,
    Different,
    /// Not the same bytes, and at least one is compressed with loss.
    Lossy,
    Unknown,
}

/// Tags from the outside in, with the number of the item, or 0 for the last.
type Place = Vec<(Tag, usize)>;

struct Compared {
    kept: Side,
    new: Side,
    changed: Vec<Place>,
    pixels: Pixels,
}

fn compare(kept: &Path, new: &Path) -> io::Result<Compared> {
    let (kept, new) = (Side::open(kept)?, Side::open(new)?);
    let mut changed = Vec::new();
    diff(&kept.set, &new.set, &mut Vec::new(), &mut changed);
    let pixels = same_pixels(&kept, &new)?;
    changed.retain(|place| {
        let tag = place[0].0;
        let encoding = OF_THE_ENCODING.contains(&tag) && pixels == Pixels::SameDecoded;
        !(OF_THE_SENDER.contains(&tag) || OFFSETS.contains(&tag) || encoding)
    });
    Ok(Compared {
        kept,
        new,
        changed,
        pixels,
    })
}

type Set = BTreeMap<Tag, Element>;

struct Element {
    /// `None` when neither the file nor the dictionary says.
    vr: Option<VR>,
    /// The VR is in the file, not from the dictionary.
    stated: bool,
    value: Value,
}

enum Value {
    /// Numbers are little-endian.
    Bytes(Vec<u8>),
    Items(Vec<Set>),
}

fn diff(a: &Set, b: &Set, at: &mut Place, out: &mut Vec<Place>) {
    let tags: BTreeSet<Tag> = a.keys().chain(b.keys()).copied().collect();
    for tag in tags {
        at.push((tag, 0));
        let same = match (a.get(&tag), b.get(&tag)) {
            (Some(x), Some(y)) => match (&x.value, &y.value) {
                (Value::Items(x), Value::Items(y)) => diff_items(x, y, at, out),
                (Value::Items(x), Value::Bytes(raw)) if y.vr.is_none() || !y.stated => {
                    items_in(raw).is_some_and(|y| diff_items(x, &y, at, out))
                }
                (Value::Bytes(raw), Value::Items(y)) if x.vr.is_none() || !x.stated => {
                    items_in(raw).is_some_and(|x| diff_items(&x, y, at, out))
                }
                (Value::Bytes(v), Value::Bytes(w)) => same_value(x, v, y, w),
                _ => false,
            },
            _ => false,
        };
        if !same {
            out.push(at.clone());
        }
        at.pop();
    }
}

/// Differences inside the items go to `out`. False when the number of items
/// differs.
fn diff_items(a: &[Set], b: &[Set], at: &mut Place, out: &mut Vec<Place>) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let last = at.len() - 1;
    for (n, (a, b)) in a.iter().zip(b).enumerate() {
        at[last].1 = n + 1;
        diff(a, b, at, out);
    }
    at[last].1 = 0;
    true
}

/// A sequence stored as an unknown value is in implicit VR (PS3.5 6.2.2).
fn items_in(raw: &[u8]) -> Option<Vec<Set>> {
    let mut scan = Scan::new(Box::new(Cursor::new(raw.to_vec()))).ok()?;
    let end = scan.end;
    scan.items(Encoding::ImplicitLe, end, Some(end), 0).ok()
}

fn is_text(vr: VR) -> bool {
    use VR::*;
    matches!(
        vr,
        AE | AS | CS | DA | DS | DT | IS | LO | LT | PN | SH | ST | TM | UC | UI | UR | UT
    )
}

fn same_value(x: &Element, a: &[u8], y: &Element, b: &[u8]) -> bool {
    if x.stated && y.stated && x.vr != y.vr {
        let bytes = |v| matches!(v, Some(VR::OB | VR::OW));
        if !(bytes(x.vr) && bytes(y.vr)) {
            return false;
        }
    }
    // What the file says is right, should the dictionary not agree.
    let vr = if x.stated { x.vr } else { y.vr.or(x.vr) };
    if vr.is_some_and(is_text) {
        return trim(a) == trim(b);
    }
    same_padded(a, b)
}

fn trim(value: &[u8]) -> &[u8] {
    let used = value.iter().rposition(|b| !matches!(b, 0 | b' '));
    &value[..used.map_or(0, |i| i + 1)]
}

/// Equal, or equal but for the byte that makes the length even.
fn same_padded(a: &[u8], b: &[u8]) -> bool {
    let (short, long) = if a.len() < b.len() { (a, b) } else { (b, a) };
    long.starts_with(short) && is_padding(&long[short.len()..], short.len() as u64)
}

fn is_padding(rest: &[u8], after: u64) -> bool {
    match rest {
        [] => true,
        [0] => after % 2 == 1,
        _ => false,
    }
}

fn same_pixels(a: &Side, b: &Side) -> io::Result<Pixels> {
    let (x, y) = match (&a.pixels, &b.pixels) {
        (None, None) => return Ok(Pixels::Same),
        (Some(x), Some(y)) if x.tag == y.tag => (x, y),
        _ => return Ok(Pixels::Different),
    };
    let one_layout = match (x.encapsulated, y.encapsulated) {
        (true, true) => a.syntax == b.syntax,
        (false, false) => a.big_endian == b.big_endian,
        _ => false,
    };
    // A single frame may be cut into any number of fragments.
    let one_cut =
        x.ranges.len() == y.ranges.len() || a.frames() == Some(1) && b.frames() == Some(1);
    if one_layout && one_cut && same_ranges(a, &x.ranges, b, &y.ranges)? {
        return Ok(Pixels::Same);
    }
    let lossless = |s: &Side| LOSSLESS.contains(&s.syntax.as_str());
    if !lossless(a) || !lossless(b) {
        return Ok(Pixels::Lossy);
    }
    if x.tag != PIXEL_DATA {
        // Floating point values are never compressed.
        return Ok(if one_layout {
            Pixels::Different
        } else {
            Pixels::Unknown
        });
    }
    let (Some(frames), Some(other)) = (a.frames(), b.frames()) else {
        return Ok(Pixels::Unknown);
    };
    if frames != other {
        return Ok(Pixels::Different);
    }
    for frame in 0..frames {
        let (Ok(x), Ok(y)) = (a.file.decode_stored(frame), b.file.decode_stored(frame)) else {
            return Ok(Pixels::Unknown);
        };
        if x.data != y.data || x.image != y.image {
            return Ok(Pixels::Different);
        }
        // An overlay in unused bits is not in the decoded values.
        if x.drops_overlay || y.drops_overlay {
            return Ok(Pixels::Unknown);
        }
    }
    Ok(Pixels::SameDecoded)
}

/// Compare parts of the files as if each were one piece.
fn same_ranges(a: &Side, x: &[Range<u64>], b: &Side, y: &[Range<u64>]) -> io::Result<bool> {
    let total = |r: &[Range<u64>]| r.iter().map(|r| r.end - r.start).sum::<u64>();
    let (len_a, len_b) = (total(x), total(y));
    if len_a.abs_diff(len_b) > 1 {
        return Ok(false);
    }
    let (mut a, mut b) = (Pieces::new(a, x)?, Pieces::new(b, y)?);
    let common = len_a.min(len_b);
    let mut left = common;
    let (mut from_a, mut from_b) = (vec![0; BUFFER], vec![0; BUFFER]);
    while left > 0 {
        let n = left.min(BUFFER as u64) as usize;
        a.read_exact(&mut from_a[..n])?;
        b.read_exact(&mut from_b[..n])?;
        if from_a[..n] != from_b[..n] {
            return Ok(false);
        }
        left -= n as u64;
    }
    let mut rest = Vec::new();
    a.read_to_end(&mut rest)?;
    b.read_to_end(&mut rest)?;
    Ok(is_padding(&rest, common))
}

struct Pieces<'a> {
    source: Box<dyn Source>,
    ranges: std::slice::Iter<'a, Range<u64>>,
    left: u64,
}

impl<'a> Pieces<'a> {
    fn new(side: &Side, ranges: &'a [Range<u64>]) -> io::Result<Self> {
        Ok(Self {
            source: side.data.open()?,
            ranges: ranges.iter(),
            left: 0,
        })
    }
}

impl Read for Pieces<'_> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        while self.left == 0 {
            let Some(range) = self.ranges.next() else {
                return Ok(0);
            };
            self.source.seek(SeekFrom::Start(range.start))?;
            self.left = range.end - range.start;
        }
        let want = (out.len() as u64).min(self.left) as usize;
        let n = self.source.read(&mut out[..want])?;
        self.left -= n as u64;
        if n == 0 && want > 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        Ok(n)
    }
}

trait Source: Read + Seek {}
impl<T: Read + Seek> Source for T {}

/// Where the encoded data set is read from.
enum Data {
    File(PathBuf),
    Inflated(Arc<[u8]>),
}

impl Data {
    fn open(&self) -> io::Result<Box<dyn Source>> {
        Ok(match self {
            Self::File(path) => Box::new(File::open(path)?),
            Self::Inflated(bytes) => Box::new(Cursor::new(Arc::clone(bytes))),
        })
    }
}

/// One of the two files.
struct Side {
    file: DicomFile,
    syntax: String,
    big_endian: bool,
    data: Data,
    set: Set,
    pixels: Option<PixelData>,
}

struct PixelData {
    tag: Tag,
    encapsulated: bool,
    /// The value, or the fragments without the offset table.
    ranges: Vec<Range<u64>>,
}

impl Side {
    fn open(path: &Path) -> io::Result<Self> {
        let file = DicomFile::open(path).map_err(|_| invalid())?;
        let syntax = file.metadata().transfer_syntax_uid.clone();
        let encoding = match syntax.as_str() {
            "1.2.840.10008.1.2" => Encoding::ImplicitLe,
            "1.2.840.10008.1.2.2" => Encoding::ExplicitBe,
            _ => Encoding::ExplicitLe,
        };
        let start = crate::content::data_set_start(path)?;
        let (data, start) = if syntax == DEFLATED {
            let mut source = File::open(path)?;
            source.seek(SeekFrom::Start(start))?;
            let mut bytes = Vec::new();
            flate2::read::DeflateDecoder::new(source)
                .take(MAX_INFLATED + 1)
                .read_to_end(&mut bytes)?;
            if bytes.len() as u64 > MAX_INFLATED {
                return Err(invalid());
            }
            (Data::Inflated(bytes.into()), 0)
        } else {
            (Data::File(path.to_owned()), start)
        };
        let mut scan = Scan::new(data.open()?)?;
        scan.seek(start)?;
        let (set, pixels) = scan.top(encoding)?;
        Ok(Self {
            file,
            syntax,
            big_endian: encoding == Encoding::ExplicitBe,
            data,
            set,
            pixels,
        })
    }

    fn frames(&self) -> Option<u32> {
        self.file.image().ok().map(|i| i.frames)
    }

    /// The value as text, `None` when the attribute is not there.
    fn describe(&self, place: &Place) -> Option<String> {
        let ((tag, _), outer) = place.split_last()?;
        // Text is better from here, but not everything is in it.
        let parsed = outer
            .iter()
            .try_fold(self.file.data_set(), |set: &InMemDicomObject, (tag, n)| {
                set.get(*tag)?.items()?.get(n - 1)
            })
            .and_then(|set| set.get(*tag));
        let raw = outer
            .iter()
            .try_fold(&self.set, |set, (tag, n)| match &set.get(tag)?.value {
                Value::Items(items) => items.get(n - 1),
                Value::Bytes(_) => None,
            })
            .and_then(|set| set.get(tag));
        let Some(raw) = raw else {
            // Perhaps in a sequence that is stored as an unknown value.
            return parsed.map(|e| shorten(&e.to_str().unwrap_or_default()));
        };
        let bytes = match &raw.value {
            Value::Items(items) => return Some(format!("{} items", items.len())),
            Value::Bytes(bytes) => bytes,
        };
        let binary = matches!(
            raw.vr,
            None | Some(VR::OB | VR::OW | VR::OD | VR::OF | VR::OL | VR::OV)
        );
        if !binary && let Some(text) = parsed.and_then(|e| e.to_str().ok()) {
            return Some(shorten(&text));
        }
        let text = std::str::from_utf8(trim(bytes)).ok();
        if let Some(text) = text.filter(|t| !t.chars().any(char::is_control)) {
            return Some(shorten(text));
        }
        let first: String = bytes.iter().take(16).map(|b| format!(" {b:02X}")).collect();
        let more = if bytes.len() > 16 { " ..." } else { "" };
        Some(format!("{} bytes:{first}{more}", bytes.len()))
    }
}

fn shorten(text: &str) -> String {
    const LONGEST: usize = 256;
    let text = text.trim_matches(|c: char| c.is_whitespace() || c == '\0');
    match text.char_indices().nth(LONGEST) {
        Some((end, _)) => format!("{}...", &text[..end]),
        None => text.to_owned(),
    }
}

fn name(place: &Place) -> String {
    let parts = place.iter().map(|(tag, item)| {
        let known = StandardDataDictionary.by_tag(*tag);
        let name = match known.filter(|_| tag.0 % 2 == 0) {
            Some(entry) => entry.alias().to_owned(),
            None => format!("({:04X},{:04X})", tag.0, tag.1),
        };
        match item {
            0 => name,
            n => format!("{name}[{n}]"),
        }
    });
    parts.collect::<Vec<_>>().join(" > ")
}

fn invalid() -> io::Error {
    io::ErrorKind::InvalidData.into()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Encoding {
    ImplicitLe,
    ExplicitLe,
    ExplicitBe,
}

struct Header {
    tag: Tag,
    vr: Option<VR>,
    stated: bool,
    len: u32,
}

/// Reads an encoded data set and checks every length.
struct Scan {
    reader: BufReader<Box<dyn Source>>,
    pos: u64,
    end: u64,
}

impl Scan {
    fn new(mut source: Box<dyn Source>) -> io::Result<Self> {
        let end = source.seek(SeekFrom::End(0))?;
        source.seek(SeekFrom::Start(0))?;
        Ok(Self {
            reader: BufReader::with_capacity(1 << 15, source),
            pos: 0,
            end,
        })
    }

    fn seek(&mut self, to: u64) -> io::Result<()> {
        if to > self.end {
            return Err(invalid());
        }
        self.reader.seek_relative(to as i64 - self.pos as i64)?;
        self.pos = to;
        Ok(())
    }

    fn array<const N: usize>(&mut self) -> io::Result<[u8; N]> {
        let mut out = [0; N];
        self.reader.read_exact(&mut out)?;
        self.pos += N as u64;
        Ok(out)
    }

    fn bytes(&mut self, len: u64, limit: u64) -> io::Result<Vec<u8>> {
        if len > limit.min(self.end).saturating_sub(self.pos) {
            return Err(invalid());
        }
        let mut out = vec![0; len as usize];
        self.reader.read_exact(&mut out)?;
        self.pos += len;
        Ok(out)
    }

    fn u16(&mut self, e: Encoding) -> io::Result<u16> {
        let b = self.array()?;
        Ok(match e {
            Encoding::ExplicitBe => u16::from_be_bytes(b),
            _ => u16::from_le_bytes(b),
        })
    }

    fn u32(&mut self, e: Encoding) -> io::Result<u32> {
        let b = self.array()?;
        Ok(match e {
            Encoding::ExplicitBe => u32::from_be_bytes(b),
            _ => u32::from_le_bytes(b),
        })
    }

    fn header(&mut self, e: Encoding) -> io::Result<Header> {
        let tag = Tag(self.u16(e)?, self.u16(e)?);
        if tag.0 == 0xFFFE || e == Encoding::ImplicitLe {
            let known = StandardDataDictionary.by_tag(tag);
            return Ok(Header {
                tag,
                vr: known.map(|e| e.vr().relaxed()).filter(|v| *v != VR::UN),
                stated: false,
                len: self.u32(e)?,
            });
        }
        // Codes that are not known have a 32-bit length.
        let vr = VR::from_binary(self.array()?).unwrap_or(VR::UN);
        let long = matches!(
            vr,
            VR::OB
                | VR::OD
                | VR::OF
                | VR::OL
                | VR::OV
                | VR::OW
                | VR::SQ
                | VR::SV
                | VR::UC
                | VR::UN
                | VR::UR
                | VR::UT
                | VR::UV
        );
        let len = if long {
            self.array::<2>()?;
            self.u32(e)?
        } else {
            u32::from(self.u16(e)?)
        };
        Ok(Header {
            tag,
            vr: Some(vr).filter(|v| *v != VR::UN),
            stated: vr != VR::UN,
            len,
        })
    }

    /// The whole data set. Pixel data stays in the file.
    fn top(&mut self, e: Encoding) -> io::Result<(Set, Option<PixelData>)> {
        let mut set = Set::new();
        let mut pixels = None;
        while self.pos < self.end && !self.only_zeros()? {
            let h = self.header(e)?;
            if h.tag.0 == 0x7FE0 && matches!(h.tag.1, 0x08..=0x10) {
                let found = self.pixel_data(&h, e)?;
                if pixels.replace(found).is_some() {
                    return Err(invalid());
                }
            } else {
                self.element(&h, e, self.end, 0, &mut set)?;
            }
        }
        Ok((set, pixels))
    }

    /// Whether nothing but zeros follows, as after some old files.
    fn only_zeros(&mut self) -> io::Result<bool> {
        let start = self.pos;
        let mut zeros = true;
        // First the size of a tag, which is enough in most cases.
        let mut size = 4;
        while zeros && self.pos < self.end {
            let piece = self.bytes(size.min(self.end - self.pos), self.end)?;
            zeros = piece.iter().all(|b| *b == 0);
            size = 1 << 13;
        }
        if !zeros {
            self.seek(start)?;
        }
        Ok(zeros)
    }

    fn pixel_data(&mut self, h: &Header, e: Encoding) -> io::Result<PixelData> {
        let encapsulated = h.len == UNDEFINED;
        let ranges = if encapsulated {
            let mut ranges = self.fragments(e)?;
            if ranges.is_empty() {
                return Err(invalid());
            }
            ranges.remove(0);
            ranges
        } else {
            let start = self.pos;
            self.seek(start + u64::from(h.len))?;
            std::iter::once(start..self.pos).collect()
        };
        Ok(PixelData {
            tag: h.tag,
            encapsulated,
            ranges,
        })
    }

    /// Starts with the offset table.
    fn fragments(&mut self, e: Encoding) -> io::Result<Vec<Range<u64>>> {
        let mut ranges = Vec::new();
        loop {
            let h = self.header(e)?;
            match h.tag {
                SEQUENCE_END => return Ok(ranges),
                ITEM if h.len != UNDEFINED => {
                    let start = self.pos;
                    self.seek(start + u64::from(h.len))?;
                    ranges.push(start..self.pos);
                }
                _ => return Err(invalid()),
            }
        }
    }

    fn element(
        &mut self,
        h: &Header,
        e: Encoding,
        limit: u64,
        depth: u32,
        set: &mut Set,
    ) -> io::Result<()> {
        let value = if h.len == UNDEFINED && h.tag == PIXEL_DATA {
            // An icon: the fragments, each with its length.
            let mut bytes = Vec::new();
            for range in self.fragments(e)? {
                let after = self.pos;
                self.seek(range.start)?;
                let len = range.end - range.start;
                bytes.extend(len.to_le_bytes());
                bytes.extend(self.bytes(len, limit)?);
                self.seek(after)?;
            }
            Value::Bytes(bytes)
        } else if h.len == UNDEFINED {
            let inner = if h.vr.is_none() {
                Encoding::ImplicitLe
            } else {
                e
            };
            Value::Items(self.items(inner, limit, None, depth)?)
        } else if h.vr == Some(VR::SQ) {
            let end = self.pos + u64::from(h.len);
            if end > limit {
                return Err(invalid());
            }
            Value::Items(self.items(e, end, Some(end), depth)?)
        } else {
            let mut bytes = self.bytes(u64::from(h.len), limit)?;
            if e == Encoding::ExplicitBe {
                swap(h.vr, &mut bytes)?;
            }
            Value::Bytes(bytes)
        };
        if h.tag.1 == 0 || h.tag == PADDING {
            return Ok(());
        }
        let element = Element {
            vr: h.vr,
            stated: h.stated,
            value,
        };
        match set.insert(h.tag, element) {
            None => Ok(()),
            // It is not clear which one counts.
            Some(_) => Err(invalid()),
        }
    }

    /// Items up to `end`, or up to the delimiter when there is no `end`.
    fn items(
        &mut self,
        e: Encoding,
        limit: u64,
        end: Option<u64>,
        depth: u32,
    ) -> io::Result<Vec<Set>> {
        if depth > MAX_DEPTH {
            return Err(invalid());
        }
        let mut items = Vec::new();
        while end.is_none_or(|end| self.pos < end) {
            let item = self.header(e)?;
            match item.tag {
                SEQUENCE_END if end.is_none() => break,
                ITEM => {}
                _ => return Err(invalid()),
            }
            let item_end = (item.len != UNDEFINED).then(|| self.pos + u64::from(item.len));
            if item_end.is_some_and(|end| end > limit) {
                return Err(invalid());
            }
            let mut set = Set::new();
            while item_end.is_none_or(|end| self.pos < end) {
                let h = self.header(e)?;
                if h.tag == ITEM_END && item_end.is_none() {
                    break;
                }
                self.element(&h, e, item_end.unwrap_or(limit), depth + 1, &mut set)?;
            }
            if item_end.is_some_and(|end| self.pos != end) {
                return Err(invalid());
            }
            items.push(set);
        }
        if end.is_some_and(|end| self.pos != end) {
            return Err(invalid());
        }
        Ok(items)
    }
}

/// From big to little endian.
fn swap(vr: Option<VR>, bytes: &mut [u8]) -> io::Result<()> {
    let size = match vr {
        // The byte order of unknown values is not known.
        None if !bytes.is_empty() => return Err(invalid()),
        Some(VR::AT | VR::OW | VR::SS | VR::US) => 2,
        Some(VR::FL | VR::OF | VR::OL | VR::SL | VR::UL) => 4,
        Some(VR::FD | VR::OD | VR::OV | VR::SV | VR::UV) => 8,
        _ => return Ok(()),
    };
    if !bytes.len().is_multiple_of(size) {
        return Err(invalid());
    }
    bytes.chunks_exact_mut(size).for_each(<[u8]>::reverse);
    Ok(())
}
