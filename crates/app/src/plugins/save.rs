//! Images from a plug-in as a new series of the study. The originals stay as they are.
//!
//! First every file is written beside the library, and when the plug-in has ended well, the
//! library takes them.

use super::work::ByHand;
use crate::mpr::save::{decimal, decimals, even};
use crate::roi::{Place, derived};
use crate::tasks::lock;
use crate::volume3d::save::{Words, begin, finish, new_uid, reference_indicator, take_file};
use dicom_core::value::DataSetSequence;
use dicom_core::{DataElement, PrimitiveValue, Tag, VR};
use dicom_dictionary_std::tags;
use dicom_object::InMemDicomObject;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use viewer_dicom_core::DicomFile;
use viewer_engine::{CHANGED, FrameHeader, PixelUnit};
use viewer_library::{ImageId, Library, SeriesId, StudyId};
use viewer_types::Window;

/// In the library folder. Files are here only until the library has taken them.
const FOLDER: &str = "plugin-saving";
const SAFETY: &str = "(not for diagnostic use)";

/// Series that the library is taking now. The program waits for them.
static TAKING: AtomicUsize = AtomicUsize::new(0);

pub fn is_taking() -> bool {
    TAKING.load(Ordering::Acquire) > 0
}

/// What a crash has left. Before anything is saved.
pub fn clean(library: &Library) {
    let _ = std::fs::remove_dir_all(library.root().join(FOLDER));
}

pub struct Writer {
    folder: PathBuf,
    series: String,
    /// Name and version of the plug-in.
    title: String,
    /// As it is on the screen.
    window: Option<Window>,
    /// The one that was read last: the frames of a file come one after the other.
    source: Mutex<Option<(PathBuf, Arc<DicomFile>)>>,
    /// Each with the image that it was made of.
    files: Mutex<Vec<(PathBuf, ImageId)>>,
    /// Of all images of the run.
    by_hand: OnceLock<ByHand>,
}

impl Writer {
    pub fn new(library: &Library, title: String, window: Option<Window>) -> Result<Self, String> {
        let series = new_uid()?;
        let folder = library.root().join(FOLDER).join(&series);
        std::fs::create_dir_all(&folder).map_err(|e| failed(&e))?;
        Ok(Self {
            folder,
            series,
            title,
            window,
            source: Mutex::new(None),
            files: Mutex::default(),
            by_hand: OnceLock::new(),
        })
    }

    /// Before the first image is written.
    pub fn about(&self, by_hand: ByHand) {
        let _ = self.by_hand.set(by_hand);
    }

    fn source(&self, path: &Path) -> Result<Arc<DicomFile>, String> {
        if let Some((known, file)) = lock(&self.source).as_ref()
            && known == path
        {
            return Ok(Arc::clone(file));
        }
        let file = DicomFile::open(path).map_err(|_| "An original image cannot be read.")?;
        let file = Arc::new(file);
        *lock(&self.source) = Some((path.to_owned(), Arc::clone(&file)));
        Ok(file)
    }

    /// Image `n` of the series, from 0.
    pub fn write(
        &self,
        n: usize,
        header: &FrameHeader,
        place: &Place,
        values: &[f32],
    ) -> Result<(), String> {
        let source = self.source(&place.source.path)?;
        let bytes = self.file(n, header, &source, values);
        let bytes = bytes.map_err(|e| format!("The images cannot be saved: {e}."))?;
        let path = self.folder.join(format!("{n:05}.dcm"));
        std::fs::write(&path, bytes).map_err(|e| failed(&e))?;
        lock(&self.files).push((path, place.image));
        Ok(())
    }

