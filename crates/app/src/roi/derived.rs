//! A series whose pixel values were changed by hand, or that was changed in a view (filter,
//! subtraction and the like), as a new series of derived images in the same study. Its images
//! have the values that are shown, their place in the patient, and say what was done. The
//! images they were made of stay as they are.
//!
//! A size that was calibrated by hand is not written: other programs could not tell it from a
//! true one. The new files have the size of the original ones, and say so.

use super::images::Place;
use crate::feature::Request;
use crate::films;
use crate::mpr::save::{FOLDER, Taking, decimal, decimals, even};
use crate::print::Images;
use crate::tasks::{Bus, Message};
use crate::viewer::fusion::Wanted;
use crate::viewer::less::BEYOND;
use crate::viewer::remade::Remade;
use crate::volume3d::save::{
    Words, begin, finish, names_in_pixels, new_uid, patient_orientation, put_named,
    reference_indicator, take_file, text_of,
};
use dicom_core::value::DataSetSequence;
use dicom_core::{DataElement, PrimitiveValue, Tag, VR};
use dicom_dictionary_std::tags;
use dicom_object::InMemDicomObject;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use viewer_dicom_core::{DicomFile, SpacingSource};
use viewer_engine::{
    Adjustment, CancelToken, FrameHeader, FrameSource, LoadedFrame, PixelUnit, ValueChange,
    ValuePlace, Windowing, Work, moved_plane,
};
use viewer_library::{ImageId, Library, SeriesId, StudyId};
use viewer_roi::Roi;
use viewer_types::{FrameRef, Pixels, PlaneGeometry, VoiFunction, dot};

const SAFETY: &str = "(not for diagnostic use)";
const NUMBER: &str = "9500";
const OF_VIEW: &str = "9600";
const OF_REGION: &str = "9700";
/// Of the description of every series that is made of changed values.
pub const PREFIX: &str = "Changed by hand: ";
/// Where the images had a size by hand. Follows on another sentence.
pub const SIZE: &str = " The size of the pixels is that of the original file; a calibration by \
                        hand is not in this one.";
const FAILED: &str = "the program failed unexpectedly";

pub struct Order {
    pub study: StudyId,
    /// Of the series that it is made of.
    pub title: String,
    pub places: Vec<Place>,
    /// Images as a view has made them, and not those of the files.
    pub view: Option<View>,
    /// A region that was found in them, and what becomes of their pixels.
    pub grown: Option<Grown>,
}

/// The result of region growing.
pub struct Grown {
    /// Brushes on the images that it reaches.
    pub regions: HashMap<FrameRef, Arc<Roi>>,
    /// The new value of all pixels inside, and outside. `None` leaves them as they are.
    pub inside: Option<f32>,
    pub outside: Option<f32>,
    /// How it was found, as a part of a sentence.
    pub words: String,
}

impl Grown {
    fn changes(&self, frame: &FrameRef, width: u32, height: u32) -> Vec<ValueChange> {
        let region = self.regions.get(frame).and_then(|r| r.mask(width, height));
        let region = region.map(|mask| Arc::new(super::pixels::region(&mask, width, height).0));
        let inside = self.inside.zip(region.clone().map(ValuePlace::Inside));
        let around = region.map_or(ValuePlace::Everywhere, ValuePlace::Outside);
        let outside = self.outside.map(|value| (value, around));
        let changes = outside.into_iter().chain(inside);
        let limits = [None; 2];
        let change = |(value, place)| ValueChange {
            place,
            work: Work::Set { value, limits },
        };
        changes.map(change).collect()
    }

    /// The whole sentence.
    fn text(&self) -> String {
        let part = |what, value: Option<f32>| {
            value.map(|v| format!("pixels {what} it have the value {}", decimal(v.into())))
        };
        let parts = [part("inside", self.inside), part("outside", self.outside)];
        let parts: Vec<String> = parts.into_iter().flatten().collect();
        format!("Region growing, {}: {}", self.words, parts.join(", "))
    }
}

