//! "Import Pictures, PDF or NIfTI": files that are no DICOM files become some, after a person
//! has said whose they are. Nothing about the patient is taken from the files or their names.

use super::dialog::{Asked, Dialog, choose, close};
use super::filter::input;
use super::incoming::{Coming, Kind, MIN_FREE, Progress};
use super::raw::{paint_preview, row, running, short};
use super::work::Done;
use super::{Browser, Request, dates, words};
use crate::theme;
use eframe::egui::{self, Button, ColorImage, ComboBox, RichText, TextureHandle, Ui, vec2};
use std::cmp::Ordering as Order;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use viewer_dicom_core::{DicomFile, RawKind, RawPreview};
use viewer_formats::{About, Content, Error, Patient, PlaceFrom, Source, Study};
use viewer_library::{Library, StudyId};

const PICTURE: f32 = 300.0;
const FIELD: f32 = 226.0;
/// Rows of the list of files.
const ROW: f32 = theme::CONTROL;
/// At once. Each file is opened to see what is in it.
pub const MOST: usize = 5000;

const SEXES: [(&str, &str); 4] = [
    ("", "Not known"),
    ("F", "Female"),
    ("M", "Male"),
    ("O", "Other"),
];
/// What pictures of patients mostly are.
const MODALITIES: [(&str, &str); 14] = [
    ("OT", "Other"),
    ("XC", "Photograph"),
    ("CT", "CT"),
    ("MR", "MR"),
    ("PT", "PET"),
    ("NM", "Nuclear medicine"),
    ("US", "Ultrasound"),
    ("CR", "Computed radiography"),
    ("DX", "Digital radiography"),
    ("MG", "Mammography"),
    ("XA", "Angiography"),
    ("ES", "Endoscopy"),
    ("GM", "Microscopy"),
    ("OP", "Eye photograph"),
];

/// What is seen of the whole: a file, one of its images, and the place of a volume.
type Look = (PathBuf, u64, Option<PlaceFrom>);

struct Entry {
    path: PathBuf,
    name: String,
    source: Result<Arc<Source>, String>,
    /// Chosen by the user, for volumes.
    place: Option<PlaceFrom>,
}

/// The words of the list for a study, and what its files say.
pub type Said = Result<(String, Patient, Study), String>;

/// The study that was selected in the list.
struct Selected {
    id: StudyId,
    /// `None` while it is read.
    said: Option<Said>,
}

pub struct FormatsDialog {
    files: Vec<Entry>,
    /// Files are being opened.
    reading: usize,
    left_out: usize,
    /// In the list, and an image of it.
    shown: (usize, u64),
    selected: Option<Selected>,
    to_selected: bool,
    pub name: String,
    pub id: String,
    pub birth_date: String,
    pub sex: &'static str,
    pub study: String,
    pub date: String,
    pub modality: &'static str,
    pub series: String,
    asked: Option<Look>,
    busy: bool,
    /// For the picture that is being made.
    stop: Arc<AtomicBool>,
    picture: Option<Result<(TextureHandle, [f64; 2]), String>>,
    running: bool,
    error: Option<String>,
    focused: bool,
}

/// Opened files, with their paths.
pub type Opened = Vec<(PathBuf, Result<Source, Error>)>;

/// Numbers in names count as numbers, so that page 10 comes behind page 9.
fn by_name(a: &str, b: &str) -> Order {
    let parts = |text: &str| -> Vec<(u128, String)> {
        let mut out = vec![(0, String::new())];
        let mut digits = String::new();
        for c in text.chars().chain(['\0']) {
            if c.is_ascii_digit() && digits.len() < 30 {
                digits.push(c);
                continue;
            }
            if !digits.is_empty() {
                out.push((digits.parse().unwrap_or(0), String::new()));
                digits.clear();
            }
            if c != '\0'
                && let Some(last) = out.last_mut()
            {
                last.1.extend(c.to_lowercase());
            }
        }
        out
    };
    parts(a).cmp(&parts(b)).then_with(|| a.cmp(b))
}

/// A sentence from words that begin with a small letter.
fn sentence(text: &str) -> String {
    let mut letters = text.chars();
    let first = letters.next().map(|c| c.to_uppercase().to_string());
    first.unwrap_or_default() + letters.as_str() + "."
}

