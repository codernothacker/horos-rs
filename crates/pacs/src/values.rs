//! Values of data sets, and which study a received file belongs to.

use std::panic::catch_unwind;
use std::path::Path;

use dicom_core::Tag;
use dicom_dictionary_std::tags;
use dicom_object::InMemDicomObject;
use viewer_dicom_core::DicomFile;

pub(crate) struct Ids {
    /// Empty when the file has none, as are the UIDs of the library.
    pub study_uid: String,
    pub series_uid: String,
}

/// As the library cleans its values.
fn clean(s: &str) -> String {
    s.trim_matches(|c: char| c.is_whitespace() || c == '\0')
        .replace('\0', "")
}

pub(crate) fn text(object: &InMemDicomObject, tag: Tag) -> String {
    let value = object.get(tag).and_then(|e| e.to_str().ok());
    value.map(|v| clean(&v)).unwrap_or_default()
}

/// `None` when the file cannot be read; the library then tells why.
pub(crate) fn ids(path: &Path) -> Option<Ids> {
    catch_unwind(|| {
        let file = DicomFile::open(path).ok()?;
        Some(Ids {
            study_uid: text(file.data_set(), tags::STUDY_INSTANCE_UID),
            series_uid: text(file.data_set(), tags::SERIES_INSTANCE_UID),
        })
    })
    .ok()
    .flatten()
}
