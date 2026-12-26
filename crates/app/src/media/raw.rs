//! "Export to Raw Data": the values of the pixels in one file for each series, and beside it a
//! description that other programs and our own import read. Nothing here draws.
//!
//! Horos writes a file for each image, always with 16 bits, and nothing that says what is in
//! it. Here values that do not fit into 16 bits are written as floating point numbers.

use super::export::What;
use crate::browser::series_title;
use crate::films;
use crate::pacs::export::is_inside;
use crate::pacs::widgets::count;
use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use viewer_dicom_core::{RawDescription, RawFormat, RawKind, RawOrder, raw_values};
use viewer_engine::{CancelToken, FrameHeader, FrameSource, LoadError};
use viewer_library::{Library, SeriesId, StudyId};
use viewer_types::FrameRef;

#[derive(Clone, Debug, PartialEq)]
pub struct Series {
    pub id: SeriesId,
    pub title: String,
    pub images: u32,
}

/// The series with images, of studies or as they were chosen.
pub fn collect(library: &Library, what: &What) -> Result<Vec<Series>, String> {
    let failed = |e: viewer_library::Error| format!("The library cannot be read: {e}.");
    let mut out = Vec::new();
    let mut add = |study: StudyId, only: Option<SeriesId>| {
        for row in library.series(study).map_err(failed)? {
            if row.frame_count > 0 && only.is_none_or(|id| id == row.id) {
                out.push(Series {
                    id: row.id,
                    title: format!("{} {}", row.modality, series_title(&row)),
                    images: row.frame_count,
                });
            }
        }
        Ok::<_, String>(())
    };
    match what {
        What::Studies(ids) => ids.iter().try_for_each(|id| add(*id, None))?,
        What::Series(ids) => {
            for id in ids {
                let files = library.series_files(*id).map_err(failed)?;
                if let Some(file) = files.first() {
                    add(file.study, Some(*id))?;
                }
            }
        }
    }
    Ok(out)
}

#[derive(Clone)]
pub struct Order {
    pub series: Vec<SeriesId>,
    /// A folder that exists.
    pub folder: PathBuf,
    /// Of the folder that is made in it.
    pub name: String,
    /// Name, ID, dates and descriptions go into the descriptions.
    pub patient: bool,
}

/// What was made.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Outcome {
    /// The new folder, if there is something in it.
    pub made: Option<PathBuf>,
    /// Each file with its description in words.
    pub files: Vec<String>,
    /// Images that could not be read.
    pub missing: usize,
    pub stopped: Option<String>,
}

enum Trouble {
    Cancelled,
    Io(std::io::Error),
    /// It cannot be read.
    Image(usize),
    /// The values need another type.
    Kind,
}

impl From<std::io::Error> for Trouble {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}

/// Images that make one file.
struct Part {
    images: Vec<(FrameRef, FrameHeader)>,
}

/// Images belong together when they have the same shape, direction and kind of values.
fn belongs(a: &FrameHeader, b: &FrameHeader) -> bool {
    let shape = |h: &FrameHeader| (h.width, h.height, h.color, h.pixel_spacing);
    let near = |a: [f64; 3], b: [f64; 3]| (0..3).all(|i| (a[i] - b[i]).abs() < 1e-3);
    let direction = match (&a.geometry, &b.geometry) {
        (Some(a), Some(b)) => near(a.row_dir, b.row_dir) && near(a.col_dir, b.col_dir),
        (None, None) => true,
        _ => false,
    };
    let values = a.unit == b.unit && a.changed == b.changed && a.by_hand == b.by_hand;
    shape(a) == shape(b) && direction && values
}

