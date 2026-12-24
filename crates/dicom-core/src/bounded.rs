//! The reader for encoded DICOM data that nobody has checked.
//!
//! Every length in a file or a message is a claim. `dicom-object` allocates
//! what is claimed, up to 4 GiB, and calls itself for every nested sequence,
//! so a few bytes can use up the memory or the stack, and either ends the
//! process. Everything that goes through encoded data uses [`Reader`], and
//! `dicom-object` gets data only from [`read_object`]. The limits:
//!
//! - a value or an item is never longer than the data that is really there;
//! - [`MAX_DEPTH`] sequences inside each other;
//! - [`MAX_HEADERS`] elements, items and delimiters in one data set, which
//!   also ends a sequence without an end and trying the same data again;
//! - [`inflated_limit`] bytes from a deflated data set.

use std::cell::Cell;
use std::io::{self, BufReader, Read, Seek, SeekFrom};
use std::ops::Range;
use std::sync::{Mutex, PoisonError};

use dicom_core::dictionary::{DataDictionary, DataDictionaryEntry};
use dicom_core::{Tag, VR};
use dicom_dictionary_std::StandardDataDictionary;
use dicom_object::InMemDicomObject;
use dicom_parser::dataset::{DataSetReader, DataToken};
use dicom_transfer_syntax_registry::TransferSyntax;

/// Sequences in sequences. Real files have fewer than ten.
pub const MAX_DEPTH: u32 = 64;
/// Headers in one data set. An enhanced image has some 40 for each frame, so
/// this is enough for 200 000 frames.
pub const MAX_HEADERS: u64 = 1 << 23;
/// Size of a deflated data set when it is inflated, whatever its file size.
pub const MAX_INFLATED: u64 = 1 << 30;
/// Every file may have this much. It holds 1000 images of 512 x 512 with 8 bits,
/// which can shrink to almost nothing when they are masks.
const ALWAYS_INFLATED: u64 = 1 << 28;
/// Beyond that, bytes for each compressed byte. Images reach 2 to 10, with a
/// large empty border some 60. Deflate itself ends at 1032.
const MAX_RATIO: u64 = 200;
/// Only one data set larger than this is inflated at a time.
const LARGE: u64 = 1 << 24;

/// The length of a value that ends with a delimiter.
pub const UNDEFINED: u32 = u32::MAX;
pub const ITEM: Tag = Tag(0xFFFE, 0xE000);
pub const ITEM_END: Tag = Tag(0xFFFE, 0xE00D);
pub const SEQUENCE_END: Tag = Tag(0xFFFE, 0xE0DD);

/// Why data was refused. Only the text of `Syntax` can quote values from it.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum BoundedError {
    #[error("could not read the data: {0}")]
    Io(#[from] io::Error),
    #[error("unexpected end of data at byte {offset}")]
    End { offset: u64 },
    #[error("a value at byte {offset} is longer than the data that holds it")]
    TooLong { offset: u64 },
    #[error("sequences are nested too deeply at byte {offset}")]
    TooDeep { offset: u64 },
    #[error("more than {MAX_HEADERS} elements at byte {offset}")]
    TooMany { offset: u64 },
    #[error("the inflated data set is larger than its limit")]
    TooLarge,
    /// Not a claim that is too large, but nothing that can be understood.
    #[error("the data set could not be parsed: {0}")]
    Syntax(String),
}

type Result<T, E = BoundedError> = std::result::Result<T, E>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Encoding {
    ImplicitLe,
    ExplicitLe,
    ExplicitBe,
}

impl Encoding {
    /// Of the data set in a file or message with this transfer syntax. All
    /// compressed ones are Explicit VR Little Endian.
    pub fn of(transfer_syntax: &str) -> Self {
        match transfer_syntax {
            "1.2.840.10008.1.2" => Self::ImplicitLe,
            "1.2.840.10008.1.2.2" => Self::ExplicitBe,
            _ => Self::ExplicitLe,
        }
    }

    pub(crate) fn u16(self, bytes: [u8; 2]) -> u16 {
        match self {
            Self::ExplicitBe => u16::from_be_bytes(bytes),
            _ => u16::from_le_bytes(bytes),
        }
    }

    pub(crate) fn u32(self, bytes: [u8; 4]) -> u32 {
        match self {
            Self::ExplicitBe => u32::from_be_bytes(bytes),
            _ => u32::from_le_bytes(bytes),
        }
    }
}

/// Whether an explicit VR has two reserved bytes and a 32-bit length. That is
/// so for all that were added later, thus also for codes that are not known.
pub fn has_long_length(code: [u8; 2]) -> bool {
    !matches!(
        &code,
        b"AE"
            | b"AS"
            | b"AT"
            | b"CS"
            | b"DA"
            | b"DS"
            | b"DT"
            | b"FL"
            | b"FD"
            | b"IS"
            | b"LO"
            | b"LT"
            | b"PN"
            | b"SH"
            | b"SL"
            | b"SS"
            | b"ST"
            | b"TM"
            | b"UI"
            | b"UL"
            | b"US"
    )
}

