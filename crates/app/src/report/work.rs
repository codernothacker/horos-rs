//! What takes time: reading the study, LibreOffice, and the way of a finished report into the
//! library. The texts of errors name nobody.

use super::dates;
use crate::print::collect::{Order, What, collect};
use crate::roi::{Drawing, SavedRois, Sheet, measured, value_of};
use eframe::egui::text::FontDefinitions;
use egui_system_font_provider::SystemFontProvider;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use viewer_dicom_core::DicomFile;
use viewer_engine::{CancelToken, FrameSource, Grid, Identity};
use viewer_film::{Film, Layout, Paper, Rect, Typesetter, Unseen};
use viewer_library::{ImageId, Library, Received, StoredFile, StudyId, StudyRow};
use viewer_report::*;
use viewer_roi_store::{Software, SourceImage};

/// More would make a document that nobody can work with.
const MOST_KEY_IMAGES: usize = 12;
/// Of a key image in the document, mm and dots per inch.
const LARGE: f64 = 100.0;
const DPI: f64 = 200.0;
const MAX_TEMPLATE: u64 = 64 << 20;

fn text(e: impl std::fmt::Display) -> String {
    e.to_string()
}

fn io(e: std::io::Error) -> String {
    e.kind().to_string()
}

/// A report in the library.
#[derive(Clone, Debug)]
pub struct Shown {
    pub version: Version,
    pub path: PathBuf,
    /// A later one names it.
    pub replaced: bool,
}

impl Shown {
    /// A PDF from elsewhere that was brought along, and not a version of a report: it was not
    /// made here, and it names no other one. Nothing is known about its state.
    pub fn is_document(&self) -> bool {
        let Version { ours, before, .. } = &self.version;
        !ours && before.is_empty() && !self.replaced
    }
}

/// All reports in a PDF, the newest first, and how many files cannot be read.
pub fn versions(library: &Library, study: StudyId) -> Result<(Vec<Shown>, usize), String> {
    let _held = library.hold_files();
    let files = library.study_files(study).map_err(text)?;
    let files = files.iter().filter(|f| is_report(f));
    let (mut out, mut unreadable) = (Vec::new(), 0);
    for file in files {
        match DicomFile::open(&file.path)
            .ok()
            .as_ref()
            .and_then(Version::of)
        {
            Some(version) => out.push(Shown {
                version,
                path: file.path.clone(),
                replaced: false,
            }),
            None => unreadable += 1,
        }
    }
    let named: BTreeSet<String> = out.iter().flat_map(|s| s.version.before.clone()).collect();
    for shown in &mut out {
        shown.replaced = named.contains(&shown.version.object.sop_instance_uid);
    }
    out.sort_by(|a, b| {
        let key = |s: &Shown| (s.version.made.clone(), s.version.number);
        key(b).cmp(&key(a))
    });
    Ok((out, unreadable))
}

pub fn is_report(file: &StoredFile) -> bool {
    file.sop_class_uid.as_deref() == Some(ENCAPSULATED_PDF)
}

/// Whether the library has a report of ours.
pub fn has_finished(library: &Library, study: StudyId) -> bool {
    versions(library, study).is_ok_and(|(all, _)| all.iter().any(|s| s.version.ours))
}

/// The latest versions of the same report as `from`: what a new one has to name.
fn heads(all: &[Shown], from: &[String]) -> Vec<Version> {
    let mut same: BTreeSet<&str> = from.iter().map(String::as_str).collect();
    loop {
        let count = same.len();
        for Shown { version, .. } in all {
            let own = version.object.sop_instance_uid.as_str();
            let before = || version.before.iter().map(String::as_str);
            if same.contains(own) || before().any(|b| same.contains(b)) {
                same.extend(before().chain([own]));
            }
        }
        if same.len() == count {
            break;
        }
    }
    let latest = |s: &&Shown| {
        let uid = s.version.object.sop_instance_uid.as_str();
        same.contains(uid) && !s.replaced
    };
    all.iter()
        .filter(latest)
        .map(|s| s.version.clone())
        .collect()
}

fn other_study(version: &Version, subject: &Subject) -> bool {
    version.study_instance_uid != subject.study_instance_uid
}

