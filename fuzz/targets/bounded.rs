//! `bounded`: the reader that everything else is built on, in every encoding.
#![no_main]

use std::io::Cursor;

use dicom_transfer_syntax_registry::entries;
use viewer_dicom_core::bounded::*;

/// Goes through a data set as the readers of the other crates do.
fn walk<R: std::io::Read + std::io::Seek>(
    reader: &mut Reader<R>,
    encoding: Encoding,
    limit: u64,
    depth: u32,
) -> Result<(), BoundedError> {
    reader.check_depth(depth)?;
    while reader.left(limit) > 0 {
        let before = reader.position();
        let header = reader.header(encoding, limit)?;
        assert!(reader.position() > before && reader.position() <= limit.min(reader.end()));
        let _ = header.vr();
        if header.len == UNDEFINED {
            walk(reader, encoding, limit, depth + 1)?;
        } else if header.tag == ITEM_END || header.tag == SEQUENCE_END {
            return Ok(());
        } else if header.len % 3 == 0 {
            let value = reader.value(header.len.into(), limit)?;
            assert_eq!(value.len(), header.len as usize);
        } else {
            reader.skip(header.len.into(), limit)?;
        }
    }
    Ok(())
}

libfuzzer_sys::fuzz_target!(init: viewer_fuzz::setup(), |data: &[u8]| {
    let Some((&kind, data)) = data.split_first() else { return };
    let (encoding, syntax) = match kind % 4 {
        0 => (Encoding::ImplicitLe, entries::IMPLICIT_VR_LITTLE_ENDIAN.erased()),
        1 => (Encoding::ExplicitLe, entries::EXPLICIT_VR_LITTLE_ENDIAN.erased()),
        2 => (Encoding::ExplicitBe, entries::EXPLICIT_VR_BIG_ENDIAN.erased()),
        _ => {
            if let Ok(out) = inflate(data) {
                assert!(out.len() as u64 <= MAX_INFLATED);
            }
            return;
        }
    };
    let end = data.len() as u64;
    let mut reader = Reader::new(Cursor::new(data), 0..end).unwrap();
    let _ = walk(&mut reader, encoding, end, 0);
    let _ = read_object(&mut Cursor::new(data), 0..end, &syntax);
    // A part of a larger source.
    let _ = read_object(&mut Cursor::new(data), end / 3..end, &syntax);
});
