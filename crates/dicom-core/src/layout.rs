//! A bounds-checking pass over the encoded data set.
//!
//! dicom-rs allocates what element headers declare and recurses into nested
//! sequences. This pass runs first, rejects lengths that exceed the file and
//! nesting that is too deep, and finds the pixel data so that frames can be
//! read from disk one at a time.

use std::io::{BufReader, Read, Seek, SeekFrom};
use std::ops::Range;

use dicom_core::dictionary::{DataDictionary, DataDictionaryEntry};
use dicom_core::{Tag, VR};
use dicom_dictionary_std::StandardDataDictionary;

use crate::error::{DicomError, Result};

const MAX_DEPTH: u32 = 64;
const UNDEFINED: u32 = u32::MAX;
const ITEM: Tag = Tag(0xFFFE, 0xE000);
const ITEM_END: Tag = Tag(0xFFFE, 0xE00D);
const SEQUENCE_END: Tag = Tag(0xFFFE, 0xE0DD);

pub(crate) trait ReadSeek: Read + Seek {}
impl<T: Read + Seek> ReadSeek for T {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Encoding {
    ImplicitLe,
    ExplicitLe,
    ExplicitBe,
}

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

struct Header {
    tag: Tag,
    vr: Option<VR>,
    len: u32,
}

pub(crate) struct Walker<'a> {
    reader: BufReader<&'a mut dyn ReadSeek>,
    pos: u64,
    end: u64,
    cuts: Vec<Range<u64>>,
    /// The current top-level element holds something that must be cut but
    /// cannot be without invalidating an enclosing length.
    cut_top: bool,
}

impl<'a> Walker<'a> {
    pub fn new(source: &'a mut dyn ReadSeek, start: u64, end: u64) -> Result<Self> {
        source.seek(SeekFrom::Start(start))?;
        Ok(Self {
            reader: BufReader::with_capacity(32 * 1024, source),
            pos: start,
            end,
            cuts: Vec::new(),
            cut_top: false,
        })
    }

    fn malformed<T>(&self, reason: &'static str) -> Result<T> {
        Err(DicomError::Malformed {
            offset: self.pos,
            reason,
        })
    }

    fn bytes<const N: usize>(&mut self) -> Result<[u8; N]> {
        if self.end - self.pos < N as u64 {
            return self.malformed("unexpected end of data");
        }
        let mut buf = [0; N];
        self.reader.read_exact(&mut buf)?;
        self.pos += N as u64;
        Ok(buf)
    }

    fn skip(&mut self, len: u64, limit: u64) -> Result<()> {
        if len > limit.saturating_sub(self.pos) {
            return self.malformed("an element is longer than the data that holds it");
        }
        self.reader.seek_relative(len as i64)?;
        self.pos += len;
        Ok(())
    }

    fn u16(&mut self, enc: Encoding) -> Result<u16> {
        let b = self.bytes()?;
        Ok(match enc {
            Encoding::ExplicitBe => u16::from_be_bytes(b),
            _ => u16::from_le_bytes(b),
        })
    }

    fn u32(&mut self, enc: Encoding) -> Result<u32> {
        let b = self.bytes()?;
        Ok(match enc {
            Encoding::ExplicitBe => u32::from_be_bytes(b),
            _ => u32::from_le_bytes(b),
        })
    }

