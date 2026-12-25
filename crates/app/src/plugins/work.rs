//! Between the library and a plug-in: what it is told, the values of the images, and where its
//! images go. On other threads, because files are read.

use super::save::Writer;
use crate::films;
use crate::roi::{Place, is_roi_series};
use std::collections::BTreeSet;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use viewer_engine::{CancelToken, FrameHeader, FrameSource, LoadedFrame};
use viewer_library::{FilesHeld, Library, SeriesId, StudyId, StudyRow};
use viewer_plugin::{
    Control, Ended, ImageInfo, Images, Input, Job, Limits, Manifest, Module, Output, Patient,
    RoiInfo, SeriesInfo, Values, WorksOn, scrub,
};
use viewer_roi::{Roi, Shape};
use viewer_types::Pixels;

/// So long for a preview, whatever the plug-in may take otherwise.
const PREVIEW_SECONDS: u32 = 10;

/// What a plug-in is told about a series or a study, without values.
pub struct Scope {
    pub places: Vec<Place>,
    pub headers: Vec<Arc<FrameHeader>>,
    infos: Vec<ImageInfo>,
    series: Vec<SeriesInfo>,
    pub patient: Patient,
    /// Names and IDs that no plug-in gets unasked.
    known: Vec<String>,
    _held: FilesHeld,
}

/// Of a series, or without one, of all series of the study.
pub fn scope(
    library: &Library,
    study: StudyId,
    series: Option<SeriesId>,
    control: &Control,
    done: &AtomicUsize,
) -> Result<Scope, String> {
    let gone = "The study is not in the library any more.";
    let held = library.hold_files();
    let all = library.series(study).map_err(|e| e.to_string())?;
    let wanted = |s: &&viewer_library::SeriesRow| match series {
        Some(id) => s.id == id,
        None => s.frame_count > 0 && !is_roi_series(s),
    };
    // Of merged studies those that the images belong to.
    let of = |s: &viewer_library::SeriesRow| s.merged_from.as_ref().map_or(study, |m| m.study.id);
    let studies: BTreeSet<StudyId> = all.iter().filter(wanted).map(of).collect();
    let mut rows = Vec::new();
    for study in studies {
        let row = library.separate_study(study).map_err(|e| e.to_string())?;
        rows.push(row.ok_or(gone)?);
    }
    let known = rows
        .iter()
        .flat_map(|r| [r.patient_name.as_str(), r.patient_id.as_str()]);
    let known: Vec<&str> = known.collect();
    let who = |r: &StudyRow| Patient {
        name: r.patient_name.clone(),
        id: r.patient_id.clone(),
        born: r.patient_birth_date.clone(),
        sex: r.patient_sex.clone(),
    };
    // Nobody when they are of several.
    let key = |r: &StudyRow| {
        let Patient {
            name,
            id,
            born,
            sex,
        } = who(r);
        [name, id, born, sex]
    };
    let first = rows.first();
    let patient = first.filter(|f| rows.iter().all(|r| key(r) == key(f)));
    let mut out = Scope {
        places: Vec::new(),
        headers: Vec::new(),
        infos: Vec::new(),
        series: Vec::new(),
        patient: patient.map(who).unwrap_or_default(),
        known: known.iter().map(|k| (*k).to_owned()).collect(),
        _held: held,
    };
    let source = films::source();
    for (n, s) in all.iter().filter(wanted).enumerate() {
        let entries = library.frame_entries(s.id).map_err(|e| e.to_string())?;
        out.series.push(SeriesInfo {
            number: s.series_number,
            modality: s.modality.clone(),
            description: scrub(&s.description, &known),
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
        match read.map_err(failed)?.frame.pixels {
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
        Shape::Rect { .. } => "rectangle",
        Shape::Oval { .. } => "oval",
        Shape::ClosedPolygon(_) => "polygon",
        Shape::OpenPolygon(_) => "open_polygon",
        Shape::Pencil(_) => "pencil",
        Shape::Point(_) => "point",
        Shape::Text { .. } => "text",
        Shape::Arrow { .. } => "arrow",
        Shape::Brush(_) => "mask",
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
    let known: Vec<&str> = scope.known.iter().map(String::as_str).collect();
    let mut info = Vec::new();
    let mut drawn = Vec::new();
    for (place, roi, selected) in rois {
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
            name: scrub(&roi.name, &known),
            kind: kind(&roi.shape),
            selected,
            area,
            points: roi.shape.handles().iter().map(|p| [p.x, p.y]).collect(),
        });
        drawn.push((image, roi));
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
    let marked = |new: viewer_plugin::NewRoi| {
        let mut roi = new.roi;
        // On the image, and in the files with ROIs.
        roi.name = match roi.name.as_str() {
            "" => title.clone(),
            name => format!("{name} [{title}]"),
        };
        let comment = std::mem::take(&mut roi.comments);
        let made = format!("Made by the plug-in {title}. Not for diagnostic use. {comment}");
        roi.comments = made.trim_end().to_owned();
        (places[new.image].clone(), roi)
    };
    let rois = std::mem::take(&mut output.rois);
    let made = Made {
        rois: rois.into_iter().map(marked).collect(),
        output,
    };
    let picture = crate::tasks::lock(&picture).take();
    Ok((made, picture))
}
