//! What of a study is sent: everything, or only the key images, and with ROIs or without.
//!
//! ROIs are files of their own: reports that name images, and masks that belong to a report. Those
//! that this program or Horos has written are meant here. Reports and segmentations of others
//! belong to the study, whatever is in them. A file that cannot be read any more is judged by what
//! the library has noted of its series.

use std::collections::{HashMap, HashSet};

use viewer_library::{ImageId, Library, SeriesId, SeriesRow, StoredFile, StudyId};
use viewer_roi::horos::SERIES_DESCRIPTION;
use viewer_roi_store::{Origin, Problem, ReadError, Report, Version, is_roi_file, lineages, read};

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
    /// Files with ROIs that cannot be read, so that nobody knows on which images they are.
    lost: usize,
    /// Reports that cannot be read, and that nothing else says enough about.
    unclear: usize,
    /// Only of some series.
    some: bool,
}

impl std::fmt::Debug for Contents {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Contents").finish_non_exhaustive()
    }
}

/// Whether a series is one of ROIs, as this program and Horos name them.
fn is_ours(series: &SeriesRow) -> bool {
    matches!(
        (series.modality.as_str(), series.description.as_str()),
        ("SR", "ROI measurements" | SERIES_DESCRIPTION) | ("SEG", "ROI segmentation")
    )
}

/// An image with an ROI may be missing in what was read.
fn is_incomplete(report: &Report) -> bool {
    report.problems.iter().any(|p| {
        !matches!(
            p,
            // Masks are not asked for here, and the rest names the image all the same.
            Problem::SegmentationMissing { .. }
                | Problem::PrivateDamaged
                | Problem::SeveralFrames { .. }
                | Problem::EmptySegmentation
                | Problem::OnWholeSeries { .. }
        )
    })
}

/// Series Instance UIDs of a series, and whether its ROIs are ours.
type Series = HashMap<SeriesId, (Vec<String>, bool)>;

impl Contents {
    /// Reads all reports of the studies, so call it where that may take a while.
    pub fn of(library: &Library, studies: &[StudyId]) -> Result<Self> {
        Self::read(library, studies, None)
    }

    /// Of single series, each with the study that it is in. The ROIs on their images are in
    /// series of their own; of these the newest version goes along.
    pub fn of_series(library: &Library, series: &[(StudyId, SeriesId)]) -> Result<Self> {
        let mut studies: Vec<StudyId> = series.iter().map(|s| s.0).collect();
        studies.sort();
        studies.dedup();
        let chosen = series.iter().map(|s| s.1).collect();
        Self::read(library, &studies, Some(&chosen))
    }

