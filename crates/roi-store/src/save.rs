use std::collections::{HashMap, HashSet};

use dicom_core::VR;
use dicom_dictionary_std::tags;
use dicom_object::FileMetaTableBuilder;
use dicom_transfer_syntax_registry::entries;
use viewer_roi::Shape;

use crate::data::{self, COMPREHENSIVE_SR, Obj, new_uid, put, put_empty};
use crate::geometry::{self, Graphic};
use crate::model::REQUIRED;
use crate::private::{self, Block, Entry, MAX_MASK_PIXELS};
use crate::{ImageRois, RoiSet, Software, Timestamp, Version, measurements, seg, sr};

const IMPLEMENTATION_CLASS_UID: &str = "2.25.213965017412648193571236095541870116287";
/// Largest value in an element that has a 16-bit length in Explicit VR.
const MAX_SHORT_VALUE: usize = 0xFFFE;

/// Why a set was not saved. Positions are indices into [`RoiSet::images`] and the ROIs
/// of that image.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum SaveError {
    #[error("ROI {roi} of image {image} has a coordinate or property that is not a number")]
    NotFinite { image: usize, roi: usize },
    #[error("ROI {roi} of image {image} has no points")]
    NoPoints { image: usize, roi: usize },
    #[error("the brush ROIs are too large to save")]
    TooLarge,
    #[error("ROI {roi} of image {image} has an invalid or repeated tracking UID")]
    TrackingUid { image: usize, roi: usize },
    #[error("image {image} lacks its {what}")]
    ImageIncomplete { image: usize, what: &'static str },
    #[error("image {image} is not of the same study")]
    OtherStudy { image: usize },
    #[error("an earlier version is not of the same study")]
    OtherStudyBefore,
    #[error("the system gave no random numbers")]
    NoRandomNumbers,
    #[error("the DICOM file could not be written: {0}")]
    Write(String),
}

/// A complete DICOM file.
#[derive(Clone)]
pub struct NewFile {
    pub sop_class_uid: String,
    pub sop_instance_uid: String,
    pub series_instance_uid: String,
    pub bytes: Vec<u8>,
}

impl std::fmt::Debug for NewFile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NewFile")
            .field("sop_instance_uid", &self.sop_instance_uid)
            .field("bytes", &self.bytes.len())
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Debug)]
pub struct Saved {
    /// The measurement report, which stands for the version.
    pub report: NewFile,
    /// Files with the brush ROIs. Store them before the report that points to them.
    pub segmentations: Vec<NewFile>,
    /// `(image, roi)` of ROIs that lie partly outside their image. Other programs see
    /// the part inside, with the measured values of the whole. This one loses nothing.
    pub clipped: Vec<(usize, usize)>,
}

/// An ROI with everything that goes into its measurement group.
pub(crate) struct Item<'a> {
    pub image: &'a ImageRois,
    pub index: usize,
    pub uid: String,
    pub label: String,
    pub graphics: Vec<Graphic>,
}

/// Makes the files for a set of ROIs. `before` are the versions it follows: none for a
/// new set, usually the one it was read from, and all heads of a [`crate::Lineage`] to
/// settle a conflict. A new version stays in the series of the one before.
///
/// Save the whole set each time. An empty one is right when all ROIs were deleted. Do
/// not save what [`crate::read`] gave with a [`crate::Problem`] without asking the user,
/// since the ROIs that could not be read would be missing in the new version.
pub fn save(
    set: &RoiSet,
    before: &[Version],
    software: &Software,
    now: Timestamp,
) -> Result<Saved, SaveError> {
    let number = before.iter().filter_map(|v| v.instance_number).max();
    // Numbers of segmentations are made from this one, and must fit an integer string.
    let number = number.unwrap_or(0).saturating_add(1).min(2_000_000);
    let ours = before.iter().filter(|v| v.written_here);
    let masks = |v: &Version| v.segmentation_series_uid.clone();
    let context = Context {
        set,
        software: Some(software),
        now,
        number,
        report_series: ours.clone().map(|v| v.series_instance_uid.clone()).next(),
        mask_series: ours.clone().find_map(masks),
    };
    write(context, before)
}

