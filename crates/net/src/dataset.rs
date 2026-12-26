//! Reading DICOM files and re-encoding data sets between the uncompressed
//! transfer syntaxes.
//!
//! Nothing here trusts a length: `viewer_dicom_core::bounded` has the limits.

use crate::error::{Error, Result};
use crate::uid;
use dicom_dictionary_std::tags;
use dicom_encoding::text::{SpecificCharacterSet, TextCodec};
use dicom_encoding::transfer_syntax::TransferSyntaxIndex;
use dicom_object::InMemDicomObject;
use dicom_transfer_syntax_registry::{TransferSyntax, TransferSyntaxRegistry};
use std::fs::File;
use std::io::{self, Cursor, Read, Seek, SeekFrom};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use viewer_dicom_core::bounded::{
    BoundedError, Encoding, Reader, UNDEFINED, inflate_file, inflated_limit, read_object,
};

/// Limit for the File Meta Information, without its values in memory.
const MAX_META: u64 = 64 << 20;
/// Bytes of a UID: 64 characters, with some room for wrong padding.
const MAX_UID: u64 = 66;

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
/// `start..end`.
pub(crate) fn scan_identity<R: Read + Seek>(
    source: R,
    start: u64,
    end: u64,
    transfer_syntax: &str,
) -> io::Result<Identity> {
    if transfer_syntax == uid::DEFLATED_EXPLICIT_VR_LE {
        return Ok(Identity::Unknown);
    }
    match find_identity(source, start, end, Encoding::of(transfer_syntax)) {
        Err(BoundedError::Io(e)) => Err(e),
        other => Ok(other.unwrap_or(Identity::Malformed)),
    }
}