/// What is in a file, in a few words.
fn contents(source: &Source) -> String {
    let kind = source.kind.name();
    match &source.content {
        Content::Pdf => kind.to_owned(),
        Content::Pictures(pages) => match pages.as_slice() {
            [p] => format!("{kind}, {} × {}", p.width, p.height),
            more => format!("{kind}, {} pages", more.len()),
        },
        Content::Nifti(n) => {
            let times = match n.times {
                1 => String::new(),
                more => format!(" × {more} times"),
            };
            format!("{kind}, {} × {} × {}{times}", n.width, n.height, n.slices)
        }
    }
}

/// Which day the text in the field stands for.
fn understood(ui: &mut Ui, text: &str) {
    if let Ok(Some(day)) = dates::read(text) {
        ui.colored_label(theme::DIM, dates::clear(&day));
    }
}

impl FormatsDialog {
    fn new(selected: Option<StudyId>) -> Self {
        Self {
            files: Vec::new(),
            reading: 0,
            left_out: 0,
            shown: (0, 0),
            selected: selected.map(|id| Selected { id, said: None }),
            to_selected: false,
            name: String::new(),
            id: String::new(),
            birth_date: String::new(),
            sex: "",
            study: String::new(),
            date: String::new(),
            modality: "OT",
            series: String::new(),
            asked: None,
            busy: false,
            stop: Arc::default(),
            picture: None,
            running: false,
            error: None,
            focused: false,
        }
    }

    pub fn runs(&self) -> bool {
        self.running
    }

    pub fn ended(&mut self, error: Option<String>) {
        (self.running, self.error, self.focused) = (false, error, false);
    }

    /// All files are open, and the picture is that of the file that is chosen.
    fn is_settled(&self) -> bool {
        let known = self.selected.as_ref().is_none_or(|s| s.said.is_some());
        self.reading == 0 && known && !self.busy && self.asked == self.look()
    }

    /// As clicks in the list and on the slider. For the tests and `--flow`.
    pub fn show(&mut self, name: &str, image: u64) -> bool {
        let found = self.files.iter().position(|f| f.name == name);
        self.shown = (found.unwrap_or(0), image);
        found.is_some()
    }

    pub fn take_place(&mut self, place: PlaceFrom) {
        if let Some(file) = self.files.get_mut(self.shown.0) {
            file.place = Some(place);
        }
    }

    /// As a click on "The selected study".
    pub fn add_to_selected(&mut self) {
        self.to_selected = self.selected.is_some();
    }

    fn good(&self) -> impl Iterator<Item = (&Arc<Source>, Option<PlaceFrom>)> {
        let all = self.files.iter();
        all.filter_map(|f| Some((f.source.as_ref().ok()?, f.place)))
    }

    fn opened(&mut self, asked: usize, opened: Opened) {
        self.reading = self.reading.saturating_sub(asked);
        for (path, source) in opened {
            // Both files of a pair lead to the one with the header.
            let path = source.as_ref().map_or(path, |s| s.path.clone());
            if self.files.iter().any(|f| f.path == path) {
                continue;
            }
            let name = path.file_name().unwrap_or_default();
            self.files.push(Entry {
                name: name.to_string_lossy().into_owned(),
                path,
                source: source.map(Arc::new).map_err(|e| sentence(&e.to_string())),
                place: None,
            });
        }
        let looked = self.files.get(self.shown.0).map(|f| f.path.clone());
        self.files.sort_by(|a, b| by_name(&a.name, &b.name));
        // The first one that can be used, until somebody has chosen.
        let same = self
            .files
            .iter()
            .position(|f| Some(&f.path) == looked.as_ref());
        let first = self.files.iter().position(|f| f.source.is_ok());
        match (self.asked.is_some(), same, first) {
            (true, Some(same), _) => self.shown.0 = same,
            (_, _, first) => self.choose(first.unwrap_or(0)),
        }
    }

    /// The ends of a volume are often empty, so its middle is shown first.
    fn choose(&mut self, file: usize) {
        let source = self.files.get(file).and_then(|f| f.source.as_ref().ok());
        let image = match source.map(|s| &s.content) {
            Some(Content::Nifti(n)) => u64::from(n.slices / 2),
            _ => 0,
        };
        self.shown = (file, image);
    }

