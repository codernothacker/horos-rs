//! Where frames come from: the [`FrameSource`] trait and its DICOM implementation.

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use viewer_dicom_core::dicom_object::Tag;
use viewer_dicom_core::{
    Cover, DicomFile, ImageSides, Overlay, Shutter, ShutterShape, SpacingSource, SuvBasis,
    VoiLutFunction,
};
use viewer_types::{Frame, FrameRef, Pixels, PlaneGeometry, VoiFunction, Window};

use crate::acquisition::AcquisitionInfo;
use crate::cine::CineTiming;
use crate::edits::Edits;
use crate::slab::SlabFacts;
use crate::viewport::{WindowPreset, Windowing};

/// Files whose parsed header is kept.
const OPEN_FILES: usize = 8;

/// What the numbers in a grey frame mean.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum PixelUnit {
    Hounsfield,
    /// Standardised uptake value by body weight, g/ml.
    SuvBodyWeight,
    /// As named in the file, for example `Bq/ml`, `OD` or `MGML`.
    Other(String),
    /// Stored values without a stated unit.
    #[default]
    Unspecified,
}

impl PixelUnit {
    /// Text to show after a value; empty when there is no unit.
    pub fn label(&self) -> &str {
        match self {
            Self::Hounsfield => "HU",
            Self::SuvBodyWeight => "SUV",
            Self::Other(name) => name,
            Self::Unspecified => "",
        }
    }
}

/// Header fields shared by all frames of a file. `None` when absent or empty.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FileHeader {
    pub study_uid: Option<String>,
    pub series_uid: Option<String>,
    pub instance_uid: Option<String>,
    pub frame_of_reference_uid: Option<String>,
    pub modality: Option<String>,
    /// DICOM PN value, components separated by `^`.
    pub patient_name: Option<String>,
    pub patient_id: Option<String>,
    /// DICOM DA value.
    pub patient_birth_date: Option<String>,
    pub patient_sex: Option<String>,
    pub accession_number: Option<String>,
    pub study_date: Option<String>,
    pub study_time: Option<String>,
    pub study_description: Option<String>,
    pub series_description: Option<String>,
    pub series_number: Option<i32>,
    pub instance_number: Option<i32>,
    pub frame_count: u32,
    pub cine: CineTiming,
    /// The frames are one compressed film. Their number is what the file says, and the film
    /// can have another one.
    pub video: bool,
    /// `L`, `R` or `B` for both sides, and how a projection was taken.
    pub laterality: Option<char>,
    pub projection: Option<String>,
    /// Position and direction are only a guess, as in images made of raw data.
    pub sides_unknown: bool,
    /// Compression has lost something, at some time.
    pub lossy: bool,
    pub lossy_ratio: Option<f64>,
}

/// Everything known about one frame without decoding it.
#[derive(Clone, Debug, PartialEq)]
pub struct FrameHeader {
    pub file: Arc<FileHeader>,
    /// Zero-based index in the file.
    pub frame: u32,
    pub width: u32,
    pub height: u32,
    pub geometry: Option<PlaneGeometry>,
    /// Which way the edges point, also without a position. See [`crate::header_edge_labels`].
    pub sides: Option<ImageSides>,
    /// `[between columns, between rows]` in mm.
    pub pixel_spacing: Option<[f64; 2]>,
    /// The spacing was measured at the detector, so lengths in the patient are smaller.
    pub spacing_at_detector: bool,
    /// Row spacing / column spacing. From Pixel Aspect Ratio when there is no spacing.
    pub pixel_aspect: f64,
    pub slice_thickness: Option<f64>,
    /// Slice Location of the file, used only when `geometry` is absent.
    pub slice_location: Option<f64>,
    /// Unit of the pixel values as [`FrameSource::decode`] returns them.
    pub unit: PixelUnit,
    /// Factor from the returned pixel values to SUVbw, when it is known. It is 1 when they
    /// are SUV already.
    pub suv_factor: Option<f64>,
    /// Of a PET: why there is no factor.
    pub suv_fault: Option<Arc<str>>,
    /// Windows of the file, in the unit of the returned pixel values.
    pub presets: Vec<WindowPreset>,
    /// The pixels are decoded to colour.
    pub color: bool,
    /// What the file wants to be covered. The values below it are as in the file.
    pub shutter: Option<Arc<Shutter>>,
    /// It has one that cannot be used.
    pub shutter_fault: bool,
    pub acquisition: AcquisitionInfo,
    /// Several images were made into this one. Never set by a [`FrameSource`].
    pub slab: Option<SlabFacts>,
    /// What the user has done to it. Never set by a [`FrameSource`].
    pub edits: Option<Arc<Edits>>,
    /// Another series is in its pixels. Never set by a [`FrameSource`].
    pub joined: Option<Joined>,
    /// The spacing was calibrated by hand. Everything that uses it has to say so.
    pub by_hand: bool,
    /// Pixel values were changed by hand. The image and all that is made of it have to say so.
    pub changed: bool,
}

