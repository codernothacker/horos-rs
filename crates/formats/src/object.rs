//! The DICOM files that are made of others: Secondary Captures, Parametric Maps for floating
//! point values, and Encapsulated PDFs. Each has new UIDs and says what it was made of.

use dicom_core::{DataElement, PrimitiveValue, Tag, VR};
use dicom_dictionary_std::{tags, uids};
use std::fs::File;
use std::io::{self, BufWriter, Read, Write};
use std::path::Path;
use std::sync::atomic::AtomicBool;
use viewer_dicom_core::dicom_object::{FileDicomObject, FileMetaTableBuilder, InMemDicomObject};
use viewer_dicom_core::{DicomFile, FloatImage, SIDES_UNKNOWN, put_parametric_map};
use viewer_report::{ENCAPSULATED_PDF, MAX_PDF, check_pdf};

use crate::nifti::{Grid, PlaceFrom};
use crate::{Content, Error, Kind, Nifti, Picture, Result, Source, ValueKind, go_on, sizes};

type Obj = InMemDicomObject;

const IMPLEMENTATION: &str = "2.25.98713640265187349016723580914467230158";

/// Values as DICOM writes them. Texts are cut to what an attribute can hold.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Patient {
    /// `Family^Given`.
    pub name: String,
    pub id: String,
    pub issuer: String,
    /// `YYYYMMDD` or empty.
    pub birth_date: String,
    /// `F`, `M`, `O` or empty.
    pub sex: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Study {
    /// Of a study that exists. Without it, a new one is made.
    pub uid: Option<String>,
    pub description: String,
    /// `YYYYMMDD`, or empty when nobody knows it.
    pub date: String,
    pub time: String,
    pub accession: String,
    pub id: String,
    pub referring: String,
}

/// What a person has said about the files.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct About {
    pub patient: Patient,
    pub study: Study,
    /// Of the images. Documents always have `DOC`.
    pub modality: String,
    /// Of the series. The format is added to it.
    pub description: String,
    /// `YYYYMMDD` and `HHMMSS` of now.
    pub now: [String; 2],
}

fn is_date(text: &str) -> bool {
    let part = |from: usize, to: usize| text.get(from..to).and_then(|t| t.parse::<u32>().ok());
    let digits = text.len() == 8 && text.bytes().all(|b| b.is_ascii_digit());
    let (Some(year), Some(month), Some(day)) = (part(0, 4), part(4, 6), part(6, 8)) else {
        return false;
    };
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let days = match month {
        2 if leap => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        1..=12 => 31,
        _ => 0,
    };
    digits && year > 0 && (1..=days).contains(&day)
}

impl About {
    /// A new study needs the name of a patient, and dates have to be some.
    pub fn check(&self) -> Result<()> {
        let empty = |t: &str| text(t, 64).is_empty();
        if self.study.uid.is_none() && empty(&self.patient.name) {
            return Err(Error::NoName);
        }
        let good = |t: &String| t.is_empty() || is_date(t);
        // What a file says that is there already is taken over as it is.
        match self.study.uid {
            None if !good(&self.patient.birth_date) => Err(Error::Date("date of birth")),
            None if !good(&self.study.date) => Err(Error::Date("date of the study")),
            _ => Ok(()),
        }
    }
}

/// What a file of a study says about its patient and itself, so that others can be added to
/// it. `None` when it does not say which study it is.
pub fn known(file: &DicomFile) -> Option<(Patient, Study)> {
    let get = |tag: Tag| {
        let value = file.data_set().get(tag).and_then(|e| e.to_str().ok());
        value.map_or(String::new(), |v| {
            v.trim_end_matches(['\0', ' ']).to_owned()
        })
    };
    let uid = get(tags::STUDY_INSTANCE_UID);
    let patient = Patient {
        name: get(tags::PATIENT_NAME),
        id: get(tags::PATIENT_ID),
        issuer: get(tags::ISSUER_OF_PATIENT_ID),
        birth_date: get(tags::PATIENT_BIRTH_DATE),
        sex: get(tags::PATIENT_SEX),
    };
    let study = Study {
        description: get(tags::STUDY_DESCRIPTION),
        date: get(tags::STUDY_DATE),
        time: get(tags::STUDY_TIME),
        accession: get(tags::ACCESSION_NUMBER),
        id: get(tags::STUDY_ID),
        referring: get(tags::REFERRING_PHYSICIAN_NAME),
        uid: Some(uid),
    };
    let is_there = study.uid.as_ref().is_some_and(|u| !u.is_empty());
    is_there.then_some((patient, study))
}