    fn look(&self) -> Option<Look> {
        let file = self.files.get(self.shown.0)?;
        let source = file.source.as_ref().ok()?;
        (source.images() > 0).then(|| (file.path.clone(), self.shown.1, file.place))
    }

    pub fn ui(&mut self, ui: &mut Ui, list: &mut Browser) -> bool {
        ui.heading("Import Pictures, PDF or NIfTI");
        if self.running {
            return running(ui, list);
        }
        if self.files.is_empty() && self.reading == 0 {
            ui.label("There is no file.");
            return close(ui, &mut self.focused);
        }
        let height = (ui.ctx().content_rect().height() - 190.0).max(160.0);
        egui::ScrollArea::vertical()
            .id_salt("formats")
            .max_height(height)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                ui.horizontal_top(|ui| {
                    ui.vertical(|ui| {
                        ui.set_width(366.0);
                        self.files_ui(ui);
                        ui.add_space(6.0);
                        self.whose_ui(ui);
                    });
                    ui.add_space(12.0);
                    ui.vertical(|ui| {
                        ui.set_width(PICTURE);
                        self.picture_ui(ui);
                    });
                });
            });
        self.ask_picture(list);
        let about = self.about();
        if let Err(e) = &about {
            ui.colored_label(theme::WARN, e);
        } else if !self.to_selected && self.id.trim().is_empty() {
            let text = "Without a patient ID, other studies of this patient may not be found.";
            ui.colored_label(theme::WARN, text);
        }
        if let Some(e) = &self.error {
            ui.colored_label(theme::ERROR, format!("Nothing was imported: {e}"));
        }
        ui.add_space(8.0);
        let count = self.good().count();
        let ready = about.is_ok()
            && count > 0
            && self.reading == 0
            && list.incoming.is_none()
            && self.unplaced().is_none();
        let files = words::count(count as u64, "file", "files");
        match choose(ui, &format!("Import {files}"), ready, false, &mut true) {
            Asked::Yes => {
                self.start(list);
                false
            }
            Asked::Cancel => {
                self.stop.store(true, Ordering::Relaxed);
                true
            }
            Asked::Open => false,
        }
    }

    fn files_ui(&mut self, ui: &mut Ui) {
        let rows = self.files.len().clamp(2, 5) as f32;
        let gap = ui.spacing().item_spacing.y;
        let mut chosen = None;
        theme::well().show(ui, |ui| {
            egui::ScrollArea::vertical()
                .id_salt("formats-files")
                .max_height(rows * (ROW + gap))
                .auto_shrink([false, true])
                .show_rows(ui, ROW, self.files.len(), |ui, visible| {
                    for i in visible {
                        let (file, on) = (&self.files[i], self.shown.0 == i);
                        let what = match &file.source {
                            Ok(source) => contents(source),
                            Err(_) => "cannot be used".into(),
                        };
                        let color = match file.source {
                            Ok(_) => theme::DIM,
                            Err(_) => theme::ERROR,
                        };
                        let size = vec2(ui.available_width(), ROW);
                        let row = Button::selectable(
                            on,
                            (
                                RichText::new(&file.name),
                                egui::Atom::grow(),
                                RichText::new(what).color(color),
                            ),
                        )
                        .truncate()
                        .min_size(size);
                        if ui.add(row).clicked() {
                            chosen = Some(i);
                        }
                    }
                });
        });
        if let Some(i) = chosen {
            self.choose(i);
        }
        let bad = self.files.iter().filter(|f| f.source.is_err()).count();
        if self.reading > 0 {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Looking into the files");
            });
        } else if bad > 0 {
            let text = format!(
                "{} cannot be used and will be left out.",
                words::count(bad as u64, "file", "files")
            );
            ui.colored_label(theme::WARN, text);
        }
        if self.left_out > 0 {
            let text = format!("Only {MOST} files at once. {} are left out.", self.left_out);
            ui.colored_label(theme::WARN, text);
        }
    }

    /// The first volume whose place cannot be used.
    fn unplaced(&self) -> Option<&'static str> {
        self.good()
            .find_map(|(source, place)| match &source.content {
                Content::Nifti(n) => n.place(place).grid.err(),
                _ => None,
            })
    }

    fn whose_ui(&mut self, ui: &mut Ui) {
        if let Some(selected) = &self.selected {
            ui.horizontal(|ui| {
                ui.radio_value(&mut self.to_selected, false, "A new study");
                ui.radio_value(&mut self.to_selected, true, "The selected study");
            });
            if self.to_selected {
                match &selected.said {
                    None => {
                        ui.spinner();
                    }
                    Some(Err(e)) => {
                        ui.colored_label(theme::ERROR, e);
                    }
                    Some(Ok((title, ..))) => {
                        ui.label(RichText::new(title).strong());
                        let text = "The new images get the patient and the study of its files. \
                                    Those files stay as they are.";
                        ui.colored_label(theme::DIM, text);
                    }
                }
            }
        }
        if !self.to_selected {
            row(ui, "Patient name", |ui| {
                input(ui, &mut self.name, FIELD, "Family^Given")
            });
            row(ui, "Patient ID", |ui| input(ui, &mut self.id, FIELD, ""));
            row(ui, "Date of birth", |ui| {
                let field = input(ui, &mut self.birth_date, 116.0, &dates::example());
                understood(ui, &self.birth_date);
                field
            });
            row(ui, "Sex", |ui| {
                pick(ui, "formats-sex", &mut self.sex, &SEXES)
            });
            row(ui, "Study description", |ui| {
                input(ui, &mut self.study, FIELD, "")
            });
            row(ui, "Study date", |ui| {
                let field = input(ui, &mut self.date, 116.0, "not known");
                if ui.button("Today").clicked() {
                    self.date = chrono::Local::now().format("%Y-%m-%d").to_string();
                }
                understood(ui, &self.date);
                field
            });
        }
        let images = self.good().any(|(s, _)| s.images() > 0);
        if images {
            row(ui, "Modality", |ui| {
                pick(ui, "formats-modality", &mut self.modality, &MODALITIES)
            });
        }
        row(ui, "Series description", |ui| {
            input(ui, &mut self.series, FIELD, "Imported")
        });
    }

    fn picture_ui(&mut self, ui: &mut Ui) {
        let Some(file) = self.files.get_mut(self.shown.0) else {
            return;
        };
        let source = match &file.source {
            Ok(source) => Arc::clone(source),
            Err(e) => {
                paint_preview(ui, PICTURE, None, vec2(1.0, 1.0), Some("Cannot be used"));
                ui.colored_label(theme::ERROR, e);
                return;
            }
        };
        if source.content == Content::Pdf {
            paint_preview(ui, PICTURE, None, vec2(1.0, 1.0), Some("PDF document"));
            ui.label("It is stored as it is, and shown on the page \"Report\" of the study.");
            return;
        }
        let texture = match &self.picture {
            Some(Ok((texture, _))) => Some(texture),
            _ => None,
        };
        let instead = matches!(self.picture, Some(Err(_))).then_some("No picture");
        let size = match (&source.content, texture) {
            // As large as it is in the patient.
            (Content::Nifti(n), _) => {
                let spacing = n.place(file.place).grid.map_or([1.0; 2], |g| g.spacing);
                let long = |n: u32, s: f64| (f64::from(n) * s) as f32;
                vec2(long(n.width, spacing[0]), long(n.height, spacing[1]))
            }
            (_, Some(texture)) => texture.resolution_vec2(),
            _ => vec2(1.0, 1.0),
        };
        let area = paint_preview(ui, PICTURE, texture, size, instead);
        if let Content::Nifti(n) = &source.content
            && let place = n.place(file.place)
            && let Ok(grid) = place.grid
        {
            let guess = place.from == PlaceFrom::Nothing;
            letters(ui, area, grid.letters(), guess);
        }
        let images = source.images();
        if images > 1 {
            let mut image = self.shown.1.min(images - 1) + 1;
            ui.spacing_mut().slider_width = PICTURE - 120.0;
            ui.add(egui::Slider::new(&mut image, 1..=images).text("Image"));
            self.shown.1 = image - 1;
        }
        match &self.picture {
            Some(Err(e)) => {
                ui.colored_label(theme::ERROR, e);
            }
            Some(Ok((_, [low, high]))) if low.is_finite() => {
                let text = format!("Stored values from {} to {}", short(*low), short(*high));
                ui.colored_label(theme::DIM, text);
            }
            _ => {}
        }
        if let Content::Nifti(n) = &source.content {
            volume_ui(ui, n, &mut file.place);
        }
        for note in &source.notes {
            ui.colored_label(theme::WARN, note);
        }
    }

    /// What the user says, or what is missing.
    fn about(&self) -> Result<About, String> {
        let now = chrono::Local::now();
        let date = |text: &str, what: &str| {
            let read = dates::read(text).map(Option::unwrap_or_default);
            let example = dates::example();
            read.map_err(|_| format!("{what} is not complete. Write it as {example}."))
        };
        let (patient, study) = match (&self.selected, self.to_selected) {
            (Some(selected), true) => match &selected.said {
                Some(Ok((_, patient, study))) => (patient.clone(), study.clone()),
                Some(Err(e)) => return Err(e.clone()),
                None => return Err("The study is being read.".into()),
            },
            _ => {
                let patient = Patient {
                    name: self.name.clone(),
                    id: self.id.clone(),
                    birth_date: date(&self.birth_date, "The date of birth")?,
                    sex: self.sex.into(),
                    ..Patient::default()
                };
                let study = Study {
                    description: self.study.clone(),
                    date: date(&self.date, "The date of the study")?,
                    ..Study::default()
                };
                (patient, study)
            }
        };
        let about = About {
            patient,
            study,
            modality: self.modality.into(),
            description: self.series.clone(),
            now: ["%Y%m%d", "%H%M%S"].map(|f| now.format(f).to_string()),
        };
        about.check().map_err(|e| sentence(&e.to_string()))?;
        Ok(about)
    }

    /// One after the other, and always the one that is chosen now.
    fn ask_picture(&mut self, list: &mut Browser) {
        let wanted = self.look();
        if self.asked == wanted {
            return;
        }
        // The end of a volume takes long to reach when it is compressed.
        self.stop.store(true, Ordering::Relaxed);
        if self.busy {
            return;
        }
        let other = |a: &Look, b: &Look| a.0 != b.0;
        if self
            .asked
            .as_ref()
            .zip(wanted.as_ref())
            .is_none_or(|(a, b)| other(a, b))
        {
            self.picture = None;
        }
        self.asked.clone_from(&wanted);
        let source = self.files.get(self.shown.0);
        let source = source.and_then(|f| f.source.as_ref().ok()).cloned();
        let (Some((_, image, place)), Some(source)) = (wanted, source) else {
            return;
        };
        (self.busy, self.stop) = (true, Arc::default());
        let stop = Arc::clone(&self.stop);
        list.long(move |_| {
            Done::FormatsPicture(match source.preview(image, place, &stop) {
                Err(Error::Cancelled) => None,
                made => Some(made.map_err(|e| sentence(&e.to_string()))),
            })
        });
    }

    pub fn arrived(&mut self, ctx: &egui::Context, picture: Option<Result<RawPreview, String>>) {
        self.busy = false;
        let Some(picture) = picture else {
            return;
        };
        self.picture = Some(picture.map(|p| {
            let image = ColorImage::from_rgb(p.size.map(|n| n as usize), &p.rgb);
            let texture = ctx.load_texture("formats", image, egui::TextureOptions::LINEAR);
            (texture, p.range)
        }));
    }

    fn start(&mut self, list: &mut Browser) {
        let Ok(about) = self.about() else {
            return;
        };
        if list.incoming.is_some() {
            return;
        }
        self.stop.store(true, Ordering::Relaxed);
        (self.running, self.error) = (true, None);
        let progress = list.begin_incoming(Kind::Formats);
        let good = self.good().map(|(s, place)| (Arc::clone(s), place));
        let sources: Vec<_> = good.collect();
        list.long(move |library| {
            Done::CameIn(match make(library, &sources, &about, &progress) {
                Err(Error::Cancelled) => None,
                made => Some(made.map_err(|e| e.to_string())),
            })
        });
    }
}

