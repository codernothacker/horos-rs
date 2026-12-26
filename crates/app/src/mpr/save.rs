//! Planes and curved pictures as derived images in the study. They hold values and not a copy
//! of the screen: slope and intercept, the window, and, when they are flat, position, direction
//! and spacing of the pixels. So other windows and programs show them at their place. They are
//! computed on the processor from the volume in main memory, whatever the screen shows.

use super::film::Phases;
use super::gpu::{Looks, display, plain_frame, slab};
use super::look::{CLUTS, Opacity};
use super::scene::{Scene, Show, name, plain_name};
use crate::feature::Request;
use crate::films;
use crate::made::Made;
use crate::movie::{self, Format, Names, Size, Sizes, Target, Trouble};
use crate::print::typesetter;
use crate::roi::derived::one_patient;
use crate::tasks::{Message, Services};
use crate::volume3d::save::{Words, begin, finish, new_uid, reference_indicator, take_file};
use dicom_core::value::DataSetSequence;
use dicom_core::{DataElement, PrimitiveValue, Tag, VR};
use dicom_dictionary_std::tags;
use dicom_object::InMemDicomObject;
use eframe::egui::FontDefinitions;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, channel};
use viewer_dicom_core::DicomFile;
use viewer_engine::{CancelToken, FrameSource, Identity, ImageInfo, PixelUnit, Viewport};
use viewer_film::{Film, Layout, Picture};
use viewer_library::{Library, SeriesId, StudyId};
use viewer_mpr::{Grid, Rigid, Samples, SeriesVolume, SlabMode, View, slab_samples};
use viewer_render::{Clut, ReslicePlane, reference};
use viewer_types::{FrameRef, PlaneGeometry, Vec3, VoiFunction, dot};

/// In the library folder. Files are here only until the library has taken them.
pub const FOLDER: &str = "mpr-saving";
const LONGEST: f64 = 1024.0;
pub const MOST: usize = 2000;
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

/// A flat image and its place in the patient.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Flat {
    pub plane: PlaneGeometry,
    pub size: [u32; 2],
}

/// Values without a place: a picture that is not flat. NaN where nothing is known.
pub type Bent = Box<dyn Fn(&Stopped) -> Result<([u32; 2], Vec<f32>), String> + Send>;

/// Whether nobody wants the images any more.
pub type Stopped<'a> = dyn Fn() -> bool + Sync + 'a;

pub enum Content {
    /// With the distance from one to the next when they are parallel and even.
    Flat(Vec<Flat>, Option<f64>),
    /// One place in each phase of a series in time.
    Phases(Box<Phases>),
    Bent(Bent),
}

/// All that is needed for the files, without a window.
pub struct Order {
    pub content: Content,
    /// The volume, and one over it, each with the way from the coordinates of the base.
    pub layers: Vec<(Arc<SeriesVolume>, Rigid)>,
    pub looks: Looks,
    pub thickness: f64,
    pub mode: SlabMode,
    pub study: StudyId,
    /// The files that name the patient and the study.
    pub source: SeriesId,
    /// The other series, if it is in the pixels.
    pub on_top: Option<SeriesId>,
    pub frame_of_reference: Option<String>,
    /// What it shows.
    pub title: String,
    pub image_type: &'static str,
    /// Of CID 7203: its code and meaning.
    pub derivation: [&'static str; 2],
    /// What has to be known about the values.
    pub marks: Vec<String>,
    /// With the colours of the view in place of the values.
    pub painted: bool,
}

/// A movie of the images of an order.
pub struct Movie {
    pub to: PathBuf,
    pub format: Format,
    /// Images in a second.
    pub rate: f64,
    pub size: Size,
    /// Whose images they are is written on them.
    pub names: bool,
    pub fonts: FontDefinitions,
}

#[derive(Default)]
struct Shared {
    done: AtomicUsize,
    stop: AtomicBool,
}

struct Running {
    shared: Arc<Shared>,
    total: usize,
    what: &'static str,
    result: Receiver<Result<String, String>>,
}

impl Drop for Running {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Release);
    }
}

/// Parallel planes: a stretch along the normal of a view, as distances of planes from the
/// origin of the patient coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Range {
    normal: Vec3,
    pub from: f64,
    pub to: f64,
    pub every: f64,
}

impl Range {
    pub fn count(&self) -> usize {
        let steps = (self.to - self.from) / self.every;
        if steps.is_finite() && steps >= 0.0 {
            (steps + 1e-6).floor() as usize + 1
        } else {
            0
        }
    }
}

/// The derived images of a window.
#[derive(Default)]
pub struct Saving {
    pub study: Option<StudyId>,
    pub range: Option<Range>,
    /// Single ones of a window are one series.
    series: Option<(String, u32)>,
    running: Option<Running>,
    pub said: Option<Result<String, String>>,
}

impl Saving {
    pub fn is_busy(&self) -> bool {
        self.running.is_some()
    }

    /// Images that are made, and how many there will be.
    pub fn progress(&self) -> Option<(usize, usize)> {
        let running = self.running.as_ref()?;
        Some((running.shared.done.load(Ordering::Relaxed), running.total))
    }

