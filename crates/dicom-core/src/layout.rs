//! A bounds-checking pass over the encoded data set.
//!
//! dicom-rs allocates what element headers declare and recurses into nested
//! sequences. This pass runs first, rejects lengths that exceed the file and
//! nesting that is too deep, and finds the pixel data so that frames can be
//! read from disk one at a time.

use std::io::{Read, Seek};
use std::ops::Range;

use dicom_core::{Tag, VR};

use crate::bounded::{Encoding, Header, ITEM, ITEM_END, Reader, SEQUENCE_END, UNDEFINED};
use crate::error::{DicomError, Result};

pub(crate) trait ReadSeek: Read + Seek {}
impl<T: Read + Seek> ReadSeek for T {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SampleKind {
    Integer,
    Float32,
    Float64,
}

#[derive(Debug)]
pub(crate) struct Fragment {
    pub offset: u64,
    pub len: u32,
    /// Offset of the item tag from the first item after the offset table.
    pub item_offset: u64,
    pub magic: [u8; 4],
}

#[derive(Debug)]
pub(crate) enum PixelLayout {
    Native {
        kind: SampleKind,
        offset: u64,
        /// Bytes really present, which can be fewer than declared.
        len: u64,
        /// Big-endian data stored as 16-bit words rather than bytes.
        words: bool,
    },
    Encapsulated {
        offsets: Vec<u32>,
        fragments: Vec<Fragment>,
        /// The file ended before the sequence did.
        truncated: bool,
    },
}

#[derive(Debug)]
pub(crate) struct Layout {
    /// Byte ranges to hand to the data set parser, in order.
    pub keep: Vec<Range<u64>>,
    /// Where the value of Specific Character Set is, within the kept bytes.
    pub character_set: Option<Range<usize>>,
    pub pixels: Option<PixelLayout>,
}

pub(crate) struct Walker<'a> {
    reader: Reader<&'a mut dyn ReadSeek>,
    cuts: Vec<Range<u64>>,
    /// The current top-level element holds something that must be cut but
    /// cannot be without invalidating an enclosing length.
    cut_top: bool,
}

impl<'a> Walker<'a> {
    pub fn new(source: &'a mut dyn ReadSeek, start: u64, end: u64) -> Result<Self> {
        Ok(Self {
            reader: Reader::new(source, start..end)?,
            cuts: Vec::new(),
            cut_top: false,
        })
    }

    fn pos(&self) -> u64 {
        self.reader.position()
    }

    fn left(&self) -> u64 {
        self.reader.left(u64::MAX)
    }

    fn malformed<T>(&self, reason: &'static str) -> Result<T> {
        Err(DicomError::Malformed {
            offset: self.pos(),
            reason,
        })
    }

    fn header(&mut self, enc: Encoding) -> Result<Header> {
        Ok(self.reader.header(enc, u64::MAX)?)
    }

    /// Skip the value of a non-pixel element, checking everything inside it.
    /// `open` is true while no enclosing sequence or item has a fixed length.
    fn value(
        &mut self,
        h: &Header,
        start: u64,
        limit: u64,
        enc: Encoding,
        depth: u32,
        open: bool,
    ) -> Result<()> {
        if h.len == UNDEFINED {
            if h.tag == Tag(0x7FE0, 0x0010) {
                return self.fragments(enc, false).map(|_| ());
            }
            // PS3.5 6.2.2: UN with undefined length holds implicit VR data,
            // which dicom-rs would read as explicit. Leave it out.
            if h.vr() == Some(VR::UN) && enc != Encoding::ImplicitLe {
                self.items(limit, None, Encoding::ImplicitLe, depth + 1, false)?;
                if open {
                    self.cuts.push(start..self.pos());
                } else {
                    self.cut_top = true;
                }
                return Ok(());
            }
            return self.items(limit, None, enc, depth + 1, open);
        }
        let len = u64::from(h.len);
        if h.vr() != Some(VR::SQ) {
            return Ok(self.reader.skip(len, limit)?);
        }
        if len > self.reader.left(limit) {
            return self.malformed("a sequence is longer than the data that holds it");
        }
        let end = self.pos() + len;
        self.items(end, Some(end), enc, depth + 1, false)
    }

    fn items(
        &mut self,
        limit: u64,
        end: Option<u64>,
        enc: Encoding,
        depth: u32,
        open: bool,
    ) -> Result<()> {
        self.reader.check_depth(depth)?;
        loop {
            if end.is_some_and(|e| self.pos() >= e) {
                return Ok(());
            }
            let item = self.header(enc)?;
            match item.tag {
                SEQUENCE_END => return Ok(()),
                ITEM => {}
                _ => return self.malformed("a sequence holds something other than items"),
            }
            let item_end = if item.len == UNDEFINED {
                None
            } else {
                let len = u64::from(item.len);
                if len > self.reader.left(limit) {
                    return self.malformed("an item is longer than its sequence");
                }
                Some(self.pos() + len)
            };
            let inner_limit = item_end.unwrap_or(limit);
            loop {
                if item_end.is_some_and(|e| self.pos() >= e) {
                    break;
                }
                let start = self.pos();
                let h = self.header(enc)?;
                if h.tag == ITEM_END {
                    break;
                }
                let open = open && item_end.is_none();
                self.value(&h, start, inner_limit, enc, depth, open)?;
            }
        }
    }

