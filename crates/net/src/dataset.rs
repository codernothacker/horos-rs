//! Reading DICOM files and re-encoding data sets between the uncompressed
//! transfer syntaxes.
//!
//! `dicom-object` allocates whatever length an element claims, up to 4 GiB,
//! and recurses into sequences without a limit. So file headers are scanned
//! here, and data sets are checked before they are given to it.

use crate::error::{Error, Result};
use crate::uid;
use dicom_encoding::transfer_syntax::TransferSyntaxIndex;
use dicom_object::InMemDicomObject;
use dicom_parser::dataset::{DataSetReader, DataToken};
use dicom_transfer_syntax_registry::{TransferSyntax, TransferSyntaxRegistry};
use std::cell::Cell;
use std::fs::File;
use std::io::{self, BufReader, Read, Seek, SeekFrom};
use std::path::Path;

/// Limit for the File Meta Information, without its values in memory.
const MAX_META: u64 = 64 << 20;
/// Sequences in sequences.
const MAX_DEPTH: u32 = 64;

/// Whether an explicit VR has two reserved bytes and a 32-bit length.
fn has_long_length(vr: [u8; 2]) -> bool {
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

/// Result of looking for the SOP class and instance UID of a data set.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Identity {
    Found {
        sop_class: String,
        sop_instance: String,
    },
    /// The elements are absent although their place in the data set was read.
    Missing,
    /// The data set cannot be scanned without a full parser.
    Unknown,
    Malformed,
}

/// Find the identity in the first elements of the data set which spans
/// `start..end`. It is a scanner on purpose: no length from the data is
/// trusted for an allocation.
pub(crate) fn scan_identity<R: Read + Seek>(
    reader: &mut R,
    start: u64,
    end: u64,
    transfer_syntax: &str,
) -> io::Result<Identity> {
    if transfer_syntax == uid::DEFLATED_EXPLICIT_VR_LE {
        return Ok(Identity::Unknown);
    }
    let implicit = transfer_syntax == uid::IMPLICIT_VR_LE;
    let big_endian = transfer_syntax == uid::EXPLICIT_VR_BE;
    let u16_of = |b: [u8; 2]| {
        if big_endian {
            u16::from_be_bytes(b)
        } else {
            u16::from_le_bytes(b)
        }
    };
    let u32_of = |b: [u8; 4]| {
        if big_endian {
            u32::from_be_bytes(b)
        } else {
            u32::from_le_bytes(b)
        }
    };
    let mut pos = start;
    let mut sop_class = None;
    let mut last = 0;
    reader.seek(SeekFrom::Start(start))?;
    loop {
        if end - pos < 8 {
            return Ok(if end == pos && pos > start {
                Identity::Missing
            } else {
                Identity::Malformed
            });
        }
        let mut h = [0u8; 8];
        reader.read_exact(&mut h)?;
        pos += 8;
        let tag = (u32::from(u16_of([h[0], h[1]])) << 16) | u32::from(u16_of([h[2], h[3]]));
        let has_vr = h[4..6].iter().all(u8::is_ascii_uppercase);
        if tag < last || !(implicit || has_vr) {
            return Ok(Identity::Malformed);
        }
        last = tag;
        if tag > 0x0008_0018 {
            return Ok(Identity::Missing);
        }
        let len = if implicit {
            u32_of([h[4], h[5], h[6], h[7]])
        } else {
            if has_long_length([h[4], h[5]]) {
                if end - pos < 4 {
                    return Ok(Identity::Malformed);
                }
                let mut l = [0u8; 4];
                reader.read_exact(&mut l)?;
                pos += 4;
                u32_of(l)
            } else {
                u32::from(u16_of([h[6], h[7]]))
            }
        };
        if len == u32::MAX {
            return Ok(Identity::Unknown);
        }
        if u64::from(len) > end - pos {
            return Ok(Identity::Malformed);
        }
        if matches!(tag, 0x0008_0016 | 0x0008_0018) {
            if len > 66 {
                return Ok(Identity::Malformed);
            }
            let mut v = vec![0; len as usize];
            reader.read_exact(&mut v)?;
            let v = String::from_utf8_lossy(&v);
            let v = uid::trim(&v).to_owned();
            if tag == 0x0008_0016 {
                sop_class = Some(v);
            } else {
                return Ok(match sop_class {
                    Some(sop_class) => Identity::Found {
                        sop_class,
                        sop_instance: v,
                    },
                    None => Identity::Missing,
                });
            }
        } else {
            reader.seek(SeekFrom::Current(i64::from(len)))?;
        }
        pos += u64::from(len);
    }
}