/// How another series is in the pixels of an image.
#[derive(Clone, Debug, PartialEq)]
pub struct Joined {
    pub how: JoinedHow,
    /// As it is written on the image, in one or more lines.
    pub words: Arc<str>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JoinedHow {
    /// Its colours lie over those of the image.
    Flattened,
    /// It is taken off.
    Less,
    /// Only what lies between limits is left of the difference.
    LessWithinLimits,
    /// The image is multiplied by it.
    Times,
    /// It is one of the three colours of the image.
    Colour,
    /// The image itself was computed, as a plane through a volume or a picture of one. The
    /// words say what it is, and there may be one series in it or two.
    Computed,
}

impl Default for FrameHeader {
    fn default() -> Self {
        Self {
            file: Arc::default(),
            frame: 0,
            width: 0,
            height: 0,
            geometry: None,
            sides: None,
            pixel_spacing: None,
            spacing_at_detector: false,
            pixel_aspect: 1.0,
            slice_thickness: None,
            slice_location: None,
            unit: PixelUnit::Unspecified,
            suv_factor: None,
            suv_fault: None,
            presets: Vec::new(),
            color: false,
            shutter: None,
            shutter_fault: false,
            acquisition: AcquisitionInfo::default(),
            slab: None,
            edits: None,
            joined: None,
            by_hand: false,
            changed: false,
        }
    }
}

/// What the stream of a film says about itself. The file header can say something else.
#[derive(Clone, Debug, PartialEq)]
pub struct FilmFacts {
    pub frames: u32,
    /// Frames in a second, `None` for a single one.
    pub rate: Option<f64>,
    /// Faults that the user has to know about, in whole sentences.
    pub notes: Vec<String>,
}

/// One decoded frame with its header.
#[derive(Clone, Debug)]
pub struct LoadedFrame {
    pub frame: Frame,
    pub header: Arc<FrameHeader>,
    /// Smallest and largest finite value. `None` for colour. `[0, 0]` when a grey frame has
    /// no finite value.
    pub range: Option<[f32; 2]>,
    /// What to show at first when the file names no window, see [`crate::usual_range`].
    pub usual: Option<[f64; 2]>,
    /// Some pixel values are not whole numbers.
    pub fractional: bool,
    /// Overlay planes of the file. They are not in the pixels.
    pub overlays: Vec<Overlay>,
    /// The file has overlays that cannot be read. The image itself is fine.
    pub overlay_error: Option<String>,
    /// The film that it is a part of.
    pub film: Option<Arc<FilmFacts>>,
    /// The image as it was before the user changed its pixels, see [`crate::Edits`]. This is
    /// what ROIs measure.
    pub before: Option<Arc<LoadedFrame>>,
}

impl LoadedFrame {
    /// Scans the pixels once for `range` and `fractional`.
    pub fn new(frame: Frame, header: Arc<FrameHeader>) -> Self {
        let (mut range, mut usual, mut fractional) = (None, None, false);
        if let Pixels::Gray(values) = &frame.pixels {
            let (mut min, mut max) = (f32::INFINITY, f32::NEG_INFINITY);
            for v in values.iter().copied().filter(|v| v.is_finite()) {
                min = min.min(v);
                max = max.max(v);
                fractional |= v.trunc() != v;
            }
            let all = if min <= max { [min, max] } else { [0.0; 2] };
            range = Some(all);
            if frame.default_window.is_none() {
                usual = Some(crate::usual::of_frame(values, all, &header));
            }
        }
        Self {
            // SUV stays fractional on a slice that happens to hold whole numbers only.
            fractional: fractional || (range.is_some() && header.unit == PixelUnit::SuvBodyWeight),
            frame,
            header,
            range,
            usual,
            overlays: Vec::new(),
            overlay_error: None,
            film: None,
            before: None,
        }
    }