/// Makes the folder. It has its name only when all is in it. `progress` gets the images that
/// are done, and all.
pub fn run(
    library: &Library,
    order: &Order,
    cancel: &CancelToken,
    mut progress: impl FnMut(usize, usize),
) -> Outcome {
    let mut out = Outcome::default();
    let to = order.folder.join(&order.name);
    let place = is_inside(&order.folder, library.root());
    let refused = match place {
        Ok(false) if to.symlink_metadata().is_ok() => Some("There is something with this name."),
        Ok(false) => None,
        Ok(true) => Some("The library is no place for an export. Choose another folder."),
        Err(_) => Some("The folder cannot be opened."),
    };
    if let Some(refused) = refused {
        out.stopped = Some(refused.into());
        return out;
    }
    let part = order
        .folder
        .join(format!("{}.{}.part", order.name, std::process::id()));
    let all = |out: &mut Outcome| -> Result<(), String> {
        let failed = |e: viewer_library::Error| format!("The library cannot be read: {e}.");
        let mut series = Vec::new();
        for id in &order.series {
            series.push(library.frame_entries(*id).map_err(failed)?);
        }
        let total = series.iter().map(Vec::len).sum();
        fs::create_dir(&part).map_err(|e| written(&e))?;
        let mut done = 0;
        for (n, entries) in series.into_iter().enumerate() {
            let images = entries.into_iter().map(|e| e.source).collect();
            let name = format!("Series {}", n + 1);
            let mut step = |more: usize| progress((done + more).min(total), total);
            let count = write(&part, &name, images, order.patient, cancel, out, &mut step);
            done += count.map_err(|e| match e {
                Trouble::Cancelled => "Cancelled.".to_owned(),
                Trouble::Io(e) => written(&e),
                Trouble::Image(_) | Trouble::Kind => "The images cannot be read.".into(),
            })?;
        }
        if out.files.is_empty() {
            return Err("No image could be read.".into());
        }
        fs::rename(&part, &to).map_err(|e| written(&e))?;
        out.made = Some(to);
        Ok(())
    };
    if let Err(why) = all(&mut out) {
        out.files.clear();
        out.stopped = Some(why);
        // Only what was made here.
        let _ = fs::remove_dir_all(&part);
    }
    out
}

fn written(e: &std::io::Error) -> String {
    match e.kind() {
        std::io::ErrorKind::StorageFull => "There is no more room in the folder.".into(),
        kind => format!("The files cannot be written: {kind}."),
    }
}

/// Writes a series. Gives the number of its images.
fn write(
    folder: &Path,
    name: &str,
    images: Vec<FrameRef>,
    patient: bool,
    cancel: &CancelToken,
    out: &mut Outcome,
    progress: &mut dyn FnMut(usize),
) -> Result<usize, Trouble> {
    let source = films::source();
    let all = images.len();
    let mut parts: Vec<Part> = Vec::new();
    for image in images {
        cancel.check().map_err(|_| Trouble::Cancelled)?;
        let Ok(header) = source.header(&image) else {
            out.missing += 1;
            continue;
        };
        match parts.iter_mut().find(|p| belongs(&p.images[0].1, &header)) {
            Some(part) => part.images.push((image, header)),
            None => parts.push(Part {
                images: vec![(image, header)],
            }),
        }
    }
    let several = parts.len() > 1;
    let mut done = 0;
    for (n, mut part) in parts.into_iter().enumerate() {
        let name = match several {
            true => format!("{name}, part {}", n + 1),
            false => name.to_owned(),
        };
        let count = part.images.len();
        let path = folder.join(format!("{name}.raw"));
        let mut kinds = match part.images[0].1.color {
            true => vec![RawKind::Rgb8],
            false => vec![RawKind::F32, RawKind::U16, RawKind::I16],
        };
        let kind = loop {
            let Some(kind) = kinds.last().copied() else {
                return Err(Trouble::Kind);
            };
            if part.images.is_empty() {
                break kind;
            }
            let mut step = |n| progress(done + n);
            match pixels(&path, kind, &part, &source, cancel, &mut step) {
                Ok(()) => break kind,
                Err(Trouble::Kind) => drop(kinds.pop()),
                // Without it, from the beginning, so that no place in the file is wrong.
                Err(Trouble::Image(at)) => {
                    part.images.remove(at);
                    out.missing += 1;
                }
                Err(e) => return Err(e),
            }
        };
        done += count;
        if part.images.is_empty() {
            let _ = fs::remove_file(&path);
            continue;
        }
        describe(folder, &name, kind, &part, patient, out)?;
    }
    Ok(all)
}

fn pixels(
    path: &Path,
    kind: RawKind,
    part: &Part,
    source: &dyn FrameSource,
    cancel: &CancelToken,
    progress: &mut dyn FnMut(usize),
) -> Result<(), Trouble> {
    let mut file = BufWriter::new(File::create(path)?);
    let mut bytes = Vec::new();
    for (n, (image, header)) in part.images.iter().enumerate() {
        cancel.check().map_err(|_| Trouble::Cancelled)?;
        let loaded = match source.decode(image, cancel) {
            Ok(loaded) if *loaded.header == *header => loaded,
            Err(LoadError::Cancelled) => return Err(Trouble::Cancelled),
            _ => return Err(Trouble::Image(n)),
        };
        bytes.clear();
        if !raw_values(kind, &loaded.frame.pixels, &mut bytes) {
            return Err(Trouble::Kind);
        }
        file.write_all(&bytes)?;
        progress(n + 1);
    }
    file.flush()?;
    file.get_ref().sync_all()?;
    Ok(())
}

