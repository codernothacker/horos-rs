//! What of a study is sent: everything, or only the key images, and with ROIs or without.
//!
//! ROIs are files of their own: reports that name images, and masks that belong to a report. Those
//! that this program or Horos has written are meant here. Reports and segmentations of others
//! belong to the study, whatever is in them.

use std::collections::{HashMap, HashSet};

use viewer_dicom_core::DicomFile;
use viewer_library::{ImageId, Library, StoredFile, StudyId};
use viewer_roi_store::{Origin, ReadError, Version, is_roi_file, lineages, read};

use crate::error::Result;

const SEGMENTATION: &str = dicom_dictionary_std::uids::SEGMENTATION_STORAGE;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Content {
    /// Nothing but the files with a key image, and the ROIs on them.
    pub key_images: bool,
    pub rois: bool,
}

impl Default for Content {
    /// Everything.
    fn default() -> Self {
        Self {
            key_images: false,
            rois: true,
        }
    }
}

/// The files of studies, sorted by what they are for.
#[derive(Clone, Default)]
pub struct Contents {
    all: Vec<ImageId>,
    /// ROIs in every version.
    rois: HashSet<ImageId>,
    /// Files with a key image.
    keys: Vec<ImageId>,
    /// ROIs on key images, in the newest version.
    key_rois: Vec<ImageId>,
}

impl std::fmt::Debug for Contents {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Contents").finish_non_exhaustive()
    }
}

impl Contents {
    /// Reads all reports of the studies, so call it where that may take a while.
    pub fn of(library: &Library, studies: &[StudyId]) -> Result<Self> {
        let _held = library.hold_files();
        let (mut out, mut seen) = (Self::default(), HashSet::new());
        for study in studies {
            let mut keys = Vec::new();
            for frame in library.key_images(*study)? {
                if seen.insert(frame.image) {
                    keys.push(frame.image);
                }
            }
            out.keys.extend(&keys);
            for (_, files) in library.files_by_study(*study)? {
                out.add(&files, &keys);
            }
        }
        let mut once = HashSet::new();
        out.all.retain(|i| once.insert(*i));
        Ok(out)
    }

    /// The files to send.
    pub fn images(&self, what: Content) -> Vec<ImageId> {
        match (what.key_images, what.rois) {
            (false, true) => self.all.clone(),
            (false, false) => {
                let all = self.all.iter().copied();
                all.filter(|i| !self.rois.contains(i)).collect()
            }
            (true, false) => self.keys.clone(),
            (true, true) => [&self.keys[..], &self.key_rois].concat(),
        }
    }

    /// The files of one study.
    fn add(&mut self, files: &[StoredFile], keys: &[ImageId]) {
        self.all.extend(files.iter().map(|f| f.image));
        let uid = |f: &StoredFile| f.sop_instance_uid.clone();
        let class = |f: &StoredFile| f.sop_class_uid.clone().unwrap_or_default();
        let named: HashMap<String, ImageId> = files
            .iter()
            .filter_map(|f| Some((uid(f)?, f.image)))
            .collect();
        let keys: HashSet<String> = files
            .iter()
            .filter(|f| keys.contains(&f.image))
            .filter_map(uid)
            .collect();
        let (masks, texts): (Vec<_>, Vec<_>) = files
            .iter()
            .filter(|f| is_roi_file(&class(f)))
            .partition(|f| class(f) == SEGMENTATION);
        let (mut versions, mut found, mut series): (Vec<Version>, Vec<_>, HashSet<String>) =
            Default::default();
        for file in texts {
            let Ok(bytes) = std::fs::read(&file.path) else {
                continue;
            };
            let mut asked = Vec::new();
            let report = read(bytes, &mut |mask| {
                asked.push(mask.to_owned());
                None
            });
            let report = match report {
                Ok(report) => report,
                // Damaged ones, which only Horos writes so.
                Err(ReadError::NoImage | ReadError::NoArchive | ReadError::Archive(_)) => {
                    self.rois.insert(file.image);
                    continue;
                }
                Err(_) => continue,
            };
            if report.origin != Origin::Horos && !report.version.written_here {
                continue;
            }
            let mut set = vec![file.image];
            set.extend(asked.iter().filter_map(|mask| named.get(mask)));
            self.rois.extend(&set);
            series.extend(report.version.segmentation_series_uid.clone());
            let on = |i: &viewer_roi_store::LoadedImage| {
                keys.contains(i.image.sop_instance_uid.trim_end_matches([' ', '\0']))
            };
            found.push((set, report.images.iter().any(on)));
            versions.push(report.version);
        }
        // Those of older versions whose report is gone.
        for file in masks.iter().filter(|_| !series.is_empty()) {
            let of = DicomFile::open(&file.path);
            let of = of
                .ok()
                .and_then(|f| f.metadata().series_instance_uid.clone());
            if of.is_some_and(|s| series.contains(&s)) {
                self.rois.insert(file.image);
            }
        }
        for set in lineages(&versions) {
            // Of a conflict all versions, as nobody has decided.
            for head in set.heads {
                let (files, on_key) = &found[head];
                if *on_key {
                    self.key_rois.extend(files);
                }
            }
        }
    }
}