    pub fn what(&self) -> &'static str {
        self.running.as_ref().map_or("", |r| r.what)
    }

    pub fn cancel(&mut self) {
        if let Some(running) = &self.running {
            running.shared.stop.store(true, Ordering::Release);
        }
    }

    pub fn logic(&mut self) {
        let Some(running) = &self.running else {
            return;
        };
        let result = match running.result.try_recv() {
            Ok(result) => result,
            Err(std::sync::mpsc::TryRecvError::Empty) => return,
            Err(_) => Err("The images are not saved: the program failed unexpectedly.".into()),
        };
        self.running = None;
        self.said = Some(result);
    }

    /// Makes the images and gives them to the library, on other threads.
    pub fn start(&mut self, order: Order, services: Services) {
        if self.is_busy() {
            return;
        }
        let total = order.count();
        let one = total == 1;
        let (uid, first) = match (one, self.series.take()) {
            (true, Some((uid, number))) => (Ok(uid), number + 1),
            _ => (new_uid(), 1),
        };
        let uid = match uid {
            Ok(uid) => uid,
            Err(e) => {
                self.said = Some(Err(format!("The images are not saved: {e}.")));
                return;
            }
        };
        if one {
            self.series = Some((uid.clone(), first));
        }
        let (sender, result) = channel();
        let shared = Arc::new(Shared::default());
        let (library, state) = (services.library.clone(), Arc::clone(&shared));
        let started = services.tasks.detached("mpr-images", move |bus| {
            let study = order.study;
            let made = save(order, &library, &uid, first, &state);
            if made.as_ref().map_or_else(|e| e.1 > 0, |n| *n > 0) {
                bus.send(Message::Request(Request::LibraryChanged));
                bus.send(Message::Request(Request::StudyChanged(study)));
            }
            let said = match made {
                Ok(1) => Ok("The image is in the study, as a series of derived images.".into()),
                Ok(n) => Ok(format!(
                    "{n} derived images are in the study, as a new series."
                )),
                Err((e, 0)) => Err(format!("Nothing was added to the study: {e}.")),
                Err((e, n)) => Err(format!("Only {n} images were added to the study: {e}.")),
            };
            let _ = sender.send(said);
            bus.ctx().request_repaint_of(eframe::egui::ViewportId::ROOT);
        });
        self.run(started, shared, total, "Adding images to the study", result);
    }

    fn run(
        &mut self,
        started: Result<(), String>,
        shared: Arc<Shared>,
        total: usize,
        what: &'static str,
        result: Receiver<Result<String, String>>,
    ) {
        self.said = None;
        match started {
            Ok(()) => {
                self.running = Some(Running {
                    shared,
                    total,
                    what,
                    result,
                });
            }
            Err(e) => self.said = Some(Err(format!("The images are not saved: {e}."))),
        }
    }

    /// Makes a movie of the images. Nothing comes into the study.
    pub fn start_movie(&mut self, mut order: Order, movie: Movie, services: Services) {
        if self.is_busy() {
            return;
        }
        // As they are on the screen.
        order.painted = true;
        // Each is made, and then drawn.
        let total = 2 * order.count();
        let (sender, result) = channel();
        let shared = Arc::new(Shared::default());
        let (library, state) = (services.library.clone(), Arc::clone(&shared));
        let started = services.tasks.detached("mpr-movie", move |bus| {
            let said = match film(order, &movie, &library, &state) {
                Ok(()) => Ok(MOVIE_SAVED.into()),
                Err(Trouble::Stopped) => Ok(Trouble::Stopped.to_string()),
                Err(e) => Err(format!("The movie is not saved: {e}.")),
            };
            let _ = sender.send(said);
            bus.ctx().request_repaint_of(eframe::egui::ViewportId::ROOT);
        });
        self.run(started, shared, total, "Making the movie", result);
    }
}

pub const MOVIE_SAVED: &str = "The movie is saved.";

/// The images as files beside the library, a movie of them, and the files are gone again.
fn film(order: Order, movie: &Movie, library: &Library, shared: &Shared) -> Result<(), Trouble> {
    let uid = new_uid().map_err(Trouble::Failed)?;
    let folder = library.root().join(FOLDER).join(&uid);
    let stopped = || shared.stop.load(Ordering::Acquire);
    let made = write(order, library, &uid, 1, &folder, shared);
    let result = match made {
        _ if stopped() => Err(Trouble::Stopped),
        Err(e) => Err(Trouble::Failed(e)),
        Ok((files, _)) => draw(&files, movie, library, shared),
    };
    let _ = std::fs::remove_dir_all(&folder);
    result
}

/// A whole image, which is one of those in a movie and says so in its corner.
fn whole(size: [u32; 2], pixel_aspect: f64, place: usize, of: usize) -> Viewport {
    let mut viewport = Viewport::new(of, [1.0; 2]);
    viewport.set_image(ImageInfo {
        size,
        pixel_aspect,
        window: None,
        function: VoiFunction::default(),
        lut_range: None,
        range: None,
        usual: None,
        fractional: false,
    });
    viewport.renumber(of, |_| place);
    viewport
}