/// The first image of the study that can be read. It says whose report it is, so it is never
/// one of a study that was merged into this one.
fn image(files: &[StoredFile], study: StudyId) -> Result<DicomFile, String> {
    let own = files.iter().filter(|f| f.study == study && f.has_pixels);
    let image = own
        .take(20)
        .filter_map(|f| DicomFile::open(&f.path).ok())
        .next();
    image.ok_or("No image of the study can be read, so no report can be made for it.".into())
}

/// Whom a report is about: the study itself, without what is merged into it.
fn subject(library: &Library, study: StudyId, image: &DicomFile) -> Result<Subject, String> {
    let uid = image.metadata().study_instance_uid.clone();
    let uid =
        uid.ok_or("The images have no Study Instance UID, so no report can belong to them.")?;
    let row = library.separate_study(study).map_err(text)?;
    let row = row.ok_or("The study is not in the library any more.")?;
    Ok(Subject {
        study_instance_uid: uid,
        patient_id: row.patient_id,
    })
}

/// The image that a draft is finished with. Fails unless study and patient are the ones that
/// the draft was begun for.
fn image_for(
    library: &Library,
    study: StudyId,
    files: &[StoredFile],
    draft: &Shared,
) -> Result<DicomFile, String> {
    let image = image(files, study)?;
    if *draft.lock().subject() != subject(library, study, &image)? {
        let text = "The draft was begun for another study or another patient. Begin a new report.";
        return Err(text.into());
    }
    Ok(image)
}

/// The study, and what is merged into it of the same patient. A report has nothing of another
/// patient. When there are several, each with what tells it from the others: usually its date.
fn of_patient(library: &Library, study: StudyId) -> Result<HashMap<StudyId, String>, String> {
    let own = library.separate_study(study).map_err(text)?;
    let mut all = vec![own.ok_or("The study is not in the library any more.")?];
    let merged = library.series(study).map_err(text)?;
    for from in merged.into_iter().filter_map(|s| s.merged_from) {
        if !from.other_patient && all.iter().all(|s| s.id != from.study.id) {
            all.push(from.study.clone());
        }
    }
    let day = |s: &StudyRow| match s.study_date.as_str() {
        "" => "an unknown day".into(),
        date => dates::of(date),
    };
    let time = |s: &StudyRow| match (s.study_time.get(..2), s.study_time.get(2..4)) {
        (Some(hour), Some(minute)) => format!("{} {hour}:{minute}", day(s)),
        _ => day(s),
    };
    let names: Vec<_> = all.iter().map(day).collect();
    let times: Vec<_> = all.iter().map(time).collect();
    let once = |all: &[String], what: &String| all.iter().filter(|a| *a == what).count() == 1;
    let name = |i: usize| match () {
        _ if all.len() == 1 => String::new(),
        _ if once(&names, &names[i]) => names[i].clone(),
        _ if once(&times, &times[i]) => times[i].clone(),
        _ => format!("{}, study {} of {}", times[i], i + 1, all.len()),
    };
    Ok((0..all.len()).map(|i| (all[i].id, name(i))).collect())
}

/// What a new report is made of.
#[derive(Clone)]
pub struct Wish {
    pub study: StudyId,
    pub measurements: bool,
    pub key_images: bool,
    /// Names of ROIs and texts on the key images.
    pub names: bool,
    /// Ours when there is none.
    pub template: Option<PathBuf>,
    /// The finished report that this one is to replace.
    pub replaces: Vec<String>,
    pub fonts: FontDefinitions,
}

