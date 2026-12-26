//! Pictures as they are on the screen, with their ROIs and texts, as new images in the study:
//! Secondary Captures in colours. Each has a UID of its own and names the images it was made
//! of. Those stay as they are.
//!
//! They keep their place in the patient and the size of their pixels where that is known, also
//! when the view is enlarged or turned. A size that was calibrated by hand is only in the words,
//! as other programs could not tell it from a true one.

use super::work::{self, Size, Sizes};
use crate::films;
use crate::mpr::save::{FOLDER, Taking, decimal, decimals};
use crate::print::Images;
use crate::roi::derived::{MadeOf, Others, Patients, put, samples};
use crate::viewer::remade::Remade;
use crate::volume3d::save::{
    Words, begin, finish, names_in_pixels, new_uid, put_named, reference_indicator, take_image,
};
use dicom_core::PrimitiveValue;
use dicom_core::VR;
use dicom_core::value::DataSetSequence;
use dicom_core::{DataElement, Tag};
use dicom_dictionary_std::tags;
use dicom_object::InMemDicomObject;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use viewer_dicom_core::DicomFile;
use viewer_engine::{CancelToken, FrameHeader, header_edge_labels};
use viewer_film::{Film, Typesetter};
use viewer_library::{Library, StudyId};
use viewer_types::{PlaneGeometry, Vec3, dot};

pub const SAFETY: &str = "(not for diagnostic use)";
const NUMBER: &str = "9800";
const STOPPED: &str = "it was stopped";

/// Pictures for the study, one for each page of the film.
pub struct Order {
    /// The one that is open. Its images can belong to others that were merged into it.
    pub study: StudyId,
    pub film: Arc<Film>,
    pub sizes: Sizes,
    pub images: Vec<Image>,
    /// Of the new series, without the warning.
    pub name: String,
    /// The new images are marked as key images.
    pub key: bool,
}

/// What the film does not know about one of its pictures.
#[derive(Clone)]
pub struct Image {
    /// The study of its file.
    pub study: Option<StudyId>,
    pub made: Option<(Arc<Remade>, usize)>,
    /// How many ROIs are drawn on it.
    pub rois: usize,
    /// The patient, or names and texts of ROIs, are in the pixels.
    pub named: bool,
    /// Texts of the file are, which nobody has looked at.
    pub text: bool,
    /// The images of the other windows in the same picture.
    pub beside: Vec<Beside>,
}

/// The study of the file, and what has made the image of it.
pub type Beside = (Option<StudyId>, Option<(Arc<Remade>, usize)>);