fn draw(
    files: &[PathBuf],
    movie: &Movie,
    library: &Library,
    shared: &Shared,
) -> Result<(), Trouble> {
    let source = films::source();
    let picture = |(i, path): (usize, &PathBuf)| -> Result<Picture, String> {
        let of = FrameRef {
            path: path.clone(),
            frame: 0,
        };
        let header = source.header(&of).map_err(|e| e.to_string())?;
        let size = [header.width, header.height];
        let viewport = whole(size, header.pixel_aspect, i, files.len());
        Ok(Picture {
            source: of,
            header: Arc::new(header),
            maker: None,
            viewport,
            shutter: None,
            marks: [].into(),
            withheld: 0,
        })
    };
    let pictures: Result<Vec<_>, _> = files.iter().enumerate().map(picture).collect();
    let layout = Layout {
        identity: match movie.names {
            true => Identity::Show,
            false => Identity::Hide,
        },
        ..Layout::default()
    };
    let pictures = pictures.map_err(Trouble::Failed)?;
    let film = Film::pictures(movie.size.mm(), layout, pictures)?;
    let target = Target {
        format: movie.format,
        to: &movie.to,
        names: &Names::Movie,
        replace: movie.to.exists(),
        library: library.root(),
    };
    let cancel = CancelToken::default();
    let mut progress = |done| {
        shared.done.store(files.len() + done, Ordering::Relaxed);
        if shared.stop.load(Ordering::Acquire) {
            cancel.cancel();
        }
    };
    let mut texts = typesetter(movie.fonts.clone());
    let sizes = Sizes::Same(movie.size);
    let saved = movie::write(
        &film,
        sizes,
        movie.rate,
        &target,
        &source,
        &mut texts,
        &cancel,
        &mut progress,
    )?;
    match saved.missing {
        0 => Ok(()),
        n => Err(Trouble::Failed(format!("{n} images could not be read"))),
    }
}

impl Order {
    /// Of images.
    fn count(&self) -> usize {
        match &self.content {
            Content::Flat(all, _) => all.len(),
            Content::Phases(phases) => phases.plan.len(),
            Content::Bent(_) => 1,
        }
    }
}

/// Counts for as long as it lives.
pub struct Taking;

impl Taking {
    pub fn begin() -> Self {
        TAKING.fetch_add(1, Ordering::AcqRel);
        Self
    }
}

impl Drop for Taking {
    fn drop(&mut self) {
        TAKING.fetch_sub(1, Ordering::AcqRel);
    }
}

/// First all files beside the library, and then all of them into it. Gives their number, or
/// what went wrong and how many are there.
fn save(
    order: Order,
    library: &Library,
    series: &str,
    first: u32,
    shared: &Shared,
) -> Result<usize, (String, usize)> {
    let folder = library.root().join(FOLDER).join(series);
    // The same series can get another one when the program is quick.
    let folder = folder.join(first.to_string());
    let result = write(order, library, series, first, &folder, shared);
    let result = result.map_err(|e| (e, 0)).and_then(|(files, study)| {
        let _taking = Taking::begin();
        if shared.stop.load(Ordering::Acquire) {
            return Err(("it was cancelled".into(), 0));
        }
        for (i, file) in files.iter().enumerate() {
            take_file(library, file, study).map_err(|e| (e, i))?;
        }
        Ok(files.len())
    });
    let _ = std::fs::remove_dir_all(&folder);
    result
}

/// A file that names the patient, and the study that it belongs to. Fails when the files of the
/// series on top name another one.
fn source_of(library: &Library, order: &Order) -> Result<(DicomFile, StudyId), String> {
    let series = order.source;
    one_patient(library, [Some(series), order.on_top])?;
    let files = library.series_files(series).map_err(|e| e.to_string())?;
    let file = files.iter().find(|f| f.has_pixels);
    let file = file.ok_or("the files of the series are gone")?;
    let source = DicomFile::open(&file.path).map_err(|e| e.to_string())?;
    // Not the one that it may be merged into.
    Ok((source, file.study))
}

/// The pictures of an order in the colours of the window, as DICOM files that nobody keeps: for
/// paper and e-mail. With the study that they belong to.
pub fn painted(
    order: &Order,
    library: &Library,
    stopped: &Stopped,
) -> Result<(Vec<Vec<u8>>, StudyId), String> {
    let (source, study) = source_of(library, order)?;
    let writer = Writer {
        source: &source,
        layers: &order.layers,
        looks: &order.looks,
        thickness: order.thickness,
        mode: order.mode,
        step: None,
        frame_of_reference: order.frame_of_reference.as_deref(),
        title: &order.title,
        image_type: order.image_type,
        derivation: order.derivation,
        marks: &order.marks,
        series: &new_uid()?,
        first: 1,
        painted: true,
        phases: None,
    };
    let pictures = match &order.content {
        Content::Bent(make) => {
            let (size, values) = make(stopped)?;
            vec![writer.colours(0, None, size, vec![values])?]
        }
        Content::Phases(_) => {
            return Err("all phases together can only be a movie or a series".into());
        }
        Content::Flat(all, _) => {
            let one = |(i, flat): (usize, &Flat)| {
                if stopped() {
                    return Err("it was cancelled".to_owned());
                }
                writer.colours(i, Some(flat), flat.size, writer.layers_of(flat)?)
            };
            all.iter().enumerate().map(one).collect::<Result<_, _>>()?
        }
    };
    Ok((pictures, study))
}