fn text(text: &str, most: usize) -> String {
    let clean = text
        .trim()
        .chars()
        .filter(|c| !c.is_control() && *c != '\\');
    clean.take(most).collect()
}

fn put(obj: &mut Obj, tag: Tag, vr: VR, value: impl Into<PrimitiveValue>) {
    let value: PrimitiveValue = value.into();
    obj.put(DataElement::new(tag, vr, value));
}

/// The number in at most 16 letters, as near to it as possible.
pub(crate) fn decimal(n: f64) -> String {
    let n = n + 0.0;
    let short = n.to_string();
    if short.len() <= 16 {
        return short;
    }
    let fixed = (0..=14).map(|digits| format!("{n:.digits$}"));
    let powers = (0..=14).map(|digits| format!("{n:.digits$e}"));
    let off = |text: &String| text.parse::<f64>().map_or(f64::INFINITY, |v| (v - n).abs());
    let fits = fixed.chain(powers).filter(|text| text.len() <= 16);
    fits.min_by(|a, b| off(a).total_cmp(&off(b)))
        .unwrap_or_default()
}

fn decimals(all: &[f64]) -> String {
    all.iter()
        .copied()
        .map(decimal)
        .collect::<Vec<_>>()
        .join("\\")
}

/// A PDF is stored as it is. Only its size, its beginning and its end are looked at.
pub fn read_pdf(path: &Path) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    let most = MAX_PDF as u64 + 1;
    File::open(path)?.take(most).read_to_end(&mut bytes)?;
    if bytes.len() > MAX_PDF {
        return Err(Error::TooLarge("a PDF may have 256 MB"));
    }
    check_pdf(&bytes).map_err(|_| Error::Damaged)?;
    Ok(bytes)
}

/// Images that belong together.
struct Series {
    uid: String,
    number: u32,
    description: String,
    /// Frame of reference.
    space: String,
}

/// An image or a document among others.
struct One<'a> {
    series: &'a Series,
    number: u64,
    class: &'a str,
    instance: &'a str,
    modality: &'a str,
    derivation: &'a str,
}

fn common(about: &About, study: &str, one: &One) -> Obj {
    let mut obj = Obj::new_empty();
    let o = &mut obj;
    let (p, s) = (&about.patient, &about.study);
    let [date, time] = &about.now;
    let number = one.number.to_string();
    let series_number = one.series.number.to_string();
    let texts: [(Tag, VR, &str); 27] = [
        (tags::SPECIFIC_CHARACTER_SET, VR::CS, "ISO_IR 192"),
        (tags::PATIENT_NAME, VR::PN, &text(&p.name, 324)),
        (tags::PATIENT_ID, VR::LO, &text(&p.id, 64)),
        (tags::PATIENT_BIRTH_DATE, VR::DA, &text(&p.birth_date, 8)),
        (tags::PATIENT_SEX, VR::CS, &text(&p.sex, 16)),
        (tags::STUDY_INSTANCE_UID, VR::UI, study),
        (tags::STUDY_DATE, VR::DA, &text(&s.date, 8)),
        (tags::STUDY_TIME, VR::TM, &text(&s.time, 14)),
        (tags::STUDY_ID, VR::SH, &text(&s.id, 16)),
        (tags::ACCESSION_NUMBER, VR::SH, &text(&s.accession, 16)),
        (
            tags::REFERRING_PHYSICIAN_NAME,
            VR::PN,
            &text(&s.referring, 324),
        ),
        (tags::STUDY_DESCRIPTION, VR::LO, &text(&s.description, 64)),
        (tags::SERIES_INSTANCE_UID, VR::UI, &one.series.uid),
        (tags::SERIES_NUMBER, VR::IS, &series_number),
        (tags::SERIES_DESCRIPTION, VR::LO, &one.series.description),
        (tags::MODALITY, VR::CS, one.modality),
        (tags::CONVERSION_TYPE, VR::CS, "WSD"),
        (tags::MANUFACTURER, VR::LO, "Viewer"),
        (tags::SOFTWARE_VERSIONS, VR::LO, env!("CARGO_PKG_VERSION")),
        (tags::SOP_CLASS_UID, VR::UI, one.class),
        (tags::SOP_INSTANCE_UID, VR::UI, one.instance),
        (tags::INSTANCE_NUMBER, VR::IS, &number),
        (tags::INSTANCE_CREATION_DATE, VR::DA, date),
        (tags::INSTANCE_CREATION_TIME, VR::TM, time),
        (tags::CONTENT_DATE, VR::DA, date),
        (tags::CONTENT_TIME, VR::TM, time),
        (tags::DERIVATION_DESCRIPTION, VR::ST, one.derivation),
    ];
    for (tag, vr, value) in texts {
        put(o, tag, vr, value);
    }
    if !p.issuer.is_empty() {
        put(o, tags::ISSUER_OF_PATIENT_ID, VR::LO, text(&p.issuer, 64));
    }
    obj
}

