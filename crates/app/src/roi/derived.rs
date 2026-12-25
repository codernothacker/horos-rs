//! A series whose pixel values were changed by hand, as a new series of derived images in the
//! same study. Its images have the values that are shown, their place in the patient, and say
//! what was done. The images they were made of stay as they are.
//!
//! A size that was calibrated by hand is not written: other programs could not tell it from a
//! true one. The new files have the size of the original ones, and say so.

use super::images::Place;
use crate::feature::Request;
use crate::films;
use crate::mpr::save::{FOLDER, Taking, decimal, decimals, even};
use crate::tasks::{Bus, Message};
use crate::volume3d::save::{Words, begin, finish, new_uid, reference_indicator, take_file};
use dicom_core::value::DataSetSequence;
use dicom_core::{DataElement, PrimitiveValue, Tag, VR};
use dicom_dictionary_std::tags;
use dicom_object::InMemDicomObject;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use viewer_dicom_core::{DicomFile, SpacingSource};
use viewer_engine::{CancelToken, FrameSource, LoadedFrame, PixelUnit};
use viewer_library::{Library, StudyId};
use viewer_types::{Pixels, VoiFunction};

const SAFETY: &str = "(not for diagnostic use)";
const NUMBER: &str = "9500";
const FAILED: &str = "the program failed unexpectedly";

pub struct Order {
    pub study: StudyId,
    /// Of the series that it is made of.
    pub title: String,
    pub places: Vec<Place>,
}

#[derive(Default)]
struct Shared {
    done: AtomicUsize,
    stop: AtomicBool,
}

struct Running {
    shared: Arc<Shared>,
    total: usize,
    result: Receiver<Result<String, String>>,
}

impl Drop for Running {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Release);
    }
}

#[derive(Default)]
pub struct Saving {
    running: Option<Running>,
    pub said: Option<Result<String, String>>,
}

impl Saving {
    pub fn progress(&self) -> Option<(usize, usize)> {
        let running = self.running.as_ref()?;
        Some((running.shared.done.load(Ordering::Relaxed), running.total))
    }

    pub fn cancel(&self) {
        if let Some(running) = &self.running {
            running.shared.stop.store(true, Ordering::Release);
        }
    }

    pub fn logic(&mut self) {
        let Some(running) = &self.running else {
            return;
        };
        self.said = match running.result.try_recv() {
            Err(TryRecvError::Empty) => return,
            Ok(said) => Some(said),
            Err(_) => Some(Err(format!("The series is not saved: {FAILED}."))),
        };
        self.running = None;
    }

    pub fn start(&mut self, order: Order, library: Library, bus: &Bus) {
        if self.running.is_some() {
            return;
        }
        let (sender, result) = channel();
        let shared = Arc::new(Shared::default());
        let (state, bus) = (Arc::clone(&shared), bus.clone());
        let total = order.places.len();
        let work = move || {
            let made = save(&order, &library, &state);
            if made.as_ref().map_or_else(|e| e.1 > 0, |n| *n > 0) {
                bus.send(Message::Request(Request::LibraryChanged));
                bus.send(Message::Request(Request::StudyChanged(order.study)));
            }
            let _ = sender.send(match made {
                Ok(n) => Ok(format!(
                    "{} in the study, as a new series.",
                    super::store::count(n, "derived image is", "derived images are")
                )),
                Err((e, 0)) => Err(format!("Nothing was added to the study: {e}.")),
                Err((e, n)) => Err(format!("Only {n} images were added to the study: {e}.")),
            });
            bus.ctx().request_repaint_of(eframe::egui::ViewportId::ROOT);
        };
        self.said = None;
        let thread = std::thread::Builder::new().name("derived-series".into());
        match thread.spawn(work) {
            Ok(_) => {
                self.running = Some(Running {
                    shared,
                    total,
                    result,
                });
            }
            Err(e) => {
                let why = format!("The series is not saved: {}.", e.kind());
                self.said = Some(Err(why));
            }
        }
    }
}