fn pick(
    ui: &mut Ui,
    id: &str,
    value: &mut &'static str,
    all: &[(&'static str, &'static str)],
) -> egui::Response {
    let name = all.iter().find(|a| a.0 == *value).map_or(*value, |a| a.1);
    ComboBox::from_id_salt(id)
        .selected_text(name)
        .width(FIELD - 8.0)
        .show_ui(ui, |ui| {
            for (code, name) in all {
                ui.selectable_value(value, code, *name);
            }
        })
        .response
}

/// The sides of the patient at the edges of the picture.
fn letters(ui: &Ui, area: egui::Rect, letters: [char; 4], guess: bool) {
    use egui::Align2;
    let area = area.shrink(6.0);
    let places = [
        (area.left_center(), Align2::LEFT_CENTER),
        (area.right_center(), Align2::RIGHT_CENTER),
        (area.center_top(), Align2::CENTER_TOP),
        (area.center_bottom(), Align2::CENTER_BOTTOM),
    ];
    for (letter, (at, align)) in letters.into_iter().zip(places) {
        let text = if guess {
            format!("{letter}?")
        } else {
            letter.into()
        };
        let font = egui::FontId::proportional(theme::BODY);
        let shadow = at + vec2(1.0, 1.0);
        let dark = egui::Color32::BLACK;
        ui.painter().text(shadow, align, &text, font.clone(), dark);
        ui.painter().text(at, align, &text, font, theme::ANNOTATION);
    }
}