fn with_meta(obj: Obj, class: &str, instance: &str) -> Result<FileDicomObject<Obj>> {
    let meta = FileMetaTableBuilder::new()
        .media_storage_sop_class_uid(class)
        .media_storage_sop_instance_uid(instance)
        .implementation_class_uid(IMPLEMENTATION)
        .implementation_version_name("VIEWER_FORMAT_1")
        .transfer_syntax(uids::EXPLICIT_VR_LITTLE_ENDIAN);
    obj.with_meta(meta).map_err(|_| Error::Dicom)
}

/// Writes the object, and behind it its last element with the bytes, so that they are not
/// copied in memory.
fn store(
    obj: Obj,
    [class, instance]: [&str; 2],
    path: &Path,
    (tag, vr): (Tag, [u8; 2]),
    bytes: &[u8],
) -> Result<()> {
    let object = with_meta(obj, class, instance)?;
    let mut out = BufWriter::new(File::create_new(path)?);
    object.write_all(&mut out).map_err(|_| Error::Dicom)?;
    let even = u32::try_from(bytes.len().next_multiple_of(2));
    let even = even.map_err(|_| Error::TooLarge("the picture"))?;
    out.write_all(&tag.group().to_le_bytes())?;
    out.write_all(&tag.element().to_le_bytes())?;
    out.write_all(&vr)?;
    out.write_all(&[0, 0])?;
    out.write_all(&even.to_le_bytes())?;
    out.write_all(bytes)?;
    if bytes.len() % 2 == 1 {
        out.write_all(&[0])?;
    }
    out.flush()?;
    Ok(())
}

/// Where an image of a volume is, and what else only volumes have.
struct InVolume<'a> {
    of: &'a Nifti,
    grid: &'a Grid,
    from: PlaceFrom,
    slice: u32,
    time: u32,
    /// Least and greatest value to be shown.
    shown: Option<[f64; 2]>,
}