/// The start of an element, an item or a delimiter.
#[derive(Clone, Copy, Debug)]
pub struct Header {
    pub tag: Tag,
    /// The VR as written, `None` where it is not: in Implicit VR, and for
    /// items and delimiters.
    pub code: Option<[u8; 2]>,
    /// Only a claim, or [`UNDEFINED`].
    pub len: u32,
}

impl Header {
    /// The stated VR, UN when it is not known, or else that of the dictionary.
    pub fn vr(&self) -> Option<VR> {
        match self.code {
            Some(code) => Some(VR::from_binary(code).unwrap_or(VR::UN)),
            None if self.tag.0 == ITEM.0 => None,
            None => StandardDataDictionary
                .by_tag(self.tag)
                .map(|e| e.vr().relaxed()),
        }
    }
}

/// Goes through encoded data without believing it.
#[derive(Debug)]
pub struct Reader<R> {
    source: BufReader<R>,
    pos: u64,
    end: u64,
    headers: u64,
}

impl<R: Read + Seek> Reader<R> {
    /// Read `range` of the source, which must not be longer than that.
    pub fn new(mut source: R, range: Range<u64>) -> Result<Self> {
        source.seek(SeekFrom::Start(range.start))?;
        Ok(Self {
            source: BufReader::with_capacity(32 * 1024, source),
            pos: range.start,
            end: range.end,
            headers: 0,
        })
    }

    /// Offset in the source.
    pub fn position(&self) -> u64 {
        self.pos
    }

    /// Where the data ends.
    pub fn end(&self) -> u64 {
        self.end
    }

    /// Bytes up to `limit`, or to the end if that comes first.
    pub fn left(&self, limit: u64) -> u64 {
        limit.min(self.end).saturating_sub(self.pos)
    }

    fn claim(&self, len: u64, limit: u64) -> Result<()> {
        if len > self.left(limit) {
            return Err(BoundedError::TooLong { offset: self.pos });
        }
        Ok(())
    }

    pub fn array<const N: usize>(&mut self, limit: u64) -> Result<[u8; N]> {
        if self.left(limit) < N as u64 {
            return Err(BoundedError::End { offset: self.pos });
        }
        let mut out = [0; N];
        self.source.read_exact(&mut out)?;
        self.pos += N as u64;
        Ok(out)
    }

    /// Read a header that ends before `limit`.
    pub fn header(&mut self, encoding: Encoding, limit: u64) -> Result<Header> {
        self.headers += 1;
        if self.headers > MAX_HEADERS {
            return Err(BoundedError::TooMany { offset: self.pos });
        }
        let [a, b, c, d] = self.array(limit)?;
        let tag = Tag(encoding.u16([a, b]), encoding.u16([c, d]));
        if tag.0 == ITEM.0 || encoding == Encoding::ImplicitLe {
            let len = encoding.u32(self.array(limit)?);
            let code = None;
            return Ok(Header { tag, code, len });
        }
        let code = self.array(limit)?;
        let len = if has_long_length(code) {
            self.array::<2>(limit)?;
            encoding.u32(self.array(limit)?)
        } else {
            encoding.u16(self.array(limit)?).into()
        };
        let code = Some(code);
        Ok(Header { tag, code, len })
    }

    /// Pass over a value of `len` bytes that ends before `limit`.
    pub fn skip(&mut self, len: u64, limit: u64) -> Result<()> {
        self.claim(len, limit)?;
        self.go_to(self.pos + len)
    }

    /// Read a value of `len` bytes that ends before `limit`.
    pub fn value(&mut self, len: u64, limit: u64) -> Result<Vec<u8>> {
        self.claim(len, limit)?;
        let mut out = vec![0; len as usize];
        self.source.read_exact(&mut out)?;
        self.pos += len;
        Ok(out)
    }

    /// Continue at another offset, as to try again.
    pub fn go_to(&mut self, to: u64) -> Result<()> {
        if to > self.end {
            return Err(BoundedError::End { offset: self.pos });
        }
        self.source.seek_relative(to as i64 - self.pos as i64)?;
        self.pos = to;
        Ok(())
    }

    /// To call with the number of sequences around, before reading the items
    /// of another one.
    pub fn check_depth(&self, depth: u32) -> Result<()> {
        if depth > MAX_DEPTH {
            return Err(BoundedError::TooDeep { offset: self.pos });
        }
        Ok(())
    }
}

/// Counts down what is left of a source.
struct Counted<'a, R> {
    source: R,
    left: &'a Cell<u64>,
}