/// Where a volume lies, and the choice when its file says two places.
fn volume_ui(ui: &mut Ui, nifti: &viewer_formats::Nifti, chosen: &mut Option<PlaceFrom>) {
    let place = nifti.place(*chosen);
    if place.from == PlaceFrom::Nothing {
        let text = "The file does not say how the patient lies in it. The letters at the sides \
                    are a guess, and the series says so in its name.";
        ui.colored_label(theme::WARN, text);
    } else if nifti.is_ambiguous() {
        ui.colored_label(theme::WARN, "The file has two positions. Choose one:");
        let mut from = place.from;
        for place in &nifti.places {
            let name = match place.from {
                PlaceFrom::Sform => format!("In {} (sform)", place.about),
                _ => format!("In {} (qform)", place.about),
            };
            let ready = place.grid.is_ok();
            ui.add_enabled_ui(ready, |ui| ui.radio_value(&mut from, place.from, name));
        }
        if from != place.from {
            *chosen = Some(from);
        }
    } else {
        let text = format!("Position in {}, as the file says", place.about);
        ui.colored_label(theme::DIM, text);
    }
    if let Err(why) = place.grid {
        ui.colored_label(theme::ERROR, format!("No position can be used: {why}."));
    }
    if matches!(nifti.kind(), RawKind::F32 | RawKind::F64) {
        let text = "Floating point values are stored as DICOM Parametric Maps. Not every \
                    program can show those.";
        ui.colored_label(theme::DIM, text);
    }
}