    fn file(
        &self,
        n: usize,
        header: &FrameHeader,
        source: &DicomFile,
        values: &[f32],
    ) -> Result<Vec<u8>, String> {
        let about = &header.file;
        let of = match about.series_number {
            Some(number) => format!(", from series {number}"),
            None => String::new(),
        };
        let by_hand = self.by_hand.get().copied().unwrap_or_default();
        let mut derivation = format!(
            "Not for diagnostic use. Computed by the plug-in {}{of}, image {}. The makers of this \
             program have not checked the plug-in.",
            self.title,
            n + 1
        );
        if header.changed {
            derivation += &format!(" {CHANGED} before that.");
        } else if by_hand.values > 0 {
            derivation += &format!(" {CHANGED} before that in other images it was made of.");
        }
        if by_hand.sizes > 0 {
            derivation += " The plug-in got a size of the pixels calibrated by hand.";
        }
        if header.by_hand {
            derivation += derived::SIZE;
        }
        let modality = about.modality.as_deref().unwrap_or("OT");
        let text = |tag: Tag| {
            let value = source.data_set().get(tag)?.to_str().ok()?;
            let value = value.trim_matches(|c: char| c == '\0' || c.is_whitespace());
            (!value.is_empty()).then(|| value.to_owned())
        };
        let inverted = text(tags::PHOTOMETRIC_INTERPRETATION).as_deref() == Some("MONOCHROME1");
        let words = Words {
            series: &self.series,
            series_number: "9500",
            description: &description(&self.title, by_hand.values > 0),
            number: n as u32 + 1,
            image_type: "DERIVED\\SECONDARY",
            modality,
            photometric: if inverted {
                "MONOCHROME1"
            } else {
                "MONOCHROME2"
            },
            derivation: &derivation,
            named: false,
        };
        let (mut obj, instance) = begin(source, &words)?;
        let mut put = |tag: Tag, vr: VR, value: PrimitiveValue| {
            obj.put(DataElement::new(tag, vr, value));
        };
        put(tags::IMAGE_COMMENTS, VR::LT, derivation.as_str().into());
        // The side of the body, and a name in the pixels, stay what they were.
        for tag in [
            tags::LATERALITY,
            tags::IMAGE_LATERALITY,
            tags::BURNED_IN_ANNOTATION,
        ] {
            if let Some(value) = text(tag) {
                put(tag, VR::CS, value.into());
            }
        }
        let [columns, rows] = [header.width, header.height].map(u16::try_from);
        let (Ok(columns), Ok(rows)) = (columns, rows) else {
            return Err("the image is too large".into());
        };
        put(tags::ROWS, VR::US, rows.into());
        put(tags::COLUMNS, VR::US, columns.into());
        let frame = about.frame_of_reference_uid.as_deref();
        // Its size by hand must not look like one of the device. It has no position, see
        // `HandSpacing`.
        let of_file = header.by_hand;
        if of_file {
            derived::place(source, header.frame, &mut obj)?;
            if let Some(ways) = text(tags::PATIENT_ORIENTATION) {
                let ways = PrimitiveValue::from(ways);
                obj.put(DataElement::new(tags::PATIENT_ORIENTATION, VR::CS, ways));
            }
        }
        let mut put = |tag: Tag, vr: VR, value: PrimitiveValue| {
            obj.put(DataElement::new(tag, vr, value));
        };
        if let Some((plane, uid)) = header.geometry.zip(frame) {
            put(tags::FRAME_OF_REFERENCE_UID, VR::UI, uid.into());
            put(
                tags::POSITION_REFERENCE_INDICATOR,
                VR::LO,
                reference_indicator(source),
            );
            let directions = [plane.row_dir, plane.col_dir].concat();
            for (tag, values) in [
                (tags::IMAGE_POSITION_PATIENT, plane.origin.as_slice()),
                (tags::IMAGE_ORIENTATION_PATIENT, &directions),
                (tags::PIXEL_SPACING, &[plane.row_spacing, plane.col_spacing]),
            ] {
                put(tag, VR::DS, decimals(values).into());
            }
            let thickness = header.slice_thickness.map(decimal);
            let thickness = thickness.map_or(PrimitiveValue::Empty, PrimitiveValue::from);
            put(tags::SLICE_THICKNESS, VR::DS, thickness);
        } else if !of_file {
            let ways = text(tags::PATIENT_ORIENTATION);
            let ways = ways.map_or(PrimitiveValue::Empty, PrimitiveValue::from);
            put(tags::PATIENT_ORIENTATION, VR::CS, ways);
            if let Some([x, y]) = header.pixel_spacing {
                let tag = match header.spacing_at_detector {
                    true => tags::IMAGER_PIXEL_SPACING,
                    false => tags::PIXEL_SPACING,
                };
                put(tag, VR::DS, decimals(&[y, x]).into());
            }
        }

        let stored = Stored::of(values);
        put(tags::RESCALE_SLOPE, VR::DS, decimal(stored.slope).into());
        let intercept = decimal(stored.intercept);
        put(tags::RESCALE_INTERCEPT, VR::DS, intercept.into());
        let suv = header.unit == PixelUnit::SuvBodyWeight;
        let kind = match &header.unit {
            PixelUnit::Hounsfield => "HU",
            PixelUnit::Other(kind) if modality != "PT" => kind,
            _ => "US",
        };
        put(tags::RESCALE_TYPE, VR::LO, kind.into());
        if modality == "PT" {
            let units = match &header.unit {
                _ if suv => "GML",
                PixelUnit::Other(u) if u == "Bq/ml" => "BQML",
                PixelUnit::Other(u) if u == "counts" => "CNTS",
                PixelUnit::Other(u) => u,
                _ => "",
            };
            put(tags::UNITS, VR::CS, units.into());
            if suv {
                put(tags::SUV_TYPE, VR::CS, "BW".into());
            }
        }
        let window = self.window.or(header.presets.first().map(|p| p.window()));
        if let Some(window) = window {
            put(tags::WINDOW_CENTER, VR::DS, decimal(window.center).into());
            put(tags::WINDOW_WIDTH, VR::DS, decimal(window.width).into());
        }
        for (tag, value) in [
            (tags::SAMPLES_PER_PIXEL, 1),
            (tags::BITS_ALLOCATED, 16),
            (tags::BITS_STORED, 16),
            (tags::HIGH_BIT, 15),
            (tags::PIXEL_REPRESENTATION, 1),
        ] {
            put(tag, VR::US, u16::into(value));
        }
        put(tags::PIXEL_DATA, VR::OW, stored.pixels.into());

        let meta = source.metadata();
        if let (Some(class), Some(instance)) =
            (meta.sop_class_uid.as_deref(), about.instance_uid.as_deref())
        {
            let mut image = item(&[
                (tags::REFERENCED_SOP_CLASS_UID, VR::UI, class),
                (tags::REFERENCED_SOP_INSTANCE_UID, VR::UI, instance),
            ]);
            if about.frame_count > 1 {
                let number = (header.frame + 1).to_string();
                image.put(DataElement::new(
                    tags::REFERENCED_FRAME_NUMBER,
                    VR::IS,
                    PrimitiveValue::from(number),
                ));
            }
            obj.put(DataElement::new(
                tags::SOURCE_IMAGE_SEQUENCE,
                VR::SQ,
                DataSetSequence::from(vec![image]),
            ));
        }
        finish(obj, &instance)
    }

