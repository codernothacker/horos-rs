//! ROIs for de-identified copies of a study.
//!
//! A report cannot be cleaned: its content is text and references. So the ROIs are read and
//! written again for the copied images, as they are after `viewer-deid`: with their UIDs,
//! patient and dates. The new files have no observer, institution or equipment, and what the
//! user typed only when that is wanted, after a search for what identifies the patient.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use dicom_core::dictionary::{DataDictionary, DataDictionaryEntry};
use dicom_core::{Tag, VR};
use dicom_dictionary_std::StandardDataDictionary;
use viewer_deid::{Error, Identity, Session};
use viewer_dicom_core::DicomFile;
use viewer_roi::{Channel, Shape};

use crate::data::{SEGMENTATION, new_uid};
use crate::private::{Block, GROUP};
use crate::save::{Context, NewFile, write};
use crate::{
    Header, ImageRois, LoadedImage, Origin, Problem, Report, RoiEntry, RoiSet, SaveError,
    SourceImage, Timestamp, Version, codes, is_roi_file, lineages, read,
};

/// A file of the study that is copied.
#[derive(Clone)]
pub struct StoredObject {
    pub path: PathBuf,
    pub sop_class_uid: String,
    pub sop_instance_uid: String,
}

/// The ROIs that this program has written for a study, to go along with copies of its
/// images. Reports and segmentations of other programs are not among them.
#[derive(Default)]
pub struct RoiCopies {
    files: HashMap<String, StoredObject>,
    /// The newest reports of each set. More than one is a conflict.
    sets: Vec<Vec<String>>,
    /// Reports and segmentations that [`Self::make`] makes anew.
    replaced: HashSet<String>,
}

/// A new file that takes the place of an old one.
#[derive(Clone)]
pub struct RoiCopy {
    /// The report with these ROIs.
    pub source: PathBuf,
    pub sop_class_uid: String,
    pub sop_instance_uid: String,
    pub bytes: Vec<u8>,
}

/// What became of the ROIs. Tell the user.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Summary {
    /// In the copies.
    pub rois: usize,
    /// Names, comments and text ROIs that are in the copies.
    pub texts: usize,
    /// Names and comments that are not in the copies.
    pub texts_left_out: usize,
    /// Text ROIs that are not in the copies.
    pub text_rois_left_out: usize,
    /// ROIs on images that were not copied.
    pub without_image: usize,
    /// ROIs that could not be read.
    pub unreadable: usize,
    /// Reports that could not be made anew, and why. The texts quote nothing.
    pub failed: Vec<(PathBuf, String)>,
}

impl Summary {
    pub fn add(&mut self, other: Summary) {
        self.rois += other.rois;
        self.texts += other.texts;
        self.texts_left_out += other.texts_left_out;
        self.text_rois_left_out += other.text_rois_left_out;
        self.without_image += other.without_image;
        self.unreadable += other.unreadable;
        self.failed.extend(other.failed);
    }
}

impl RoiCopies {
    /// Looks through all files of a study, also when only a part of them is copied.
    pub fn find(files: impl IntoIterator<Item = StoredObject>) -> Self {
        let files = files.into_iter().filter(|f| is_roi_file(&f.sop_class_uid));
        let files: HashMap<_, _> = files.map(|f| (f.sop_instance_uid.clone(), f)).collect();
        let mut uids: Vec<&String> = files.keys().collect();
        uids.sort();
        let mut out = Self::default();
        let (mut versions, mut uid_of, mut mask_series) = (Vec::new(), Vec::new(), HashSet::new());
        for uid in &uids {
            let file = &files[*uid];
            if file.sop_class_uid == SEGMENTATION {
                continue;
            }
            // What cannot be read is left to `viewer-deid`.
            let Ok(bytes) = std::fs::read(&file.path) else {
                continue;
            };
            let mut masks = Vec::new();
            let report = read(bytes, &mut |mask| {
                masks.push(mask.to_owned());
                None
            });
            let Ok(report) = report else {
                continue;
            };
            if is_ours(&report) {
                out.replaced.extend(masks);
                mask_series.extend(report.version.segmentation_series_uid.clone());
                out.replaced.insert((*uid).clone());
            }
            versions.push(report.version);
            uid_of.push(*uid);
        }
        // Masks whose report is gone.
        let masks = files.values().filter(|f| f.sop_class_uid == SEGMENTATION);
        for file in masks.filter(|_| !mask_series.is_empty()) {
            let series = DicomFile::open(&file.path)
                .ok()
                .and_then(|f| f.metadata().series_instance_uid.clone());
            if series.is_some_and(|s| mask_series.contains(&s)) {
                out.replaced.insert(file.sop_instance_uid.clone());
            }
        }
        for set in lineages(&versions) {
            let heads = set.heads.iter().filter(|i| versions[**i].written_here);
            let heads: Vec<String> = heads.map(|i| uid_of[*i].clone()).collect();
            if !heads.is_empty() {
                out.sets.push(heads);
            }
        }
        out.files = files;
        out
    }

    pub fn is_empty(&self) -> bool {
        self.sets.is_empty()
    }

