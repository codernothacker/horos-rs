//! Reading DICOM files and re-encoding data sets between the uncompressed
//! transfer syntaxes.

use crate::error::{Error, Result};
use crate::uid;
use dicom_encoding::transfer_syntax::TransferSyntaxIndex;
use dicom_object::{FileMetaTable, InMemDicomObject};
use dicom_transfer_syntax_registry::{TransferSyntax, TransferSyntaxRegistry};
use std::fs::File;
use std::io::{self, BufReader, Read, Seek, SeekFrom};
use std::path::Path;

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
            match &[h[4], h[5]] {
                b"OB" | b"OD" | b"OF" | b"OL" | b"OV" | b"OW" | b"SQ" | b"SV" | b"UC" | b"UN"
                | b"UR" | b"UT" | b"UV" => {
                    if end - pos < 4 {
                        return Ok(Identity::Malformed);
                    }
                    let mut l = [0u8; 4];
                    reader.read_exact(&mut l)?;
                    pos += 4;
                    u32_of(l)
                }
                _ => u32::from(u16_of([h[6], h[7]])),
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

/// Read the header of a DICOM file. Blocking.
pub(crate) fn inspect(path: &Path) -> Result<FileInfo> {
    let file = File::open(path).map_err(Error::Storage)?;
    let end = file.metadata().map_err(Error::Storage)?.len();
    let mut reader = BufReader::new(file);
    let mut magic = [0; 4];
    reader
        .seek(SeekFrom::Start(128))
        .and_then(|_| reader.read_exact(&mut magic))
        .map_err(|_| Error::Dataset)?;
    if &magic != b"DICM" {
        return Err(Error::Dataset);
    }
    reader.seek(SeekFrom::Start(128)).map_err(Error::Storage)?;
    let meta = FileMetaTable::from_reader(&mut reader).map_err(|_| Error::Dataset)?;
    let offset = reader.stream_position().map_err(Error::Storage)?;
    if offset >= end {
        return Err(Error::Dataset);
    }
    let transfer_syntax = uid::trim(meta.transfer_syntax()).to_owned();
    // The data set is what the receiver sees, so it wins over the header.
    let (sop_class, sop_instance) =
        match scan_identity(&mut reader, offset, end, &transfer_syntax).map_err(Error::Storage)? {
            Identity::Found {
                sop_class,
                sop_instance,
            } => (sop_class, sop_instance),
            Identity::Malformed => return Err(Error::Dataset),
            Identity::Missing | Identity::Unknown => (
                uid::trim(meta.media_storage_sop_class_uid()).to_owned(),
                uid::trim(meta.media_storage_sop_instance_uid()).to_owned(),
            ),
        };
    if ![&sop_class, &sop_instance, &transfer_syntax]
        .into_iter()
        .all(|u| uid::is_valid(u))
    {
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

pub(crate) fn decode(data: &[u8], ts: &str) -> Result<InMemDicomObject> {
    InMemDicomObject::read_dataset_with_ts(data, registered(ts)?).map_err(|_| Error::Dataset)
}

/// Whether [`reencode`] can read this transfer syntax.
pub(crate) fn is_uncompressed(ts: &str) -> bool {
    uid::UNCOMPRESSED.contains(&ts) || ts == uid::EXPLICIT_VR_BE
}

/// Change the encoding of an uncompressed data set. Blocking.
pub(crate) fn reencode(path: &Path, info: &FileInfo, target: &str) -> Result<Vec<u8>> {
    let mut file = File::open(path).map_err(Error::Storage)?;
    file.seek(SeekFrom::Start(info.offset))
        .map_err(Error::Storage)?;
    let object = InMemDicomObject::read_dataset_with_ts(
        BufReader::new(file),
        registered(&info.transfer_syntax)?,
    )
    .map_err(|_| Error::Dataset)?;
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
}