impl Image {
    /// All images in the picture.
    fn parts(&self) -> impl Iterator<Item = (Option<StudyId>, Option<&(Arc<Remade>, usize)>)> {
        let first = (self.study, self.made.as_ref());
        let beside = self.beside.iter().map(|b| (b.0, b.1.as_ref()));
        std::iter::once(first).chain(beside)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stored {
    pub images: usize,
    /// One for each study.
    pub series: usize,
    /// Images that cannot be read.
    pub missing: usize,
}

/// The name of a series with the warning, as long as DICOM allows.
pub fn description(name: &str) -> String {
    let name: String = name.trim().chars().take(64 - SAFETY.len() - 1).collect();
    format!("{} {SAFETY}", name.trim()).trim().to_owned()
}

/// First all files beside the library, and then all of them into it. Otherwise it says what went
/// wrong, and how many are there.
pub fn store(
    order: &Order,
    library: &Library,
    texts: &mut Typesetter,
    cancel: &CancelToken,
    progress: &mut dyn FnMut(usize),
) -> Result<Stored, (String, usize)> {
    let nothing = |e: String| (e, 0);
    let folder = library.root().join(FOLDER);
    let folder = folder.join(new_uid().map_err(nothing)?);
    let made = write(order, library, &folder, texts, cancel, progress);
    let result = made.map_err(nothing).and_then(|(files, stored)| {
        let _taking = Taking::begin();
        if cancel.is_cancelled() {
            return Err(nothing(STOPPED.into()));
        }
        for (i, (file, study)) in files.iter().enumerate() {
            let image = take_image(library, file, *study).map_err(|e| (e, i))?;
            if order.key {
                let marked = library.set_key_image(image, 0, true);
                marked.map_err(|e| (e.to_string(), i + 1))?;
            }
        }
        Ok(stored)
    });
    let _ = std::fs::remove_dir_all(&folder);
    result
}

type Files = Vec<(PathBuf, StudyId)>;

fn write(
    order: &Order,
    library: &Library,
    folder: &Path,
    texts: &mut Typesetter,
    cancel: &CancelToken,
    progress: &mut dyn FnMut(usize),
) -> Result<(Files, Stored), String> {
    let failed = |e: std::io::Error| match e.kind() {
        std::io::ErrorKind::StorageFull => "the disk is full".to_owned(),
        kind => format!("the files cannot be written: {kind}"),
    };
    let gone = || "an image is not in the study any more".to_owned();
    if order.images.len() != order.film.pages() {
        return Err("the pictures have changed".into());
    }
    // Before anything is made: no picture may show two patients.
    let nobody = Patients::new(library, order.study)?;
    let mut others: Vec<(*const Remade, Others)> = Vec::new();
    let kept = Images::default();
    for (page, image) in order.images.iter().enumerate() {
        let mut patients = nobody.nobody();
        if image.beside.len() + 1 != order.film.on_page(page).count() {
            return Err("the pictures have changed".into());
        }
        for ((study, made), (picture, _)) in image.parts().zip(order.film.on_page(page)) {
            patients.add(study.ok_or_else(gone)?);
            patients.add_sources(std::slice::from_ref(&picture.source))?;
            let Some((made, at)) = made else {
                continue;
            };
            patients.add_sources(&made.sources(*at))?;
            if let Some((series, wanted)) = made.other() {
                patients.add_series(series)?;
                if !others.iter().any(|o| o.0 == Arc::as_ptr(made)) {
                    let stop = || cancel.is_cancelled();
                    let read = Others::read(library, series, wanted, &kept, &stop)?;
                    others.push((Arc::as_ptr(made), read));
                }
            }
        }
        patients.is_one()?;
    }

    std::fs::create_dir_all(folder).map_err(failed)?;
    let source = films::source();
    let mut made_of = MadeOf::default();
    let mut open: Option<(PathBuf, DicomFile)> = None;
    // One series for each study, with the number of its last image.
    let mut series: BTreeMap<StudyId, (String, u32)> = BTreeMap::new();
    let mut files = Files::new();
    let mut missing = 0;
    let description = description(&order.name);
    for (page, image) in order.images.iter().enumerate() {
        let study = image.study.ok_or_else(gone)?;
        let size = order.sizes.of(&order.film, page);
        let alone = work::alone(&order.film, page, size).map_err(|e| e.to_string())?;
        let (film, page) = alone.as_ref().map_or((&*order.film, page), |f| (f, 0));
        let drawn = work::draw(film, page, size, &source, texts, cancel);
        let (rgb, lost) = drawn.map_err(|e| match e {
            viewer_film::Error::Cancelled => STOPPED.to_owned(),
            e => e.to_string(),
        })?;
        progress(files.len() + missing + 1);
        if lost {
            missing += 1;
            continue;
        }
        let (picture, _) = film.on_page(page).next().ok_or_else(gone)?;
        let path = &picture.source.path;
        if open.as_ref().is_none_or(|o| o.0 != *path) {
            let file = DicomFile::open(path).map_err(|_| "an image cannot be read")?;
            open = Some((path.clone(), file));
        }
        let (_, file) = open.as_ref().ok_or_else(gone)?;
        let mut sources = Vec::new();
        for ((_, made), (picture, _)) in image.parts().zip(film.on_page(page)) {
            let Some((made, at)) = made else {
                sources.push(picture.source.clone());
                continue;
            };
            sources.extend(made.sources(*at));
            let other = others.iter().find(|o| o.0 == Arc::as_ptr(made));
            sources.extend(
                other.map_or_else(Vec::new, |o| o.1.beside(picture.header.geometry.as_ref())),
            );
        }
        let about: Vec<_> = sources.iter().map(|s| made_of.about(s)).collect();
        let stated = names_in_pixels(about.iter().map(|a| a.named.as_deref()));
        let number = match series.get_mut(&study) {
            Some(known) => {
                known.1 += 1;
                known.1
            }
            None => {
                series.insert(study, (new_uid()?, 1));
                1
            }
        };
        let one = One {
            file,
            header: &picture.header,
            beside: film.on_page(page).skip(1).map(|p| &*p.0.header).collect(),
            placed: match image.beside.is_empty() {
                true => Placed::of(film, page, size, &picture.header),
                false => Placed::nowhere(),
            },
            size,
            image,
            series: &series[&study].0,
            description: &description,
            number,
            named: match stated {
                _ if image.named => Some("YES"),
                Some("NO") if image.text => None,
                stated => stated,
            },
            made_of: about.into_iter().filter_map(|a| a.item).collect(),
        };
        let name = folder.join(format!("{:05}.dcm", files.len()));
        std::fs::write(&name, one.bytes(rgb)?).map_err(failed)?;
        files.push((name, study));
    }
    if files.is_empty() {
        return Err("no image can be read".into());
    }
    let stored = Stored {
        images: files.len(),
        series: series.len(),
        missing,
    };
    Ok((files, stored))
}

/// Where the pixels of a picture are.
#[derive(Clone, Debug, PartialEq)]
pub enum Placed {
    /// In the patient.
    Plane(PlaneGeometry),
    /// Only which way they point, to the right and down. The size of a pixel, between rows and
    /// between columns, can be known all the same.
    Sides {
        sides: [String; 2],
        spacing: Option<[f64; 2]>,
        at_detector: bool,
    },
}

const MM: f64 = 25.4;

impl Placed {
    /// Of several images side by side, which have no place and no size together.
    fn nowhere() -> Self {
        Self::Sides {
            sides: Default::default(),
            spacing: None,
            at_detector: false,
        }
    }

    pub fn of(film: &Film, page: usize, size: Size, header: &FrameHeader) -> Self {
        let mut found = Self::Sides {
            sides: Default::default(),
            spacing: None,
            at_detector: header.spacing_at_detector,
        };
        let Some((rect, view)) = film.seen(page) else {
            return found;
        };
        let to_pixel = view.screen_to_pixel([rect.width, rect.height]);
        // From the middle of a pixel of the picture to one of the image.
        let mm = |n: f64| (n + 0.5) / size.dpi * MM;
        let at = |[x, y]: [f64; 2]| to_pixel.apply([mm(x) - rect.x, mm(y) - rect.y]);
        let step = MM / size.dpi;
        let steps = [[step, 0.0], [0.0, step]].map(|v| to_pixel.vector(v));

        let hand = header.by_hand;
        if let Some(plane) = header.geometry.filter(|_| !hand) {
            let mut plane = plane;
            // A thick slab is in the middle between its first and its last image.
            let slab = header.slab.as_ref().filter(|s| s.images > 1);
            if let Some(last) = slab.and_then(|s| s.last) {
                for (at, to) in plane.origin.iter_mut().zip(last.origin) {
                    *at += (to - *at) / 2.0;
                }
            }
            let origin = at([0.0; 2]);
            let ways = steps.map(|[c, r]| -> Vec3 {
                std::array::from_fn(|i| {
                    plane.row_dir[i] * c * plane.col_spacing
                        + plane.col_dir[i] * r * plane.row_spacing
                })
            });
            let long = ways.map(|w| dot(w, w).sqrt());
            let square = dot(ways[0], ways[1]).abs() < 1e-6 * long[0] * long[1];
            if long.iter().all(|l| l.is_finite() && *l > 0.0) && square {
                return Self::Plane(PlaneGeometry {
                    origin: plane.pixel_to_patient(origin[0], origin[1]),
                    row_dir: ways[0].map(|v| v / long[0]),
                    col_dir: ways[1].map(|v| v / long[1]),
                    col_spacing: long[0],
                    row_spacing: long[1],
                });
            }
        }
        if let Self::Sides { sides, spacing, .. } = &mut found {
            let letters = header_edge_labels(header, &view);
            *sides = [letters.right, letters.bottom].map(|l| l.to_string());
            let known = header.pixel_spacing.filter(|_| !hand);
            let known = known.filter(|s| s.iter().all(|v| v.is_finite() && *v > 0.0));
            *spacing = known.map(|[column, row]| {
                let long = steps.map(|[c, r]| (c * column).hypot(r * row));
                [long[1], long[0]]
            });
        }
        found
    }

    fn write(&self, file: &DicomFile, header: &FrameHeader, obj: &mut InMemDicomObject) {
        let mut decimals_ = |tag: Tag, values: &[f64]| {
            put(obj, tag, VR::DS, decimals(values).into());
        };
        match self {
            Self::Plane(plane) => {
                decimals_(tags::IMAGE_POSITION_PATIENT, &plane.origin);
                let directions = [plane.row_dir, plane.col_dir].concat();
                decimals_(tags::IMAGE_ORIENTATION_PATIENT, &directions);
                decimals_(tags::PIXEL_SPACING, &[plane.row_spacing, plane.col_spacing]);
                let thickness = match header.slab.as_ref().filter(|s| s.images > 1) {
                    Some(slab) => slab.thickness,
                    None => header.slice_thickness,
                };
                let thickness = thickness.map(decimal);
                let thickness = thickness.map_or(PrimitiveValue::Empty, Into::into);
                put(obj, tags::SLICE_THICKNESS, VR::DS, thickness);
                if let Some(uid) = file.metadata().frame_of_reference_uid.clone() {
                    put(obj, tags::FRAME_OF_REFERENCE_UID, VR::UI, uid.into());
                    let sides = reference_indicator(file);
                    put(obj, tags::POSITION_REFERENCE_INDICATOR, VR::LO, sides);
                }
            }
            Self::Sides {
                sides,
                spacing,
                at_detector,
            } => {
                if let Some(spacing) = spacing {
                    let tag = match at_detector {
                        true => tags::IMAGER_PIXEL_SPACING,
                        false => tags::PIXEL_SPACING,
                    };
                    decimals_(tag, spacing);
                }
                // Has to be there where no other element tells the directions.
                let known = sides.iter().all(|s| {
                    !s.is_empty()
                        && s.chars()
                            .all(|c| matches!(c, 'A' | 'P' | 'R' | 'L' | 'H' | 'F'))
                });
                let sides = match known {
                    true => PrimitiveValue::Strs(sides.to_vec().into()),
                    false => PrimitiveValue::Empty,
                };
                put(obj, tags::PATIENT_ORIENTATION, VR::CS, sides);
            }
        }
    }
}

struct One<'a> {
    file: &'a DicomFile,
    /// As the picture has it, after all that was done to the image.
    header: &'a FrameHeader,
    /// The other images in the picture.
    beside: Vec<&'a FrameHeader>,
    placed: Placed,
    size: Size,
    image: &'a Image,
    series: &'a str,
    description: &'a str,
    number: u32,
    named: Option<&'static str>,
    made_of: Vec<InMemDicomObject>,
}

impl One<'_> {
    /// What was done, without a name of anybody.
    fn words(&self) -> String {
        let what = match self.beside.len() {
            0 => "an image as it was".to_owned(),
            n => format!("{} images side by side as they were", n + 1),
        };
        let mut words =
            format!("Not for diagnostic use. Picture of {what} shown, with window and colours.");
        match self.image.rois {
            0 => {}
            1 => words += " One ROI is drawn in the pixels.",
            n => words += &format!(" {n} ROIs are drawn in the pixels."),
        }
        let headers = || std::iter::once(self.header).chain(self.beside.iter().copied());
        let mut done = Vec::new();
        for what in headers().flat_map(|h| h.done_to_it()) {
            let what = format!(" {}.", what.trim_end_matches('.'));
            if !done.contains(&what) {
                words += &what;
                done.push(what);
            }
        }
        if headers().any(|h| h.changed) {
            words += " Pixel values changed by hand.";
        }
        if headers().any(|h| h.by_hand) {
            words += " Lengths in the pixels come from a calibration by hand; the size of the \
                      pixels is not in this file.";
        }
        words + " The pixels are colours and no measured values."
    }

