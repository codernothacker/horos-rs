//! What `viewer-pacs` does with a compressed file before it is sent to a node
//! that accepts nothing compressed. The module is private there.
#![no_main]

// Not all of it is used here.
#[allow(dead_code)]
#[path = "../../crates/pacs/src/transcode.rs"]
mod transcode;
#[allow(dead_code)]
#[path = "../../crates/pacs/src/values.rs"]
mod values;

use viewer_dicom_core::DicomFile;

libfuzzer_sys::fuzz_target!(init: viewer_fuzz::setup(), |data: &[u8]| {
    if viewer_fuzz::left_out(data) {
        return;
    }
    let path = viewer_fuzz::folder().join("in");
    std::fs::write(&path, data).unwrap();
    let _ = values::ids(&path);
    let Ok(file) = DicomFile::from_bytes(data) else { return };
    let size = file.image().map(|i| i.pixels() * u64::from(i.samples_per_pixel * i.frames));
    if size.is_ok_and(|n| n > 1 << 22) {
        return;
    }
    for implicit in [false, true] {
        let from = &file.metadata().transfer_syntax_uid;
        let _ = transcode::transcode(&path, from, implicit);
    }
});