/// First all files beside the library, and then all of them into it. Gives their number, or
/// what went wrong and how many are there.
fn save(order: &Order, library: &Library, shared: &Shared) -> Result<usize, (String, usize)> {
    let nothing = |e: String| (e, 0);
    let uid = new_uid().map_err(nothing)?;
    let folder = library.root().join(FOLDER).join(&uid);
    let result = write(order, &uid, &folder, shared).map_err(nothing);
    let result = result.and_then(|files| {
        let _taking = Taking::begin();
        if shared.stop.load(Ordering::Acquire) {
            return Err(nothing("it was cancelled".into()));
        }
        for (i, file) in files.iter().enumerate() {
            let of = library.image_file(order.places[i].image);
            let of = of.map_err(|e| (e.to_string(), i))?.study;
            take_file(library, file, of).map_err(|e| (e, i))?;
        }
        Ok(files.len())
    });
    let _ = std::fs::remove_dir_all(&folder);
    result
}

fn write(
    order: &Order,
    series: &str,
    folder: &Path,
    shared: &Shared,
) -> Result<Vec<PathBuf>, String> {
    let failed = |e: std::io::Error| match e.kind() {
        std::io::ErrorKind::StorageFull => "the disk is full".to_owned(),
        kind => format!("the files cannot be written: {kind}"),
    };
    std::fs::create_dir_all(folder).map_err(failed)?;
    let source = films::source();
    let mut open: Option<(PathBuf, DicomFile)> = None;
    let mut files = Vec::with_capacity(order.places.len());
    for (i, place) in order.places.iter().enumerate() {
        if shared.stop.load(Ordering::Acquire) {
            return Err("it was cancelled".into());
        }
        let unread = |_| format!("image {} cannot be read", i + 1);
        let path = &place.source.path;
        if open.as_ref().is_none_or(|o| o.0 != *path) {
            open = Some((path.clone(), DicomFile::open(path).map_err(|_| unread(()))?));
        }
        let Some((_, file)) = &open else {
            return Err(unread(()));
        };
        let loaded = source.decode(&place.source, &CancelToken::default());
        let loaded = loaded.map_err(|_| unread(()))?;
        let name = folder.join(format!("{i:05}.dcm"));
        let one = One {
            file,
            loaded: &loaded,
            frame: place.source.frame,
            title: &order.title,
            series,
            number: i as u32 + 1,
        };
        std::fs::write(&name, one.bytes()?).map_err(failed)?;
        files.push(name);
        shared.done.fetch_add(1, Ordering::Relaxed);
    }
    Ok(files)
}

struct One<'a> {
    file: &'a DicomFile,
    loaded: &'a LoadedFrame,
    frame: u32,
    title: &'a str,
    series: &'a str,
    number: u32,
}

/// How values become 16 bits.
#[derive(Debug, PartialEq)]
struct Scale {
    slope: f64,
    intercept: f64,
    /// Every value comes back as it was.
    exact: bool,
    /// Stands for what is not a number.
    nothing: Option<u16>,
}

impl Scale {
    fn of(values: &[f32], factor: f64) -> Self {
        let (mut low, mut high) = (f64::INFINITY, f64::NEG_INFINITY);
        let (mut whole, mut gaps) = (true, false);
        for v in values {
            let v = f64::from(*v) * factor;
            if v.is_finite() {
                (low, high) = (low.min(v), high.max(v));
                whole &= v.fract() == 0.0;
            } else {
                gaps = true;
            }
        }
        if low > high {
            (low, high) = (0.0, 0.0);
        }
        // The place before the smallest value is free then.
        let free = f64::from(u8::from(gaps));
        // A Decimal String has room for all whole numbers of this size.
        let exact = whole && high - low + free <= 65_535.0 && low.abs().max(high.abs()) < 1e9;
        let slope = match high - low {
            all if !exact && all > 0.0 => even(all / 65_000.0),
            _ => 1.0,
        };
        let intercept = low - free * slope;
        // As whoever reads the file has it.
        let intercept = decimal(intercept).parse().unwrap_or(intercept);
        Self {
            slope,
            intercept,
            exact,
            nothing: gaps.then_some(0),
        }
    }