/// What is needed to send a file.
#[derive(Clone, Debug)]
pub(crate) struct FileInfo {
    pub sop_class: String,
    pub sop_instance: String,
    pub transfer_syntax: String,
    /// Offset and length of the data set.
    pub offset: u64,
    pub len: u64,
}

/// What is needed from the File Meta Information. Empty where absent.
#[derive(Debug, Default, PartialEq, Eq)]
struct Meta {
    sop_class: String,
    sop_instance: String,
    transfer_syntax: String,
}

/// Read the File Meta Information and leave the reader at the data set.
///
/// All elements of group 0002 are read, whatever the group length says. No
/// length is trusted: values are limited to those of a UID, or skipped.
fn read_meta<R: Read + Seek>(reader: &mut BufReader<R>, end: u64) -> Result<Meta> {
    const START: u64 = 132;
    let damaged = |_| Error::FileHeader;
    let mut magic = [0; 4];
    reader
        .seek(SeekFrom::Start(128))
        .and_then(|_| reader.read_exact(&mut magic))
        .map_err(damaged)?;
    if &magic != b"DICM" {
        return Err(Error::FileHeader);
    }
    let mut meta = Meta::default();
    let mut pos = START;
    loop {
        // Less than a tag is left: no data set, which the caller notices.
        if end.saturating_sub(pos) < 8 {
            break;
        }
        let mut h = [0; 8];
        reader.read_exact(&mut h).map_err(damaged)?;
        if h[..2] != [2, 0] {
            reader.seek_relative(-8).map_err(damaged)?;
            break;
        }
        pos += 8;
        if !h[4..6].iter().all(u8::is_ascii_uppercase) {
            return Err(Error::FileHeader);
        }
        let len = if has_long_length([h[4], h[5]]) {
            let mut len = [0; 4];
            reader.read_exact(&mut len).map_err(damaged)?;
            pos += 4;
            u32::from_le_bytes(len)
        } else {
            u32::from(u16::from_le_bytes([h[6], h[7]]))
        };
        pos += u64::from(len);
        if pos > end || pos - START > MAX_META {
            return Err(Error::FileHeader);
        }
        let field = match u16::from_le_bytes([h[2], h[3]]) {
            0x0002 => &mut meta.sop_class,
            0x0003 => &mut meta.sop_instance,
            0x0010 => &mut meta.transfer_syntax,
            _ => {
                reader.seek_relative(i64::from(len)).map_err(damaged)?;
                continue;
            }
        };
        // Of 64 characters, with some room for wrong padding.
        if len > 66 {
            return Err(Error::FileHeader);
        }
        let mut value = vec![0; len as usize];
        reader.read_exact(&mut value).map_err(damaged)?;
        *field = uid::trim(&String::from_utf8_lossy(&value)).to_owned();
    }
    Ok(meta)
}

/// Read the header of a DICOM file. Blocking.
pub(crate) fn inspect(path: &Path) -> Result<FileInfo> {
    let file = File::open(path).map_err(Error::Storage)?;
    let end = file.metadata().map_err(Error::Storage)?.len();
    let mut reader = BufReader::new(file);
    let meta = read_meta(&mut reader, end)?;
    let offset = reader.stream_position().map_err(Error::Storage)?;
    if offset >= end {
        return Err(Error::Dataset);
    }
    let transfer_syntax = meta.transfer_syntax;
    if !uid::is_valid(&transfer_syntax) {
        return Err(Error::FileHeader);
    }
    // The data set is what the receiver sees, so it wins over the header.
    let (sop_class, sop_instance) =
        match scan_identity(&mut reader, offset, end, &transfer_syntax).map_err(Error::Storage)? {
            Identity::Found {
                sop_class,
                sop_instance,
            } => (sop_class, sop_instance),
            Identity::Malformed => return Err(Error::Dataset),
            Identity::Missing | Identity::Unknown => (meta.sop_class, meta.sop_instance),
        };
    if !uid::is_valid(&sop_class) || !uid::is_valid(&sop_instance) {
        return Err(Error::Dataset);
    }
    Ok(FileInfo {
        sop_class,
        sop_instance,
        transfer_syntax,
        offset,
        len: end - offset,
    })
}