/// A new draft, and what the user should know about it.
pub fn new_report(
    library: &Library,
    drafts: &Drafts,
    wish: Wish,
) -> Result<(Draft, Vec<String>), String> {
    let _held = library.hold_files();
    let mut files = library.study_files(wish.study).map_err(text)?;
    let studies = of_patient(library, wish.study)?;
    files.retain(|f| studies.contains_key(&f.study));
    let file = image(&files, wish.study)?;
    let subject = subject(library, wish.study, &file)?;
    if !wish.replaces.is_empty() {
        let (all, _) = versions(library, wish.study)?;
        if heads(&all, &wish.replaces)
            .iter()
            .any(|v| other_study(v, &subject))
        {
            let text = "This report belongs to a study that was merged into this one. Open that \
                        study on its own to replace it.";
            return Err(text.into());
        }
    }
    let row = library.study(wish.study).map_err(text)?;
    let row = row.ok_or("The study is not in the library any more.")?;
    let mut notes = Vec::new();
    if row.merged_count > 0 {
        let whose = match row.merged_patients {
            true => " At least one of them is of ANOTHER PATIENT.",
            false => "",
        };
        let what = match row.merged_count {
            1 => "Another study is".into(),
            n => format!("{n} other studies are"),
        };
        notes.push(format!(
            "{what} merged into this one.{whose} The report names the patient and the data of the \
             study they were merged into. Key images and measurements come from all studies of \
             this patient."
        ));
    }
    let template = match &wish.template {
        None => default_template().map_err(text)?,
        Some(path) => {
            let size = path.metadata().map_err(io)?.len();
            if size > MAX_TEMPLATE {
                return Err("The template is too large.".into());
            }
            std::fs::read(path).map_err(|e| format!("The template cannot be read: {}", io(e)))?
        }
    };
    let places = places(library, wish.study, &studies, &files)?;
    let rois = match wish.measurements || wish.key_images {
        true => {
            let images = files.iter().map(|f| f.image).collect();
            measured(library, wish.study, wish.measurements, Some(&images))?
        }
        false => SavedRois::default(),
    };
    notes.extend(rois.notes);
    let measurements = rois.set.map(|set| {
        let place = |i: &SourceImage| {
            let key = (i.image.sop_instance_uid.clone(), i.image.frame);
            places.get(&key).cloned().unwrap_or_default()
        };
        measurement_table(&set, place, value_of)
    });
    let shown = match wish.key_images {
        true => key_images(library, &wish, &places, &files, &rois.sheet, &mut notes)?,
        false => Vec::new(),
    };
    if row.merged_patients {
        let all = library.key_images(wish.study).map_err(text)?;
        let own: HashSet<ImageId> = files.iter().map(|f| f.image).collect();
        let keys = all
            .iter()
            .filter(|k| wish.key_images && !own.contains(&k.image));
        let count = |n: usize, one: &str, more: &str| match n {
            0 => None,
            1 => Some(format!("1 {one}")),
            n => Some(format!("{n} {more}")),
        };
        let keys = count(keys.count(), "key image", "key images");
        let rois = count(rois.elsewhere, "ROI", "ROIs");
        let left_out: Vec<String> = keys.into_iter().chain(rois).collect();
        if !left_out.is_empty() {
            let left_out = left_out.join(" and ");
            notes.push(format!(
                "Left out, because they are of another patient: {left_out}."
            ));
        }
    }
    let on = shown.iter().map(|(on, _)| on.clone()).collect();
    let on = (!wish.measurements).then_some(on);
    let made_of = Rois::new(on, marks(&rois.sheet, &files));
    let key_images = shown.into_iter().map(|(_, image)| image).collect();
    let count = files.iter().filter(|f| f.has_pixels).count();
    let today = dates::today().ok_or("The clock of the computer is wrong.")?;
    let content = Content {
        fields: study_fields(&file, count, today, dates::format()),
        file: Some(&file),
        dates: dates::format(),
        measurements: measurements.unwrap_or_default(),
        key_images,
    };
    let filled = fill(&template, &content).map_err(text)?;
    if !filled.unknown.is_empty() {
        notes.push(format!(
            "The template has fields that mean nothing here. They are still in the text: {}",
            filled.unknown.join(", ")
        ));
    }
    if !filled.removed.is_empty() {
        let text = "Parts of the template are not in the document: macros, embedded objects or \
                    links to other files.";
        notes.push(text.into());
    }
    let draft = drafts.create_after(subject, &filled.odt, wish.replaces, Some(made_of));
    Ok((draft.map_err(text)?, notes))
}

/// For a comparison with a later state.
fn marks(sheet: &Sheet, files: &[StoredFile]) -> Vec<RoiMark> {
    let uids = uids(files);
    sheet
        .marks()
        .filter_map(|(image, frame, state)| {
            Some(RoiMark {
                image: name_of(uids.get(&image)?, frame),
                state: format!("{state:016x}"),
            })
        })
        .collect()
}

fn name_of(uid: &str, frame: u32) -> String {
    format!("{uid}/{}", frame + 1)
}