    /// Gives all files to the library, for the study of the original images. The new series and how many images it has, or what
    /// went wrong and how many are there.
    pub fn take(
        &self,
        library: &Library,
        study: StudyId,
    ) -> Result<(SeriesId, usize), (String, usize)> {
        let _taking = Taking::begin();
        let mut files = std::mem::take(&mut *lock(&self.files));
        files.sort();
        for (n, (file, image)) in files.iter().enumerate() {
            let of = library.image_file(*image);
            let of = of.map_err(|e| (e.to_string(), n))?.study;
            take_file(library, file, of).map_err(|e| (e, n))?;
        }
        let all = library.series(study);
        let all = all.map_err(|e| (e.to_string(), files.len()))?;
        let new = all
            .iter()
            .find(|s| s.series_instance_uids.contains(&self.series));
        new.map(|s| (s.id, files.len()))
            .ok_or_else(|| ("the new series is not in the library".into(), files.len()))
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

fn item(elements: &[(Tag, VR, &str)]) -> InMemDicomObject {
    let mut item = InMemDicomObject::new_empty();
    for (tag, vr, text) in elements {
        item.put(DataElement::new(*tag, *vr, PrimitiveValue::from(*text)));
    }
    item
}

/// Not more than 64 letters, and the warnings are always there. The whole name is in the
/// description of the derivation.
fn description(title: &str, changed: bool) -> String {
    let before = if changed { derived::PREFIX } else { "" };
    let room = 63 - SAFETY.len() - before.len();
    let title: String = title.chars().take(room).collect();
    format!("{before}{} {SAFETY}", title.trim_end())
}

fn failed(e: &std::io::Error) -> String {
    match e.kind() {
        std::io::ErrorKind::StorageFull => "The images cannot be saved: the disk is full.".into(),
        kind => format!("The images cannot be saved: {kind}."),
    }
}

/// Values in 16 bits.
struct Stored {
    slope: f64,
    intercept: f64,
    pixels: Vec<u8>,
}

impl Stored {
    /// Whole numbers stay as they are when they fit. Others are as fine as there is room.
    fn of(values: &[f32]) -> Self {
        let all = values.iter().copied().map(f64::from);
        let (low, high) = all.clone().fold((f64::MAX, f64::MIN), |(low, high), v| {
            (low.min(v), high.max(v))
        });
        let whole = all.clone().all(|v| v.trunc() == v);
        let fits = low >= f64::from(i16::MIN) && high <= f64::from(i16::MAX);
        let (slope, intercept) = match high - low {
            _ if whole && fits => (1.0, 0.0),
            all => {
                let slope = match all {
                    all if whole && all <= 65_000.0 => 1.0,
                    all if all > 0.0 => even(all / 64_000.0),
                    _ => 1.0,
                };
                // As it is written, so that whoever reads it has the same number.
                let middle = ((low + high) / 2.0 / slope).round() * slope;
                let middle = if all > 0.0 { middle } else { low };
                (slope, decimal(middle).parse().unwrap_or(0.0))
            }
        };
        let stored = |v: f64| ((v - intercept) / slope).round() as i16;
        Self {
            slope,
            intercept,
            pixels: all.flat_map(|v| stored(v).to_le_bytes()).collect(),
        }
    }
}

/// Counts for as long as it lives.
struct Taking;

impl Taking {
    fn begin() -> Self {
        TAKING.fetch_add(1, Ordering::AcqRel);
        Self
    }
}

impl Drop for Taking {
    fn drop(&mut self) {
        TAKING.fetch_sub(1, Ordering::AcqRel);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn back(values: &[f32]) -> (Stored, Vec<f64>) {
        let stored = Stored::of(values);
        let pairs = stored.pixels.as_chunks::<2>().0.iter();
        let values =
            pairs.map(|b| f64::from(i16::from_le_bytes(*b)) * stored.slope + stored.intercept);
        let values = values.collect();
        (stored, values)
    }

    #[test]
    fn a_long_name_leaves_room_for_the_warning() {
        let long = description(&"Name ".repeat(12), false);
        assert!(
            long.len() <= 64 && long.ends_with(" (not for diagnostic use)"),
            "{long}"
        );
        assert_eq!(
            description("Half 1.5", false),
            "Half 1.5 (not for diagnostic use)"
        );
        let changed = description(&"Name ".repeat(12), true);
        assert!(changed.len() <= 64 && changed.starts_with("Changed by hand: Name "));
        assert!(changed.ends_with(" (not for diagnostic use)"), "{changed}");
    }

    #[test]
    fn whole_numbers_are_exact_and_others_nearly() {
        let (stored, values) = back(&[-1024.0, 0.0, 3071.0]);
        assert_eq!((stored.slope, stored.intercept), (1.0, 0.0));
        assert_eq!(values, [-1024.0, 0.0, 3071.0]);
        // Of a modality with 16 bits without sign.
        assert_eq!(back(&[0.0, 65_000.0, 7.0]).1, [0.0, 65_000.0, 7.0]);
        for all in [[0.0, 0.25, 12.7], [1e6, 1.5e6, 1.25e6], [-1e-3, 2e-3, 0.0]] {
            let (_, values) = back(&all);
            let range = f64::from(all.iter().copied().fold(f32::MIN, f32::max))
                - f64::from(all.iter().copied().fold(f32::MAX, f32::min));
            for (a, b) in values.iter().zip(all) {
                assert!((a - f64::from(b)).abs() <= range / 12_000.0, "{a} {b}");
            }
        }
        assert_eq!(back(&[0.5, 0.5]).1, [0.5, 0.5]);
    }
}