pub(crate) fn write(context: Context, before: &[Version]) -> Result<Saved, SaveError> {
    let set = context.set;
    let study = set.header.study_instance_uid();
    if before.iter().any(|v| v.study_instance_uid != study) {
        return Err(SaveError::OtherStudyBefore);
    }
    for (image, i) in set.images.iter().enumerate() {
        check_image(image, i, study)?;
    }

    let (mut items, mut clipped) = (Vec::new(), Vec::new());
    let mut uids = HashSet::new();
    let mut mask_pixels = 0usize;
    for (image, i) in set.images.iter().enumerate() {
        for (roi, entry) in i.rois.iter().enumerate() {
            let shape = &entry.roi.shape;
            check_numbers(&entry.roi).ok_or(SaveError::NotFinite { image, roi })?;
            if let Shape::ClosedPolygon(p) | Shape::OpenPolygon(p) | Shape::Pencil(p) = shape
                && p.is_empty()
            {
                return Err(SaveError::NoPoints { image, roi });
            }
            let uid = match &entry.uid {
                Some(uid) => uid.clone(),
                None => new_uid().ok_or(SaveError::NoRandomNumbers)?,
            };
            if !data::is_uid(&uid) || !uids.insert(uid.clone()) {
                return Err(SaveError::TrackingUid { image, roi });
            }
            let (graphics, outside) = match shape {
                Shape::Brush(mask) => {
                    mask_pixels = mask_pixels.saturating_add(mask.data().len());
                    (Vec::new(), seg::is_outside(mask, &i.image))
                }
                Shape::Layer(layer) => {
                    mask_pixels = mask_pixels.saturating_add(layer.picture.rgba().len());
                    geometry::graphics(&entry.roi, i.image.columns, i.image.rows)
                }
                _ => geometry::graphics(&entry.roi, i.image.columns, i.image.rows),
            };
            if outside {
                clipped.push((image, roi));
            }
            let label = Some(data::clean(&entry.roi.name)).filter(|n| !n.is_empty());
            items.push(Item {
                image: i,
                index: roi,
                uid,
                label: label.unwrap_or_else(|| format!("ROI {}", items.len() + 1)),
                graphics,
            });
        }
    }
    if mask_pixels > MAX_MASK_PIXELS || items.len() > data::MAX_ROIS {
        return Err(SaveError::TooLarge);
    }

    let series = |old: &Option<String>| {
        let old = old.clone().or_else(new_uid);
        old.ok_or(SaveError::NoRandomNumbers)
    };
    let seg_series = series(&context.mask_series)?;
    let sr_series = series(&context.report_series)?;

    let segments = seg::write(&context, &items, &seg_series)?;
    let block = Block {
        rois: items
            .iter()
            .map(|item| {
                let entry = &item.image.rois[item.index];
                let hash = match segments.places.get(item.uid.as_str()) {
                    Some(place) => place.digest.clone(),
                    None => geometry::digest_of_group(&item.graphics),
                };
                Entry::new(item.uid.clone(), item.label.clone(), hash, &entry.roi)
            })
            .collect(),
    };
    let mut report = sr::write(&context, &items, &segments, before);
    private::write(&mut report, &block).map_err(|e| SaveError::Write(e.to_string()))?;
    // Curves with more than 8191 points do not fit Explicit VR.
    let long = items.iter().flat_map(|i| &i.graphics);
    let long = long.map(|g| g.points.len() * 8).max().unwrap_or(0) > MAX_SHORT_VALUE;
    Ok(Saved {
        report: context.file(report, COMPREHENSIVE_SR, "SR", &sr_series, long)?,
        segmentations: segments.files,
        clipped,
    })
}

/// Whether all numbers are finite.
fn check_numbers(roi: &viewer_roi::Roi) -> Option<()> {
    let sizes = match roi.shape {
        Shape::Oval { rx, ry, .. } => [rx, ry],
        // One that is not above 0 could not be read again.
        Shape::Perpendicular { aspect, .. } => [aspect, aspect.ln()],
        _ => [0.0; 2],
    };
    let [r, g, b] = roi.color;
    let style = [r, g, b, roi.opacity, roi.thickness].map(f64::from);
    // The ends are all points of every other shape.
    let points = roi.shape.ends();
    let ok =
        style.iter().chain(&sizes).all(|v| v.is_finite()) && points.iter().all(|p| p.is_finite());
    ok.then_some(())
}

