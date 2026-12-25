//! The images of a study as the ROI tools know them. The only place that gives out
//! [`ImageKey`]s.

use crate::films;
use std::collections::HashMap;
use std::sync::Arc;
use viewer_dicom_core::DicomFile;
use viewer_engine::{FrameHeader, FrameSource, PixelUnit};
use viewer_library::ImageId;
use viewer_roi::{LengthUnit, Roi, Spacing};
use viewer_roi_store::{Header, SourceImage, ValueUnit};
use viewer_roi_tools::{ImageInfo, ImageKey};
use viewer_types::FrameRef;

/// Where a frame is.
#[derive(Clone, Debug, PartialEq)]
pub struct Place {
    pub image: ImageId,
    pub source: FrameRef,
}

/// What the file itself says about the size of its pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum InFile {
    /// That in the patient.
    True([f64; 2]),
    /// For parts of the image.
    Ultrasound,
    AtDetector([f64; 2]),
    Unknown,
}

impl InFile {
    fn of(source: &SourceImage) -> Self {
        let spacing = source.spacing;
        match spacing.unit() {
            _ if !source.us_regions.is_empty() => Self::Ultrasound,
            LengthUnit::Pixel => Self::Unknown,
            LengthUnit::Millimetre if spacing.may_be_magnified() => {
                Self::AtDetector(spacing.pixel())
            }
            LengthUnit::Millimetre => Self::True(spacing.pixel()),
        }
    }

    /// Whether a size by hand replaces one that is known to be true.
    pub fn is_true(self) -> bool {
        matches!(self, Self::True(_) | Self::Ultrasound)
    }
}

/// What the header says about a frame, as far as ROIs need it.
#[derive(Debug)]
pub struct Facts {
    pub source: SourceImage,
    pub info: ImageInfo,
    /// Of the values as they are shown.
    pub header: FrameHeader,
    /// Whatever was calibrated by hand.
    pub in_file: InFile,
    /// `None` when the file has no Study Instance UID. Then nothing can be saved.
    pub study: Option<Header>,
}

impl Facts {
    /// Reads the file. The text of an error names nobody.
    pub fn read(key: ImageKey, place: &Place, images: &films::Source) -> Result<Self, String> {
        let file = DicomFile::open(&place.source.path).map_err(|_| "The file cannot be read.")?;
        let failed = |_| "The description of the image cannot be read.".to_owned();
        let mut source = SourceImage::of_file(&file, place.source.frame).map_err(failed)?;
        let header = images.header(&place.source).map_err(|e| e.to_string())?;
        source.value_unit = match &header.unit {
            PixelUnit::Hounsfield => ValueUnit::Hounsfield,
            PixelUnit::SuvBodyWeight => ValueUnit::SuvBodyWeight,
            // Reading the file has found out what this is, such as Bq/ml.
            PixelUnit::Other(_) if source.value_unit == ValueUnit::BecquerelPerMl => {
                ValueUnit::BecquerelPerMl
            }
            PixelUnit::Other(_) | PixelUnit::Unspecified => ValueUnit::Unknown,
        };
        let in_file = InFile::of(&source);
        if let Some([col, row]) = header.pixel_spacing.filter(|_| header.by_hand) {
            let size = Spacing::by_hand(col, row, header.spacing_at_detector);
            source.calibrate(size.ok_or("The size calibrated by hand cannot be used.")?);
        }
        source.values_changed = header.changed;
        Ok(Self {
            in_file,
            info: ImageInfo {
                key,
                width: source.columns,
                height: source.rows,
                spacing: source.spacing,
                plane: source.geometry,
                frame_of_reference: source.frame_of_reference_uid.clone(),
            },
            study: Header::of_file(&file),
            source,
            header,
        })
    }

    /// The scale to measure this ROI with, and why there is none in mm.
    pub fn spacing_of(&self, roi: &Roi) -> (Spacing, Option<String>) {
        if self.source.us_regions.is_empty() {
            return (self.source.spacing, None);
        }
        match roi.us_spacing(&self.source.us_regions) {
            Ok(spacing) => (spacing, None),
            Err(why) => (Spacing::PIXELS, Some(why.to_string())),
        }
    }
}

#[derive(Clone)]
pub enum Known {
    /// It is being read.
    Asked,
    Yes(Arc<Facts>),
    No(String),
}

#[derive(Default)]
pub struct Images {
    keys: HashMap<(ImageId, u32), ImageKey>,
    /// By key.
    places: Vec<Place>,
    facts: HashMap<ImageKey, Known>,
    /// Raised when the files may be others. Answers about those of before do not count.
    pub epoch: u64,
}

impl Images {
    /// The key of a frame, which stays the same as long as the study is open.
    pub fn key(&mut self, place: &Place) -> ImageKey {
        let next = ImageKey(self.places.len() as u64);
        let key = *self
            .keys
            .entry((place.image, place.source.frame))
            .or_insert(next);
        if key == next {
            self.places.push(place.clone());
        } else if let Some(old) = self.places.get_mut(key.0 as usize)
            && old != place
        {
            // The library has another file for the image now.
            *old = place.clone();
            self.facts.remove(&key);
        }
        key
    }

    pub fn place(&self, key: ImageKey) -> Option<&Place> {
        self.places.get(usize::try_from(key.0).ok()?)
    }

    pub fn known(&self, key: ImageKey) -> Option<&Known> {
        self.facts.get(&key)
    }

    pub fn facts(&self, key: ImageKey) -> Option<&Arc<Facts>> {
        match self.facts.get(&key)? {
            Known::Yes(facts) => Some(facts),
            _ => None,
        }
    }

    /// Of whichever image.
    pub fn any_facts(&self) -> Option<&Arc<Facts>> {
        self.facts.values().find_map(|known| match known {
            Known::Yes(facts) => Some(facts),
            _ => None,
        })
    }

    pub fn learn(&mut self, key: ImageKey, known: Known) {
        self.facts.insert(key, known);
    }

    /// Files may have changed. The keys stay.
    pub fn forget_facts(&mut self) {
        self.facts.clear();
        self.epoch += 1;
    }
}