fn registered(ts: &str) -> Result<&'static TransferSyntax> {
    TransferSyntaxRegistry.get(ts).ok_or(Error::Dataset)
}

pub(crate) fn encode(object: &InMemDicomObject, ts: &str) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    object
        .write_dataset_with_ts(&mut out, registered(ts)?)
        .map_err(|_| Error::Dataset)?;
    Ok(out)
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

/// Check that no element or item of a data set of `len` bytes claims more
/// than what is left, and that sequences are not nested too deeply.
///
/// This is the parser that `dicom-object` uses, so both understand the data in
/// the same way. It gives out each header before it allocates for the value.
fn check_structure(source: impl Read, len: u64, ts: &TransferSyntax) -> Result<()> {
    let left = &Cell::new(len);
    let source = Counted { source, left };
    let mut depth = 0;
    for token in DataSetReader::new_with_ts(source, ts).map_err(|_| Error::Dataset)? {
        let claimed = match token.map_err(|_| Error::Dataset)? {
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
                None
            }
            _ => None,
        };
        if depth > MAX_DEPTH || claimed.is_some_and(|n| u64::from(n) > left.get()) {
            return Err(Error::Dataset);
        }
    }
    Ok(())
}

pub(crate) fn decode(data: &[u8], ts: &str) -> Result<InMemDicomObject> {
    let ts = registered(ts)?;
    check_structure(data, data.len() as u64, ts)?;
    InMemDicomObject::read_dataset_with_ts(data, ts).map_err(|_| Error::Dataset)
}

/// Whether [`reencode`] can read this transfer syntax.
pub(crate) fn is_uncompressed(ts: &str) -> bool {
    uid::UNCOMPRESSED.contains(&ts) || ts == uid::EXPLICIT_VR_BE
}

/// Change the encoding of an uncompressed data set. Blocking.
pub(crate) fn reencode(path: &Path, info: &FileInfo, target: &str) -> Result<Vec<u8>> {
    let ts = registered(&info.transfer_syntax)?;
    let mut file = File::open(path).map_err(Error::Storage)?;
    let mut data_set = || {
        file.seek(SeekFrom::Start(info.offset))
            .map_err(Error::Storage)?;
        let file = file.try_clone().map_err(Error::Storage)?;
        Ok::<_, Error>(BufReader::new(file.take(info.len)))
    };
    // Reads the file twice, but only the second time into memory as a whole.
    check_structure(data_set()?, info.len, ts)?;
    let object =
        InMemDicomObject::read_dataset_with_ts(data_set()?, ts).map_err(|_| Error::Dataset)?;
    encode(&object, target)
}

#[cfg(test)]
mod tests {
    use super::*;
    use dicom_core::{DataElement, VR};
    use dicom_dictionary_std::tags;
    use std::io::Cursor;

    fn scan(data: &[u8], ts: &str) -> Identity {
        scan_identity(&mut Cursor::new(data), 0, data.len() as u64, ts).unwrap()
    }

    #[test]
    fn identity_in_every_uncompressed_syntax() {
        let object = InMemDicomObject::from_element_iter([
            DataElement::new(tags::SPECIFIC_CHARACTER_SET, VR::CS, "ISO_IR 192"),
            DataElement::new(tags::SOP_CLASS_UID, VR::UI, "1.2.3"),
            DataElement::new(tags::SOP_INSTANCE_UID, VR::UI, "1.2.3.4"),
            DataElement::new(tags::MODALITY, VR::CS, "OT"),
        ]);
        for ts in [
            uid::EXPLICIT_VR_LE,
            uid::IMPLICIT_VR_LE,
            uid::EXPLICIT_VR_BE,
        ] {
            let data = encode(&object, ts).unwrap();
            assert_eq!(
                scan(&data, ts),
                Identity::Found {
                    sop_class: "1.2.3".into(),
                    sop_instance: "1.2.3.4".into()
                }
            );
            assert_eq!(scan(&data[..20], ts), Identity::Malformed);
        }
    }