    /// Memory held by the pixels and the overlays.
    pub fn bytes(&self) -> usize {
        let pixels = match &self.frame.pixels {
            Pixels::Gray(v) => size_of_val::<[f32]>(v),
            Pixels::Rgba8(v) => v.len(),
        };
        pixels + self.overlays.iter().map(|o| o.mask.len()).sum::<usize>()
    }

    /// The overlays as one image of a single colour, transparent where they are empty. Each of
    /// its pixels stands for `reduce` x `reduce` pixels of the frame and is set when one of
    /// them is, so that thin lines survive when the frame is shown small. Pixel `p` of the
    /// frame is `(p + 0.5) / reduce - 0.5` here. What lies outside the frame is left out.
    /// `None` when nothing is set.
    pub fn overlay_image(&self, reduce: u32, color: [u8; 3]) -> Option<Frame> {
        let reduce = reduce.max(1);
        let [width, height] = [self.frame.width, self.frame.height].map(|n| n.div_ceil(reduce));
        let mut any = false;
        let [r, g, b] = color;
        // The colour is everywhere, so that smoothing changes the opacity only.
        let mut pixels = [r, g, b, 0].repeat(width as usize * height as usize);
        for o in &self.overlays {
            for (i, _) in o.mask.iter().enumerate().filter(|(_, on)| **on != 0) {
                let (x, y) = (i % o.width as usize, i / o.width as usize);
                let x = i64::from(o.origin_column) + x as i64;
                let y = i64::from(o.origin_row) + y as i64;
                let inside = (0..i64::from(self.frame.width)).contains(&x)
                    && (0..i64::from(self.frame.height)).contains(&y);
                if inside {
                    let (x, y) = (x as usize / reduce as usize, y as usize / reduce as usize);
                    pixels[(y * width as usize + x) * 4 + 3] = 255;
                    any = true;
                }
            }
        }
        any.then(|| Frame {
            width,
            height,
            pixels: Pixels::Rgba8(pixels.into()),
            inverted: false,
            geometry: None,
            pixel_spacing: None,
            default_window: None,
            voi_function: VoiFunction::Linear,
            voi_lut: None,
        })
    }
}

/// Why a frame could not be loaded.
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
#[non_exhaustive]
pub enum LoadError {
    #[error("{0}")]
    Decode(Arc<str>),
    #[error("the decoder failed unexpectedly")]
    Panicked,
    /// The work was given up because nobody needs the frame any more. Never stored.
    #[error("cancelled")]
    Cancelled,
}

impl LoadError {
    pub fn decode(message: impl std::fmt::Display) -> Self {
        Self::Decode(message.to_string().into())
    }
}

/// Tells a decoder that its result is no longer needed.
#[derive(Clone, Debug, Default)]
pub struct CancelToken(Arc<AtomicBool>);

impl CancelToken {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }

    /// `Err(LoadError::Cancelled)` once cancelled, for use with `?` between steps.
    pub fn check(&self) -> Result<(), LoadError> {
        if self.is_cancelled() {
            Err(LoadError::Cancelled)
        } else {
            Ok(())
        }
    }
}

/// Makes an image out of those of files, for example one less a mask. For all that has to show
/// it as the viewer does: paper, movies, new files.
pub trait FrameMaker: fmt::Debug + Send + Sync {
    /// Fails when the files are not those any more that it was made for. May block.
    fn make(&self, files: &dyn FrameSource, cancel: &CancelToken)
    -> Result<LoadedFrame, LoadError>;
}

/// Reads frames. Called on worker threads only, several at a time, and may block.
pub trait FrameSource: Send + Sync + 'static {
    fn header(&self, frame: &FrameRef) -> Result<FrameHeader, LoadError>;

    /// Long work should call [`CancelToken::check`] between steps.
    fn decode(&self, frame: &FrameRef, cancel: &CancelToken) -> Result<LoadedFrame, LoadError>;
}

struct OpenFile {
    file: DicomFile,
    header: Arc<FileHeader>,
    /// Factor to SUVbw, and whether the values are SUVbw already.
    suv: Option<(f64, bool)>,
    suv_fault: Option<Arc<str>>,
}

type Opening = Arc<OnceLock<Result<Arc<OpenFile>, LoadError>>>;