impl<R: Read> Read for Counted<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.source.read(buf)?;
        self.left.set(self.left.get().saturating_sub(n as u64));
        Ok(n)
    }
}

/// Go through the data with the parser that `dicom-object` uses, so that both
/// understand it in the same way, also where it is damaged. The parser gives
/// out each header before it allocates for the value.
fn check(source: impl Read, len: u64, syntax: &TransferSyntax) -> Result<()> {
    let left = &Cell::new(len);
    let counted = Counted { source, left };
    let (mut depth, mut headers) = (0, 0);
    let failed = |e: dicom_parser::dataset::read::Error| BoundedError::Syntax(chain(&e));
    for token in DataSetReader::new_with_ts(counted, syntax).map_err(failed)? {
        let claimed = match token.map_err(failed)? {
            DataToken::ElementHeader(header) => header.len.get(),
            DataToken::ItemStart { len } => len.get(),
            DataToken::SequenceStart { len, .. } => {
                depth += 1;
                len.get()
            }
            DataToken::PixelSequenceStart => {
                depth += 1;
                None
            }
            DataToken::SequenceEnd => {
                depth -= 1;
                continue;
            }
            _ => continue,
        };
        headers += 1;
        let offset = len - left.get();
        if depth > i64::from(MAX_DEPTH) {
            return Err(BoundedError::TooDeep { offset });
        }
        if headers > MAX_HEADERS {
            return Err(BoundedError::TooMany { offset });
        }
        if claimed.is_some_and(|n| u64::from(n) > left.get()) {
            return Err(BoundedError::TooLong { offset });
        }
    }
    Ok(())
}

/// Parse `range` of a source, which is read twice, with `dicom-object`.
pub fn read_object<R: Read + Seek>(
    source: &mut R,
    range: Range<u64>,
    syntax: &TransferSyntax,
) -> Result<InMemDicomObject> {
    let len = range.end.saturating_sub(range.start);
    // A panic in the parser is an error as well.
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        source.seek(SeekFrom::Start(range.start))?;
        check(BufReader::new((&mut *source).take(len)), len, syntax)?;
        source.seek(SeekFrom::Start(range.start))?;
        let again = BufReader::new((&mut *source).take(len));
        InMemDicomObject::read_dataset_with_ts(again, syntax)
            .map_err(|e| BoundedError::Syntax(chain(&e)))
    }))
    .unwrap_or_else(|_| Err(BoundedError::Syntax("internal panic".into())))
}

/// The limit for a deflated data set of `compressed` bytes.
pub fn inflated_limit(compressed: u64) -> u64 {
    compressed
        .saturating_mul(MAX_RATIO)
        .clamp(ALWAYS_INFLATED, MAX_INFLATED)
}

/// Decompress a deflated data set. The compressed data is kept in memory
/// meanwhile; [`inflate_file`] reads it twice instead.
pub fn inflate(source: impl Read) -> Result<Vec<u8>> {
    let mut packed = Vec::new();
    source.take(MAX_INFLATED + 1).read_to_end(&mut packed)?;
    if packed.len() as u64 > MAX_INFLATED {
        return Err(BoundedError::TooLarge);
    }
    let limit = inflated_limit(packed.len() as u64);
    inflate_file(io::Cursor::new(packed), limit)
}

/// Decompress a deflated data set from the current position on. The first pass
/// only counts, so the result is allocated once and in the right size.
pub fn inflate_file(mut source: impl Read + Seek, limit: u64) -> Result<Vec<u8>> {
    static ONE_LARGE: Mutex<()> = Mutex::new(());
    let start = source.stream_position()?;
    let counted = flate2::read::DeflateDecoder::new(&mut source).take(limit.saturating_add(1));
    let size = io::copy(&mut { counted }, &mut io::sink())?;
    if size > limit {
        return Err(BoundedError::TooLarge);
    }
    let _alone = (size > LARGE).then(|| ONE_LARGE.lock().unwrap_or_else(PoisonError::into_inner));
    let mut out = Vec::new();
    let room = usize::try_from(size).map_err(|_| BoundedError::TooLarge)?;
    out.try_reserve_exact(room)
        .map_err(|_| BoundedError::TooLarge)?;
    source.seek(SeekFrom::Start(start))?;
    flate2::read::DeflateDecoder::new(source)
        .take(size)
        .read_to_end(&mut out)?;
    if out.len() != room {
        // The file has changed in between.
        return Err(io::Error::from(io::ErrorKind::UnexpectedEof).into());
    }
    Ok(out)
}

fn chain(e: &dyn std::error::Error) -> String {
    let mut out = e.to_string();
    let mut next = e.source();
    while let Some(e) = next {
        out = format!("{out}: {e}");
        next = e.source();
    }
    out
}
