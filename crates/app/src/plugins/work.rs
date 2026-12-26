//! Between the library and a plug-in: what it is told, the values of the images, and where its
//! images go. On other threads, because files are read.

use super::save::Writer;
use crate::films;
use crate::roi::{Place, is_roi_series};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use viewer_engine::{CHANGED, CancelToken, FrameHeader, FrameSource, LoadedFrame};
use viewer_library::{FilesHeld, Library, SeriesId, SeriesRow, StudyId, StudyRow};
use viewer_plugin::{
    Control, Ended, ImageInfo, Images, Input, Job, Limits, Manifest, Module, Output, Patient,
    ROIS_OF_AN_IMAGE, RoiInfo, SeriesInfo, Values, WorksOn, scrub, too_many,
};
use viewer_roi::{Roi, Shape};
use viewer_types::Pixels;

/// So long for a preview, whatever the plug-in may take otherwise.
const PREVIEW_SECONDS: u32 = 10;

/// What a plug-in is told about a series or a study, without values.
pub struct Scope {
    pub places: Vec<Place>,
    pub headers: Vec<Arc<FrameHeader>>,
    /// The one that all images are of, also when it is merged into another one.
    pub study: StudyId,
    infos: Vec<ImageInfo>,
    pub(super) series: Vec<SeriesInfo>,
    pub(super) patient: Patient,
    pub(super) private: Private,
    _held: FilesHeld,
}

impl Scope {
    fn scrub(&self, text: &str) -> String {
        fn all(of: &[String]) -> Vec<&str> {
            of.iter().map(String::as_str).collect()
        }
        scrub(text, &all(&self.private.known), &all(&self.private.born))
    }
}

/// What must not be in any text for a plug-in: also that of studies merged with this one,
/// which can be of another patient.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Private {
    /// Names, IDs and accession numbers.
    pub known: Vec<String>,
    /// Days of birth.
    pub born: Vec<String>,
}

/// What a plug-in works on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Of {
    Series(SeriesId),
    /// The series of this study, without those of studies that are merged with it.
    Study(StudyId),
    /// Key images and the like, which are of several series, and perhaps of several patients.
    Marked,
}

/// Of all patients whose images are shown together with this study.
fn private(library: &Library, study: StudyId) -> Result<Private, String> {
    let shown = library.shown_in(study);
    let mut studies: Vec<StudyRow> = Vec::new();
    let one = library.separate_study(shown).map_err(|e| e.to_string())?;
    studies.extend(one);
    let mut parts = library.parts(shown).map_err(|e| e.to_string())?;
    while let Some(part) = parts.pop() {
        studies.push(part.study);
        parts.extend(part.parts);
    }
    let mut out = Private::default();
    let add = |to: &mut Vec<String>, text: String| {
        if !text.is_empty() && !to.contains(&text) {
            to.push(text);
        }
    };
    for study in studies {
        add(&mut out.known, study.patient_name);
        add(&mut out.known, study.patient_id);
        add(&mut out.known, study.accession_number);
        add(&mut out.born, study.patient_birth_date);
    }
    Ok(out)
}