/// DICOM files on disk. Keeps the parsed headers of the last few files, so that the frames
/// of a multi-frame file do not each parse it again.
#[derive(Default)]
pub struct DicomSource {
    convert_suv: bool,
    /// Most recently used last.
    files: Mutex<Vec<(PathBuf, Opening)>>,
}

impl DicomSource {
    /// With `convert_suv`, PET values that can be converted are returned as SUVbw, and their
    /// windows with them. PET values that cannot be converted keep the unit of the file.
    pub fn new(convert_suv: bool) -> Self {
        Self {
            convert_suv,
            files: Mutex::default(),
        }
    }

    fn open(&self, path: &Path) -> Result<Arc<OpenFile>, LoadError> {
        let opening = {
            let mut files = self.files.lock().unwrap_or_else(PoisonError::into_inner);
            let entry = match files.iter().position(|(p, _)| p == path) {
                Some(i) => files.remove(i),
                None => (path.to_owned(), Opening::default()),
            };
            files.push(entry.clone());
            if files.len() > OPEN_FILES {
                files.remove(0);
            }
            entry.1
        };
        // Parsed once, while others who want the same file wait. The list is not locked, so
        // a slow disk holds up only the workers that need it.
        let result = opening.get_or_init(|| {
            DicomFile::open(path)
                .map(|file| Arc::new(OpenFile::new(file)))
                .map_err(LoadError::decode)
        });
        if result.is_err() {
            self.forget(path);
        }
        result.clone()
    }

    /// The next attempt reads the file again.
    fn forget(&self, path: &Path) {
        let mut files = self.files.lock().unwrap_or_else(PoisonError::into_inner);
        files.retain(|(p, _)| p != path);
    }

    /// The factor to apply to the pixel values, when they are to be shown as SUV.
    fn conversion(&self, open: &OpenFile) -> Option<f64> {
        open.suv
            .filter(|(_, already)| *already || self.convert_suv)
            .map(|(factor, _)| factor)
    }

    /// The first frame of a file that is not on the disk.
    pub fn decode_bytes(&self, bytes: Vec<u8>) -> Result<LoadedFrame, LoadError> {
        let file = DicomFile::from_bytes(bytes).map_err(LoadError::decode)?;
        self.load(&OpenFile::new(file), 0, &CancelToken::default())
    }

    fn load(
        &self,
        open: &OpenFile,
        frame: u32,
        cancel: &CancelToken,
    ) -> Result<LoadedFrame, LoadError> {
        let header = self.frame_header(open, frame)?;
        cancel.check()?;
        let mut decoded = open.file.decode_frame(frame).map_err(LoadError::decode)?;
        cancel.check()?;
        if let (Some(factor), Pixels::Gray(values)) = (self.conversion(open), &decoded.pixels) {
            if factor != 1.0 {
                let scale = |v: &f32| (f64::from(*v) * factor) as f32;
                decoded.pixels = Pixels::Gray(values.iter().map(scale).collect());
            }
            decoded.default_window = decoded
                .default_window
                .map(|w| suv_window(w, decoded.voi_function, factor).window);
            decoded.voi_function = VoiFunction::LinearExact;
            // Its input is the stored unit, not SUV.
            decoded.voi_lut = None;
        }
        let mut loaded = LoadedFrame::new(decoded, Arc::new(header));
        match open.file.overlays(frame) {
            Ok(mut overlays) => {
                let shutter = loaded.header.shutter.as_ref();
                let shapes = shutter.map_or(&[][..], |s| &s.shapes);
                // This one is no drawing.
                let is_shutter = |o: &Overlay| {
                    let same = |s: &_| matches!(s, ShutterShape::Bitmap(b) if b.group == o.group);
                    shapes.iter().any(same)
                };
                overlays.retain(|o| !is_shutter(o));
                loaded.overlays = overlays;
            }
            Err(e) => loaded.overlay_error = Some(e.to_string()),
        }
        Ok(loaded)
    }