/// Runs on its own thread.
fn make(
    library: &Library,
    sources: &[(Arc<Source>, Option<PlaceFrom>)],
    about: &About,
    progress: &Arc<Progress>,
) -> Result<PathBuf, Error> {
    let documents = |s: &Source| u64::from(s.content == Content::Pdf);
    let all = sources.iter().map(|(s, _)| s.images() + documents(s)).sum();
    progress.all.store(all, Ordering::Relaxed);
    // They are written, and then copied by the import.
    let needed = sources.iter().map(|(s, _)| s.bytes()).sum::<u64>() * 2 + MIN_FREE;
    if library.available_space().is_ok_and(|free| free < needed) {
        return Err(Error::Io(std::io::ErrorKind::StorageFull.into()));
    }
    let coming = Coming::begin(library)?;
    let mut uid = || crate::volume3d::save::new_uid().map_err(std::io::Error::other);
    let sources: Vec<_> = sources.iter().map(|(s, p)| (&**s, *p)).collect();
    let done = |n| progress.done.store(n, Ordering::Relaxed);
    viewer_formats::write(
        &sources,
        about,
        coming.path(),
        &mut uid,
        &progress.cancel,
        &done,
    )?;
    Ok(coming.finish()?)
}

/// Of the first file of the study that can be read. Those of studies that were merged into it
/// are not asked, as they may be of others.
fn said(library: &Library, study: StudyId) -> Said {
    let row = library.study(study).map_err(|e| e.to_string())?;
    let title = row.as_ref().map(words::study).unwrap_or_default();
    let all = library.files_by_study(study).map_err(|e| e.to_string())?;
    let own = all.into_iter().find(|(id, _)| *id == study);
    let mut files = own.into_iter().flat_map(|(_, files)| files).take(20);
    let found = files.find_map(|f| viewer_formats::known(&DicomFile::open(f.path).ok()?));
    let found = found.map(|(patient, own)| (title, patient, own));
    found.ok_or("No file of the selected study says which study it is.".into())
}