/// The images of a view.
pub struct View {
    pub made: Remade,
    /// Which of these images belongs to each of the places.
    pub images: Vec<usize>,
    /// Of grey images, as they are on the screen.
    pub window: Option<Windowing>,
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
        let held = library.hold_files();
        let work = move || {
            let _held = held;
            let made = save(&order, &library, &state);
            if made.as_ref().map_or_else(|e| e.1 > 0, |n| n.0 > 0) {
                bus.send(Message::Request(Request::LibraryChanged));
                bus.send(Message::Request(Request::StudyChanged(order.study)));
            }
            let _ = sender.send(match made {
                Ok((n, beyond)) => {
                    let count = super::store::count;
                    let n = count(n, "derived image is", "derived images are");
                    let mut said = format!("{n} in the study, as a new series.");
                    if beyond > 0 {
                        let left = count(beyond, "image is", "images are");
                        said += &format!(
                            " {left} left out, because the other series does not reach so far."
                        );
                    }
                    Ok(said)
                }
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

/// First all files beside the library, and then all of them into it. Gives their number and that
/// of images without the other series, or what went wrong and how many are there.
fn save(
    order: &Order,
    library: &Library,
    shared: &Shared,
) -> Result<(usize, usize), (String, usize)> {
    let nothing = |e: String| (e, 0);
    of_one_patient(order, library).map_err(nothing)?;
    let uid = new_uid().map_err(nothing)?;
    let folder = library.root().join(FOLDER).join(&uid);
    let result = write(order, &uid, &folder, library, shared).map_err(nothing);
    let result = result.and_then(|files| {
        let _taking = Taking::begin();
        if shared.stop.load(Ordering::Acquire) {
            return Err(nothing("it was cancelled".into()));
        }
        for (i, (file, image)) in files.iter().enumerate() {
            let of = library.image_file(*image);
            let of = of.map_err(|e| (e.to_string(), i))?.study;
            take_file(library, file, of).map_err(|e| (e, i))?;
        }
        Ok((files.len(), order.places.len() - files.len()))
    });
    let _ = std::fs::remove_dir_all(&folder);
    result
}

/// Whatever was shown and chosen before: the images and all that is put into them are of one
/// patient, with the same name and ID in all files. Patients that the user has joined are not,
/// as a new file has the name of only one of them.
fn of_one_patient(order: &Order, library: &Library) -> Result<(), String> {
    let mut patients = Patients::new(library, order.study)?;
    for (i, place) in order.places.iter().enumerate() {
        let own = library.image_file(place.image).map_err(|e| e.to_string())?;
        patients.add(own.study);
        if let Some(view) = &order.view {
            let at = view.images.get(i).copied().ok_or_else(gone)?;
            patients.add_sources(&view.made.sources(at))?;
        }
    }
    if let Some((series, _)) = order.view.as_ref().and_then(|v| v.made.other()) {
        patients.add_series(series)?;
    }
    patients.is_one()
}

fn gone() -> String {
    "an image is not in the study any more".to_owned()
}

/// Whom the files name that a new image, or a new series, is made of.
pub struct Patients<'a> {
    library: &'a Library,
    studies: Arc<HashMap<PathBuf, StudyId>>,
    of: HashSet<StudyId>,
}

impl<'a> Patients<'a> {
    pub fn new(library: &'a Library, study: StudyId) -> Result<Self, String> {
        let files = library.study_files(study).map_err(|e| e.to_string())?;
        Ok(Self {
            library,
            studies: Arc::new(files.into_iter().map(|f| (f.path, f.study)).collect()),
            of: HashSet::new(),
        })
    }

    /// The same files, and nobody yet.
    pub fn nobody(&self) -> Self {
        Self {
            library: self.library,
            studies: Arc::clone(&self.studies),
            of: HashSet::new(),
        }
    }

    pub fn add(&mut self, study: StudyId) {
        self.of.insert(study);
    }

    pub fn add_sources(&mut self, sources: &[FrameRef]) -> Result<(), String> {
        for source in sources {
            self.of
                .insert(*self.studies.get(&source.path).ok_or_else(gone)?);
        }
        Ok(())
    }

    /// Another series that is in the pixels.
    pub fn add_series(&mut self, series: SeriesId) -> Result<(), String> {
        let files = self.library.series_files(series);
        let files = files.map_err(|e| e.to_string())?;
        if files.is_empty() {
            return Err("the other series is not in the library any more".into());
        }
        self.of.extend(files.iter().map(|f| f.study));
        Ok(())
    }

    /// Fails when the files name several.
    pub fn is_one(&self) -> Result<(), String> {
        let mut patients = HashSet::new();
        for study in &self.of {
            let row = self.library.separate_study(*study);
            let row = row.map_err(|e| e.to_string())?;
            patients.insert(row.ok_or_else(gone)?.patient_in_files);
        }
        match patients.len() {
            0 | 1 => Ok(()),
            _ => Err(
                "the files name two patients, or one with different names, IDs or birth \
                      dates, and these must not come into one series"
                    .into(),
            ),
        }
    }
}

/// Fails when the files of these series name several patients. For pictures that are made of the
/// pixels of all of them.
pub fn one_patient(
    library: &Library,
    series: impl IntoIterator<Item = Option<SeriesId>>,
) -> Result<(), String> {
    let mut patients = Patients {
        library,
        studies: Arc::default(),
        of: HashSet::new(),
    };
    for series in series.into_iter().flatten() {
        patients.add_series(series)?;
    }
    patients.is_one()
}

/// Each file with the image that it was made of first.
fn write(
    order: &Order,
    series: &str,
    folder: &Path,
    library: &Library,
    shared: &Shared,
) -> Result<Vec<(PathBuf, ImageId)>, String> {
    let failed = |e: std::io::Error| match e.kind() {
        std::io::ErrorKind::StorageFull => "the disk is full".to_owned(),
        kind => format!("the files cannot be written: {kind}"),
    };
    std::fs::create_dir_all(folder).map_err(failed)?;
    let source = films::source();
    // A mask, and the images of a slab, are needed more than once.
    let kept = Images::default();
    let other = match order.view.as_ref().and_then(|v| v.made.other()) {
        Some((series, wanted)) => {
            let stop = || shared.stop.load(Ordering::Acquire);
            Others::read(library, series, wanted, &kept, &stop)?
        }
        None => Others::default(),
    };
    let mut made_of = MadeOf::default();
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
        let mut sources = vec![place.source.clone()];
        let mut by_hand = false;
        let loaded = match &order.view {
            None => {
                let loaded = source.decode(&place.source, &CancelToken::default());
                let loaded = loaded.map_err(|_| unread(()))?;
                match &order.grown {
                    None => loaded,
                    Some(grown) => {
                        by_hand = loaded.header.changed;
                        let (width, height) = (loaded.header.width, loaded.header.height);
                        with_values(loaded, grown.changes(&place.source, width, height))
                    }
                }
            }
            Some(view) => {
                let at = view.images.get(i).copied().unwrap_or(usize::MAX);
                sources = view.made.sources(at);
                let loaded = view.made.make(&kept, at, &CancelToken::default());
                let loaded = match loaded.map_err(|e| e.to_string()) {
                    Err(e) if order.places.len() > 1 && e.contains(BEYOND) => {
                        shared.done.fetch_add(1, Ordering::Relaxed);
                        continue;
                    }
                    loaded => loaded.map_err(|e| format!("image {} cannot be made: {e}", i + 1))?,
                };
                sources.extend(other.beside(loaded.header.geometry.as_ref()));
                loaded
            }
        };
        let about: Vec<_> = sources.iter().map(|s| made_of.about(s)).collect();
        let named = names_in_pixels(about.iter().map(|a| a.named.as_deref()));
        let items = about.into_iter().filter_map(|a| a.item);
        let name = folder.join(format!("{i:05}.dcm"));
        let one = One {
            file,
            loaded: &loaded,
            frame: place.source.frame,
            title: &order.title,
            series,
            number: files.len() as u32 + 1,
            view: order.view.as_ref(),
            grown: order.grown.as_ref().map(|g| (g, by_hand)),
            made_of: items.collect(),
            named,
        };
        std::fs::write(&name, one.bytes()?).map_err(failed)?;
        files.push((name, place.image));
        shared.done.fetch_add(1, Ordering::Relaxed);
    }
    if files.is_empty() {
        return Err(BEYOND.trim_end_matches('.').to_owned());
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
    view: Option<&'a View>,
    /// And whether values were changed by hand before.
    grown: Option<(&'a Grown, bool)>,
    /// Items for the images that it was made of.
    made_of: Vec<InMemDicomObject>,
    /// Burned In Annotation of all of them.
    named: Option<&'static str>,
}

/// The slices of another series whose values are in the images.
#[derive(Default)]
pub struct Others {
    slices: Vec<(FrameRef, PlaneGeometry)>,
    /// From one to the next, mm.
    step: f64,
    moved: [f64; 3],
}

impl Others {
    /// `stop` says that nobody wants it any more.
    pub fn read(
        library: &Library,
        series: SeriesId,
        wanted: &Wanted,
        source: &dyn FrameSource,
        stop: &dyn Fn() -> bool,
    ) -> Result<Self, String> {
        let entries = library.frame_entries(series).map_err(|e| e.to_string())?;
        let mut slices = Vec::with_capacity(entries.len());
        for entry in entries {
            if stop() {
                return Err("it was cancelled".into());
            }
            let header = source.header(&entry.source);
            let header = header.map_err(|_| "an image of the other series cannot be read")?;
            slices.extend(header.geometry.map(|g| (entry.source, g)));
        }
        let grid = wanted.volume.grid();
        Ok(Self {
            slices,
            step: grid.voxel_size_along(grid.first_slice().normal()),
            moved: wanted.moved_by().unwrap_or_default(),
        })
    }

    /// Values between two slices are made of both.
    pub fn beside(&self, plane: Option<&PlaneGeometry>) -> Vec<FrameRef> {
        let Some(plane) = plane else {
            return Vec::new();
        };
        let normal = plane.normal();
        let away = |other: &PlaneGeometry| {
            let way = std::array::from_fn(|i| other.origin[i] + self.moved[i] - plane.origin[i]);
            dot(way, normal).abs()
        };
        let near = self
            .slices
            .iter()
            .filter(|s| away(&s.1) < self.step * 0.999);
        near.map(|s| s.0.clone()).collect()
    }
}

/// What the files are called in DICOM. A mask is asked for with every image.
#[derive(Default)]
pub struct MadeOf(HashMap<FrameRef, About>);

#[derive(Clone, Default)]
pub struct About {
    pub item: Option<InMemDicomObject>,
    /// Its Burned In Annotation.
    pub named: Option<String>,
}

impl MadeOf {
    pub fn about(&mut self, source: &FrameRef) -> About {
        let known = self.0.entry(source.clone());
        known.or_insert_with(|| about(source)).clone()
    }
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

/// Where it is in the patient, and how large its pixels are, as the original file says.
pub fn place(file: &DicomFile, frame: u32, obj: &mut InMemDicomObject) -> Result<(), String> {
    place_with(file, frame, |plane, thickness| (*plane, thickness), obj)
}

/// As [`place`], with another plane and thickness than those of the file.
fn place_with(
    file: &DicomFile,
    frame: u32,
    placed: impl FnOnce(&PlaneGeometry, Option<f64>) -> (PlaneGeometry, Option<f64>),
    obj: &mut InMemDicomObject,
) -> Result<(), String> {
    let info = file.frame_info(frame);
    let info = info.map_err(|_| "a file cannot be read")?;
    let meta = file.metadata();
    let spacing = info
        .spacing
        .map(|s| (s.source, decimals(&[s.row, s.column])));
    if let Ok(plane) = &info.geometry {
        let (plane, thickness) = placed(plane, info.slice_thickness);
        let directions = [plane.row_dir, plane.col_dir].concat();
        for (tag, values) in [
            (tags::IMAGE_POSITION_PATIENT, plane.origin.as_slice()),
            (tags::IMAGE_ORIENTATION_PATIENT, &directions),
            (tags::PIXEL_SPACING, &[plane.row_spacing, plane.col_spacing]),
        ] {
            put(obj, tag, VR::DS, decimals(values).into());
        }
        let thickness = thickness.map(decimal);
        let thickness = thickness.map_or(PrimitiveValue::Empty, Into::into);
        put(obj, tags::SLICE_THICKNESS, VR::DS, thickness);
        let frame = meta.frame_of_reference_uid.clone();
        if let Some(uid) = frame {
            put(obj, tags::FRAME_OF_REFERENCE_UID, VR::UI, uid.into());
            let sides = reference_indicator(file);
            put(obj, tags::POSITION_REFERENCE_INDICATOR, VR::LO, sides);
        }
        return Ok(());
    }
    // Has to be there where no other element tells the directions.
    let sides = patient_orientation(file, frame);
    put(obj, tags::PATIENT_ORIENTATION, VR::CS, sides);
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
        // As it was on the screen. A table of the file is not in the new one.
        let shown = self.view.and_then(|v| v.window);
        let shown = shown.filter(|w| w.function != VoiFunction::Lut);
        let (window, function) = match shown {
            Some(w) => (Some(w.window), w.function),
            None => (frame.default_window, frame.voi_function),
        };
        if let Some(window) = window {
            for (tag, value) in [
                (tags::WINDOW_CENTER, window.center),
                (tags::WINDOW_WIDTH, window.width),
            ] {
                put(obj_, tag, VR::DS, decimal(value * factor).into());
            }
            let function = match function {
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
        let mut what = header.done_to_it();
        if let Some((grown, by_hand)) = self.grown {
            if by_hand {
                what.push("Pixel values changed by hand before".into());
            }
            what.push(grown.text());
        } else if header.changed {
            what.push("Pixel values changed by hand".into());
        } else if what.is_empty() {
            what.push(match self.view {
                None => "Pixel values of this image as they were, in a series with values \
                         changed by hand"
                    .into(),
                Some(_) => "This image as it was, in a series with changed ones".into(),
            });
        }
        let mut derivation = format!("Not for diagnostic use. {}.{more}", what.join(". "));
        if header.by_hand {
            derivation += SIZE;
        }
        if !self.loaded.overlays.is_empty() || self.loaded.overlay_error.is_some() {
            derivation += " The overlays of the original file are not in this one.";
        }
        if header.shutter.is_some() || header.shutter_fault {
            derivation += " The shutter of the original file is not in this one.";
        }
        let title = match self.view {
            None if self.grown.is_some() => format!("Region growing: {}", self.title),
            None => format!("{PREFIX}{}", self.title),
            // Both have some room, and more where the other one is short.
            Some(view) => {
                let (name, title) = (view.made.name(), self.title.trim());
                let room = 64 - SAFETY.len() - 3;
                let title: String = title
                    .chars()
                    .take(room - name.chars().count().min(26))
                    .collect();
                let name: String = name.chars().take(room - title.chars().count()).collect();
                format!("{}: {title}", name.trim())
            }
        };
        let title: String = title.chars().take(64 - SAFETY.len() - 1).collect();
        let words = Words {
            series: self.series,
            series_number: match self.view {
                None if self.grown.is_some() => OF_REGION,
                None => NUMBER,
                Some(_) => OF_VIEW,
            },
            description: &format!("{} {SAFETY}", title.trim()),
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
        let placed = |plane: &_, thickness| self.placed(plane, thickness);
        place_with(self.file, self.frame, placed, out)?;
        // A view can show images of several moments.
        if self.view.is_none() {
            moment(self.file, header, out);
        }
        self.made_of(out);
        put_named(out, self.named);
        Ok((obj, instance))
    }

    /// A view can have moved it. A thick slab is in the middle between its first and last image.
    fn placed(&self, file: &PlaneGeometry, thickness: Option<f64>) -> (PlaneGeometry, Option<f64>) {
        let header = &self.loaded.header;
        let moved = header.edits.as_ref().and_then(|e| e.moved);
        let mut plane = moved_plane(file, moved.unwrap_or_default());
        let Some(slab) = header.slab.as_ref().filter(|s| s.images > 1) else {
            return (plane, thickness);
        };
        if let Some(last) = &slab.last {
            for (at, to) in plane.origin.iter_mut().zip(last.origin) {
                *at += (to - *at) / 2.0;
            }
        }
        (plane, slab.thickness)
    }

    /// The images that it was made of.
    fn made_of(&self, obj: &mut InMemDicomObject) {
        if !self.made_of.is_empty() {
            let items = DataSetSequence::from(self.made_of.clone());
            obj.put(DataElement::new(tags::SOURCE_IMAGE_SEQUENCE, VR::SQ, items));
        }
    }
}

/// When it was acquired, as the original file says, so that the phases of a series in time are
/// known in the new one as well.
fn moment(file: &DicomFile, header: &FrameHeader, obj: &mut InMemDicomObject) {
    let is = &header.acquisition;
    for (tag, value) in [
        (tags::TRIGGER_TIME, is.trigger_time_ms),
        (tags::FRAME_REFERENCE_TIME, is.frame_reference_time_ms),
    ] {
        if let Some(value) = value {
            put(obj, tag, VR::DS, decimal(value).into());
        }
    }
    let position = is
        .temporal_position_identifier
        .or(is.temporal_position_index);
    for (tag, value) in [
        (tags::TEMPORAL_POSITION_IDENTIFIER, position),
        (tags::ACQUISITION_NUMBER, is.acquisition_number),
    ] {
        if let Some(value) = value {
            put(obj, tag, VR::IS, value.to_string().into());
        }
    }
    if let Some(percent) = is.cardiac_phase_percent {
        let tag = tags::NOMINAL_PERCENTAGE_OF_CARDIAC_PHASE;
        put(obj, tag, VR::FD, percent.into());
    }
    for (tag, vr) in [
        (tags::ACQUISITION_DATE, VR::DA),
        (tags::ACQUISITION_TIME, VR::TM),
    ] {
        if let Some(value) = text_of(file, tag) {
            put(obj, tag, vr, value.into());
        }
    }
}

/// An image with other pixel values.
fn with_values(loaded: LoadedFrame, changes: Vec<ValueChange>) -> LoadedFrame {
    let values = changes.into();
    let adjustment = Adjustment {
        spacing: None,
        values,
    };
    adjustment.apply(loaded)
}

fn about(source: &FrameRef) -> About {
    let Ok(file) = DicomFile::open(&source.path) else {
        return About::default();
    };
    About {
        item: item(&file, source.frame),
        named: text_of(&file, tags::BURNED_IN_ANNOTATION),
    }
}

fn item(file: &DicomFile, frame: u32) -> Option<InMemDicomObject> {
    let meta = file.metadata();
    let (class, uid) = (
        meta.sop_class_uid.as_ref()?,
        meta.sop_instance_uid.as_ref()?,
    );
    let mut item = InMemDicomObject::new_empty();
    let class = PrimitiveValue::from(class.as_str());
    put(&mut item, tags::REFERENCED_SOP_CLASS_UID, VR::UI, class);
    let uid = PrimitiveValue::from(uid.as_str());
    put(&mut item, tags::REFERENCED_SOP_INSTANCE_UID, VR::UI, uid);
    if file.data_set().get(tags::NUMBER_OF_FRAMES).is_some() {
        let frame = (frame + 1).to_string();
        let tag = tags::REFERENCED_FRAME_NUMBER;
        put(&mut item, tag, VR::IS, frame.into());
    }
    Some(item)
}

pub fn put(obj: &mut InMemDicomObject, tag: Tag, vr: VR, value: PrimitiveValue) {
    obj.put(DataElement::new(tag, vr, value));
}

pub fn samples(obj: &mut InMemDicomObject, samples: u16, bits: u16) {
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