    /// Read the items of encapsulated pixel data. In lenient mode a file that
    /// ends early gives the fragments found so far.
    fn fragments(&mut self, enc: Encoding, lenient: bool) -> Result<PixelLayout> {
        let mut offsets = Vec::new();
        let mut fragments = Vec::new();
        let mut first_item = None;
        let mut truncated = false;
        let mut have_table = false;
        loop {
            if lenient && self.left() < 8 {
                truncated = true;
                break;
            }
            let item_start = self.pos();
            let h = self.header(enc)?;
            match h.tag {
                SEQUENCE_END => break,
                ITEM if h.len != UNDEFINED => {}
                _ => return self.malformed("pixel data holds something other than fragments"),
            }
            let len = u64::from(h.len);
            if len > self.left() {
                if lenient {
                    truncated = true;
                    break;
                }
                return self.malformed("a pixel data fragment is longer than the file");
            }
            if !have_table {
                have_table = true;
                for _ in 0..h.len / 4 {
                    offsets.push(u32::from_le_bytes(self.reader.array(u64::MAX)?));
                }
                self.reader.skip(len % 4, u64::MAX)?;
                continue;
            }
            let offset = self.pos();
            let magic = if len >= 4 {
                self.reader.array(u64::MAX)?
            } else {
                [0; 4]
            };
            self.reader.go_to(offset + len)?;
            fragments.push(Fragment {
                offset,
                len: h.len,
                item_offset: item_start - *first_item.get_or_insert(item_start),
                magic,
            });
        }
        Ok(PixelLayout::Encapsulated {
            offsets,
            fragments,
            truncated,
        })
    }

    /// Walk the whole data set up to and including the pixel data.
    pub fn data_set(mut self, enc: Encoding) -> Result<Layout> {
        let begin = self.pos();
        let mut pixels = None;
        let mut data_end;
        let mut character_set = None;
        loop {
            data_end = self.pos();
            if self.left() < 8 {
                break;
            }
            let h = self.header(enc)?;
            if h.tag == Tag(0, 0) {
                break; // zero padding after the data set
            }
            if h.tag == ITEM_END && h.len == 0 {
                self.cuts.push(data_end..self.pos());
                continue;
            }
            let kind = match h.tag {
                Tag(0x7FE0, 0x0008) => Some(SampleKind::Float32),
                Tag(0x7FE0, 0x0009) => Some(SampleKind::Float64),
                Tag(0x7FE0, 0x0010) => Some(SampleKind::Integer),
                _ => None,
            };
            if let Some(kind) = kind {
                pixels = Some(if h.len == UNDEFINED {
                    self.fragments(enc, true)?
                } else {
                    PixelLayout::Native {
                        kind,
                        offset: self.pos(),
                        len: u64::from(h.len).min(self.left()),
                        words: h.vr() != Some(VR::OB),
                    }
                });
                break;
            }
            if h.tag == Tag(0x0008, 0x0005) && u64::from(h.len) <= self.left() {
                let cut: u64 = self.cuts.iter().map(|c| c.end - c.start).sum();
                let at = (self.pos() - begin - cut) as usize;
                character_set = Some(at..at + h.len as usize);
            }
            let cuts_before = self.cuts.len();
            self.value(&h, data_end, u64::MAX, enc, 0, true)?;
            if std::mem::take(&mut self.cut_top) {
                self.cuts.truncate(cuts_before);
                self.cuts.push(data_end..self.pos());
            }
        }
        let mut keep = Vec::with_capacity(self.cuts.len() + 1);
        let mut at = begin;
        for cut in self.cuts {
            keep.push(at..cut.start);
            at = cut.end;
        }
        keep.push(at..data_end);
        Ok(Layout {
            keep,
            character_set,
            pixels,
        })
    }

    /// Read file meta information. Returns the transfer syntax UID, if given,
    /// and the offset of the data set.
    pub fn file_meta(mut self) -> Result<(Option<String>, u64)> {
        const LE: Encoding = Encoding::ExplicitLe;
        let mut uid = None;
        loop {
            let start = self.pos();
            if self.left() < 8 {
                return Ok((uid, start));
            }
            if self.reader.array::<2>(u64::MAX)? != [2, 0] {
                return Ok((uid, start));
            }
            self.reader.go_to(start)?;
            let h = self.header(LE)?;
            if h.tag == Tag(0x0002, 0x0010) && h.len <= 64 {
                let value = self.reader.value(u64::from(h.len), u64::MAX)?;
                let text = String::from_utf8_lossy(&value);
                uid = Some(text.trim_matches(['\0', ' ']).to_owned());
            } else {
                self.reader.skip(u64::from(h.len), u64::MAX)?;
            }
        }
    }
}
