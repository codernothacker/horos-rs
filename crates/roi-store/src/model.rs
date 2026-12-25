use dicom_core::Tag;
use dicom_dictionary_std::tags;
use viewer_dicom_core::{DicomFile, UsRegion};
use viewer_roi::{Roi, Spacing, Stats};
use viewer_types::PlaneGeometry;

use crate::Code;
use crate::codes;
use crate::data::{Obj, text};

/// One frame of an image.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ImageRef {
    pub sop_class_uid: String,
    pub sop_instance_uid: String,
    /// Zero-based.
    pub frame: u32,
}

/// Patient and study attributes that the new files share with the images. Its values
/// identify the patient, so its `Debug` output does not show them.
#[derive(Clone, PartialEq)]
pub struct Header {
    pub(crate) study_instance_uid: String,
    pub(crate) values: Vec<(Tag, String)>,
}

impl std::fmt::Debug for Header {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Header(..)")
    }
}

/// Attributes to copy. The first ones are written even when they are empty (type 2).
pub(crate) const REQUIRED: [Tag; 9] = [
    tags::PATIENT_NAME,
    tags::PATIENT_ID,
    tags::PATIENT_BIRTH_DATE,
    tags::PATIENT_SEX,
    tags::STUDY_DATE,
    tags::STUDY_TIME,
    tags::REFERRING_PHYSICIAN_NAME,
    tags::STUDY_ID,
    tags::ACCESSION_NUMBER,
];
const OPTIONAL: [Tag; 6] = [
    tags::ISSUER_OF_PATIENT_ID,
    tags::PATIENT_AGE,
    tags::PATIENT_SIZE,
    tags::PATIENT_WEIGHT,
    tags::STUDY_DESCRIPTION,
    tags::TIMEZONE_OFFSET_FROM_UTC,
];

impl Header {
    /// Of any image of the study. `None` if it has no Study Instance UID.
    pub fn of_file(file: &DicomFile) -> Option<Self> {
        let obj = file.data_set();
        let values = REQUIRED.iter().chain(&OPTIONAL);
        Some(Header {
            study_instance_uid: file.metadata().study_instance_uid.clone()?,
            values: values
                .filter_map(|&tag| Some((tag, text(obj, tag)?)))
                .collect(),
        })
    }

    pub fn study_instance_uid(&self) -> &str {
        &self.study_instance_uid
    }

    pub(crate) fn get(&self, tag: Tag) -> &str {
        let found = self.values.iter().find(|(t, _)| *t == tag);
        found.map_or("", |(_, v)| v)
    }
}

/// What the pixel values mean, for the statistics.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ValueUnit {
    Unknown,
    Hounsfield,
    SuvBodyWeight,
    BecquerelPerMl,
    /// Quantity and unit, from any coding scheme.
    Other {
        quantity: Code,
        unit: Code,
    },
}

impl ValueUnit {
    pub(crate) fn unit(&self) -> Code {
        match self {
            ValueUnit::Unknown => codes::NO_UNITS,
            ValueUnit::Hounsfield => codes::HOUNSFIELD,
            ValueUnit::SuvBodyWeight => codes::G_PER_ML,
            ValueUnit::BecquerelPerMl => codes::BQ_PER_ML,
            ValueUnit::Other { unit, .. } => unit.clone(),
        }
    }
}

/// The image that ROIs were drawn on, and what is needed to describe and measure them.
#[derive(Clone, Debug)]
pub struct SourceImage {
    pub image: ImageRef,
    pub study_instance_uid: String,
    pub series_instance_uid: String,
    /// The file has Number of Frames. References then name the frame.
    pub multi_frame: bool,
    pub columns: u32,
    pub rows: u32,
    pub spacing: Spacing,
    /// Each ROI on an ultrasound image is measured with the scale of its region. If it
    /// has none, it is measured in pixels.
    pub us_regions: Vec<UsRegion>,
    pub value_unit: ValueUnit,
    /// The pixel values are not those of the file: somebody has changed them. The caller sets
    /// this, and the statistics say so.
    pub values_changed: bool,
    /// With both, a segmentation has a position in the patient.
    pub geometry: Option<PlaneGeometry>,
    pub frame_of_reference_uid: Option<String>,
    pub slice_thickness: Option<f64>,
    /// Compression ratio and method, when the image was compressed with loss.
    pub lossy: Option<[String; 2]>,
}