fn write(
    order: Order,
    library: &Library,
    series: &str,
    first: u32,
    folder: &Path,
    shared: &Shared,
) -> Result<(Vec<PathBuf>, StudyId), String> {
    let failed = |e: std::io::Error| match e.kind() {
        std::io::ErrorKind::StorageFull => "the disk is full".to_owned(),
        kind => format!("the files cannot be written: {kind}"),
    };
    std::fs::create_dir_all(folder).map_err(failed)?;
    let (source, study) = source_of(library, &order)?;
    let (flat, step, bent, phases) = match order.content {
        Content::Flat(all, step) => (all, step, None, None),
        Content::Bent(make) => (Vec::new(), None, Some(make), None),
        Content::Phases(phases) => (Vec::new(), None, None, Some(phases)),
    };
    let writer = Writer {
        source: &source,
        layers: &order.layers,
        looks: &order.looks,
        thickness: order.thickness,
        mode: order.mode,
        step,
        frame_of_reference: order.frame_of_reference.as_deref(),
        title: &order.title,
        image_type: order.image_type,
        derivation: order.derivation,
        marks: &order.marks,
        series,
        first,
        painted: order.painted,
        phases: None,
    };
    let file = |i: usize| folder.join(format!("{i:04}.dcm"));
    if let Some(make) = bent {
        let (size, values) = make(&|| shared.stop.load(Ordering::Acquire))?;
        let bytes = writer.values(0, None, size, &values)?;
        std::fs::write(file(0), bytes).map_err(failed)?;
        return Ok((vec![file(0)], study));
    }
    if let Some(phases) = phases {
        let count = phases.plan.len();
        // One after the other, because each that is read needs memory for a volume.
        for (i, there) in phases.there.into_iter().enumerate() {
            if shared.stop.load(Ordering::Acquire) {
                return Err("it was cancelled".into());
            }
            let volume = match there {
                Some(volume) => volume,
                None => {
                    let cancel = CancelToken::default();
                    let mut look = |_| {
                        if shared.stop.load(Ordering::Acquire) {
                            cancel.cancel();
                        }
                    };
                    let read = phases.plan.load(i, &cancel, &mut look);
                    Arc::new(read.map_err(|e| format!("phase {}: {e}", i + 1))?)
                }
            };
            let layers = [(volume, Rigid::IDENTITY)];
            let one = format!("Phase {} of {count}", i + 1);
            let mut marks = order.marks.clone();
            marks.push(format!("{one}: {}", phases.plan.dimension().label(i)));
            // A series has one name. The pictures of a movie are each on their own, and nothing
            // else on them would say which phase they show.
            let title = match order.painted {
                true => order.title.replace("all phases", &one.to_lowercase()),
                false => order.title.clone(),
            };
            let writer = Writer {
                layers: &layers,
                title: &title,
                marks: &marks,
                phases: Some((i + 1, count)),
                ..writer
            };
            let bytes = writer.flat(i, &phases.flat)?;
            std::fs::write(file(i), bytes).map_err(failed)?;
            shared.done.fetch_add(1, Ordering::Relaxed);
        }
        return Ok(((0..count).map(file).collect(), study));
    }
    // One processor stays for the window.
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get().saturating_sub(1));
    let next = AtomicUsize::new(0);
    let work = || -> Result<(), String> {
        loop {
            let i = next.fetch_add(1, Ordering::Relaxed);
            let Some(image) = flat.get(i) else {
                return Ok(());
            };
            if shared.stop.load(Ordering::Acquire) {
                return Err("it was cancelled".into());
            }
            let done = writer
                .flat(i, image)
                .and_then(|bytes| std::fs::write(file(i), bytes).map_err(failed));
            if done.is_err() {
                // The others need not go on.
                next.store(flat.len(), Ordering::Relaxed);
            }
            done?;
            shared.done.fetch_add(1, Ordering::Relaxed);
        }
    };
    std::thread::scope(|scope| {
        let threads = threads.clamp(1, flat.len().max(1));
        let all: Vec<_> = (0..threads).map(|_| scope.spawn(work)).collect();
        let results = all.into_iter().map(|t| {
            let failed = |_| Err("the program failed unexpectedly".to_owned());
            t.join().unwrap_or_else(failed)
        });
        results
            .collect::<Vec<_>>()
            .into_iter()
            .collect::<Result<(), _>>()
    })?;
    Ok(((0..flat.len()).map(file).collect(), study))
}

#[derive(Clone, Copy)]
struct Writer<'a> {
    source: &'a DicomFile,
    layers: &'a [(Arc<SeriesVolume>, Rigid)],
    looks: &'a Looks,
    thickness: f64,
    mode: SlabMode,
    step: Option<f64>,
    frame_of_reference: Option<&'a str>,
    title: &'a str,
    image_type: &'a str,
    derivation: [&'a str; 2],
    marks: &'a [String],
    series: &'a str,
    first: u32,
    painted: bool,
    /// The number of the phase that an image shows, and of all.
    phases: Option<(usize, usize)>,
}

/// 1, 2 or 5 with zeros, not less than this.
pub fn even(least: f64) -> f64 {
    let power = 10f64.powf(least.log10().floor());
    let found = [1.0, 2.0, 5.0, 10.0].map(|n| n * power);
    // As it is written, so that whoever reads it has the same number.
    let up = found.into_iter().find(|v| *v >= least * (1.0 - 1e-9));
    decimal(up.unwrap_or(10.0 * power)).parse().unwrap_or(1.0)
}