/// How many of the ROIs that the document was made of are not as they were.
fn changed(library: &Library, study: StudyId, draft: &Shared) -> Result<usize, String> {
    // Not held while files are read.
    let then = draft.lock().rois().cloned();
    let Some(then) = then else {
        return Ok(0);
    };
    let mut files = library.study_files(study).map_err(text)?;
    let studies = of_patient(library, study)?;
    files.retain(|f| studies.contains_key(&f.study));
    let images = files.iter().map(|f| f.image).collect();
    let now = measured(library, study, false, Some(&images))?.sheet;
    Ok(then.changed(&marks(&now, &files)))
}

fn uids(files: &[StoredFile]) -> HashMap<ImageId, &String> {
    let with_uid = files.iter();
    let with_uid = with_uid.filter_map(|f| Some((f.image, f.sop_instance_uid.as_ref()?)));
    with_uid.collect()
}

type Places = HashMap<(String, u32), String>;

/// `Series 2, image 14` for each frame, by SOP Instance UID and frame. With the date of the study
/// where there are several.
fn places(
    library: &Library,
    study: StudyId,
    studies: &HashMap<StudyId, String>,
    files: &[StoredFile],
) -> Result<Places, String> {
    let uids = uids(files);
    let mut out = HashMap::new();
    for series in library.series(study).map_err(text)? {
        let of = series.merged_from.as_ref().map_or(study, |m| m.study.id);
        let Some(date) = studies.get(&of) else {
            continue;
        };
        let mut title = series.series_number.map_or_else(
            || series.description.clone(),
            |number| format!("Series {number}"),
        );
        if !date.is_empty() {
            title += &format!(" of {date}");
        }
        for (i, entry) in library
            .frame_entries(series.id)
            .map_err(text)?
            .iter()
            .enumerate()
        {
            let Some(uid) = uids.get(&entry.image) else {
                continue;
            };
            let number = match entry.instance_number {
                // The frames of a file have one number in common.
                Some(n) if entry.source.frame == 0 => n.to_string(),
                Some(n) => format!("{n}, frame {}", entry.source.frame + 1),
                None => (i + 1).to_string(),
            };
            let place = format!("{title}, image {number}");
            out.insert(((*uid).clone(), entry.source.frame), place);
        }
    }
    Ok(out)
}

/// As they would be printed, without the text around them. Each with the name of its image.
fn key_images(
    library: &Library,
    wish: &Wish,
    places: &Places,
    files: &[StoredFile],
    rois: &Sheet,
    notes: &mut Vec<String>,
) -> Result<Vec<(String, KeyImage)>, String> {
    let mut entries = library.key_images(wish.study).map_err(text)?;
    let own: HashSet<ImageId> = files.iter().map(|f| f.image).collect();
    entries.retain(|e| own.contains(&e.image));
    if entries.is_empty() {
        return Ok(Vec::new());
    }
    let uids = uids(files);
    let mut captions = HashMap::new();
    for entry in &entries {
        let frame = entry.source.frame;
        let uid = uids.get(&entry.image).copied().cloned().unwrap_or_default();
        let name = name_of(&uid, frame);
        let place = places.get(&(uid, frame)).cloned().unwrap_or_default();
        captions.insert(entry.source.clone(), (name, place));
    }
    let (source, cancel) = (crate::films::source(), CancelToken::default());
    let order = Order {
        study: wish.study,
        shown: None,
        what: What::KeyImagesOfPatient,
        every: 1,
        same_part: false,
        shutter: true,
        smooth: true,
        made: None,
    };
    let collected = collect(
        library,
        &source,
        &order,
        Some(rois),
        &cancel,
        &mut |_, _| {},
    )?;
    notes.extend(collected.notes);
    let mut missing = collected.unreadable;
    let left_out = collected.pictures.len().saturating_sub(MOST_KEY_IMAGES);
    let fonts = wish.fonts.clone();
    let mut texts = Typesetter::new(fonts, vec![Arc::new(SystemFontProvider::new())]);
    let mut out = Vec::new();
    let mut drawn = Drawn::default();
    let pictures = collected.pictures.into_iter().zip(&collected.drawings);
    for (mut picture, drawings) in pictures.take(MOST_KEY_IMAGES) {
        picture.marks = drawings
            .iter()
            .filter_map(|d| d.marks(wish.names))
            .collect();
        let (name, caption) = captions.get(&picture.source).cloned().unwrap_or_default();
        let header = &picture.header;
        let shape = f64::from(header.height) * header.pixel_aspect / f64::from(header.width.max(1));
        let shape = if shape.is_finite() {
            shape.clamp(0.2, 5.0)
        } else {
            1.0
        };
        let size = [LARGE / shape.max(1.0), LARGE * shape.min(1.0)];
        match png(picture, size, &source, &mut texts, &cancel) {
            Some((png, unseen)) => {
                drawn.add(drawings, unseen);
                out.push((name, KeyImage { png, caption }));
            }
            None => missing += 1,
        }
    }
    if missing > 0 {
        notes.push(format!(
            "Key images that cannot be shown and are left out: {missing}"
        ));
    }
    if left_out > 0 {
        notes.push(format!(
            "Only the first {MOST_KEY_IMAGES} key images are in the document. Left out: {left_out}"
        ));
    }
    drawn.say(rois, wish.names, notes);
    Ok(out)
}