fn image(
    about: &About,
    study: &str,
    one: One,
    picture: &Picture,
    volume: Option<InVolume>,
    path: &Path,
) -> Result<()> {
    let mut derivation = one.derivation.to_owned();
    for change in &picture.changes {
        derivation = derivation + " " + change;
    }
    let one = One {
        derivation: &derivation,
        ..one
    };
    let mut obj = common(about, study, &one);
    let o = &mut obj;
    let kind = picture.kind;
    let [sample, samples] = sizes(kind);
    let float = matches!(kind, ValueKind::F32 | ValueKind::F64);
    let bits = sample as u16 * 8;
    put(o, tags::LATERALITY, VR::CS, "");
    // Both sides were compared with 65535.
    for (tag, value) in [
        (tags::SAMPLES_PER_PIXEL, samples as u16),
        (tags::ROWS, picture.height as u16),
        (tags::COLUMNS, picture.width as u16),
        (tags::BITS_ALLOCATED, bits),
    ] {
        put(o, tag, VR::US, value);
    }
    let colour = kind == ValueKind::Rgb8;
    let photometric = if colour { "RGB" } else { "MONOCHROME2" };
    put(o, tags::PHOTOMETRIC_INTERPRETATION, VR::CS, photometric);

    let place = volume.as_ref().map(|v| {
        let g = v.grid;
        let [across, down] = g.spacing;
        [
            decimals(&[down, across]),
            decimals(&g.position(v.slice)),
            decimals(&g.axes.concat()),
        ]
    });
    let distance = volume.as_ref().and_then(|v| v.grid.distance()).map(decimal);
    // The first value that is black, and the first one that is white.
    let shown = volume.as_ref().and_then(|v| v.shown);
    let window = shown.map(|[a, b]| [a / 2.0 + b / 2.0, (b - a).max(1e-15)].map(decimal));
    if let Some(v) = &volume {
        put(
            o,
            tags::FRAME_OF_REFERENCE_UID,
            VR::UI,
            one.series.space.as_str(),
        );
        let guess = v.from == PlaceFrom::Nothing;
        let reference = if guess { SIDES_UNKNOWN } else { "" };
        put(o, tags::POSITION_REFERENCE_INDICATOR, VR::LO, reference);
        if v.of.times > 1 {
            let mut whole = |tag, n: u32| put(o, tag, VR::IS, n.to_string());
            whole(tags::TEMPORAL_POSITION_IDENTIFIER, v.time + 1);
            whole(tags::NUMBER_OF_TEMPORAL_POSITIONS, v.of.times);
            if let Some(ms) = v.of.interval {
                put(o, tags::TEMPORAL_RESOLUTION, VR::DS, decimal(ms));
            }
        }
    }
    let pixels = match kind {
        ValueKind::F32 => (Tag(0x7FE0, 0x0008), *b"OF"),
        ValueKind::F64 => (Tag(0x7FE0, 0x0009), *b"OD"),
        _ if sample == 1 => (tags::PIXEL_DATA, *b"OB"),
        _ => (tags::PIXEL_DATA, *b"OW"),
    };
    if float {
        let [spacing, position, axes] = place.as_ref().map_or([None; 3], |p| {
            let [a, b, c] = p;
            [a, b, c].map(|t| Some(t.as_str()))
        });
        let map = FloatImage {
            spacing,
            distance: distance.as_deref(),
            position,
            axes: axes.unwrap_or_default(),
            place: &one.series.space,
            frame: 0,
            double: kind == ValueKind::F64,
            label: ["IMPORTED", "VALUES"],
            explanation: "Values of the file",
            window: window.as_ref().map(|w| w.each_ref().map(String::as_str)),
        };
        put_parametric_map(o, &map);
    } else {
        put(o, tags::IMAGE_TYPE, VR::CS, "DERIVED\\SECONDARY");
        put(o, tags::BITS_STORED, VR::US, bits);
        put(o, tags::HIGH_BIT, VR::US, bits - 1);
        let signed = matches!(kind, ValueKind::I8 | ValueKind::I16 | ValueKind::I32);
        put(o, tags::PIXEL_REPRESENTATION, VR::US, u16::from(signed));
        if colour {
            put(o, tags::PLANAR_CONFIGURATION, VR::US, 0_u16);
        }
        if let Some([spacing, position, axes]) = &place {
            put(o, tags::PIXEL_SPACING, VR::DS, spacing.as_str());
            put(o, tags::IMAGE_POSITION_PATIENT, VR::DS, position.as_str());
            put(o, tags::IMAGE_ORIENTATION_PATIENT, VR::DS, axes.as_str());
        }
        if let Some(distance) = &distance {
            put(o, tags::SLICE_THICKNESS, VR::DS, distance.as_str());
            put(o, tags::SPACING_BETWEEN_SLICES, VR::DS, distance.as_str());
        }
        let scale = volume.as_ref().and_then(|v| v.of.scale);
        if let Some(scale) = scale {
            put(o, tags::RESCALE_SLOPE, VR::DS, decimal(scale.slope));
            put(o, tags::RESCALE_INTERCEPT, VR::DS, decimal(scale.intercept));
            put(o, tags::RESCALE_TYPE, VR::LO, "US");
        }
        if let Some([centre, width]) = &window {
            put(o, tags::WINDOW_CENTER, VR::DS, centre.as_str());
            put(o, tags::WINDOW_WIDTH, VR::DS, width.as_str());
        }
    }
    if let Some(ratio) = picture.lossy {
        put(o, tags::LOSSY_IMAGE_COMPRESSION, VR::CS, "01");
        let ratio = format!("{:.2}", ratio.clamp(0.01, 1e6));
        put(o, tags::LOSSY_IMAGE_COMPRESSION_RATIO, VR::DS, ratio);
        let method = "ISO_10918_1";
        put(o, tags::LOSSY_IMAGE_COMPRESSION_METHOD, VR::CS, method);
    }
    store(obj, [one.class, one.instance], path, pixels, &picture.bytes)
}