    #[test]
    fn hostile_lengths_are_malformed() {
        // (0008,0016) UI claiming more than there is.
        let explicit = [8, 0, 0x16, 0, b'U', b'I', 0xFE, 0xFF, 1, 2];
        assert_eq!(scan(&explicit, uid::EXPLICIT_VR_LE), Identity::Malformed);
        let implicit = [8, 0, 5, 0, 0xF0, 0xFF, 0xFF, 0xFF, 1, 2];
        assert_eq!(scan(&implicit, uid::IMPLICIT_VR_LE), Identity::Malformed);
        assert_eq!(scan(&[], uid::IMPLICIT_VR_LE), Identity::Malformed);
        assert_eq!(
            scan(b"not dicom at all", uid::EXPLICIT_VR_LE),
            Identity::Malformed
        );
    }
    /// A file with these elements in its header, given as tag, VR and value.
    fn file(elements: &[(u8, &[u8; 2], &[u8])]) -> Vec<u8> {
        let mut out = vec![0; 128];
        out.extend_from_slice(b"DICM");
        for (element, vr, value) in elements {
            out.extend_from_slice(&[2, 0, *element, 0, vr[0], vr[1]]);
            if has_long_length(**vr) {
                out.extend_from_slice(&[0, 0]);
                out.extend_from_slice(&(value.len() as u32).to_le_bytes());
            } else {
                out.extend_from_slice(&(value.len() as u16).to_le_bytes());
            }
            out.extend_from_slice(value);
        }
        out
    }

    fn meta(data: &[u8]) -> Result<(Meta, u64)> {
        let mut reader = BufReader::new(Cursor::new(data));
        let meta = read_meta(&mut reader, data.len() as u64)?;
        Ok((meta, reader.stream_position().unwrap()))
    }

    #[test]
    fn file_header_ends_where_the_data_set_begins() {
        let elements: &[(u8, &[u8; 2], &[u8])] = &[
            (0, b"UL", &[0xFF; 4]),
            (1, b"OB", &[0, 1]),
            (2, b"UI", b"1.2.3\0"),
            (3, b"UI", b"1.2.3.4\0"),
            (0x10, b"UI", b"1.2.840.10008.1.2\0"),
            (0x13, b"SH", b"NAME"),
        ];
        let mut data = file(elements);
        let start = data.len() as u64;
        data.extend_from_slice(&[8, 0, 5, 0, 0, 0, 0, 0]);
        let (found, offset) = meta(&data).unwrap();
        assert_eq!(offset, start);
        let expected = Meta {
            sop_class: "1.2.3".into(),
            sop_instance: "1.2.3.4".into(),
            transfer_syntax: uid::IMPLICIT_VR_LE.into(),
        };
        assert_eq!(found, expected);
        // Cut anywhere, it is an error or ends early, but never panics.
        for n in 0..data.len() {
            let _ = meta(&data[..n]);
        }
    }

    #[test]
    fn damaged_file_headers_are_a_typed_error() {
        let mut long = file(&[(2, b"UN", b"1.2.3\0")]);
        long[140..144].copy_from_slice(&0xFFFF_FFF0u32.to_le_bytes());
        long.extend_from_slice(&[0; 100]);
        let wide = file(&[(2, b"UI", &[b'1'; 68])]);
        let no_vr = file(&[(2, b"\0\0", b"1.2.3\0")]);
        let mut no_magic = file(&[]);
        no_magic[128] = b'X';
        for data in [&long, &wide, &no_vr, &no_magic, &vec![0; 20]] {
            assert!(matches!(meta(data), Err(Error::FileHeader)));
        }
    }
}