    fn frame_header(&self, open: &OpenFile, frame: u32) -> Result<FrameHeader, LoadError> {
        let info = open.file.frame_info(frame).map_err(LoadError::decode)?;
        let image = open.file.image().map_err(LoadError::decode)?;
        let conversion = self.conversion(open);
        let (window, function) = match info.voi_function {
            VoiLutFunction::Supported(f) => (info.window, f),
            VoiLutFunction::Unsupported(_) => (None, VoiFunction::Linear),
        };
        let mut presets = Vec::new();
        if let Some(first) = window {
            presets = open.windows();
            // Windows in functional groups are not among those of the file.
            if presets.first().map(WindowPreset::window) != Some(first) {
                presets.insert(
                    0,
                    WindowPreset {
                        name: "File".into(),
                        center: first.center,
                        width: first.width,
                    },
                );
            }
        }
        if let Some(factor) = conversion {
            for p in &mut presets {
                let w = suv_window(p.window(), function, factor).window;
                (p.center, p.width) = (w.center, w.width);
            }
        }
        let aspect = open.numbers(Tag(0x0028, 0x0034));
        let pixel_aspect = match (info.spacing, aspect.as_slice()) {
            (Some(s), _) => s.row / s.column,
            (None, [v, h]) if *v > 0.0 && *h > 0.0 => v / h,
            _ => 1.0,
        };
        let shutter = open.file.shutter(frame).map(|s| {
            let fits = |s: &Shutter| Cover::fault(s, [image.columns, image.rows], pixel_aspect);
            match s {
                Some(s) if fits(&s).is_some() => (None, true),
                s => (s.map(Arc::new), false),
            }
        });
        let (shutter, shutter_fault) = shutter.unwrap_or((None, true));
        Ok(FrameHeader {
            file: Arc::clone(&open.header),
            frame,
            width: image.columns,
            height: image.rows,
            geometry: info.geometry.ok(),
            sides: info.sides,
            pixel_spacing: info.spacing.map(|s| [s.column, s.row]),
            spacing_at_detector: info
                .spacing
                .is_some_and(|s| s.source == SpacingSource::ImagerPixelSpacing),
            pixel_aspect,
            slice_thickness: info.slice_thickness.filter(|t| *t > 0.0),
            slice_location: open.numbers(Tag(0x0020, 0x1041)).first().copied(),
            unit: match conversion {
                Some(_) => PixelUnit::SuvBodyWeight,
                None => open.unit(info.rescale.kind.as_deref()),
            },
            suv_factor: match conversion {
                Some(_) => Some(1.0),
                None => open.suv.map(|(factor, _)| factor),
            },
            suv_fault: open.suv_fault.clone(),
            presets,
            color: image.photometric.is_color(),
            shutter,
            shutter_fault,
            acquisition: AcquisitionInfo::read(open.file.data_set(), frame),
            slab: None,
            edits: None,
            joined: None,
            by_hand: false,
            changed: false,
        })
    }
}

impl FrameSource for DicomSource {
    fn header(&self, frame: &FrameRef) -> Result<FrameHeader, LoadError> {
        let open = self.open(&frame.path)?;
        self.frame_header(&open, frame.frame)
    }

    fn decode(&self, frame: &FrameRef, cancel: &CancelToken) -> Result<LoadedFrame, LoadError> {
        cancel.check()?;
        let open = self.open(&frame.path)?;
        let loaded = self.load(&open, frame.frame, cancel);
        if matches!(loaded, Err(LoadError::Decode(_))) {
            // The file may have been replaced since its header was read.
            self.forget(&frame.path);
        }
        loaded
    }
}

/// The same window for values multiplied by `factor`. SUV needs LINEAR_EXACT, because LINEAR
/// loses a whole unit of the width.
fn suv_window(window: Window, function: VoiFunction, factor: f64) -> Windowing {
    let exact = Windowing { window, function }.to_exact();
    Windowing {
        window: Window {
            center: exact.window.center * factor,
            width: exact.window.width * factor,
        },
        ..exact
    }
}

impl OpenFile {
    fn new(file: DicomFile) -> Self {
        let m = file.metadata();
        let suv = (m.modality.as_deref() == Some("PT")).then(|| file.suv_factor());
        let (suv, suv_fault) = match suv {
            None => (None, None),
            Some(Ok(s)) => (Some((s.factor, s.basis == SuvBasis::AlreadySuv)), None),
            Some(Err(e)) => (None, Some(e.to_string().into())),
        };
        let mut open = Self {
            header: Arc::new(FileHeader {
                study_uid: m.study_instance_uid.clone(),
                series_uid: m.series_instance_uid.clone(),
                instance_uid: m.sop_instance_uid.clone(),
                frame_of_reference_uid: m.frame_of_reference_uid.clone(),
                modality: m.modality.clone(),
                patient_name: m.patient_name.clone(),
                patient_id: m.patient_id.clone(),
                patient_birth_date: m.patient_birth_date.clone(),
                patient_sex: m.patient_sex.clone(),
                accession_number: m.accession_number.clone(),
                study_date: m.study_date.clone(),
                study_time: m.study_time.clone(),
                study_description: m.study_description.clone(),
                series_description: m.series_description.clone(),
                series_number: m.series_number,
                instance_number: m.instance_number,
                frame_count: file.frame_count(),
                cine: CineTiming::default(),
                video: viewer_dicom_core::is_video(&m.transfer_syntax_uid),
                laterality: m.laterality,
                sides_unknown: viewer_dicom_core::sides_are_unknown(&file),
                projection: m.projection.clone(),
                lossy: m.lossy,
                lossy_ratio: m.lossy_ratio,
            }),
            suv,
            suv_fault,
            file,
        };
        let cine = open.cine();
        if let Some(header) = Arc::get_mut(&mut open.header) {
            header.cine = cine;
        }
        open
    }

