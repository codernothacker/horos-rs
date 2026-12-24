//! De-identification, also of files that are damaged: no panic, and what comes
//! out is a file that holds nothing of the patient outside the pixels. The
//! mapping file is read as well.
#![no_main]

use dicom_core::Tag;
use dicom_dictionary_std::tags;
use dicom_object::InMemDicomObject;
use viewer_deid::{Dates, Profile, Session};
use viewer_dicom_core::DicomFile;

/// Name and number of the patient in the seeds.
const MARKERS: [&str; 2] = ["Qzwxnamek", "Qzwxident"];

/// Whether a name or, as a whole, a number is this one.
fn is_marker(value: &[u8], tag: Tag, marker: &str) -> bool {
    let separator =
        |b: &u8| *b < 0x20 || *b == b'\\' || tag == tags::PATIENT_NAME && b"^= ,.".contains(b);
    let mut parts = value.split(separator);
    parts.any(|part| part.trim_ascii() == marker.as_bytes())
}

/// Whether the source names the patient, in an element for that or, after a damaged length,
/// with the header of one inside of another value. Elsewhere a word is only a word.
fn known(object: &InMemDicomObject, tag: Tag, marker: &str) -> bool {
    object.iter().any(|e| {
        if let Some(items) = e.items() {
            return items.iter().any(|i| known(i, tag, marker));
        }
        if e.header().tag == tags::PIXEL_DATA {
            return false;
        }
        let Ok(bytes) = e.to_bytes() else {
            return false;
        };
        if e.header().tag == tag {
            return is_marker(&bytes, tag, marker);
        }
        let vr: &[u8; 2] = if tag == tags::PATIENT_NAME {
            b"PN"
        } else {
            b"LO"
        };
        let header = [&tag.0.to_le_bytes()[..], &tag.1.to_le_bytes(), vr].concat();
        let places = bytes.windows(header.len()).enumerate();
        places.filter(|(_, w)| *w == header).any(|(at, _)| {
            let rest = &bytes[at + 6..];
            let len = rest
                .get(..2)
                .map_or(0, |l| u16::from_le_bytes([l[0], l[1]]));
            let value = rest.get(2..).unwrap_or_default();
            is_marker(&value[..value.len().min(len.into())], tag, marker)
        })
    })
}

fn search(object: &InMemDicomObject, markers: &[&str]) {
    for element in object {
        // A viewer cannot tell a name in the pixels from noise.
        if element.header().tag == tags::PIXEL_DATA {
            continue;
        }
        if let Some(items) = element.items() {
            items.iter().for_each(|i| search(i, markers));
        } else if let Ok(bytes) = element.to_bytes() {
            for marker in markers {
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
        Ok(file) => {
            let Ok(source) = DicomFile::from_bytes(data) else {
                return;
            };
            let tags = [tags::PATIENT_NAME, tags::PATIENT_ID];
            let named = MARKERS.iter().zip(tags);
            let named = named.filter(|(marker, tag)| known(source.data_set(), *tag, marker));
            let markers: Vec<_> = named.map(|(marker, _)| *marker).collect();
            search(file.data_set(), &markers);
        }
        // It may be as damaged as the source, but not more.
        Err(e) => assert!(DicomFile::from_bytes(data).is_err(), "the copy is damaged: {e}"),
    }
});