/// As many digits as a Decimal String has room for.
pub fn decimal(value: f64) -> String {
    for digits in (0..=14).rev() {
        let mut text = format!("{value:.digits$}");
        if text.contains('.') {
            text.truncate(text.trim_end_matches('0').trim_end_matches('.').len());
        }
        if text == "-0" {
            text = "0".into();
        }
        if text.len() <= 16 {
            return text;
        }
    }
    format!("{value:.8e}")
}

pub fn decimals(values: &[f64]) -> String {
    let all: Vec<String> = values.iter().map(|v| decimal(*v)).collect();
    all.join("\\")
}

impl Writer<'_> {
    /// The values of each layer in a plane.
    fn layers_of(&self, image: &Flat) -> Result<Vec<Vec<f32>>, String> {
        let mut layers = Vec::new();
        for (volume, way) in self.layers {
            let geometry = way.plane(&image.plane);
            let samples = slab_samples(volume.grid(), geometry.normal(), self.thickness);
            let slab = slab(viewer_mpr::Slab {
                mode: self.mode,
                thickness: self.thickness,
                samples,
            });
            let plane = ReslicePlane {
                geometry,
                size: image.size,
            };
            let values = reference::reslice(volume.volume(), &plane, &slab, f32::NAN);
            let values = values.map_err(|e| e.to_string())?;
            layers.push(values.into_iter().map(|v| v as f32).collect::<Vec<_>>());
        }
        Ok(layers)
    }

    fn flat(&self, i: usize, image: &Flat) -> Result<Vec<u8>, String> {
        let layers = self.layers_of(image)?;
        match layers.as_slice() {
            [values] if !self.painted => self.values(i, Some(image), image.size, values),
            _ => self.colours(i, Some(image), image.size, layers),
        }
    }

    fn object(
        &self,
        i: usize,
        flat: Option<&Flat>,
        size: [u32; 2],
        modality: &str,
        photometric: &str,
    ) -> Result<(InMemDicomObject, String), String> {
        let mut derivation = "Not for diagnostic use. ".to_owned();
        derivation += self.title;
        derivation += ", computed from the images of the study.";
        if let Some(flat) = flat.filter(|_| self.thickness > 0.0) {
            derivation += &self.about_slab(flat);
        }
        for mark in self.marks {
            derivation += &format!(" {}.", mark.trim_end_matches('.'));
        }
        let room = 64 - SAFETY.len() - 1;
        let title: String = self.title.chars().take(room).collect();
        let words = Words {
            series: self.series,
            series_number: if flat.is_some() { "9400" } else { "9401" },
            description: &format!("{} {SAFETY}", title.trim_end()),
            number: self.first + i as u32,
            image_type: self.image_type,
            modality,
            photometric,
            derivation: &derivation,
            named: false,
        };
        let (mut obj, instance) = begin(self.source, &words)?;
        let mut put = |tag: Tag, vr: VR, value: PrimitiveValue| {
            obj.put(DataElement::new(tag, vr, value));
        };
        put(tags::IMAGE_COMMENTS, VR::LT, derivation.as_str().into());
        let [columns, rows] = size.map(u16::try_from);
        let (Ok(columns), Ok(rows)) = (columns, rows) else {
            return Err("the picture is too large".into());
        };
        put(tags::ROWS, VR::US, rows.into());
        put(tags::COLUMNS, VR::US, columns.into());
        // Not known for a picture that is not flat, and then nothing is measured in it.
        if let Some(Flat { plane, .. }) = flat {
            if let Some(uid) = self.frame_of_reference {
                put(tags::FRAME_OF_REFERENCE_UID, VR::UI, uid.into());
                put(
                    tags::POSITION_REFERENCE_INDICATOR,
                    VR::LO,
                    reference_indicator(self.source),
                );
            }
            let directions = [plane.row_dir, plane.col_dir].concat();
            let normal = plane.normal();
            let grid = self.layers[0].0.grid();
            // The thickness of what a pixel is made of: a slice, when the plane has none.
            let slice = match self.thickness {
                t if t > 0.0 => t,
                _ => grid.voxel_size_along(self.layers[0].1.direction(normal)),
            };
            for (tag, values) in [
                (tags::IMAGE_POSITION_PATIENT, plane.origin.as_slice()),
                (tags::IMAGE_ORIENTATION_PATIENT, &directions),
                (tags::PIXEL_SPACING, &[plane.row_spacing, plane.col_spacing]),
                (tags::SLICE_THICKNESS, &[slice]),
            ] {
                put(tag, VR::DS, decimals(values).into());
            }
            if let Some(step) = self.step {
                put(tags::SPACING_BETWEEN_SLICES, VR::DS, decimal(step).into());
            }
        } else {
            // Has to be there where no other element tells the directions.
            put(tags::PATIENT_ORIENTATION, VR::CS, PrimitiveValue::Empty);
        }
        // Without it nobody could tell the images of one place apart.
        if let Some((phase, count)) = self.phases {
            for (tag, value) in [
                (tags::TEMPORAL_POSITION_IDENTIFIER, phase),
                (tags::NUMBER_OF_TEMPORAL_POSITIONS, count),
            ] {
                put(tag, VR::IS, value.to_string().into());
            }
        }
        let [value, meaning] = self.derivation;
        let mut code = InMemDicomObject::new_empty();
        for (tag, vr, text) in [
            (tags::CODE_VALUE, VR::SH, value),
            (tags::CODING_SCHEME_DESIGNATOR, VR::SH, "DCM"),
            (tags::CODE_MEANING, VR::LO, meaning),
        ] {
            code.put(DataElement::new(tag, vr, PrimitiveValue::from(text)));
        }
        obj.put(DataElement::new(
            tags::DERIVATION_CODE_SEQUENCE,
            VR::SQ,
            DataSetSequence::from(vec![code]),
        ));
        Ok((obj, instance))
    }

    /// Kind, thickness and samples of a slab.
    fn about_slab(&self, flat: &Flat) -> String {
        let mode = super::draw::mode_name(self.mode);
        let thick = self.thickness;
        let mut text = format!(" Slab: {mode}, {thick:.1} mm");
        for (i, (volume, way)) in self.layers.iter().enumerate() {
            text += if i > 0 { ", of the series on top" } else { "" };
            let normal = way.plane(&flat.plane).normal();
            text += &match slab_samples(volume.grid(), normal, thick) {
                Samples::Even(n) => format!(", {n} even samples for each pixel"),
                Samples::Slices(n) => format!(
                    ", at most {n} samples for each pixel, on both faces and each slice between"
                ),
            };
        }
        text + "."
    }

    /// 16 bits with slope and intercept.
    fn values(
        &self,
        i: usize,
        flat: Option<&Flat>,
        size: [u32; 2],
        values: &[f32],
    ) -> Result<Vec<u8>, String> {
        let volume = &self.layers[0].0;
        let modality = volume.modality().unwrap_or("OT");
        // SUV is stored as such, because nobody could compute it again from this file.
        let suv = volume.suv_factor().filter(|_| modality == "PT");
        let factor = suv.unwrap_or(1.0);
        let [low, high] = volume.range().map(|v| f64::from(v) * factor);
        let slope = match high - low {
            all if all > 0.0 => even(all / 64_000.0),
            _ => 1.0,
        };
        let intercept: f64 = decimal(((low + high) / 2.0 / slope).round() * slope)
            .parse()
            .unwrap_or(0.0);
        let stored = |v: f64| ((v - intercept) / slope).round();
        // Beside all values, on the dark side.
        let nothing = if volume.inverted() {
            stored(high) + 1.0
        } else {
            stored(low) - 1.0
        } as i16;
        let pixels = values.iter().map(|v| match f64::from(*v) {
            v if v.is_finite() => stored(v * factor) as i16,
            _ => nothing,
        });
        let pixels: Vec<u8> = pixels.flat_map(i16::to_le_bytes).collect();

        let photometric = if volume.inverted() {
            "MONOCHROME1"
        } else {
            "MONOCHROME2"
        };
        let (mut obj, instance) = self.object(i, flat, size, modality, photometric)?;
        let mut put = |tag: Tag, vr: VR, value: PrimitiveValue| {
            obj.put(DataElement::new(tag, vr, value));
        };
        put(tags::RESCALE_SLOPE, VR::DS, decimal(slope).into());
        put(tags::RESCALE_INTERCEPT, VR::DS, decimal(intercept).into());
        let kind = match volume.unit() {
            PixelUnit::Hounsfield => "HU",
            PixelUnit::Other(kind) if modality != "PT" => kind,
            _ => "US",
        };
        if modality == "PT" {
            let units = match (suv, volume.unit()) {
                (Some(_), _) => "GML",
                (None, PixelUnit::Other(u)) if u == "Bq/ml" => "BQML",
                (None, PixelUnit::Other(u)) if u == "counts" => "CNTS",
                (None, PixelUnit::Other(u)) => u,
                _ => "",
            };
            put(tags::UNITS, VR::CS, units.into());
            if suv.is_some() {
                put(tags::SUV_TYPE, VR::CS, "BW".into());
            }
        }
        // PET images have none, but this is a Secondary Capture, which needs one.
        put(tags::RESCALE_TYPE, VR::LO, kind.into());
        let window = self.looks.base.window;
        for (tag, value) in [
            (tags::WINDOW_CENTER, window.center),
            (tags::WINDOW_WIDTH, window.width),
        ] {
            put(tag, VR::DS, decimal(value * factor).into());
        }
        let function = match self.looks.base.voi {
            VoiFunction::Sigmoid => Some("SIGMOID"),
            VoiFunction::LinearExact => Some("LINEAR_EXACT"),
            _ => None,
        };
        if let Some(function) = function {
            put(tags::VOILUT_FUNCTION, VR::CS, function.into());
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
        put(tags::PIXEL_PADDING_VALUE, VR::SS, nothing.into());
        put(tags::PIXEL_DATA, VR::OW, pixels.into());
        finish(obj, &instance)
    }

    /// Two series over each other have no values, only colours.
    fn colours(
        &self,
        i: usize,
        flat: Option<&Flat>,
        size: [u32; 2],
        layers: Vec<Vec<f32>>,
    ) -> Result<Vec<u8>, String> {
        let dark = |over: usize| {
            let look = if over == 0 {
                self.looks.base.invert ^ self.looks.base_inverted
            } else {
                let over = self.looks.over.as_ref();
                over.is_some_and(|(look, inverted, _)| look.outside_is_high(*inverted))
            };
            if look { 1e30 } else { -1e30 }
        };
        let frames = layers.into_iter().enumerate().map(|(l, mut values)| {
            let dark = dark(l);
            values
                .iter_mut()
                .filter(|v| v.is_nan())
                .for_each(|v| *v = dark);
            plain_frame(size, values)
        });
        let frames: Vec<_> = frames.collect();
        let tables = self.looks.tables(|i, opacity| CLUTS[i].table(opacity));
        let clut = |i: usize, opacity: Opacity| -> &Clut { tables.get(i, opacity) };
        let params = display(&frames, size, self.looks, clut).ok_or("nothing is shown")?;
        let pixels = reference::render(&params, size).map_err(|e| e.to_string())?;
        let bytes = pixels.iter().flatten();
        let mut bytes: Vec<u8> = bytes.map(|v| (v * 255.0).round() as u8).collect();
        // Values have an even length.
        bytes.resize(bytes.len().next_multiple_of(2), 0);
        let (mut obj, instance) = self.object(i, flat, size, "OT", "RGB")?;
        let mut put = |tag: Tag, vr: VR, value: PrimitiveValue| {
            obj.put(DataElement::new(tag, vr, value));
        };
        for (tag, value) in [
            (tags::SAMPLES_PER_PIXEL, 3),
            (tags::PLANAR_CONFIGURATION, 0),
            (tags::BITS_ALLOCATED, 8),
            (tags::BITS_STORED, 8),
            (tags::HIGH_BIT, 7),
            (tags::PIXEL_REPRESENTATION, 0),
        ] {
            put(tag, VR::US, u16::into(value));
        }
        put(tags::PIXEL_DATA, VR::OB, bytes.into());
        finish(obj, &instance)
    }
}