/// What became of the ROIs on the key images.
#[derive(Default)]
struct Drawn {
    all: usize,
    names: usize,
    texts: usize,
    unseen: Unseen,
}

impl Drawn {
    fn add(&mut self, drawings: &[Drawing], unseen: Unseen) {
        self.all += drawings.len();
        self.texts += drawings.iter().filter(|d| d.is_text).count();
        let named = |d: &&Drawing| d.has_name() && !d.is_text;
        self.names += drawings.iter().filter(named).count();
        self.unseen += unseen;
    }

    /// Everything that is not as in the viewer, with its number.
    fn say(self, rois: &Sheet, names: bool, notes: &mut Vec<String>) {
        let mut say = |n: usize, what: &str| {
            let are = if n == 1 { "ROI is" } else { "ROIs are" };
            if n > 0 {
                notes.push(format!("{n} {are} {what}"));
            }
        };
        say(
            rois.left_out,
            "not drawn, because no image of the study can show them.",
        );
        say(
            rois.len().saturating_sub(self.all),
            "on images that are not among the key images of the document.",
        );
        if !names {
            say(self.names, "drawn on the key images without the name.");
            say(
                self.texts,
                "not drawn, because names and texts are not wanted on the key images.",
            );
        }
        say(
            self.unseen.outside,
            "outside the part of the key image that is shown.",
        );
        say(
            self.unseen.no_room,
            "drawn without the values, which have no room on the key image.",
        );
    }
}

fn png(
    picture: viewer_film::Picture,
    size: [f64; 2],
    source: &dyn FrameSource,
    texts: &mut Typesetter,
    cancel: &CancelToken,
) -> Option<(Vec<u8>, Unseen)> {
    let layout = Layout {
        grid: Grid::default(),
        margin: 0.0,
        gap: 0.0,
        identity: Identity::Hide,
        text: false,
        overlays: None,
        ..Layout::default()
    };
    // The film has lines above and below the image, which are cut off.
    let film = |size, picture| Film::new(Paper::new(size), layout.clone(), vec![picture]).ok();
    let room = |film: &Film| -> Option<Rect> { film.on_page(0).next().map(|p| p.1) };
    let probe = film([size[0], size[1] + 100.0], picture.clone())?;
    let lines = size[1] + 100.0 - room(&probe)?.height;
    let film = film([size[0], size[1] + lines], picture)?;
    let rect = room(&film)?;
    let surface = film.paper().surface([DPI; 2]);
    let mut rgb = Vec::new();
    let done = film.render(0, &surface, source, texts, cancel, 128, &mut |band| {
        rgb.extend_from_slice(band.rgb);
        Ok(())
    });
    if done.ok()?.missing > 0 {
        return None;
    }
    let dots = |mm: f64| (mm / 25.4 * DPI).round() as usize;
    let width = surface.size[0] as usize;
    let rows = dots(rect.y)..dots(rect.bottom()).min(surface.size[1] as usize);
    let part = rgb.get(rows.start * width * 3..rows.end * width * 3)?;
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, width as u32, rows.len() as u32);
    encoder.set_color(png::ColorType::Rgb);
    let mut writer = encoder.write_header().ok()?;
    writer.write_image_data(part).ok()?;
    writer.finish().ok()?;
    Some((out, film.unseen(0, texts)))
}

/// What the user looks at before the end.
pub struct Ready {
    pub copy: u32,
    pub pdf: Arc<Vec<u8>>,
    pub compared: Compared,
    /// Saved ROIs that are not as they were when the document was made.
    pub changed: usize,
}

pub enum Prepared {
    Ready(Ready),
    /// A lock file may mean that the document is open.
    AskClosed,
}