impl SourceImage {
    /// Reads all fields from the header. If the caller shows other values than those of
    /// the file, such as SUV, it must change `value_unit`.
    pub fn of_file(file: &DicomFile, frame: u32) -> viewer_dicom_core::Result<Self> {
        let info = file.frame_info(frame)?;
        let image = file.image()?;
        let (meta, obj) = (file.metadata(), file.data_set());
        let geometry = info.geometry.ok();
        let spacing = geometry
            .as_ref()
            .and_then(Spacing::of_plane)
            .or_else(|| info.spacing.as_ref().and_then(Spacing::of_header))
            .unwrap_or(Spacing::PIXELS);
        let value_unit = match (meta.modality.as_deref(), info.rescale.kind.as_deref()) {
            (_, Some("HU")) | (Some("CT"), None) => ValueUnit::Hounsfield,
            (Some("PT"), _) if meta.units.as_deref() == Some("BQML") => ValueUnit::BecquerelPerMl,
            _ => ValueUnit::Unknown,
        };
        Ok(SourceImage {
            image: ImageRef {
                sop_class_uid: meta.sop_class_uid.clone().unwrap_or_default(),
                sop_instance_uid: meta.sop_instance_uid.clone().unwrap_or_default(),
                frame,
            },
            study_instance_uid: meta.study_instance_uid.clone().unwrap_or_default(),
            series_instance_uid: meta.series_instance_uid.clone().unwrap_or_default(),
            multi_frame: obj.get(tags::NUMBER_OF_FRAMES).is_some(),
            columns: image.columns,
            rows: image.rows,
            spacing,
            us_regions: file.us_regions(),
            value_unit,
            values_changed: false,
            geometry,
            frame_of_reference_uid: meta.frame_of_reference_uid.clone(),
            slice_thickness: info.slice_thickness,
            lossy: lossy(obj),
        })
    }

    /// Measures with a pixel size that somebody has given, whatever the file says.
    pub fn calibrate(&mut self, spacing: Spacing) {
        self.spacing = spacing;
        self.us_regions.clear();
    }

    /// Scale to measure this ROI with.
    pub(crate) fn spacing_of(&self, roi: &Roi) -> Spacing {
        if self.us_regions.is_empty() {
            return self.spacing;
        }
        roi.us_spacing(&self.us_regions).unwrap_or(Spacing::PIXELS)
    }
}

fn lossy(obj: &Obj) -> Option<[String; 2]> {
    (text(obj, tags::LOSSY_IMAGE_COMPRESSION)? == "01").then(|| {
        [
            tags::LOSSY_IMAGE_COMPRESSION_RATIO,
            tags::LOSSY_IMAGE_COMPRESSION_METHOD,
        ]
        .map(|tag| text(obj, tag).unwrap_or_default())
    })
}

#[derive(Clone, Debug)]
pub struct RoiEntry {
    pub roi: Roi,
    /// Tracking UID. It stays the same in all versions: pass on what [`crate::read`]
    /// gave. `None` for a new ROI.
    pub uid: Option<String>,
    /// Statistics of the pixels, if they should be in the file.
    pub stats: Option<Stats>,
}

impl From<Roi> for RoiEntry {
    fn from(roi: Roi) -> Self {
        RoiEntry {
            roi,
            uid: None,
            stats: None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct ImageRois {
    pub image: SourceImage,
    pub rois: Vec<RoiEntry>,
}

/// All ROIs that are kept together as one version, usually those of a series or study.
#[derive(Clone, Debug)]
pub struct RoiSet {
    pub header: Header,
    pub images: Vec<ImageRois>,
}

/// The program that writes. Named as the observer of the measurements.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Software {
    pub name: String,
    pub manufacturer: String,
    pub version: String,
}

/// Local date and time.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Timestamp {
    year: u16,
    rest: [u8; 5],
}

impl Timestamp {
    /// `None` if a value is out of range.
    pub fn new(year: u16, month: u8, day: u8, hour: u8, minute: u8, second: u8) -> Option<Self> {
        let ok = (1..=9999).contains(&year)
            && (1..=12).contains(&month)
            && (1..=31).contains(&day)
            && hour < 24
            && minute < 60
            && second < 60;
        ok.then_some(Timestamp {
            year,
            rest: [month, day, hour, minute, second],
        })
    }

    pub(crate) fn date(&self) -> String {
        format!("{:04}{:02}{:02}", self.year, self.rest[0], self.rest[1])
    }

    pub(crate) fn time(&self) -> String {
        format!("{:02}{:02}{:02}", self.rest[2], self.rest[3], self.rest[4])
    }
}