/// The part of a plane that is in sight and that the volume reaches, with pixels as large as
/// the smallest side of a voxel. They do not depend on the screen. `None` when there is none.
pub fn seen(grid: &Grid, plane: &PlaneGeometry, size: [u32; 2]) -> Option<Flat> {
    Some(raster(grid, plane, across(grid, plane, size)?))
}

/// Columns and rows of the view, from the first to the last that has something of the volume.
pub fn across(grid: &Grid, plane: &PlaneGeometry, size: [u32; 2]) -> Option<[[f64; 2]; 2]> {
    let corners = grid.corners().map(|c| {
        let (c, r, _) = plane.patient_to_pixel(c);
        [c, r]
    });
    let across = [0, 1].map(|axis| {
        let low = corners
            .iter()
            .map(|c| c[axis])
            .fold(f64::INFINITY, f64::min);
        let high = corners
            .iter()
            .map(|c| c[axis])
            .fold(f64::NEG_INFINITY, f64::max);
        [low.max(-0.5), high.min(f64::from(size[axis]) - 0.5)]
    });
    across.iter().all(|a| a[1] > a[0]).then_some(across)
}

/// Pixels for this part of a view.
pub fn raster(grid: &Grid, plane: &PlaneGeometry, across: [[f64; 2]; 2]) -> Flat {
    let spacing = [plane.col_spacing, plane.row_spacing];
    let mm = [0, 1].map(|i| (across[i][1] - across[i][0]) * spacing[i]);
    let pixel = grid.smallest_voxel_side().max(mm[0].max(mm[1]) / LONGEST);
    let size = mm.map(|v| (v / pixel).round().max(1.0));
    // In the middle of what is in sight.
    let first = [0, 1].map(|i| {
        let middle = (across[i][0] + across[i][1]) / 2.0;
        middle - (size[i] - 1.0) / 2.0 * pixel / spacing[i]
    });
    Flat {
        plane: PlaneGeometry {
            origin: plane.pixel_to_patient(first[0], first[1]),
            col_spacing: pixel,
            row_spacing: pixel,
            ..*plane
        },
        size: size.map(|n| n as u32),
    }
}

