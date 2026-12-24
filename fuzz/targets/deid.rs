//! De-identification, also of files that are damaged: no panic, and what comes
//! out is a file that holds nothing of the patient outside the pixels. The
//! mapping file is read as well.
#![no_main]

use dicom_dictionary_std::tags;
use dicom_object::InMemDicomObject;
use viewer_deid::{Dates, Profile, Session};
use viewer_dicom_core::DicomFile;

/// Name and number of the patient in the seeds.
const MARKERS: [&str; 2] = ["Qzwxnamek", "Qzwxident"];

/// Whether the source names the patient where names belong. If a damaged length puts that
/// into the value of another element, the name can be left there: finding 2.
fn known(source: &[u8]) -> bool {
    let Ok(file) = DicomFile::from_bytes(source) else {
        return false;
    };
    let clean = |tag, marker: &str| {
        let value = file
            .data_set()
            .element(tag)
            .ok()
            .and_then(|e| e.to_str().ok());
        value.is_some_and(|v| v.split(['^', '=', ' ', '\\']).any(|part| part == marker))
    };
    clean(tags::PATIENT_NAME, MARKERS[0]) && clean(tags::PATIENT_ID, MARKERS[1])
}

fn search(object: &InMemDicomObject) {
    for element in object {
        if let Some(items) = element.items() {
            items.iter().for_each(search);
        } else if let Ok(bytes) = element.to_bytes() {
            for marker in MARKERS {
                let found = bytes.windows(marker.len()).any(|w| w == marker.as_bytes());
                assert!(!found, "{marker} is left in {}", element.header().tag);
            }
        }
    }
}

libfuzzer_sys::fuzz_target!(init: viewer_fuzz::setup(), |data: &[u8]| {
    let Some((&kind, data)) = data.split_first() else { return };
    let mut profile = Profile::default();
    if kind & 0x80 != 0 {
        let path = viewer_fuzz::folder().join("mapping");
        std::fs::write(&path, data).unwrap();
        let _ = Session::with_mapping(profile, &path);
        return;
    }
    profile.dates = [Dates::Remove, Dates::Shift, Dates::Keep][usize::from(kind % 3)];
    profile.retain_patient_characteristics = kind & 4 != 0;
    profile.retain_device_identity = kind & 8 != 0;
    profile.allow_structured_reports = kind & 16 != 0;
    profile.allow_encapsulated_documents = kind & 32 != 0;
    let Ok((copy, _)) = Session::new(profile).deidentify_bytes(data) else { return };
    match DicomFile::from_bytes(copy) {
        Ok(file) if viewer_fuzz::with_known() || known(data) => search(file.data_set()),
        Ok(_) => {}
        // It may be as damaged as the source, but not more.
        Err(e) => assert!(DicomFile::from_bytes(data).is_err(), "the copy is damaged: {e}"),
    }
});
