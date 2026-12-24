//! Whole files, as they are opened from a disk.
#![no_main]

use viewer_dicom_core::DicomFile;

libfuzzer_sys::fuzz_target!(init: viewer_fuzz::setup(), |data: &[u8]| {
    if viewer_fuzz::left_out(data) {
        return;
    }
    if let Ok(file) = DicomFile::from_bytes(data) {
        viewer_fuzz::use_file(&file);
        let _ = file.metadata();
    }
});