    /// Whether this file must not be copied by itself, because [`Self::make`] makes a new
    /// one of it, or because it is an older version.
    pub fn replaces(&self, sop_instance_uid: &str) -> bool {
        self.replaced.contains(sop_instance_uid)
    }

    /// About what the new files take on a disk.
    pub fn size(&self) -> u64 {
        let replaced = self.replaced.iter().filter_map(|uid| self.files.get(uid));
        let size = |f: &StoredObject| f.path.metadata().map_or(0, |m| m.len());
        replaced.map(size).sum()
    }

    /// Makes the new files, after the images were copied in the same session. `sources` has
    /// the paths of the images of the study by SOP Instance UID, and only of those that
    /// have a copy. With `texts`, names, comments and text ROIs go along when nothing in
    /// them identifies the patient.
    ///
    /// Store the files in this order: segmentations come before the report that names them.
    pub fn make(
        &self,
        session: &mut Session,
        sources: &HashMap<String, PathBuf>,
        texts: bool,
    ) -> (Vec<RoiCopy>, Summary) {
        let (mut out, mut summary) = (Vec::new(), Summary::default());
        for heads in &self.sets {
            // Reports that follow the same one, which is not there, stay a conflict.
            let common = (heads.len() > 1).then(new_uid).flatten();
            for (n, head) in heads.iter().enumerate() {
                let Some(file) = self.files.get(head) else {
                    continue;
                };
                let mut found = Summary::default();
                let maker = Maker {
                    copies: self,
                    session,
                    sources,
                    texts,
                    summary: &mut found,
                };
                match maker.report(file, n as u32 + 1, common.as_deref()) {
                    Ok(files) => {
                        let new = files.into_iter().map(|(class, uid, bytes)| RoiCopy {
                            source: file.path.clone(),
                            sop_class_uid: class,
                            sop_instance_uid: uid,
                            bytes,
                        });
                        out.extend(new);
                        summary.add(found);
                    }
                    Err(why) => summary.failed.push((file.path.clone(), why)),
                }
            }
        }
        (out, summary)
    }
}

fn is_ours(report: &Report) -> bool {
    report.origin == Origin::Report && report.version.written_here
}

/// Class, instance and content.
type Made = (String, String, Vec<u8>);

struct Maker<'a> {
    copies: &'a RoiCopies,
    session: &'a mut Session,
    sources: &'a HashMap<String, PathBuf>,
    texts: bool,
    summary: &'a mut Summary,
}