impl Scene {
    /// Everything of an order but its planes, for what is on the screen.
    pub fn order(&self, content: Content, title: String) -> Option<Order> {
        let base = self.base.volume.as_ref()?;
        let shown_over = self.over.as_ref().filter(|_| self.show != Show::Base);
        let mut layers = Vec::new();
        if shown_over.is_none() || self.show == Show::Both {
            layers.push((Arc::clone(base), Rigid::IDENTITY));
        }
        if let Some(over) = shown_over {
            let volume = over.layer.volume.as_ref()?;
            layers.push((Arc::clone(volume), over.fusion.base_to_overlay()));
        }
        Some(Order {
            content,
            layers,
            looks: self.looks()?,
            thickness: 0.0,
            mode: SlabMode::Mean,
            study: self.saving.study?,
            source: self.base.series,
            on_top: shown_over.map(|o| o.layer.series),
            frame_of_reference: base.space().frame_of_reference_uid,
            title,
            image_type: "DERIVED\\SECONDARY\\MPR",
            derivation: ["113072", "Multiplanar reformatting"],
            marks: self.notices(),
            painted: false,
        })
    }

    /// `MPR axial, MIP 10.0 mm`
    fn title_of(&self, view: View) -> String {
        let planes = self.planes.get();
        let place = name(view, planes.normal(view)).to_lowercase();
        let mut title = format!("MPR {}", place.replace(", ", " ").replace(" from ", " "));
        let (thickness, mode) = planes.slab(view);
        if thickness > 0.0 {
            title += &format!(", {} {thickness:.1} mm", super::draw::mode_name(mode));
        }
        if let Some(time) = &self.time {
            title += &format!(", phase {}", time.store.current() + 1);
        }
        title
    }