    fn stored(&self, v: f64) -> u16 {
        if v.is_finite() {
            ((v - self.intercept) / self.slope).round() as u16
        } else {
            0
        }
    }
}

impl One<'_> {
    fn bytes(&self) -> Result<Vec<u8>, String> {
        let header = &self.loaded.header;
        match &self.loaded.frame.pixels {
            Pixels::Gray(values) => self.gray(values),
            Pixels::Rgba8(values) => {
                let (mut obj, instance) = self.object("RGB", "")?;
                let pixels = values.as_chunks::<4>().0.iter();
                let pixels = pixels.flat_map(|p| [p[0], p[1], p[2]]);
                let mut pixels: Vec<u8> = pixels.collect();
                // Values have an even length.
                pixels.resize(pixels.len().next_multiple_of(2), 0);
                samples(&mut obj, 3, 8);
                put(&mut obj, tags::PLANAR_CONFIGURATION, VR::US, 0_u16.into());
                put(&mut obj, tags::PIXEL_DATA, VR::OB, pixels.into());
                debug_assert!(header.color);
                finish(obj, &instance)
            }
        }
    }

    fn modality(&self) -> &str {
        let modality = self.loaded.header.file.modality.as_deref();
        modality.unwrap_or("OT")
    }

    fn gray(&self, values: &[f32]) -> Result<Vec<u8>, String> {
        let (frame, header) = (&self.loaded.frame, &self.loaded.header);
        // Nobody could compute SUV again from this file, so it is stored as such.
        let suv = header.suv_factor.filter(|_| self.modality() == "PT");
        let factor = suv.unwrap_or(1.0);
        let scale = Scale::of(values, factor);
        let rounded = match scale.exact {
            true => String::new(),
            false => format!(" Values are rounded to steps of {}.", decimal(scale.slope)),
        };
        let photometric = if frame.inverted {
            "MONOCHROME1"
        } else {
            "MONOCHROME2"
        };
        let (mut obj, instance) = self.object(photometric, &rounded)?;
        let obj_ = &mut obj;
        samples(obj_, 1, 16);
        put(
            obj_,
            tags::RESCALE_SLOPE,
            VR::DS,
            decimal(scale.slope).into(),
        );
        let intercept = decimal(scale.intercept);
        put(obj_, tags::RESCALE_INTERCEPT, VR::DS, intercept.into());
        let kind = match &header.unit {
            PixelUnit::Hounsfield => "HU",
            PixelUnit::Other(kind) if self.modality() != "PT" => kind,
            _ => "US",
        };
        put(obj_, tags::RESCALE_TYPE, VR::LO, kind.into());
        if self.modality() == "PT" {
            let units = match (&header.unit, suv) {
                (_, Some(_)) => "GML",
                (PixelUnit::Other(u), _) if u == "Bq/ml" => "BQML",
                (PixelUnit::Other(u), _) if u == "counts" => "CNTS",
                (PixelUnit::Other(u), _) => u,
                _ => "",
            };
            put(obj_, tags::UNITS, VR::CS, units.into());
            if suv.is_some() {
                put(obj_, tags::SUV_TYPE, VR::CS, "BW".into());
            }
        }
        if let Some(window) = frame.default_window {
            for (tag, value) in [
                (tags::WINDOW_CENTER, window.center),
                (tags::WINDOW_WIDTH, window.width),
            ] {
                put(obj_, tag, VR::DS, decimal(value * factor).into());
            }
            let function = match frame.voi_function {
                VoiFunction::Sigmoid => Some("SIGMOID"),
                VoiFunction::LinearExact => Some("LINEAR_EXACT"),
                _ => None,
            };
            if let Some(function) = function {
                put(obj_, tags::VOILUT_FUNCTION, VR::CS, function.into());
            }
        }
        if let Some(nothing) = scale.nothing {
            put(obj_, tags::PIXEL_PADDING_VALUE, VR::US, nothing.into());
        }
        let pixels = values.iter().map(|v| scale.stored(f64::from(*v) * factor));
        let pixels: Vec<u8> = pixels.flat_map(u16::to_le_bytes).collect();
        put(obj_, tags::PIXEL_DATA, VR::OW, pixels.into());
        finish(obj, &instance)
    }

    /// Everything but the pixels.
    fn object(&self, photometric: &str, more: &str) -> Result<(InMemDicomObject, String), String> {
        let header = &self.loaded.header;
        let what = if header.changed {
            "Pixel values changed by hand"
        } else {
            "Pixel values of this image as they were, in a series with values changed by hand"
        };
        let mut derivation = format!("Not for diagnostic use. {what}.{more}");
        if header.by_hand {
            derivation += " The size of the pixels is that of the original file; a calibration by \
                           hand is not in this one.";
        }
        if !self.loaded.overlays.is_empty() || self.loaded.overlay_error.is_some() {
            derivation += " The overlays of the original file are not in this one.";
        }
        let room = 64 - SAFETY.len() - "Changed by hand:  ".len();
        let title: String = self.title.chars().take(room).collect();
        let words = Words {
            series: self.series,
            series_number: NUMBER,
            description: &format!("Changed by hand: {} {SAFETY}", title.trim()),
            number: self.number,
            image_type: "DERIVED\\SECONDARY",
            modality: self.modality(),
            photometric,
            derivation: &derivation,
            named: false,
        };
        let (mut obj, instance) = begin(self.file, &words)?;
        let out = &mut obj;
        put(
            out,
            tags::IMAGE_COMMENTS,
            VR::LT,
            derivation.as_str().into(),
        );
        let size = [header.width, header.height].map(u16::try_from);
        let [Ok(columns), Ok(rows)] = size else {
            return Err("the picture is too large".into());
        };
        put(out, tags::ROWS, VR::US, rows.into());
        put(out, tags::COLUMNS, VR::US, columns.into());
        self.place(out)?;
        self.made_of(out);
        Ok((obj, instance))
    }

    /// Where it is in the patient, and how large its pixels are, as the original file says.
    fn place(&self, obj: &mut InMemDicomObject) -> Result<(), String> {
        let info = self.file.frame_info(self.frame);
        let info = info.map_err(|_| "a file cannot be read")?;
        let meta = self.file.metadata();
        let spacing = info
            .spacing
            .map(|s| (s.source, decimals(&[s.row, s.column])));
        if let Ok(plane) = &info.geometry {
            let directions = [plane.row_dir, plane.col_dir].concat();
            for (tag, values) in [
                (tags::IMAGE_POSITION_PATIENT, plane.origin.as_slice()),
                (tags::IMAGE_ORIENTATION_PATIENT, &directions),
                (tags::PIXEL_SPACING, &[plane.row_spacing, plane.col_spacing]),
            ] {
                put(obj, tag, VR::DS, decimals(values).into());
            }
            let thickness = info.slice_thickness.map(decimal);
            let thickness = thickness.map_or(PrimitiveValue::Empty, Into::into);
            put(obj, tags::SLICE_THICKNESS, VR::DS, thickness);
            let frame = meta.frame_of_reference_uid.clone();
            if let Some(uid) = frame {
                put(obj, tags::FRAME_OF_REFERENCE_UID, VR::UI, uid.into());
                let sides = reference_indicator(self.file);
                put(obj, tags::POSITION_REFERENCE_INDICATOR, VR::LO, sides);
            }
            return Ok(());
        }
        // Has to be there where no other element tells the directions.
        put(
            obj,
            tags::PATIENT_ORIENTATION,
            VR::CS,
            PrimitiveValue::Empty,
        );
        match spacing {
            Some((SpacingSource::PixelSpacing, size)) => {
                put(obj, tags::PIXEL_SPACING, VR::DS, size.into());
            }
            Some((SpacingSource::ImagerPixelSpacing, size)) => {
                put(obj, tags::IMAGER_PIXEL_SPACING, VR::DS, size.into());
            }
            None => {}
        }
        Ok(())
    }

    /// The image that it was made of.
    fn made_of(&self, obj: &mut InMemDicomObject) {
        let meta = self.file.metadata();
        let (Some(class), Some(uid)) = (&meta.sop_class_uid, &meta.sop_instance_uid) else {
            return;
        };
        let mut item = InMemDicomObject::new_empty();
        let class = PrimitiveValue::from(class.as_str());
        put(&mut item, tags::REFERENCED_SOP_CLASS_UID, VR::UI, class);
        let uid = PrimitiveValue::from(uid.as_str());
        put(&mut item, tags::REFERENCED_SOP_INSTANCE_UID, VR::UI, uid);
        if self.file.data_set().get(tags::NUMBER_OF_FRAMES).is_some() {
            let frame = (self.frame + 1).to_string();
            put(
                &mut item,
                tags::REFERENCED_FRAME_NUMBER,
                VR::IS,
                frame.into(),
            );
        }
        let items = DataSetSequence::from(vec![item]);
        obj.put(DataElement::new(tags::SOURCE_IMAGE_SEQUENCE, VR::SQ, items));
    }
}

