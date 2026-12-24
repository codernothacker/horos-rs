//! What becomes of the ROIs of Horos.
//!
//! Horos keeps the ROIs of an image, or of one of its frames, in one file, and writes that
//! file again with the same UID when they change. Several files for one image come from other
//! computers. Horos then shows the ROIs of all of them and puts them into the newest
//! (`roiForImage:inArray:` in `DicomStudy.m`), so none of these files replaces another.

use std::path::Path;

use viewer_library::{Library, StudyId};
use viewer_roi::horos::ConvertError;
use viewer_roi_store::{Problem, RoiError};

use crate::error::Result;
use crate::report::RoiTally;
use crate::source::Source;

/// An ROI file with all its ROIs is a few kilobytes; with brushes some megabytes.
const MAX_FILE: u64 = 1 << 28;

/// Files with ROIs, by the image rows that name them.
pub(crate) fn rows(source: &Source) -> Vec<usize> {
    let series = source.tables.series.iter().filter(|s| s.holds_rois());
    series.flat_map(|s| s.images.iter().copied()).collect()
}

/// What one file holds.
pub(crate) struct Rois {
    /// SOP Instance UID and number of ROIs.
    pub images: Vec<(String, u64)>,
    pub problems: Vec<Problem>,
}

impl Rois {
    pub fn read(path: &Path) -> std::result::Result<Self, String> {
        let path = path.to_owned();
        let read = move || {
            let size = path.metadata().map_err(|e| e.kind().to_string())?.len();
            if size > MAX_FILE {
                return Err("the file is too large".to_owned());
            }
            let bytes = std::fs::read(path).map_err(|e| e.kind().to_string())?;
            // The texts of these errors do not quote the file.
            let report = viewer_roi_store::read(bytes, &mut |_| None).map_err(|e| e.to_string())?;
            let images = report.images.into_iter();
            Ok(Self {
                images: images
                    .map(|i| (i.image.sop_instance_uid, i.rois.len() as u64))
                    .collect(),
                problems: report.problems,
            })
        };
        std::panic::catch_unwind(read).unwrap_or_else(|_| Err("the file is damaged".to_owned()))
    }

    /// `changed` when the library keeps another version of this file.
    pub fn count(
        &self,
        changed: bool,
        mut has_image: impl FnMut(&str) -> Result<bool>,
    ) -> Result<RoiTally> {
        let mut t = RoiTally::default();
        for problem in &self.problems {
            match problem {
                Problem::OnWholeSeries { .. } => t.on_whole_series += 1,
                Problem::Roi {
                    error: RoiError::Convert(ConvertError::UnsupportedKind(_)),
                    ..
                } => t.other_kind += 1,
                Problem::Roi { .. } => t.unreadable += 1,
                _ => {}
            }
        }
        for (uid, count) in &self.images {
            match has_image(uid)? {
                true => t.usable += count,
                false => t.without_image += count,
            }
        }
        t.found = t.usable + t.without_image + t.other_kind + t.unreadable;
        if changed {
            t = RoiTally {
                found: t.found,
                changed_in_horos: t.found,
                ..RoiTally::default()
            };
        }
        Ok(t)
    }
}

/// Whether the library has this file of the study with other bytes. It keeps the one it had,
/// as ROIs that were changed here follow that one.
pub(crate) fn is_changed(
    library: &Library,
    study: Option<StudyId>,
    uid: &str,
    path: &Path,
) -> Result<bool> {
    let Some(study) = study else { return Ok(false) };
    let there = library.files_by_sop_instance_uid(uid)?;
    let Some(ours) = there.into_iter().find(|f| f.study == study) else {
        return Ok(false);
    };
    let same = match (path.metadata(), ours.path.metadata()) {
        (Ok(a), Ok(b)) if a.len() == b.len() && a.len() <= MAX_FILE => {
            matches!((std::fs::read(path), std::fs::read(&ours.path)), (Ok(a), Ok(b)) if a == b)
        }
        // One that is gone here is restored.
        (Ok(_), Err(_)) => true,
        _ => false,
    };
    Ok(!same)
}