    /// Finite values of a top-level attribute; empty when absent or unreadable.
    fn numbers(&self, tag: Tag) -> Vec<f64> {
        let values = self.file.data_set().get(tag);
        let mut values = values
            .and_then(|e| e.to_multi_float64().ok())
            .unwrap_or_default();
        if values.iter().any(|v| !v.is_finite()) {
            values.clear();
        }
        values
    }

    fn text(&self, tag: Tag) -> Option<String> {
        let value = self.file.data_set().get(tag)?.to_str().ok()?;
        let value = value.trim_matches(['\0', ' ']);
        (!value.is_empty()).then(|| value.to_owned())
    }

    fn windows(&self) -> Vec<WindowPreset> {
        let names = self.text(Tag(0x0028, 0x1055)).unwrap_or_default();
        let mut names = names.split('\\');
        self.numbers(Tag(0x0028, 0x1050))
            .into_iter()
            .zip(self.numbers(Tag(0x0028, 0x1051)))
            .enumerate()
            .map(|(i, (center, width))| WindowPreset {
                name: match names.next().map(str::trim) {
                    Some(name) if !name.is_empty() => name.to_owned(),
                    _ => format!("File {}", i + 1),
                },
                center,
                width,
            })
            .filter(|p| p.width > 0.0)
            .collect()
    }

    fn cine(&self) -> CineTiming {
        let first = |tag| self.numbers(tag).first().copied().filter(|v| *v > 0.0);
        let per_second = |milliseconds: f64| 1000.0 / milliseconds;
        let vector = || {
            // The first entry is the time before the first frame, always 0.
            let times = self.numbers(Tag(0x0018, 0x1065));
            let steps = times.get(1..)?;
            let mean = steps.iter().sum::<f64>() / steps.len() as f64;
            (mean.is_finite() && mean > 0.0).then_some(mean)
        };
        CineTiming {
            rate: first(Tag(0x0008, 0x2144))
                .or_else(|| first(Tag(0x0018, 0x0040)))
                .or_else(|| first(Tag(0x0018, 0x1063)).map(per_second))
                .or_else(|| vector().map(per_second)),
            bounce: first(Tag(0x0018, 0x1244)) == Some(1.0),
        }
    }

    fn unit(&self, rescale_type: Option<&str>) -> PixelUnit {
        let m = self.file.metadata();
        let modality = m.modality.as_deref();
        if modality == Some("PT")
            && let Some(units) = m.units.as_deref()
        {
            return PixelUnit::Other(match units {
                "BQML" => "Bq/ml".into(),
                "CNTS" => "counts".into(),
                other => other.into(),
            });
        }
        let lut_type;
        let kind = if m.has_modality_lut {
            lut_type = self
                .file
                .data_set()
                .get(Tag(0x0028, 0x3000))
                .and_then(|e| e.items()?.first()?.get(Tag(0x0028, 0x3004)))
                .and_then(|e| Some(e.to_str().ok()?.trim_matches(['\0', ' ']).to_owned()));
            Some(lut_type.as_deref().unwrap_or("US"))
        } else {
            rescale_type
        };
        match kind {
            Some("HU") => PixelUnit::Hounsfield,
            Some("US" | "") => PixelUnit::Unspecified,
            Some(other) => PixelUnit::Other(other.to_owned()),
            // PS3.3 C.8.2.1: CT values without a Rescale Type are in HU.
            None if modality == Some("CT") => PixelUnit::Hounsfield,
            None => PixelUnit::Unspecified,
        }
    }
}