fn put(obj: &mut InMemDicomObject, tag: Tag, vr: VR, value: PrimitiveValue) {
    obj.put(DataElement::new(tag, vr, value));
}

fn samples(obj: &mut InMemDicomObject, samples: u16, bits: u16) {
    for (tag, value) in [
        (tags::SAMPLES_PER_PIXEL, samples),
        (tags::BITS_ALLOCATED, bits),
        (tags::BITS_STORED, bits),
        (tags::HIGH_BIT, bits - 1),
        (tags::PIXEL_REPRESENTATION, 0),
    ] {
        put(obj, tag, VR::US, value.into());
    }
}

#[cfg(test)]
mod tests {
    use super::Scale;

    #[test]
    fn whole_numbers_are_kept_exactly() {
        let values = [-1024.0, 3071.0, 0.0, -1024.0];
        let scale = Scale::of(&values, 1.0);
        assert!(scale.exact && scale.slope == 1.0 && scale.nothing.is_none());
        for v in values.map(f64::from) {
            assert_eq!(f64::from(scale.stored(v)) + scale.intercept, v);
        }
        // Something is left for what is not a number.
        let scale = Scale::of(&[5.0, f32::NAN, 7.0], 1.0);
        assert_eq!((scale.intercept, scale.nothing), (4.0, Some(0)));
        assert_eq!([5.0, f64::NAN].map(|v| scale.stored(v)), [1, 0]);
        let widest = [0.0, 65_535.0];
        assert!(Scale::of(&widest, 1.0).exact);
        assert!(!Scale::of(&[0.0, 65_535.0, f32::INFINITY], 1.0).exact);
    }

    #[test]
    fn others_are_rounded_to_even_steps() {
        let values = [0.1_f32, 2.5, 31.9];
        let scale = Scale::of(&values, 2.0);
        assert!(!scale.exact);
        for v in values {
            let v = f64::from(v) * 2.0;
            let back = f64::from(scale.stored(v)) * scale.slope + scale.intercept;
            assert!((back - v).abs() <= scale.slope * 0.500_001, "{back} {v}");
        }
        assert!(scale.slope < 0.0021);
        assert_eq!(Scale::of(&[f32::NAN], 1.0).stored(0.0), 1);
    }
}
