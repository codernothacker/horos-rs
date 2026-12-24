//! Whole files, as they are opened from a disk.
#![no_main]

use viewer_dicom_core::{DicomFile, Elements};

libfuzzer_sys::fuzz_target!(init: viewer_fuzz::setup(), |data: &[u8]| {
    if let Ok(file) = DicomFile::from_bytes(data) {
        viewer_fuzz::use_file(&file);
        let _ = file.metadata();
    }
    // The list for people, which goes on where the other one refuses.
    if let Ok(all) = Elements::from_bytes(data, &|| false) {
        for (i, row) in all.rows.iter().enumerate() {
            assert!(row.end as usize > i && row.end as usize <= all.rows.len());
            let _ = (row.name(), row.tag_text(), row.vr_text());
        }
        for i in (0..all.rows.len()).step_by(1 + all.rows.len() / 100) {
            let _ = all.value(i, 1 << 16);
        }
        assert!(all.faults.iter().all(|f| f.row.is_none_or(|r| r < all.rows.len())));
    }
});