fn class(kind: ValueKind) -> &'static str {
    match kind {
        ValueKind::F32 | ValueKind::F64 => uids::PARAMETRIC_MAP_STORAGE,
        _ => uids::SECONDARY_CAPTURE_IMAGE_STORAGE,
    }
}

fn made_of(kind: Kind) -> String {
    let name = kind.name();
    format!("Made of a {name} file. A person has said to which patient and study it belongs.")
}

fn place_words(from: PlaceFrom, about: &str) -> String {
    match from {
        PlaceFrom::Qform => {
            format!(" Position and direction are those of its qform, about {about}.")
        }
        PlaceFrom::Sform => {
            format!(" Position and direction are those of its sform, about {about}.")
        }
        PlaceFrom::Nothing => " The file does not say where the sides of the patient are: they \
                               are a guess."
            .into(),
    }
}

/// Writes DICOM files into `folder`: all pictures as one series, each volume as a series, and
/// all documents as one series. Volumes come with the place that was chosen for them. `uid`
/// makes a new UID each time, `done` hears how many images and documents are written.
pub fn write(
    sources: &[(&Source, Option<PlaceFrom>)],
    about: &About,
    folder: &Path,
    uid: &mut dyn FnMut() -> io::Result<String>,
    cancel: &AtomicBool,
    done: &dyn Fn(u64),
) -> Result<u64> {
    about.check()?;
    let study = match &about.study.uid {
        Some(uid) => uid.clone(),
        None => uid()?,
    };
    let modality = match text(&about.modality, 16).to_ascii_uppercase() {
        none if none.is_empty() => "OT".to_owned(),
        modality => modality,
    };
    let (mut made, mut numbers) = (0, 101..);
    let mut series = |uid: &mut dyn FnMut() -> io::Result<String>,
                      formats: &str,
                      more: &str|
     -> Result<Series> {
        let end = format!(" (from {formats}{more})");
        let typed = text(&about.description, 64 - end.chars().count());
        let typed = if typed.is_empty() {
            "Imported".into()
        } else {
            typed
        };
        Ok(Series {
            uid: uid()?,
            number: numbers.next().unwrap_or_default(),
            description: typed + &end,
            space: uid()?,
        })
    };
    let names = |wanted: &dyn Fn(&Source) -> bool| {
        let mut names: Vec<&str> = Vec::new();
        for (source, _) in sources.iter().filter(|(s, _)| wanted(s)) {
            if !names.contains(&source.kind.name()) {
                names.push(source.kind.name());
            }
        }
        (!names.is_empty()).then(|| names.join(", "))
    };
    let pictures = names(&|s| matches!(s.content, Content::Pictures(_)));
    let pictures = pictures.map(|n| series(uid, &n, "")).transpose()?;
    let documents = names(&|s| s.content == Content::Pdf);
    let documents = documents.map(|n| series(uid, &n, "")).transpose()?;
    let (mut picture_number, mut document_number) = (0, 0);
    for (source, chosen) in sources {
        go_on(cancel)?;
        source.check()?;
        let derivation = made_of(source.kind);
        match &source.content {
            Content::Pictures(pages) => {
                let series = pictures.as_ref().ok_or(Error::Dicom)?;
                for page in 0..pages.len() as u64 {
                    go_on(cancel)?;
                    let picture = source.picture(page, None, cancel)?;
                    picture_number += 1;
                    let instance = uid()?;
                    let one = One {
                        series,
                        number: picture_number,
                        class: class(picture.kind),
                        instance: &instance,
                        modality: &modality,
                        derivation: &derivation,
                    };
                    let path = folder.join(format!("p{picture_number:07}.dcm"));
                    image(about, &study, one, &picture, None, &path)?;
                    made += 1;
                    done(made);
                }
            }
            Content::Pdf => {
                let series = documents.as_ref().ok_or(Error::Dicom)?;
                document_number += 1;
                let instance = uid()?;
                let one = One {
                    series,
                    number: document_number,
                    class: ENCAPSULATED_PDF,
                    instance: &instance,
                    modality: "DOC",
                    derivation: &derivation,
                };
                let path = folder.join(format!("d{document_number:07}.dcm"));
                document(about, &study, one, &read_pdf(&source.path)?, &path)?;
                made += 1;
                done(made);
            }
            Content::Nifti(nifti) => {
                let place = nifti.place(*chosen);
                let grid = place.grid.as_ref().map_err(|why| Error::Place(why))?;
                let guess = place.from == PlaceFrom::Nothing;
                let series = &series(uid, "NIfTI", if guess { ", sides unknown" } else { "" })?;
                let derivation = derivation + &place_words(place.from, place.about);
                let shown = nifti.window(cancel)?;
                let mut values = nifti.from(0, cancel)?;
                for index in 0..nifti.images() {
                    go_on(cancel)?;
                    let picture = values.next(grid.turned)?;
                    let instance = uid()?;
                    let one = One {
                        series,
                        number: index + 1,
                        class: class(picture.kind),
                        instance: &instance,
                        modality: &modality,
                        derivation: &derivation,
                    };
                    let slices = u64::from(nifti.slices);
                    let within = InVolume {
                        of: nifti,
                        grid,
                        from: place.from,
                        slice: (index % slices) as u32,
                        time: (index / slices) as u32,
                        shown,
                    };
                    let path = folder.join(format!("v{}-{index:07}.dcm", series.number));
                    image(about, &study, one, &picture, Some(within), &path)?;
                    made += 1;
                    done(made);
                }
            }
        }
        // Somebody may be writing it still.
        source.check()?;
    }
    Ok(made)
}