/// `study` is the one that is shown, with all that is merged into it.
pub fn scope(
    library: &Library,
    study: StudyId,
    of: Of,
    control: &Control,
    done: &AtomicUsize,
) -> Result<Scope, String> {
    if of == Of::Marked {
        let text = "These images are from several series. Open the series itself.";
        return Err(text.into());
    }
    let gone = "The study is not in the library any more.";
    let held = library.hold_files();
    let shown = library.separate_study(study).map_err(|e| e.to_string())?;
    let shown = shown.ok_or(gone)?;
    let all = library.series(study).map_err(|e| e.to_string())?;
    // The study that a series belongs to has the patient of its images.
    let owner = |s: &SeriesRow| s.merged_from.as_ref().map_or(study, |m| m.study.id);
    let wanted = |s: &&SeriesRow| match of {
        Of::Series(id) => s.id == id,
        Of::Marked => false,
        Of::Study(id) => owner(s) == id && s.frame_count > 0 && !is_roi_series(s),
    };
    let from = all.iter().find(wanted).ok_or("There are no images.")?;
    let row = from.merged_from.as_ref().map_or(&shown, |m| &m.study);
    let mut out = Scope {
        private: private(library, study)?,
        study: owner(from),
        places: Vec::new(),
        headers: Vec::new(),
        infos: Vec::new(),
        series: Vec::new(),
        patient: Patient {
            name: row.patient_name.clone(),
            id: row.patient_id.clone(),
            born: row.patient_birth_date.clone(),
            sex: row.patient_sex.clone(),
        },
        _held: held,
    };
    let source = films::source();
    for (n, s) in all.iter().filter(wanted).enumerate() {
        let entries = library.frame_entries(s.id).map_err(|e| e.to_string())?;
        out.series.push(SeriesInfo {
            number: s.series_number,
            modality: s.modality.clone(),
            description: out.scrub(&s.description),
            images: entries.len(),
        });
        for entry in entries {
            if control.cancel.load(Ordering::Relaxed) {
                return Err("Stopped.".into());
            }
            let number = out.places.len() + 1;
            let header = source.header(&entry.source);
            let header = header.map_err(|_| format!("Image {number} cannot be read."))?;
            let mut info = ImageInfo {
                series: n,
                number: entry.instance_number,
                columns: header.width,
                rows: header.height,
                colour: header.color,
                unit: header.unit.label().to_owned(),
                spacing: header.pixel_spacing,
                size_by_hand: header.by_hand,
                values_by_hand: header.changed,
                sides_unknown: header.file.sides_unknown,
                ..Default::default()
            };
            info.place(header.geometry, header.presets.first().map(|p| p.window()));
            out.infos.push(info);
            out.headers.push(Arc::new(header));
            out.places.push(Place {
                image: entry.image,
                source: entry.source,
            });
            done.fetch_add(1, Ordering::Relaxed);
        }
    }
    if out.places.is_empty() {
        return Err("There are no images.".into());
    }
    Ok(out)
}

/// An ROI, where it is, and whether it is selected.
pub type Drawn = (Place, Arc<Roi>, bool);

/// One run.
pub struct Order {
    pub manifest: Arc<Manifest>,
    pub module: Module,
    /// The user has allowed the name.
    pub patient: bool,
    pub values: Values,
    pub scope: Arc<Scope>,
    /// The image that is shown.
    /// None without a window with images.
    pub front: Option<Place>,
    pub rois: Vec<Drawn>,
    pub preview: bool,
}

/// What came of it, with the places of the new ROIs.
pub struct Made {
    pub output: Output,
    pub rois: Vec<(Place, Roi)>,
    /// What people have set about the images that it was computed from.
    pub note: Option<String>,
}

/// How many images of a run are not as in their files, because somebody has set something about
/// them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ByHand {
    pub images: usize,
    /// With other pixel values.
    pub values: usize,
    /// With a calibrated size of the pixels.
    pub sizes: usize,
}

impl ByHand {
    pub fn of<'a>(headers: impl Iterator<Item = &'a FrameHeader>) -> Self {
        let mut all = Self::default();
        for header in headers {
            all.images += 1;
            all.values += usize::from(header.changed);
            all.sizes += usize::from(header.by_hand);
        }
        all
    }

    /// For what is computed from them. In the words of the images themselves.
    pub fn note(self) -> Option<String> {
        let count = |n: usize| match self.images {
            1 => String::new(),
            all => format!(" in {n} of {all} images"),
        };
        let values = (self.values > 0).then(|| format!("{CHANGED}{}.", count(self.values)));
        let sizes = (self.sizes > 0).then(|| {
            format!(
                "Size of the pixels calibrated by hand{}.",
                count(self.sizes)
            )
        });
        let all: Vec<String> = values.into_iter().chain(sizes).collect();
        (!all.is_empty()).then(|| all.join(" "))
    }
}

struct Source {
    /// Those of the scope that this run has.
    images: Vec<usize>,
    scope: Arc<Scope>,
    rois: Vec<(usize, Arc<Roi>)>,
    infos: Vec<[u32; 2]>,
    cancel: CancelToken,
    to: Target,
}