/// Whether a file is for this form and not for the import of DICOM files.
pub fn is_other_format(path: &Path) -> bool {
    viewer_formats::Kind::of_file(path).is_some() && path.is_file()
}

impl Browser {
    pub fn ask_formats(&mut self) {
        let all = [
            "jpg", "jpeg", "jpe", "png", "tif", "tiff", "pdf", "nii", "gz", "hdr", "img",
        ];
        let dialog = rfd::AsyncFileDialog::new()
            .set_title("Import Pictures, PDF or NIfTI")
            .add_filter("Pictures, PDF, NIfTI", &all)
            .add_filter("All files", &["*"])
            .pick_files();
        self.long(move |_| {
            let files = pollster::block_on(dialog).unwrap_or_default();
            Done::FormatsFiles(files.iter().map(|f| f.path().to_owned()).collect())
        });
    }

    /// Shows the form, or puts more files into it. While another question is open, they wait.
    pub fn open_formats(&mut self, mut paths: Vec<PathBuf>) {
        if paths.is_empty() {
            return;
        }
        match &self.dialog {
            None => {
                let selected = match self.selected().as_slice() {
                    [one] => Some(*one),
                    _ => None,
                };
                let dialog = FormatsDialog::new(selected);
                if let Some(study) = selected {
                    self.long(move |library| {
                        Done::FormatsStudy(study, Box::new(said(library, study)))
                    });
                }
                self.dialog = Some(Dialog::Formats(Box::new(dialog)));
            }
            Some(Dialog::Formats(d)) if !d.running => {}
            Some(_) => {
                self.formats_wait.append(&mut paths);
                return;
            }
        }
        let Some(dialog) = self.formats_dialog() else {
            return;
        };
        let there = dialog.files.len() + dialog.reading;
        let room = MOST.saturating_sub(there).min(paths.len());
        dialog.left_out += paths.len() - room;
        paths.truncate(room);
        dialog.reading += room;
        if room > 0 {
            self.long(move |_| {
                let open = |p: PathBuf| {
                    let source = Source::open(&p);
                    (p, source)
                };
                Done::FormatsOpened(room, paths.into_iter().map(open).collect())
            });
        }
    }

    pub(super) fn formats_opened(&mut self, asked: usize, opened: Opened) {
        let (dicom, opened): (Vec<_>, Vec<_>) = opened
            .into_iter()
            .partition(|(_, s)| matches!(s, Err(Error::IsDicom)));
        let Some(dialog) = self.formats_dialog() else {
            return;
        };
        dialog.opened(asked, opened);
        let nothing = dialog.files.is_empty() && dialog.reading == 0;
        if !dicom.is_empty() {
            let files = words::count(dicom.len() as u64, "file", "files");
            self.say(
                format!("{files} with DICOM images: imported as they are."),
                false,
            );
            let paths = dicom.into_iter().map(|(path, _)| path);
            self.outbox.extend(paths.map(Request::Import));
            if nothing {
                self.close_dialog();
            }
        }
    }

    pub(super) fn formats_study(&mut self, study: StudyId, said: Said) {
        if let Some(dialog) = self.formats_dialog()
            && let Some(selected) = &mut dialog.selected
            && selected.id == study
        {
            selected.said = Some(said);
        }
    }

    /// The form is open, and shows everything that it was asked for. For the tests and `--flow`.
    pub fn formats_settled(&self) -> bool {
        matches!(&self.dialog, Some(Dialog::Formats(d)) if d.is_settled())
    }

    pub fn formats_dialog(&mut self) -> Option<&mut FormatsDialog> {
        match &mut self.dialog {
            Some(Dialog::Formats(d)) => Some(d),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_in_names_are_numbers() {
        let mut names = [
            "b",
            "page 10.png",
            "Page 9.png",
            "page 9a.png",
            "",
            "007",
            "8",
        ];
        names.sort_by(|a, b| by_name(a, b));
        let wanted = [
            "",
            "007",
            "8",
            "b",
            "Page 9.png",
            "page 9a.png",
            "page 10.png",
        ];
        assert_eq!(names, wanted);
    }
}
