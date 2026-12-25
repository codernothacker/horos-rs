//! Encoded data sets, read through `viewer_dicom_core::bounded` only.

use std::io::{Read, Seek};

use dicom_core::{Tag, VR};
use dicom_dictionary_std::tags;
use viewer_dicom_core::bounded::{
    BoundedError, Encoding, Header, ITEM, ITEM_END, Reader, SEQUENCE_END, UNDEFINED,
    has_long_length,
};

pub(crate) const EXPLICIT_LE: &str = "1.2.840.10008.1.2.1";
pub(crate) const IMPLICIT_LE: &str = "1.2.840.10008.1.2";
pub(crate) const EXPLICIT_BE: &str = "1.2.840.10008.1.2.2";
pub(crate) const DEFLATED: &str = "1.2.840.10008.1.2.1.99";
pub(crate) const DICOMDIR_CLASS: &str = "1.2.840.10008.1.3.10";
/// Names this software. From a random UUID.
const IMPLEMENTATION_CLASS_UID: &str = "2.25.240720250127255522268537640506315126939";
const IMPLEMENTATION_VERSION: &str = "VIEWER_MEDIA_0";
/// An element of the file meta group is never longer.
const MAX_META: u32 = 1 << 20;

/// What the start of a file says about it.
#[derive(Debug, Default)]
pub(crate) struct Head {
    /// Has the 128 bytes and `DICM`.
    pub preamble: bool,
    pub class: Option<String>,
    pub instance: Option<String>,
    pub syntax: Option<String>,
    /// Where the data set starts.
    pub data: u64,
    /// Written by this program.
    pub ours: bool,
}

pub(crate) fn uid_text(bytes: &[u8]) -> Option<String> {
    let text = std::str::from_utf8(bytes).ok()?.trim_matches(['\0', ' ']);
    let valid = |b: u8| b.is_ascii_digit() || b == b'.';
    let fits = !text.is_empty() && text.len() <= 64 && text.bytes().all(valid);
    fits.then(|| text.to_owned())
}

/// Read the file meta group. Files without a preamble are accepted, as
/// `DicomFile` accepts them.
pub(crate) fn head<R: Read + Seek>(source: R, len: u64) -> Result<Head, BoundedError> {
    let mut reader = Reader::new(source, 0..len)?;
    let mut out = Head::default();
    let start = if len >= 132 {
        reader.go_to(128)?;
        out.preamble = reader.array(len)? == *b"DICM";
        if out.preamble { 132 } else { 0 }
    } else {
        0
    };
    reader.go_to(start)?;
    if !out.preamble && reader.left(len) >= 4 && reader.array(len)? != *b"DICM" {
        reader.go_to(0)?;
    }
    loop {
        out.data = reader.position();
        if reader.left(len) < 8 || reader.array(len)? != [2, 0] {
            return Ok(out);
        }
        reader.go_to(out.data)?;
        let header = reader.header(Encoding::ExplicitLe, len)?;
        if header.len > MAX_META {
            return Err(BoundedError::TooLong { offset: out.data });
        }
        let value = reader.value(header.len.into(), len)?;
        match header.tag {
            tags::IMPLEMENTATION_CLASS_UID => {
                out.ours = uid_text(&value).as_deref() == Some(IMPLEMENTATION_CLASS_UID);
            }
            tags::MEDIA_STORAGE_SOP_CLASS_UID => out.class = uid_text(&value),
            tags::MEDIA_STORAGE_SOP_INSTANCE_UID => out.instance = uid_text(&value),
            tags::TRANSFER_SYNTAX_UID => out.syntax = uid_text(&value),
            _ => {}
        }
    }
}

/// Where in [`new_head`] the elements begin that the length of the group counts.
pub(crate) const GROUP_AT: usize = 144;

/// A preamble and a file meta group.
pub(crate) fn new_head(class: &str, instance: &str, syntax: &str) -> Vec<u8> {
    let mut group = Vec::new();
    put(&mut group, Tag(2, 1), *b"OB", &[0, 1]);
    for (element, vr, value) in [
        (0x0002, *b"UI", class),
        (0x0003, *b"UI", instance),
        (0x0010, *b"UI", syntax),
        (0x0012, *b"UI", IMPLEMENTATION_CLASS_UID),
        (0x0013, *b"SH", IMPLEMENTATION_VERSION),
    ] {
        put(&mut group, Tag(2, element), vr, value.as_bytes());
    }
    let mut out = vec![0; 128];
    out.extend(b"DICM");
    let len = (group.len() as u32).to_le_bytes();
    put(&mut out, Tag(2, 0), *b"UL", &len);
    out.extend(group);
    out
}

/// Append an element in Explicit VR Little Endian and pad its value. Only for
/// values that fit their VR.
pub(crate) fn put(out: &mut Vec<u8>, tag: Tag, vr: [u8; 2], value: &[u8]) {
    let odd = value.len() % 2;
    put_header(out, tag, vr, (value.len() + odd) as u32);
    out.extend(value);
    let pad = if vr == *b"UI" || vr == *b"OB" {
        0
    } else {
        b' '
    };
    out.extend([pad].iter().take(odd));
}

pub(crate) fn put_header(out: &mut Vec<u8>, tag: Tag, vr: [u8; 2], len: u32) {
    out.extend(tag.0.to_le_bytes());
    out.extend(tag.1.to_le_bytes());
    if tag.0 == ITEM.0 {
        out.extend(len.to_le_bytes());
    } else if has_long_length(vr) {
        out.extend(vr);
        out.extend([0, 0]);
        out.extend(len.to_le_bytes());
    } else {
        out.extend(vr);
        out.extend((len as u16).to_le_bytes());
    }
}

/// Pass over a value after its header. Everything inside a value without a
/// length is checked.
pub(crate) fn skip<R: Read + Seek>(
    reader: &mut Reader<R>,
    encoding: Encoding,
    header: &Header,
    limit: u64,
    depth: u32,
) -> Result<(), BoundedError> {
    if header.len != UNDEFINED {
        return reader.skip(header.len.into(), limit);
    }
    // PS3.5 6.2.2: UN without a length holds Implicit VR.
    let unknown = header.vr() == Some(VR::UN) && encoding != Encoding::ImplicitLe;
    let inner = if unknown {
        Encoding::ImplicitLe
    } else {
        encoding
    };
    skip_items(reader, inner, limit, depth + 1)
}

fn skip_items<R: Read + Seek>(
    reader: &mut Reader<R>,
    encoding: Encoding,
    limit: u64,
    depth: u32,
) -> Result<(), BoundedError> {
    reader.check_depth(depth)?;
    loop {
        let item = reader.header(encoding, limit)?;
        match item.tag {
            SEQUENCE_END => return Ok(()),
            ITEM => skip_item(reader, encoding, &item, limit, depth)?,
            _ => return Err(unexpected(reader)),
        }
    }
}

/// Pass over an item after its header, with the delimiter if it has one.
pub(crate) fn skip_item<R: Read + Seek>(
    reader: &mut Reader<R>,
    encoding: Encoding,
    item: &Header,
    limit: u64,
    depth: u32,
) -> Result<(), BoundedError> {
    if item.len != UNDEFINED {
        return reader.skip(item.len.into(), limit);
    }
    loop {
        let header = reader.header(encoding, limit)?;
        if header.tag == ITEM_END {
            return Ok(());
        }
        skip(reader, encoding, &header, limit, depth)?;
    }
}

pub(crate) fn unexpected<R: Read + Seek>(reader: &Reader<R>) -> BoundedError {
    BoundedError::End {
        offset: reader.position(),
    }
}