impl Maker<'_> {
    /// Nothing when no ROI is left.
    fn report(
        mut self,
        file: &StoredObject,
        number: u32,
        common: Option<&str>,
    ) -> Result<Vec<Made>, String> {
        let bytes = std::fs::read(&file.path).map_err(|e| e.kind().to_string())?;
        let mut fetch = |uid: &str| std::fs::read(&self.copies.files.get(uid)?.path).ok();
        let report = read(bytes.clone(), &mut fetch).map_err(|e| e.to_string())?;
        let lost = |p: &&Problem| {
            !matches!(
                p,
                Problem::PrivateDamaged
                    | Problem::SegmentationMissing { .. }
                    | Problem::SeveralFrames { .. }
                    | Problem::OnWholeSeries { .. }
            )
        };
        self.summary.unreadable += report.problems.iter().filter(lost).count();

        let mut found: Option<(Identity, Header)> = None;
        let mut images = Vec::new();
        // Each file once, whatever the order of its frames.
        let mut order: Vec<&str> = Vec::new();
        let mut frames: HashMap<&str, Vec<&LoadedImage>> = HashMap::new();
        for image in &report.images {
            let uid = image.image.sop_instance_uid.as_str();
            frames.entry(uid).or_default().push(image);
            if frames[uid].len() == 1 {
                order.push(uid);
            }
        }
        for uid in order {
            let frames = &frames[uid];
            if self.image(uid, frames, &mut found, &mut images).is_none() {
                let rois = frames.iter().map(|f| f.rois.len());
                self.summary.without_image += rois.sum::<usize>();
            }
        }
        let Some((mut identity, header)) = found else {
            return Ok(Vec::new());
        };
        // It has the name in UTF-8, and perhaps another one than the images have now.
        identity.add(&bytes).map_err(why)?;
        for image in &mut images {
            let rois = std::mem::take(&mut image.rois).into_iter();
            image.rois = rois.filter_map(|r| self.clean(r, &identity)).collect();
        }
        images.retain(|i| !i.rois.is_empty());
        let rois: usize = images.iter().map(|i| i.rois.len()).sum();
        if rois == 0 {
            return Ok(Vec::new());
        }

        let set = RoiSet { header, images };
        let old = &report.version;
        let created = |range| old.created.get(range).unwrap_or_default();
        let (date, time) = (created(0..8), created(8..14));
        let now = self.session.date_and_time(&identity, date, time);
        let mut series = |uid: Option<&str>| {
            let uid = uid.filter(|uid| !uid.is_empty());
            uid.map(|uid| self.session.uid(uid)).transpose()
        };
        let context = Context {
            set: &set,
            software: None,
            now: timestamp(&now).ok_or("the date is damaged")?,
            number,
            report_series: series(Some(&old.series_instance_uid)).map_err(why)?,
            mask_series: series(old.segmentation_series_uid.as_deref()).map_err(why)?,
        };
        let before: Vec<Version> = common
            .map(|uid| Version {
                sop_class_uid: file.sop_class_uid.clone(),
                sop_instance_uid: uid.to_owned(),
                series_instance_uid: context.report_series.clone().unwrap_or_default(),
                study_instance_uid: set.header.study_instance_uid().to_owned(),
                instance_number: None,
                created: String::new(),
                predecessors: Vec::new(),
                segmentation_series_uid: None,
                written_here: true,
            })
            .into_iter()
            .collect();
        let saved = write(context, &before).map_err(|e: SaveError| e.to_string())?;
        let own = |tag: Tag, value: &[u8]| is_own(tag, value, &identity);
        let files = saved.segmentations.into_iter().chain([saved.report]);
        let seal = |file: NewFile| {
            let (bytes, _) = self.session.seal(&file.bytes, &identity, &own)?;
            Ok((file.sop_class_uid, file.sop_instance_uid, bytes))
        };
        let files = files.map(seal).collect::<Result<Vec<_>, Error>>();
        let files = files.map_err(why)?;
        self.summary.rois += rois;
        Ok(files)
    }

    /// The ROIs of one file, on its copy. `None` when there is no copy.
    fn image(
        &mut self,
        uid: &str,
        frames: &[&LoadedImage],
        found: &mut Option<(Identity, Header)>,
        images: &mut Vec<ImageRois>,
    ) -> Option<()> {
        let source = std::fs::read(self.sources.get(uid)?).ok()?;
        let (copy, _) = self.session.deidentify_bytes(&source).ok()?;
        let copy = DicomFile::from_bytes(copy).ok()?;
        let mut new = Vec::new();
        for frame in frames {
            let number = frame.image.frame;
            let image = SourceImage::of_file(&copy, number).ok()?;
            let pixels = copy.decode_frame(number).ok();
            let rois = frame.rois.iter().map(|r| RoiEntry {
                // From the copy, so in the unit of its pixels.
                stats: (pixels.as_ref()).and_then(|p| r.roi.statistics(p, Channel::Value).ok()),
                roi: r.roi.clone(),
                uid: r.uid.clone(),
            });
            let rois = rois.collect();
            new.push(ImageRois { image, rois });
        }
        match found {
            Some((identity, header)) => {
                if new[0].image.study_instance_uid != header.study_instance_uid() {
                    return None;
                }
                identity.add(&source).ok()?;
            }
            None => {
                let header = Header::of_file(&copy)?;
                *found = Some((self.session.identity(&source).ok()?, header));
            }
        }
        images.extend(new);
        Some(())
    }

    /// The ROI as it may be given away.
    fn clean(&mut self, mut entry: RoiEntry, identity: &Identity) -> Option<RoiEntry> {
        let stays = |text: &str| self.texts && !identity.is_in(text);
        if let Shape::Text { text, .. } = &entry.roi.shape {
            if !stays(text) {
                self.summary.text_rois_left_out += 1;
                return None;
            }
            self.summary.texts += 1;
        }
        for text in [&mut entry.roi.name, &mut entry.roi.comments] {
            if text.trim().is_empty() {
                continue;
            }
            if stays(text) {
                self.summary.texts += 1;
            } else {
                text.clear();
                self.summary.texts_left_out += 1;
            }
        }
        if let Some(uid) = &mut entry.uid {
            *uid = self.session.uid(uid).ok()?;
        }
        Some(entry)
    }
}

fn why(e: Error) -> String {
    e.to_string()
}

fn timestamp([date, time]: &[String; 2]) -> Option<Timestamp> {
    let two = |text: &str, at| text.get(at..at + 2)?.parse().ok();
    Timestamp::new(
        date.get(..4)?.parse().ok()?,
        two(date, 4)?,
        two(date, 6)?,
        two(time, 0)?,
        two(time, 2)?,
        two(time, 4)?,
    )
}

/// Words that this program always writes, and the private element when nothing in it
/// identifies the patient. A name can be in them by chance, such as "Max" in "Maximum".
fn is_own(tag: Tag, value: &[u8], identity: &Identity) -> bool {
    if tag == Tag(GROUP, 0x1001) {
        let texts = Block::texts(value);
        return texts.is_some_and(|t| t.iter().all(|t| is_label(t) || !identity.is_in(t)));
    }
    let entry = StandardDataDictionary.by_tag(tag);
    let Ok(text) = std::str::from_utf8(value) else {
        return false;
    };
    // Terms of the standard. Those of the images were searched there.
    entry.is_some_and(|e| e.vr().relaxed() == VR::CS)
        || tag.0 == GROUP
        || codes::is_known(text)
        || is_label(text)
        || matches!(
            text,
            "ROI measurements" | "ROI segmentation" | "ROI" | "Brush ROIs" | "Segment Number"
        )
}

/// Of an ROI without a name.
fn is_label(text: &str) -> bool {
    let number = text.strip_prefix("ROI ");
    number.is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}