enum Target {
    Nowhere,
    Frame(Arc<Mutex<Option<LoadedFrame>>>),
    Files(Arc<Writer>),
}

impl Images for Source {
    fn read(&self, image: usize) -> Result<Arc<[f32]>, String> {
        let place = &self.scope.places[self.images[image]];
        let failed = |_| format!("Image {} cannot be read.", image + 1);
        let read = films::source().decode(&place.source, &self.cancel);
        let read = read.map_err(failed)?;
        // What was told about it, and what is said about the result, would be wrong.
        let (now, told) = (&read.header, &self.scope.headers[self.images[image]]);
        let set = |h: &FrameHeader| (h.changed, h.by_hand, h.pixel_spacing);
        if set(now) != set(told) {
            return Err("Somebody has changed an image meanwhile. Run it again.".into());
        }
        match read.frame.pixels {
            Pixels::Gray(values) => Ok(values),
            Pixels::Rgba8(_) => Err(format!("Image {} is in colour.", image + 1)),
        }
    }

    fn mask(&self, roi: usize) -> Option<Vec<u8>> {
        let (image, roi) = self.rois.get(roi)?;
        let [columns, rows] = self.infos[*image];
        let mask = roi.mask(columns, rows)?;
        let (left, top, width, _) = mask.bounds();
        let mut out = vec![0; columns as usize * rows as usize];
        for (n, _) in mask.data().iter().enumerate().filter(|v| *v.1 != 0) {
            let (x, y) = (n as u32 % width, n as u32 / width);
            let (x, y) = (
                i64::from(left) + i64::from(x),
                i64::from(top) + i64::from(y),
            );
            if (0..i64::from(columns)).contains(&x) && (0..i64::from(rows)).contains(&y) {
                out[y as usize * columns as usize + x as usize] = 1;
            }
        }
        Some(out)
    }

    fn write(&self, image: usize, values: Vec<f32>) -> Result<(), String> {
        let n = self.images[image];
        match &self.to {
            Target::Nowhere => Ok(()),
            Target::Frame(to) => {
                let header = Arc::clone(&self.scope.headers[n]);
                let read = films::source().decode(&self.scope.places[n].source, &self.cancel);
                let mut frame = read.map_err(|e| e.to_string())?.frame.clone();
                frame.pixels = Pixels::Gray(values.into());
                *crate::tasks::lock(to) = Some(LoadedFrame::new(frame, header));
                Ok(())
            }
            Target::Files(writer) => {
                writer.write(n, &self.scope.headers[n], &self.scope.places[n], &values)
            }
        }
    }
}

fn kind(shape: &Shape) -> &'static str {
    match shape {
        Shape::Length { .. } => "line",
        Shape::Angle { .. } => "angle",
        Shape::Cobb { .. } => "cobb_angle",
        Shape::Axis(_) => "bone_axis",
        Shape::Perpendicular { .. } => "perpendicular_distance",
        Shape::Rect { .. } => "rectangle",
        Shape::Oval { .. } => "oval",
        Shape::ClosedPolygon(_) => "polygon",
        Shape::OpenPolygon(_) => "open_polygon",
        Shape::Pencil(_) => "pencil",
        Shape::Point(_) => "point",
        Shape::Text { .. } => "text",
        Shape::Arrow { .. } => "arrow",
        Shape::Brush(_) => "mask",
        Shape::Layer(_) => "layer",
    }
}