fn find_identity<R: Read + Seek>(
    source: R,
    start: u64,
    end: u64,
    encoding: Encoding,
) -> Result<Identity, BoundedError> {
    let mut reader = Reader::new(source, start..end)?;
    let mut sop_class = None;
    let mut last = 0;
    loop {
        if reader.left(end) == 0 && reader.position() > start {
            return Ok(Identity::Missing);
        }
        let header = reader.header(encoding, end)?;
        let tag = (u32::from(header.tag.0) << 16) | u32::from(header.tag.1);
        let code = header.code.unwrap_or(*b"UN");
        if tag < last || !code.iter().all(u8::is_ascii_uppercase) {
            return Ok(Identity::Malformed);
        }
        last = tag;
        if tag > 0x0008_0018 {
            return Ok(Identity::Missing);
        }
        if header.len == UNDEFINED {
            return Ok(Identity::Unknown);
        }
        let len = u64::from(header.len);
        if !matches!(tag, 0x0008_0016 | 0x0008_0018) {
            reader.skip(len, end)?;
            continue;
        }
        if len > MAX_UID {
            return Ok(Identity::Malformed);
        }
        let value = reader.value(len, end)?;
        let value = uid::trim(&String::from_utf8_lossy(&value)).to_owned();
        if tag == 0x0008_0016 {
            sop_class = Some(value);
        } else {
            return Ok(match sop_class {
                Some(sop_class) => Identity::Found {
                    sop_class,
                    sop_instance: value,
                },
                None => Identity::Missing,
            });
        }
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

/// Read the File Meta Information, and tell where the data set begins.
///
/// All elements of group 0002 are read, whatever the group length says.
fn read_meta<R: Read + Seek>(source: R, end: u64) -> Result<(Meta, u64)> {
    const START: u64 = 132;
    let damaged = |_| Error::FileHeader;
    let mut reader = Reader::new(source, 0..end).map_err(damaged)?;
    let magic: [u8; START as usize] = reader.array(end).map_err(damaged)?;
    if magic[128..] != *b"DICM" {
        return Err(Error::FileHeader);
    }
    let mut meta = Meta::default();
    loop {
        let start = reader.position();
        // Less than a tag is left: no data set, which the caller notices.
        if reader.left(end) < 8 || reader.array::<2>(end).map_err(damaged)? != [2, 0] {
            return Ok((meta, start));
        }
        reader.go_to(start).map_err(damaged)?;
        let header = reader.header(Encoding::ExplicitLe, end).map_err(damaged)?;
        let len = u64::from(header.len);
        let code = header.code.unwrap_or_default();
        if !code.iter().all(u8::is_ascii_uppercase) || reader.position() + len - START > MAX_META {
            return Err(Error::FileHeader);
        }
        let field = match header.tag.1 {
            0x0002 => &mut meta.sop_class,
            0x0003 => &mut meta.sop_instance,
            0x0010 => &mut meta.transfer_syntax,
            _ => {
                reader.skip(len, end).map_err(damaged)?;
                continue;
            }
        };
        if len > MAX_UID {
            return Err(Error::FileHeader);
        }
        let value = reader.value(len, end).map_err(damaged)?;
        *field = uid::trim(&String::from_utf8_lossy(&value)).to_owned();
    }
}

/// Read the header of a DICOM file. Blocking.
pub(crate) fn inspect(path: &Path) -> Result<FileInfo> {
    let file = File::open(path).map_err(Error::Storage)?;
    let end = file.metadata().map_err(Error::Storage)?.len();
    let (meta, offset) = read_meta(&file, end)?;
    if offset >= end {
        return Err(Error::Dataset);
    }
    let transfer_syntax = meta.transfer_syntax;
    if !uid::is_valid(&transfer_syntax) {
        return Err(Error::FileHeader);
    }
    // The data set is what the receiver sees, so it wins over the header.
    let (sop_class, sop_instance) =
        match scan_identity(&file, offset, end, &transfer_syntax).map_err(Error::Storage)? {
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

/// The code of `text` in this character set, or `None` when the set is not known or does not
/// have all of its letters.
fn coded(text: &str, set: &str) -> Option<Vec<u8>> {
    let codec = SpecificCharacterSet::from_code(set)?;
    let bytes = codec.encode(text).ok()?;
    (codec.decode(&bytes).ok()? == text).then_some(bytes)
}

/// Whether text can be written with this value of Specific Character Set.
pub(crate) fn has_letters(set: &str, text: &str) -> bool {
    coded(text, set).is_some()
}

pub(crate) fn encode(object: &InMemDicomObject, ts: &str) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    object
        .write_dataset_with_ts(&mut out, registered(ts)?)
        .map_err(|_| Error::Dataset)?;
    Ok(out)
}

pub(crate) fn decode(data: &[u8], ts: &str) -> Result<InMemDicomObject> {
    let all = 0..data.len() as u64;
    read_object(&mut Cursor::new(data), all, registered(ts)?).map_err(|_| Error::Dataset)
}

/// As [`decode`]. A data set with other letters than ASCII that does not name its character set
/// has this one.
pub(crate) fn decode_with(data: &[u8], ts: &str, set: Option<&str>) -> Result<InMemDicomObject> {
    let object = decode(data, ts)?;
    let set = set.and_then(SpecificCharacterSet::from_code);
    let named = object.get(tags::SPECIFIC_CHARACTER_SET);
    let is_named = named.is_some_and(|e| e.to_str().is_ok_and(|s| !s.trim().is_empty()));
    let Some(set) = set.filter(|_| !is_named && !data.is_ascii()) else {
        return Ok(object);
    };
    let syntax = registered(ts)?;
    // The parser has seen all of it above.
    let again = AssertUnwindSafe(|| InMemDicomObject::read_dataset_with_ts_cs(data, syntax, set));
    let again = catch_unwind(again).map_err(|_| Error::Dataset)?;
    again.map_err(|_| Error::Dataset)
}

/// Whether [`reencode`] can read this transfer syntax.
pub(crate) fn is_uncompressed(ts: &str) -> bool {
    uid::UNCOMPRESSED.contains(&ts) || ts == uid::EXPLICIT_VR_BE
}

/// Change the encoding of an uncompressed data set. Blocking.
pub(crate) fn reencode(path: &Path, info: &FileInfo, target: &str) -> Result<Vec<u8>> {
    let ts = registered(&info.transfer_syntax)?;
    let mut file = File::open(path).map_err(Error::Storage)?;
    let object = read_object(&mut file, info.offset..info.offset + info.len, ts)
        .map_err(|_| Error::Dataset)?;
    encode(&object, target)
}

/// The whole data set of an uncompressed or deflated file of up to `limit` bytes, with the
/// pixels and what follows them. Nothing that is claimed in it is believed. Blocking.
pub fn read_file(path: &Path, limit: u64) -> Result<InMemDicomObject> {
    let mut file = File::open(path).map_err(Error::Storage)?;
    let end = file.metadata().map_err(Error::Storage)?.len();
    if end > limit {
        return Err(Error::DatasetTooLarge);
    }
    let (meta, start) = read_meta(&file, end)?;
    if meta.transfer_syntax == uid::DEFLATED_EXPLICIT_VR_LE {
        file.seek(SeekFrom::Start(start)).map_err(Error::Storage)?;
        let most = inflated_limit(end.saturating_sub(start)).min(limit);
        let bytes = inflate_file(&file, most).map_err(|_| Error::Dataset)?;
        return decode(&bytes, uid::EXPLICIT_VR_LE);
    }
    if !is_uncompressed(&meta.transfer_syntax) {
        return Err(Error::Dataset);
    }
    let syntax = registered(&meta.transfer_syntax)?;
    read_object(&mut file, start..end, syntax).map_err(|_| Error::Dataset)
}

#[cfg(test)]
mod tests {
    use super::*;
    use dicom_core::{DataElement, VR};
    use viewer_dicom_core::bounded::has_long_length;

    fn scan(data: &[u8], ts: &str) -> Identity {
        scan_identity(Cursor::new(data), 0, data.len() as u64, ts).unwrap()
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
        read_meta(Cursor::new(data), data.len() as u64)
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