fn document(about: &About, study: &str, one: One, pdf: &[u8], path: &Path) -> Result<()> {
    let mut obj = common(about, study, &one);
    let o = &mut obj;
    put(
        o,
        tags::ACQUISITION_DATE_TIME,
        VR::DT,
        PrimitiveValue::Empty,
    );
    // Nobody has read it, and most have the name of the patient.
    put(o, tags::BURNED_IN_ANNOTATION, VR::CS, "YES");
    let title = match text(&about.description, 64) {
        none if none.is_empty() => "Imported PDF".to_owned(),
        title => title,
    };
    put(o, tags::DOCUMENT_TITLE, VR::ST, title);
    let none = dicom_core::value::DataSetSequence::from(Vec::<Obj>::new());
    o.put(DataElement::new(
        tags::CONCEPT_NAME_CODE_SEQUENCE,
        VR::SQ,
        none,
    ));
    let mime = "application/pdf";
    put(o, tags::MIME_TYPE_OF_ENCAPSULATED_DOCUMENT, VR::LO, mime);
    // Not more than MAX_PDF.
    put(
        o,
        tags::ENCAPSULATED_DOCUMENT_LENGTH,
        VR::UL,
        pdf.len() as u32,
    );
    // Its type and its length have greater tags, so it cannot be written behind the others.
    let mut bytes = pdf.to_vec();
    bytes.resize(bytes.len().next_multiple_of(2), 0);
    put(o, tags::ENCAPSULATED_DOCUMENT, VR::OB, bytes);
    let object = with_meta(obj, one.class, one.instance)?;
    let mut out = BufWriter::new(File::create_new(path)?);
    object.write_all(&mut out).map_err(|_| Error::Dicom)?;
    out.flush()?;
    Ok(())
}