fn check_image(image: usize, i: &ImageRois, study: &str) -> Result<(), SaveError> {
    let source = &i.image;
    let named = [
        (&source.image.sop_class_uid, "SOP Class UID"),
        (&source.image.sop_instance_uid, "SOP Instance UID"),
        (&source.series_instance_uid, "Series Instance UID"),
    ];
    if let Some((_, what)) = named.into_iter().find(|(uid, _)| uid.is_empty()) {
        return Err(SaveError::ImageIncomplete { image, what });
    }
    if source.columns == 0 || source.rows == 0 {
        let what = "size";
        return Err(SaveError::ImageIncomplete { image, what });
    }
    if source.study_instance_uid != study {
        return Err(SaveError::OtherStudy { image });
    }
    Ok(())
}

/// What all new files share.
pub(crate) struct Context<'a> {
    pub set: &'a RoiSet,
    /// `None` in a de-identified copy: no observer, no equipment, and only the dates that
    /// must be there.
    pub software: Option<&'a Software>,
    pub now: Timestamp,
    pub number: u32,
    /// Those to continue.
    pub report_series: Option<String>,
    pub mask_series: Option<String>,
}

impl Context<'_> {
    pub fn date_and_time(&self, obj: &mut Obj) {
        put(obj, tags::CONTENT_DATE, VR::DA, self.now.date());
        put(obj, tags::CONTENT_TIME, VR::TM, self.now.time());
    }

    fn equipment(&self, o: &mut Obj, modality: &str) {
        let maker = |text: &String| {
            let text = data::short(text, 64);
            if text.is_empty() {
                "Unknown".to_owned()
            } else {
                text
            }
        };
        let values = match self.software {
            Some(s) => [&s.manufacturer, &s.name, &s.version].map(maker),
            // Only segmentations must have values.
            None if modality == "SEG" => ["REMOVED"; 3].map(String::from),
            None => return put_empty(o, tags::MANUFACTURER, VR::LO),
        };
        let [manufacturer, name, version] = values;
        put(o, tags::MANUFACTURER, VR::LO, manufacturer);
        put(o, tags::MANUFACTURER_MODEL_NAME, VR::LO, name);
        // Software has no serial number, but segmentations must state one.
        put(o, tags::DEVICE_SERIAL_NUMBER, VR::LO, "0");
        put(o, tags::SOFTWARE_VERSIONS, VR::LO, version);
    }

    /// Adds the modules that all files have, and encodes the file.
    pub fn file(
        &self,
        mut obj: Obj,
        class: &'static str,
        modality: &'static str,
        series: &str,
        implicit: bool,
    ) -> Result<NewFile, SaveError> {
        let instance = match data::text(&obj, tags::SOP_INSTANCE_UID) {
            Some(uid) => uid,
            None => new_uid().ok_or(SaveError::NoRandomNumbers)?,
        };
        let o = &mut obj;
        put(o, tags::SPECIFIC_CHARACTER_SET, VR::CS, "ISO_IR 192");
        put(o, tags::SOP_CLASS_UID, VR::UI, class);
        put(o, tags::SOP_INSTANCE_UID, VR::UI, instance.as_str());
        let header = &self.set.header;
        for tag in REQUIRED {
            put_empty(o, tag, vr_of(tag));
        }
        for (tag, value) in &header.values {
            put(o, *tag, vr_of(*tag), value.as_str());
        }
        let study = header.study_instance_uid();
        put(o, tags::STUDY_INSTANCE_UID, VR::UI, study);
        put(o, tags::MODALITY, VR::CS, modality);
        put(o, tags::SERIES_INSTANCE_UID, VR::UI, series);
        if self.software.is_some() {
            put(o, tags::INSTANCE_CREATION_DATE, VR::DA, self.now.date());
            put(o, tags::INSTANCE_CREATION_TIME, VR::TM, self.now.time());
            put(o, tags::SERIES_DATE, VR::DA, self.now.date());
            put(o, tags::SERIES_TIME, VR::TM, self.now.time());
        }
        self.equipment(o, modality);

        let syntax = if implicit {
            entries::IMPLICIT_VR_LITTLE_ENDIAN.erased()
        } else {
            entries::EXPLICIT_VR_LITTLE_ENDIAN.erased()
        };
        let meta = FileMetaTableBuilder::new()
            .media_storage_sop_class_uid(class)
            .media_storage_sop_instance_uid(instance.as_str())
            .implementation_class_uid(IMPLEMENTATION_CLASS_UID)
            .implementation_version_name("VIEWER_ROI_1")
            .transfer_syntax(syntax.uid());
        let failed = |e: &dyn std::error::Error| SaveError::Write(e.to_string());
        let file = obj.with_meta(meta).map_err(|e| failed(&e))?;
        let mut bytes = Vec::new();
        file.write_all(&mut bytes).map_err(|e| failed(&e))?;
        Ok(NewFile {
            sop_class_uid: class.to_owned(),
            sop_instance_uid: instance,
            series_instance_uid: series.to_owned(),
            bytes,
        })
    }
}