/// Makes the preview, writes the files, or neither, and waits for the end.
pub fn go(
    order: Order,
    writer: Option<Arc<Writer>>,
    control: &Arc<Control>,
) -> Result<(Made, Option<LoadedFrame>), Ended> {
    let Order {
        manifest,
        module,
        patient,
        values,
        scope,
        front,
        rois,
        preview,
    } = order;
    let same = |p: &Place| {
        let front = front.as_ref();
        front.is_some_and(|f| p.image == f.image && p.source.frame == f.source.frame)
    };
    let current = scope.places.iter().position(same);
    let images = match (manifest.works_on, current) {
        (WorksOn::Image, Some(n)) => vec![n],
        (WorksOn::Image, None) => {
            return Err(Ended::Unreadable("The image is not there any more.".into()));
        }
        _ => (0..scope.places.len()).collect(),
    };
    let current = images.iter().position(|n| Some(*n) == current);
    let by_hand = ByHand::of(images.iter().map(|n| &*scope.headers[*n]));
    if let Some(writer) = &writer {
        writer.about(by_hand);
    }
    let mut info = Vec::new();
    let mut drawn = Vec::new();
    for (place, roi, selected) in rois {
        // A picture over the image is nothing to calculate with.
        if matches!(roi.shape, Shape::Layer(_)) {
            continue;
        }
        let is_it = |n: &usize| {
            let there = &scope.places[*n];
            there.image == place.image && there.source.frame == place.source.frame
        };
        let Some(image) = images.iter().position(is_it) else {
            continue;
        };
        let area = !matches!(roi.shape, Shape::OpenPolygon(_) | Shape::Text { .. })
            && roi.mask(1, 1).is_some();
        info.push(RoiInfo {
            image,
            name: scope.scrub(&roi.name),
            kind: kind(&roi.shape),
            selected,
            area,
            points: roi.shape.handles().iter().map(|p| [p.x, p.y]).collect(),
        });
        drawn.push((image, roi));
    }
    // Those that are there count as well, or each run would add as many again.
    let mut on_image = vec![0; images.len()];
    for (image, _) in &drawn {
        on_image[*image] += 1;
    }
    let infos: Vec<ImageInfo> = images.iter().map(|n| scope.infos[*n].clone()).collect();
    let write = match current.filter(|_| preview) {
        Some(n) => [n, n + 1],
        None => [0, images.len()],
    };
    let input = Input {
        preview,
        parameters: values,
        series: scope.series.clone(),
        current,
        write,
        rois: info,
        patient: patient.then(|| scope.patient.clone()),
        images: infos.clone(),
        ..Default::default()
    };
    let picture = Arc::new(Mutex::new(None));
    let to = match (preview, writer) {
        (true, _) => Target::Frame(Arc::clone(&picture)),
        (false, Some(writer)) => Target::Files(writer),
        _ => Target::Nowhere,
    };
    let places: Vec<Place> = images.iter().map(|n| scope.places[*n].clone()).collect();
    let source = Source {
        images,
        scope,
        rois: drawn,
        infos: infos.iter().map(|i| [i.columns, i.rows]).collect(),
        cancel: CancelToken::default(),
        to,
    };
    let title = manifest.title();
    // One processor stays for the window.
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get().saturating_sub(1));
    let job = Job {
        limits: Limits {
            seconds: if preview { PREVIEW_SECONDS } else { u32::MAX },
            threads: threads.max(1),
        },
        manifest,
        input,
        images: Arc::new(source),
    };
    let mut output = viewer_plugin::run(&module, job, control)?;
    for new in &output.rois {
        on_image[new.image] += 1;
        if on_image[new.image] > ROIS_OF_AN_IMAGE {
            return Err(Ended::Wrong(too_many(new.image)));
        }
    }
    let marked = |new: viewer_plugin::NewRoi| {
        let mut roi = new.roi;
        // On the image, and in the files with ROIs.
        roi.name = match roi.name.as_str() {
            "" => title.clone(),
            name => format!("{name} [{title}]"),
        };
        let comment = std::mem::take(&mut roi.comments);
        let mut made = format!("Made by the plug-in {title}. Not for diagnostic use. ");
        if let Some(note) = by_hand.note() {
            made += &format!("{note} ");
        }
        made += &comment;
        roi.comments = made.trim_end().to_owned();
        (places[new.image].clone(), roi)
    };
    let rois = std::mem::take(&mut output.rois);
    let made = Made {
        rois: rois.into_iter().map(marked).collect(),
        output,
        note: by_hand.note(),
    };
    let picture = crate::tasks::lock(&picture).take();
    Ok((made, picture))
}