    /// The plane of a view as it is on the screen.
    pub fn one_plane(&self, view: View) -> Result<Order, String> {
        let out = self.planes.output(view);
        let grid = self.planes.get().grid();
        let flat = seen(grid, &out.plane, out.size).ok_or("nothing of the volume is in sight")?;
        self.planes_order(view, vec![flat], None)
    }

    /// For pictures that leave the program.
    pub fn picture_marks(&self) -> Vec<String> {
        let mut marks = self.about_colours();
        marks.extend(self.notices_with(plain_name));
        marks
    }

    /// These views as they are on the screen, with what is measured in them, for paper and
    /// e-mail.
    pub fn picture_of(&self, views: &[View]) -> Result<Made, String> {
        let one = |view: &View| {
            let mut order = self.one_plane(*view)?;
            let all = match &order.content {
                Content::Flat(all, _) => all.iter(),
                _ => return Err("the view is not flat".to_owned()),
            };
            let drawings = all.map(|flat| self.drawings(*view, &flat.plane)).collect();
            order.marks = self.picture_marks();
            Ok((order, drawings))
        };
        let orders: Vec<_> = views.iter().map(one).collect::<Result<_, _>>()?;
        let title = match &orders[..] {
            [(order, _)] => order.title.clone(),
            all => format!("{} planes of an MPR", all.len()),
        };
        Ok(Made::of_planes(title, orders))
    }

    pub(super) fn planes_order(
        &self,
        view: View,
        all: Vec<Flat>,
        step: Option<f64>,
    ) -> Result<Order, String> {
        let order = self.order(Content::Flat(all, step), self.title_of(view));
        let mut order = order.ok_or("the images are not there yet")?;
        (order.thickness, order.mode) = self.planes.get().slab(view);
        Ok(order)
    }

    /// The planes of a view through the whole volume, or as they were chosen for it.
    pub fn range(&mut self, view: View) -> Range {
        let planes = self.planes.get();
        let normal = planes.normal(view);
        let same = |r: &Range| dot(r.normal, normal) > 1.0 - 1e-9;
        if let Some(range) = self.saving.range.filter(same) {
            return range;
        }
        let every = match planes.slab(view).0 {
            t if t > 0.0 => t,
            _ => planes.grid().voxel_size_along(normal),
        };
        let depths = planes.grid().corners().map(|c| dot(c, normal));
        let low = depths.iter().copied().fold(f64::INFINITY, f64::min);
        let high = depths.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        let here = dot(planes.crosshair(), normal);
        // One of them is the plane on the screen, and all are inside.
        let half = every.min(high - low) / 2.0 - 1e-6;
        let steps = |to: f64| ((to - here) / every).trunc() * every;
        let range = Range {
            normal,
            from: here + steps((low + half).min(here)),
            to: here + steps((high - half).max(here)),
            every,
        };
        self.saving.range = Some(range);
        range
    }

    /// Distance of the crosshair along the normal of the range.
    pub fn depth(&self, range: &Range) -> f64 {
        dot(self.planes.get().crosshair(), range.normal)
    }

    /// The planes of a range, all with the same part of the view.
    pub fn several_planes(&self, view: View, range: &Range) -> Result<Order, String> {
        let count = range.count();
        if !(2..=MOST).contains(&count) {
            return Err(format!("{count} images are too few or too many"));
        }
        let out = self.planes.output(view);
        let grid = self.planes.get().grid();
        let flat = seen(grid, &out.plane, out.size).ok_or("nothing of the volume is in sight")?;
        let now = dot(flat.plane.origin, range.normal);
        let all = (0..count).map(|i| {
            let by = range.from + range.every * i as f64 - now;
            let mut plane = flat.plane;
            plane.origin = std::array::from_fn(|a| plane.origin[a] + range.normal[a] * by);
            Flat { plane, ..flat }
        });
        self.planes_order(view, all.collect(), Some(range.every))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The numbers of the line "Im: 3/10".
    #[test]
    fn an_image_of_a_movie_knows_its_place() {
        let third = whole([40, 30], 1.0, 2, 10);
        assert_eq!((third.state().frame, third.frame_count()), (2, 10));
        assert!(third.image().is_some_and(|i| i.size == [40, 30]));
    }

    #[test]
    fn numbers_fit_into_their_place() {
        for (value, text) in [
            (0.1, "0.1"),
            (-0.0, "0"),
            (1.0, "1"),
            (100.0, "100"),
            (-0.479425538604203, "-0.4794255386042"),
            (-123.456_789_012_345_67, "-123.45678901235"),
        ] {
            assert_eq!(decimal(value), text);
        }
        for value in [1e-7, 123_456_789_012.345, -98_765.432_1, 1e300] {
            let text = decimal(value);
            assert!(text.len() <= 16, "{text}");
            let back: f64 = text.parse().unwrap();
            assert!((back - value).abs() <= value.abs() * 1e-7, "{text}");
        }
        for (least, up) in [
            (0.063, 0.1),
            (0.1, 0.1),
            (0.11, 0.2),
            (3.1, 5.0),
            (6.0, 10.0),
        ] {
            assert!((even(least) - up).abs() < 1e-12, "{least}");
        }
    }
}