fn vr_of(tag: dicom_core::Tag) -> VR {
    match tag {
        tags::PATIENT_NAME | tags::REFERRING_PHYSICIAN_NAME => VR::PN,
        tags::PATIENT_BIRTH_DATE | tags::STUDY_DATE => VR::DA,
        tags::STUDY_TIME => VR::TM,
        tags::PATIENT_SEX => VR::CS,
        tags::STUDY_ID | tags::ACCESSION_NUMBER | tags::TIMEZONE_OFFSET_FROM_UTC => VR::SH,
        tags::PATIENT_AGE => VR::AS,
        tags::PATIENT_SIZE | tags::PATIENT_WEIGHT => VR::DS,
        _ => VR::LO,
    }
}

/// `(series, class, instance)` as the nested items that every reference list needs.
/// Keeps the order and leaves out repetitions.
pub(crate) fn by_series<'a>(
    references: impl IntoIterator<Item = (&'a str, &'a str, &'a str)>,
    instances: dicom_core::Tag,
) -> Vec<Obj> {
    let mut seen = HashSet::new();
    let mut place = HashMap::new();
    let mut series: Vec<(&str, Vec<Obj>)> = Vec::new();
    for (uid, class, instance) in references {
        if !seen.insert(instance) {
            continue;
        }
        let i = *place.entry(uid).or_insert_with(|| {
            series.push((uid, Vec::new()));
            series.len() - 1
        });
        series[i].1.push(reference(class, instance));
    }
    let item = |(uid, list): (&str, Vec<Obj>)| {
        let mut item = Obj::new_empty();
        put(&mut item, tags::SERIES_INSTANCE_UID, VR::UI, uid);
        data::put_items(&mut item, instances, list);
        item
    };
    series.into_iter().map(item).collect()
}

pub(crate) fn reference(class: &str, instance: &str) -> Obj {
    let mut item = Obj::new_empty();
    put(&mut item, tags::REFERENCED_SOP_CLASS_UID, VR::UI, class);
    put(
        &mut item,
        tags::REFERENCED_SOP_INSTANCE_UID,
        VR::UI,
        instance,
    );
    item
}

/// Reference to one frame of the image an ROI was drawn on.
pub(crate) fn image_reference(image: &crate::SourceImage) -> Obj {
    let mut item = reference(&image.image.sop_class_uid, &image.image.sop_instance_uid);
    if image.multi_frame {
        let number = (u64::from(image.image.frame) + 1).to_string();
        put(&mut item, tags::REFERENCED_FRAME_NUMBER, VR::IS, number);
    }
    item
}

/// All measurements of an item, in the order they are written.
pub(crate) fn measured(item: &Item) -> Vec<crate::Measurement> {
    measurements(&item.image.image, &item.image.rois[item.index])
}