/// The PDF of a draft: that of the user, or one from LibreOffice.
pub fn prepare(
    library: &Library,
    study: StudyId,
    draft: &Shared,
    is_closed: bool,
    from: Origin<'_>,
    cancel: &AtomicBool,
) -> Result<Prepared, String> {
    let kept = match draft.lock().ready(is_closed) {
        Err(DraftError::PerhapsOpen) => return Ok(Prepared::AskClosed),
        kept => kept.map_err(|e| format!("Not ready: {e}."))?,
    };
    let pdf = match from {
        Origin::Office(office, folder) => {
            std::fs::create_dir_all(folder).map_err(io)?;
            let pdf = office.convert(&kept.path, folder, TIME_LIMIT, cancel);
            pdf.map_err(|e| format!("{e}."))?
        }
        Origin::File(path) => {
            let size = path.metadata().map_err(io)?.len();
            if size > MAX_PDF as u64 {
                return Err("The PDF is larger than 256 MB.".into());
            }
            let pdf = std::fs::read(path).map_err(io)?;
            check_pdf(&pdf).map_err(|e| format!("{e}."))?;
            pdf
        }
    };
    let _held = library.hold_files();
    let files = library.study_files(study).map_err(text)?;
    let compared = compare(&pdf, &image_for(library, study, &files, draft)?);
    Ok(Prepared::Ready(Ready {
        copy: kept.number,
        pdf: Arc::new(pdf),
        compared,
        changed: changed(library, study, draft)?,
    }))
}

pub enum Origin<'a> {
    /// With the folder for its files.
    Office(&'a Office, &'a Path),
    File(&'a Path),
}

pub fn software() -> Software {
    Software {
        name: "Viewer".into(),
        manufacturer: "Viewer".into(),
        version: env!("CARGO_PKG_VERSION").into(),
    }
}

/// Makes the object, gives it to the library, and looks for it there. Returns its number.
pub fn finish_report(
    library: &Library,
    study: StudyId,
    draft: &Shared,
    ready: &mut Ready,
    title: &str,
    folder: &Path,
) -> Result<u32, String> {
    let _held = library.hold_files();
    let files = library.study_files(study).map_err(text)?;
    let image = image_for(library, study, &files, draft)?;
    let (all, _) = versions(library, study)?;
    let changed = changed(library, study, draft)?;
    if std::mem::replace(&mut ready.changed, changed) != changed {
        return Err("Saved ROIs were changed just now. Look at the report again.".into());
    }
    let mut draft = draft.lock();
    let known = draft.finished().iter().map(|f| f.uid.clone());
    let known: Vec<String> = known.chain(draft.replaces().iter().cloned()).collect();
    let mut before = heads(&all, &known);
    before.retain(|v| !other_study(v, draft.subject()));
    if before.is_empty() && !known.is_empty() {
        let text = "The earlier version is not in the library, so a new one cannot name it. \
                    Import it again first, or begin a new report.";
        return Err(text.into());
    }
    let keys = library.key_images(study).map_err(text)?;
    let keys: BTreeSet<i64> = keys.iter().map(|k| k.image.0).collect();
    let studies = of_patient(library, study)?;
    let sources: Vec<Reference> = files
        .iter()
        .filter(|f| keys.contains(&f.image.0) && studies.contains_key(&f.study))
        .filter_map(|f| {
            Some(Reference {
                sop_class_uid: f.sop_class_uid.clone()?,
                sop_instance_uid: f.sop_instance_uid.clone()?,
                series_instance_uid: String::new(),
            })
        })
        .collect();
    let now = chrono::Local::now();
    let clock = {
        use chrono::Timelike;
        // A leap second counts as 59.
        [now.hour(), now.minute(), now.second().min(59)].map(|n| n as u8)
    };
    let today = dates::today().ok_or("The clock of the computer is wrong.")?;
    let (reference, bytes) = finish(&NewReport {
        image: &image,
        pdf: &ready.pdf,
        title,
        sources: &sources,
        before: &before,
        software: &software(),
        now: (today, clock),
    })
    .map_err(|e| format!("{e}."))?;
    // Read again before anything is kept.
    let again = DicomFile::from_bytes(bytes.clone()).map_err(text)?;
    let version = Version::of(&again).filter(|v| v.object == reference);
    let version = version.ok_or("The report was not written correctly.")?;
    if pdf_of(&again).as_ref() != Some(&*ready.pdf) {
        return Err("The report was not written correctly.".into());
    }
    let uid = &reference.sop_instance_uid;
    draft.finish(ready.copy, uid, &bytes).map_err(text)?;
    take_in(library, &mut draft, uid, folder)?;
    let found = library.files_by_sop_instance_uid(uid).map_err(text)?;
    let found = found.iter().find(|f| f.study == study);
    let found = found.and_then(|f| DicomFile::open(&f.path).ok());
    if found.as_ref().and_then(pdf_of).as_ref() != Some(&*ready.pdf) {
        return Err(
            "The report is not where it should be in the library. Its copy is kept.".into(),
        );
    }
    Ok(version.number.unwrap_or(1))
}

