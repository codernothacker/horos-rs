//! Attributes of an image: overlays, LUTs, windows, geometry, text, SUV,
//! ultrasound regions and functional groups. The input is a part of an
//! explicit VR data set, put before the pixels of a small image.
#![no_main]

use viewer_dicom_core::DicomFile;
use viewer_fuzz::writer::{EXPLICIT, Value, color8, gray16};

libfuzzer_sys::fuzz_target!(init: viewer_fuzz::setup(), |data: &[u8]| {
    let Some((&kind, data)) = data.split_first() else { return };
    let image = match kind % 6 {
        0 => gray16(8, 8, 12, false),
        1 => gray16(8, 8, 16, true),
        2 => gray16(8, 8, 8, false).text(0x0028_0004, "CS", "PALETTE COLOR"),
        3 => color8(8, 8, "RGB", 0),
        4 => gray16(8, 4, 16, false).text(0x0028_0008, "IS", "2"),
        // Another character set as well.
        _ => gray16(8, 8, 12, false).text(0x0008_0005, "CS", "ISO 2022 IR 87\\ISO 2022 IR 149"),
    };
    // After the elements that describe the image. Later ones replace them.
    let set = image
        .put(0x0028_0104, "US", Value::Raw(data.to_vec()))
        .put(0x7FE0_0010, "OW", Value::Bytes((0..192).collect()));
    if let Ok(file) = DicomFile::from_bytes(set.file(EXPLICIT)) {
        viewer_fuzz::use_file(&file);
    }
});