    fn bytes(&self, mut rgb: Vec<u8>) -> Result<Vec<u8>, String> {
        let derivation = self.words();
        let words = Words {
            series: self.series,
            series_number: NUMBER,
            description: self.description,
            number: self.number,
            image_type: "DERIVED\\SECONDARY",
            modality: "OT",
            photometric: "RGB",
            derivation: &derivation,
            named: false,
        };
        let (mut obj, instance) = begin(self.file, &words)?;
        let out = &mut obj;
        let comment = derivation.as_str().into();
        put(out, tags::IMAGE_COMMENTS, VR::LT, comment);
        let [Ok(columns), Ok(rows)] = self.size.pixels.map(u16::try_from) else {
            return Err("a picture is too large".into());
        };
        put(out, tags::ROWS, VR::US, rows.into());
        put(out, tags::COLUMNS, VR::US, columns.into());
        if !self.beside.is_empty() {
            // The other images can be of the other side.
            put(out, tags::LATERALITY, VR::CS, PrimitiveValue::Empty);
            out.remove_element(tags::IMAGE_LATERALITY);
        }
        self.placed.write(self.file, self.header, out);
        samples(out, 3, 8);
        put(out, tags::PLANAR_CONFIGURATION, VR::US, 0_u16.into());
        if !self.made_of.is_empty() {
            let items = DataSetSequence::from(self.made_of.clone());
            out.put(DataElement::new(tags::SOURCE_IMAGE_SEQUENCE, VR::SQ, items));
        }
        put_named(out, self.named);
        // Values have an even length.
        rgb.resize(rgb.len().next_multiple_of(2), 0);
        put(out, tags::PIXEL_DATA, VR::OB, rgb.into());
        finish(obj, &instance)
    }
}