    fn read(
        library: &Library,
        studies: &[StudyId],
        chosen: Option<&HashSet<SeriesId>>,
    ) -> Result<Self> {
        let _held = library.hold_files();
        let (mut out, mut seen) = (Self::default(), HashSet::new());
        out.some = chosen.is_some();
        for study in studies {
            let mut keys = Vec::new();
            for frame in library.key_images(*study)? {
                if seen.insert(frame.image) {
                    keys.push(frame.image);
                }
            }
            let series: Series = library
                .series(*study)?
                .into_iter()
                .map(|s| (s.id, (s.series_instance_uids.clone(), is_ours(&s))))
                .collect();
            let studies = library.files_by_study(*study)?;
            if let Some(chosen) = chosen {
                let files = studies.iter().flat_map(|s| &s.1);
                let own = files.filter(|f| chosen.contains(&f.series));
                let own: HashSet<ImageId> = own.map(|f| f.image).collect();
                keys.retain(|k| own.contains(k));
            }
            for (_, files) in &studies {
                out.add(files, &keys, &series, chosen);
            }
            out.keys.extend(keys);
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

    /// Files that cannot be read, so that it is not certain whether the ROIs in them go along as
    /// `what` says. Those that may be anything are sent with all images, and not with key images.
    pub fn unread(&self, what: Content) -> usize {
        match (what.key_images, what.rois) {
            (false, false) => self.unclear,
            (true, true) => self.lost + self.unclear,
            (false, true) if self.some => self.lost + self.unclear,
            _ => 0,
        }
    }

    /// The files of one study.
    fn add(
        &mut self,
        files: &[StoredFile],
        keys: &[ImageId],
        all_series: &Series,
        chosen: Option<&HashSet<SeriesId>>,
    ) {
        let ours = |f: &StoredFile| all_series.get(&f.series).is_some_and(|s| s.1);
        let is_chosen = |f: &&StoredFile| chosen.is_none_or(|c| c.contains(&f.series));
        self.all
            .extend(files.iter().filter(is_chosen).map(|f| f.image));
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
        // Without a choice all versions of all ROIs are sent anyway.
        let images = files.iter().filter(|f| chosen.is_some() && is_chosen(f));
        let images: HashSet<String> = images.filter_map(uid).collect();
        let (masks, texts): (Vec<_>, Vec<_>) = files
            .iter()
            .filter(|f| is_roi_file(&class(f)))
            .partition(|f| class(f) == SEGMENTATION);
        let (mut versions, mut found, mut series): (Vec<Version>, Vec<_>, HashSet<String>) =
            Default::default();
        // By their UIDs. A later version may make up for them.
        let mut lost = Vec::new();
        for file in texts {
            let mut asked = Vec::new();
            let report = std::fs::read(&file.path).ok().map(|bytes| {
                read(bytes, &mut |mask| {
                    asked.push(mask.to_owned());
                    None
                })
            });
            let report = match report {
                Some(Ok(report)) => report,
                // Damaged ones, which only Horos writes so.
                Some(Err(ReadError::NoImage | ReadError::NoArchive | ReadError::Archive(_))) => {
                    self.rois.insert(file.image);
                    lost.push(uid(file));
                    continue;
                }
                None | Some(Err(_)) if ours(file) => {
                    self.rois.insert(file.image);
                    lost.push(uid(file));
                    continue;
                }
                None | Some(Err(_)) => {
                    self.unclear += 1;
                    continue;
                }
            };
            if report.origin != Origin::Horos && !report.version.written_here && !ours(file) {
                continue;
            }
            let mut set = vec![file.image];
            set.extend(asked.iter().filter_map(|mask| named.get(mask)));
            self.rois.extend(&set);
            series.extend(report.version.segmentation_series_uid.clone());
            let on = |some: &HashSet<String>| {
                let mut named = report.images.iter().map(|i| &i.image.sop_instance_uid);
                named.any(|uid| some.contains(uid.trim_end_matches([' ', '\0'])))
            };
            let (on_key, on_chosen) = (on(&keys), on(&images));
            let lost = !on_key && !on_chosen && is_incomplete(&report);
            found.push((set, [on_key, on_chosen], lost));
            versions.push(report.version);
        }
        // Also those whose report is gone or cannot be read.
        for file in masks {
            let of = all_series.get(&file.series);
            if ours(file) || of.is_some_and(|s| s.0.iter().any(|uid| series.contains(uid))) {
                self.rois.insert(file.image);
            }
        }
        let is_replaced = |uid: &Option<String>| {
            let uid = uid.as_deref();
            let mut before = versions.iter().flat_map(|v| &v.predecessors);
            before.any(|p| Some(p.as_str()) == uid)
        };
        self.lost += lost.iter().filter(|uid| !is_replaced(uid)).count();
        for set in lineages(&versions) {
            // Of a conflict all versions, as nobody has decided.
            for head in set.heads {
                let (files, [on_key, on_chosen], incomplete) = &found[head];
                if *on_key {
                    self.key_rois.extend(files);
                }
                if *on_chosen {
                    self.all.extend(files);
                }
                self.lost += usize::from(*incomplete);
            }
        }
    }
}