fn describe(
    folder: &Path,
    name: &str,
    kind: RawKind,
    part: &Part,
    patient: bool,
    out: &mut Outcome,
) -> Result<(), Trouble> {
    let first = &part.images[0].1;
    let planes: Vec<_> = part.images.iter().map(|i| i.1.geometry).collect();
    let order = RawOrder::of(&planes);
    let distance = match order {
        RawOrder::Regular(_, distance) => Some(distance),
        _ => None,
    };
    let mut more = vec![(
        "Derived",
        "values of the pixels as a viewer uses them, after the rescaling that the DICOM files \
         ask for. Not for diagnostic use"
            .to_owned(),
    )];
    let unit = match first.unit.label() {
        "" => "unknown",
        unit => unit,
    };
    more.push(("PixelUnit", unit.into()));
    let mut say = |is: bool, name, text: &str| {
        if is {
            more.push((name, text.to_owned()));
        }
    };
    let detector = "measured at the detector, not in the patient";
    say(
        first.spacing_at_detector,
        "PixelWidthAndHeightAre",
        detector,
    );
    say(first.by_hand, "PixelWidthAndHeightAre", "set by hand");
    say(first.changed, "ValuesWere", "changed by hand");
    let mut headers = part.images.iter().map(|i| &i.1);
    say(
        headers.any(|h| h.shutter.is_some() || h.shutter_fault),
        "Shutter",
        "The file has a shutter. These are all values, also those below it.",
    );
    let file = &first.file;
    let text = |t: &Option<String>| t.clone().unwrap_or_default();
    say(true, "Modality", &text(&file.modality));
    if patient {
        for (name, value) in [
            ("PatientName", &file.patient_name),
            ("PatientID", &file.patient_id),
            ("StudyDate", &file.study_date),
            ("StudyDescription", &file.study_description),
            ("SeriesDescription", &file.series_description),
        ] {
            say(value.is_some(), name, &text(value));
        }
    } else {
        let why = "left out here. The images themselves may still show who it is";
        say(true, "Patient", why);
    }
    let uneven = order.place().is_none() && planes.iter().any(Option::is_some);
    let positions = format!("{name}, positions.txt");
    say(uneven, "PositionsOfImages", &positions);
    let description = RawDescription {
        format: RawFormat {
            width: first.width,
            height: first.height,
            frames: u32::try_from(part.images.len()).map_err(|_| Trouble::Kind)?,
            kind,
            big_endian: false,
            offset: 0,
            spacing: first.pixel_spacing,
            distance,
        },
        order,
        file: format!("{name}.raw"),
        more,
    };
    fs::write(folder.join(format!("{name}.mhd")), description.write())?;
    if uneven {
        let mut list = String::from(
            "Image\tImagePositionPatient, mm\tImageOrientationPatient, along the row and down \
             the column\r\n",
        );
        for (n, plane) in planes.iter().enumerate() {
            let place = plane.map_or("unknown\tunknown".into(), |p| {
                let [x, y, z] = p.origin;
                let ([a, b, c], [d, e, f]) = (p.row_dir, p.col_dir);
                format!("{x} {y} {z}\t{a} {b} {c} {d} {e} {f}")
            });
            list += &format!("{}\t{place}\r\n", n + 1);
        }
        fs::write(folder.join(positions), list)?;
    }
    let images = count(part.images.len(), "image", "images");
    let kind = match kind {
        RawKind::Rgb8 => "RGB",
        RawKind::F32 => "32 bit floating point",
        RawKind::U16 => "16 bit unsigned",
        _ => "16 bit signed",
    };
    let sizes = match (first.pixel_spacing, order) {
        (None, _) => ", size of the pixels unknown",
        (_, RawOrder::Regular(..) | RawOrder::Single(_)) => "",
        (_, RawOrder::Unknown) => ", distance of the images unknown",
        _ => ", distances of the images not equal",
    };
    let (w, h) = (first.width, first.height);
    out.files
        .push(format!("{name}.raw: {images} of {w} x {h}, {kind}{sizes}"));
    Ok(())
}