    fn header(&mut self, enc: Encoding) -> Result<Header> {
        let tag = Tag(self.u16(enc)?, self.u16(enc)?);
        if tag.0 == 0xFFFE || enc == Encoding::ImplicitLe {
            let len = self.u32(enc)?;
            let vr = StandardDataDictionary
                .by_tag(tag)
                .filter(|_| tag.0 != 0xFFFE)
                .map(|e| e.vr().relaxed());
            return Ok(Header { tag, vr, len });
        }
        // Must agree with dicom-rs: unknown codes are UN with a 32-bit length.
        let vr = VR::from_binary(self.bytes()?).unwrap_or(VR::UN);
        let short = matches!(
            vr,
            VR::AE
                | VR::AS
                | VR::AT
                | VR::CS
                | VR::DA
                | VR::DS
                | VR::DT
                | VR::FL
                | VR::FD
                | VR::IS
                | VR::LO
                | VR::LT
                | VR::PN
                | VR::SH
                | VR::SL
                | VR::SS
                | VR::ST
                | VR::TM
                | VR::UI
                | VR::UL
                | VR::US
        );
        let len = if short {
            u32::from(self.u16(enc)?)
        } else {
            self.bytes::<2>()?;
            self.u32(enc)?
        };
        Ok(Header {
            tag,
            vr: Some(vr),
            len,
        })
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
            if h.vr == Some(VR::UN) && enc != Encoding::ImplicitLe {
                self.items(limit, None, Encoding::ImplicitLe, depth + 1, false)?;
                if open {
                    self.cuts.push(start..self.pos);
                } else {
                    self.cut_top = true;
                }
                return Ok(());
            }
            return self.items(limit, None, enc, depth + 1, open);
        }
        let len = u64::from(h.len);
        if h.vr != Some(VR::SQ) {
            return self.skip(len, limit);
        }
        if len > limit.saturating_sub(self.pos) {
            return self.malformed("a sequence is longer than the data that holds it");
        }
        let end = self.pos + len;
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
        if depth > MAX_DEPTH {
            return self.malformed("sequences are nested too deeply");
        }
        loop {
            if end.is_some_and(|e| self.pos >= e) {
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
                if len > limit.saturating_sub(self.pos) {
                    return self.malformed("an item is longer than its sequence");
                }
                Some(self.pos + len)
            };
            let inner_limit = item_end.unwrap_or(limit);
            loop {
                if item_end.is_some_and(|e| self.pos >= e) {
                    break;
                }
                let start = self.pos;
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
            if lenient && self.end - self.pos < 8 {
                truncated = true;
                break;
            }
            let item_start = self.pos;
            let h = self.header(enc)?;
            match h.tag {
                SEQUENCE_END => break,
                ITEM if h.len != UNDEFINED => {}
                _ => return self.malformed("pixel data holds something other than fragments"),
            }
            let len = u64::from(h.len);
            if len > self.end - self.pos {
                if lenient {
                    truncated = true;
                    break;
                }
                return self.malformed("a pixel data fragment is longer than the file");
            }
            if !have_table {
                have_table = true;
                for _ in 0..h.len / 4 {
                    offsets.push(u32::from_le_bytes(self.bytes()?));
                }
                self.skip(len % 4, self.end)?;
                continue;
            }
            let offset = self.pos;
            let magic = if len >= 4 { self.bytes()? } else { [0; 4] };
            self.skip(offset + len - self.pos, self.end)?;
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
        let begin = self.pos;
        let mut pixels = None;
        let mut data_end;
        let mut character_set = None;
        loop {
            data_end = self.pos;
            if self.end - self.pos < 8 {
                break;
            }
            let h = self.header(enc)?;
            if h.tag == Tag(0, 0) {
                break; // zero padding after the data set
            }
            if h.tag == ITEM_END && h.len == 0 {
                self.cuts.push(data_end..self.pos);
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
                        offset: self.pos,
                        len: u64::from(h.len).min(self.end - self.pos),
                        words: h.vr != Some(VR::OB),
                    }
                });
                break;
            }
            if h.tag == Tag(0x0008, 0x0005) && u64::from(h.len) <= self.end - self.pos {
                let cut: u64 = self.cuts.iter().map(|c| c.end - c.start).sum();
                let at = (self.pos - begin - cut) as usize;
                character_set = Some(at..at + h.len as usize);
            }
            let cuts_before = self.cuts.len();
            self.value(&h, data_end, self.end, enc, 0, true)?;
            if std::mem::take(&mut self.cut_top) {
                self.cuts.truncate(cuts_before);
                self.cuts.push(data_end..self.pos);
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
            let start = self.pos;
            if self.end - self.pos < 8 {
                return Ok((uid, start));
            }
            let group = self.u16(LE)?;
            if group != 0x0002 {
                return Ok((uid, start));
            }
            self.reader.seek_relative(-2)?;
            self.pos -= 2;
            let h = self.header(LE)?;
            if h.tag == Tag(0x0002, 0x0010) && h.len <= 64 {
                let mut buf = vec![0; h.len as usize];
                if u64::from(h.len) > self.end - self.pos {
                    return self.malformed("unexpected end of data");
                }
                self.reader.read_exact(&mut buf)?;
                self.pos += u64::from(h.len);
                let text = String::from_utf8_lossy(&buf);
                uid = Some(text.trim_matches(['\0', ' ']).to_owned());
            } else {
                self.skip(u64::from(h.len), self.end)?;
            }
        }
    }
}
