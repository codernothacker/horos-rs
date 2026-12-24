//! ROI files of Horos and OsiriX. The format of the archive is in `viewer_roi::horos`.

use dicom_core::Tag;
use dicom_dictionary_std::tags;
use viewer_roi::horos::{ENCAPSULATED_DOCUMENT, LEGACY_ROI, SERIES_DESCRIPTION, decode_rois};

use crate::data::{Obj, code, integer, items, text};
use crate::read::{LoadedRoi, Problem, ReadError, Report, RoiError};
use crate::{Code, Fidelity, ImageRef};

const TITLE: Code = Code::new("1", "99HUG", "ROI Annotations");
const IMAGE_REFERENCE: Code = Code::new("IHE.10", "99HUG", "Image Reference");

/// Horos keeps reports, annotations and window states in the same way. Only the
/// description and the title tell them apart.
pub(crate) fn is_horos(obj: &Obj) -> bool {
    let title = code(obj, tags::CONCEPT_NAME_CODE_SEQUENCE);
    text(obj, tags::SERIES_DESCRIPTION).as_deref() == Some(SERIES_DESCRIPTION)
        || title.is_some_and(|t| t.is(&TITLE) && t.meaning == TITLE.meaning)
}

/// The archive of the old element in a file with Implicit VR. The number of that element is
/// one of those that name the owner of a private group, so the DICOM reader takes the
/// archive for text and spoils it. An archive starts with its length-prefixed signature.
pub(crate) fn implicit_archive(file: &[u8]) -> Option<Vec<u8>> {
    let (group, element) = LEGACY_ROI;
    let [g0, g1] = group.to_le_bytes();
    let [e0, e1] = element.to_le_bytes();
    let at = file
        .windows(10)
        .position(|w| w[..4] == [g0, g1, e0, e1] && w[8..] == [4, 11])?;
    let (len, value) = file[at + 4..].split_first_chunk()?;
    let len = usize::try_from(u32::from_le_bytes(*len)).ok()?;
    value.get(..len).map(<[u8]>::to_vec)
}

pub(crate) fn read(obj: &Obj, old: Option<Vec<u8>>, report: &mut Report) -> Result<(), ReadError> {
    let image = items(obj, tags::CONTENT_SEQUENCE)
        .iter()
        .find(|i| code(i, tags::CONCEPT_NAME_CODE_SEQUENCE).is_some_and(|c| c.is(&IMAGE_REFERENCE)))
        .and_then(|i| items(i, tags::REFERENCED_SOP_SEQUENCE).first())
        .and_then(|r| {
            Some(ImageRef {
                sop_class_uid: text(r, tags::REFERENCED_SOP_CLASS_UID).unwrap_or_default(),
                sop_instance_uid: text(r, tags::REFERENCED_SOP_INSTANCE_UID)?,
                // Horos numbers frames from 0, and keeps the number here.
                frame: integer(obj, tags::INSTANCE_NUMBER).unwrap_or(0),
            })
        })
        .ok_or(ReadError::NoImage)?;
    let bytes = |(group, element)| {
        let bytes = obj.get(Tag(group, element))?.to_bytes().ok()?;
        Some(bytes.into_owned())
    };
    let archive = bytes(ENCAPSULATED_DOCUMENT)
        .or(old)
        .or_else(|| bytes(LEGACY_ROI))
        .ok_or(ReadError::NoArchive)?;
    let rois = decode_rois(&archive).map_err(ReadError::Archive)?;
    for (index, roi) in rois.into_iter().enumerate() {
        let converted = roi
            .map_err(RoiError::Archive)
            .and_then(|r| Ok((r.aliased, r.to_roi().map_err(RoiError::Convert)?)));
        let (on_whole_series, roi) = match converted {
            Ok(both) => both,
            Err(error) => {
                report.problems.push(Problem::Roi { index, error });
                continue;
            }
        };
        if on_whole_series {
            report.problems.push(Problem::OnWholeSeries { index });
        }
        let loaded = LoadedRoi {
            roi,
            uid: None,
            measurements: Vec::new(),
            fidelity: Fidelity::Imported,
            text_changed: false,
        };
        report.add(image.clone(), loaded);
    }
    Ok(())
}