/// Gives a version to the library. The one in the draft stays until that is done.
pub fn take_in(
    library: &Library,
    draft: &mut Draft,
    uid: &str,
    folder: &Path,
) -> Result<(), String> {
    let version = draft.finished().iter().find(|f| f.uid == uid);
    let Some(path) = version.and_then(|f| f.waits.clone()) else {
        return Ok(());
    };
    std::fs::create_dir_all(folder).map_err(io)?;
    let copy = folder.join(format!("{uid}.dcm"));
    std::fs::copy(path, &copy).map_err(io)?;
    match library.import_received(&copy) {
        Ok(Received::Quarantined(_) | Received::AlreadyTaken) => {
            Err("The library did not take the finished report. It is kept beside the draft.".into())
        }
        Ok(_) => draft.taken(uid).map_err(text),
        Err(e) => {
            let _ = std::fs::remove_file(&copy);
            Err(format!(
                "{e}. The finished report is kept and is imported at the next start."
            ))
        }
    }
}

/// Writes the PDF of a finished report to a folder that is removed at the end.
pub fn copy_to_look(path: &Path, folder: &Path) -> Result<PathBuf, String> {
    let file = DicomFile::open(path).map_err(|_| "The report cannot be read.")?;
    let pdf = pdf_of(&file).ok_or("There is no complete PDF in the report.")?;
    write_to_look(&pdf, folder)
}

pub fn write_to_look(pdf: &[u8], folder: &Path) -> Result<PathBuf, String> {
    std::fs::create_dir_all(folder).map_err(io)?;
    // The name can be seen in titles and lists of recent files.
    let folder = tempfile::Builder::new().prefix("").tempdir_in(folder);
    let path = folder.map_err(io)?.keep().join("Report.pdf");
    std::fs::write(&path, pdf).map_err(io)?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_version_names_the_last_ones() {
        let shown = |uid: &str, before: &[&str], replaced| Shown {
            version: Version {
                study_instance_uid: "1".into(),
                object: Reference {
                    sop_class_uid: ENCAPSULATED_PDF.into(),
                    sop_instance_uid: uid.into(),
                    series_instance_uid: "2".into(),
                },
                number: Some(1),
                title: String::new(),
                made: Default::default(),
                before: before.iter().map(|b| (*b).into()).collect(),
                ours: true,
            },
            path: PathBuf::new(),
            replaced,
        };
        // One from elsewhere is a report only when it belongs to one.
        let foreign = |before: &[&str], replaced| {
            let mut one = shown("z", before, replaced);
            assert!(!one.is_document());
            one.version.ours = false;
            one.is_document()
        };
        assert!(foreign(&[], false));
        assert!(!foreign(&["a"], false) && !foreign(&[], true));
        // Two people have replaced the first one, and there is another report.
        let all = [
            shown("a", &[], true),
            shown("b", &["a"], false),
            shown("c", &["a"], false),
            shown("x", &[], false),
        ];
        let uids = |from: &[&str]| -> Vec<String> {
            let from: Vec<String> = from.iter().map(|f| (*f).to_owned()).collect();
            let heads = heads(&all, &from);
            heads
                .into_iter()
                .map(|v| v.object.sop_instance_uid)
                .collect()
        };
        assert_eq!(uids(&["b"]), ["b", "c"]);
        assert_eq!(uids(&["a"]), ["b", "c"]);
        assert_eq!(uids(&["x"]), ["x"]);
        assert_eq!(uids(&["gone"]), [""; 0]);
        assert_eq!(uids(&[]), [""; 0]);
    }
}
