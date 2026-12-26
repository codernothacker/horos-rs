//! Structured reports as text. The input is a data set, put after the head of a file.
#![no_main]

use viewer_dicom_core::{DicomFile, MOST_LINES, Report};
use viewer_fuzz::writer::{DataSet, EXPLICIT, Value};

libfuzzer_sys::fuzz_target!(init: viewer_fuzz::setup(), |data: &[u8]| {
    let set = DataSet::default()
        .text(0x0008_0016, "UI", "1.2.840.10008.5.1.4.1.1.88.33")
        .text(0x0008_0018, "UI", "2.25.1")
        .put(0x0040_A032, "DT", Value::Raw(data.to_vec()));
    let Ok(file) = DicomFile::from_bytes(set.file(EXPLICIT)) else { return };
    let Some(report) = Report::read(&file) else { return };
    assert!(report.lines.len() <= MOST_LINES);
    let text = report.text(data.len() % 2 == 0);
    let is_text = |c: char| c == '\n' || !c.is_control();
    assert!(text.chars().all(is_text), "control letters");
});
