//! ROI files of Horos and OsiriX. The format of the archive is in `viewer_roi::horos`.

use std::sync::Arc;

use dicom_core::Tag;
use dicom_dictionary_std::tags;
use viewer_roi::Shape;
use viewer_roi::horos::{
    ArchivedRoi, ENCAPSULATED_DOCUMENT, ImportError, LEGACY_ROI, SERIES_DESCRIPTION, decode_rois,
};
use viewer_roi::typedstream::{Archive, Value};

use crate::data::{MAX_ROIS, Obj, code, implicit_bytes, integer, items, text, uid};
use crate::private::MAX_MASK_PIXELS;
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

/// `decode_rois` limits the input, the nesting, the number of values and the output, but
/// not the number of entries that are no ROIs, which take as much memory as ROIs.
fn decode(data: &[u8]) -> Result<Vec<Result<ArchivedRoi, ImportError>>, ImportError> {
    let archive = Archive::parse(data)?;
    if let [Value::Object(root)] = archive.roots()
        // An array is its length, then its entries.
        && archive.values(*root).len() > MAX_ROIS + 1
    {
        return Err(ImportError::TooLarge);
    }
    drop(archive);
    decode_rois(data)
}

/// `parse` spoils the archive of the old element in a file with Implicit VR: the number of
/// that element is one of those that name the owner of a private group, which is text. So
/// `file` is needed too.
pub(crate) fn read(
    obj: &Obj,
    file: &Arc<[u8]>,
    implicit: bool,
    report: &mut Report,
) -> Result<(), ReadError> {
    let image = items(obj, tags::CONTENT_SEQUENCE)
        .iter()
        .find(|i| code(i, tags::CONCEPT_NAME_CODE_SEQUENCE).is_some_and(|c| c.is(&IMAGE_REFERENCE)))
        .and_then(|i| items(i, tags::REFERENCED_SOP_SEQUENCE).first())
        .and_then(|r| {
            Some(ImageRef {
                sop_class_uid: uid(r, tags::REFERENCED_SOP_CLASS_UID).unwrap_or_default(),
                sop_instance_uid: uid(r, tags::REFERENCED_SOP_INSTANCE_UID)?,
                // Horos numbers frames from 0, and keeps the number here.
                frame: integer(obj, tags::INSTANCE_NUMBER).unwrap_or(0),
            })
        })
        .ok_or(ReadError::NoImage)?;
    let bytes = |(group, element)| {
        let bytes = obj.get(Tag(group, element))?.to_bytes().ok()?;
        Some(bytes.into_owned())
    };
    let old = || match implicit {
        true => implicit_bytes(file, Tag(LEGACY_ROI.0, LEGACY_ROI.1)),
        false => bytes(LEGACY_ROI),
    };
    let archive = bytes(ENCAPSULATED_DOCUMENT)
        .or_else(old)
        .ok_or(ReadError::NoArchive)?;
    let rois = decode(&archive).map_err(ReadError::Archive)?;
    // A small file can hold large pictures.
    let mut pictures = MAX_MASK_PIXELS;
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
        if let Shape::Layer(layer) = &roi.shape {
            let Some(left) = pictures.checked_sub(layer.picture.rgba().len()) else {
                report.problems.push(Problem::TooLarge);
                break;
            };
            pictures = left;
        }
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
