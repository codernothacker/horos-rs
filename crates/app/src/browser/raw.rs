//! "Import Raw Data": a file with nothing but pixels becomes DICOM files, after a person has
//! said what is in it and has seen it.

use super::dialog::{Asked, Dialog, choose, close};
use super::filter::input;
use super::incoming::{Coming, Kind, MIN_FREE, Progress};
use super::work::Done;
use super::{Browser, words};
use crate::theme;
use eframe::egui::{self, Button, ColorImage, ComboBox, DragValue, TextureHandle, Ui, vec2};
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use viewer_dicom_core::{
    RAW_HEADER_MAX, RawAbout, RawDescription, RawError, RawFormat, RawKind, RawPlace, RawPreview,
    raw_preview, raw_to_dicom,
};
use viewer_library::Library;

/// Width of the picture, and its greatest height.
const PICTURE: f32 = 330.0;
const LABELS: f32 = 128.0;

pub struct RawDialog {
    path: PathBuf,
    /// Of the file, or why it cannot be read.
    size: Result<u64, String>,
    pub format: RawFormat,
    /// Width and height of a pixel and the distance of the images, as they are typed. Nobody
    /// types them for the user: lengths that are wrong would look like true ones.
    pub sizes: [String; 3],
    /// What a description beside the file says about the patient.
    place: Option<RawPlace>,
    /// Whether there is one, or why it is of no use.
    described: Option<Result<(), String>>,
    /// Shown, from 0.
    frame: u32,
    pub name: String,
    pub id: String,
    pub description: String,
    /// What the picture is about, or will be.
    asked: Option<(RawFormat, u32)>,
    /// One is being made.
    busy: bool,
    picture: Option<Result<(TextureHandle, [f64; 2]), String>>,
    running: bool,
    error: Option<String>,
    focused: bool,
}

fn kind_name(kind: RawKind) -> &'static str {
    match kind {
        RawKind::U8 => "8 bit, unsigned",
        RawKind::I8 => "8 bit, signed",
        RawKind::U16 => "16 bit, unsigned",
        RawKind::I16 => "16 bit, signed",
        RawKind::U32 => "32 bit, unsigned",
        RawKind::I32 => "32 bit, signed",
        RawKind::F32 => "32 bit floating point",
        RawKind::F64 => "64 bit floating point",
        RawKind::Rgb8 => "RGB, 8 bit each",
    }
}

pub fn row(ui: &mut Ui, name: &str, add: impl FnOnce(&mut Ui) -> egui::Response) {
    ui.horizontal(|ui| {
        let size = vec2(LABELS, theme::CONTROL);
        let label = ui.allocate_ui_with_layout(
            size,
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.set_min_width(LABELS);
                ui.colored_label(theme::DIM, name)
            },
        );
        add(ui).labelled_by(label.inner.id);
    });
}

/// The picture in a square, as large as it can be with these sides, or words instead of it.
/// Gives its place.
pub fn paint_preview(
    ui: &mut Ui,
    side: f32,
    texture: Option<&TextureHandle>,
    size: egui::Vec2,
    instead: Option<&str>,
) -> egui::Rect {
    let (rect, response) = ui.allocate_exact_size(vec2(side, side), egui::Sense::hover());
    ui.painter().rect_filled(rect, theme::RADIUS, theme::WELL);
    let size = (size * (side / size.max_elem())).max(vec2(1.0, 1.0));
    let place = egui::Rect::from_center_size(rect.center(), size);
    if let Some(texture) = texture {
        egui::Image::new(texture).paint_at(ui, place);
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Image, true, "Preview"));
    } else if let Some(words) = instead {
        let font = egui::FontId::proportional(theme::BODY);
        let middle = egui::Align2::CENTER_CENTER;
        ui.painter()
            .text(rect.center(), middle, words, font, theme::DIM);
    }
    place
}

fn number<T: egui::emath::Numeric>(
    ui: &mut Ui,
    name: &str,
    value: &mut T,
    range: std::ops::RangeInclusive<T>,
    end: &str,
) {
    row(ui, name, |ui| {
        let field = DragValue::new(value).range(range).suffix(end);
        ui.add_sized(vec2(130.0, theme::CONTROL), field)
    });
}

impl RawDialog {
    fn new(path: PathBuf) -> Self {
        let (path, description) = described(path);
        let size = std::fs::metadata(&path).map(|m| m.len());
        let mut dialog = Self {
            path,
            size: size.map_err(|e| format!("The file cannot be read: {}", e.kind())),
            // As in Horos, but for the type, which it has as 16 bits, signed.
            format: RawFormat {
                width: 512,
                height: 512,
                frames: 1,
                kind: RawKind::I16,
                big_endian: false,
                offset: 0,
                spacing: None,
                distance: None,
            },
            sizes: Default::default(),
            place: None,
            described: None,
            frame: 0,
            name: "Raw Data".into(),
            id: "RD0001".into(),
            description: "Raw Data Secondary Capture".into(),
            asked: None,
            busy: false,
            picture: None,
            running: false,
            error: None,
            focused: false,
        };
        dialog.described = description.map(|description| {
            let description = description?;
            dialog.type_all(description.format);
            dialog.place = description.order.place();
            Ok(())
        });
        dialog
    }

    pub fn runs(&self) -> bool {
        self.running
    }

    pub fn ended(&mut self, error: Option<String>) {
        (self.running, self.error, self.focused) = (false, error, false);
    }

    pub fn show(&mut self, frame: u32) {
        self.frame = frame;
    }

    /// The picture shows what is typed. For the tests and `--flow`.
    pub fn is_settled(&self) -> bool {
        !self.busy && self.asked == Some((self.format, self.frame))
    }

    pub fn ui(&mut self, ui: &mut Ui, list: &mut Browser) -> bool {
        ui.heading("Import Raw Data");
        let size = match &self.size {
            Ok(size) => *size,
            Err(e) => {
                ui.colored_label(theme::ERROR, e);
                ui.add_space(8.0);
                return close(ui, &mut self.focused);
            }
        };
        if self.running {
            return running(ui, list);
        }
        let height = (ui.ctx().content_rect().height() - 190.0).max(160.0);
        egui::ScrollArea::vertical()
            .id_salt("raw-data")
            .max_height(height)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                ui.horizontal_top(|ui| {
                    ui.vertical(|ui| {
                        ui.set_width(336.0);
                        self.fields(ui);
                    });
                    ui.add_space(16.0);
                    ui.vertical(|ui| {
                        ui.set_width(PICTURE);
                        self.picture_ui(ui);
                    });
                });
                self.fit_ui(ui, size);
                match &self.described {
                    Some(Ok(())) => {
                        ui.label(
                            "The sizes and the type are those of the description beside the \
                             file (.mhd).",
                        );
                    }
                    Some(Err(e)) => {
                        let text = format!("The description beside the file is not used: {e}.");
                        ui.colored_label(theme::WARN, text);
                    }
                    None => {}
                }
                let place = "The description also says how the patient lies in the images, and \
                             the letters at their sides follow it.";
                let known = self.place.is_some() && matches!(self.known(), Ok((Some(_), Some(_))));
                ui.colored_label(
                    theme::DIM,
                    if known {
                        place
                    } else {
                        "The file does not say how the patient lies in the images. When all sizes \
                     are known, the letters at their sides are a guess with a question mark: \
                     columns to the left, rows to the back, images to the head. The series says \
                     so in its name."
                    },
                );
                match self.known() {
                    Err(e) => ui.colored_label(theme::ERROR, e),
                    Ok((None, _)) => ui.colored_label(
                        theme::WARN,
                        "Without the size of a pixel, lengths and areas are given in pixels.",
                    ),
                    Ok((_, None)) => ui.colored_label(
                        theme::WARN,
                        "Without the slice distance there is no MPR and no 3D.",
                    ),
                    Ok(_) => ui.label("The sizes are used as they are typed."),
                };
                ui.colored_label(
                    theme::DIM,
                    match self.format.kind {
                        RawKind::F32 | RawKind::F64 => {
                            "They are stored as DICOM Parametric Maps, which keep floating point \
                             values as they are. Not every program can show those."
                        }
                        _ => "They are stored as DICOM Secondary Captures with their own values.",
                    },
                );
            });
        self.ask_picture(list);
        if let Some(e) = &self.error {
            ui.colored_label(theme::ERROR, format!("Nothing was imported: {e}"));
        }
        ui.add_space(8.0);
        let fits = self.format.fit(size).is_ok_and(|f| f.is_enough());
        let ready = fits && self.known().is_ok() && list.incoming.is_none();
        let images = words::count(self.format.frames.into(), "image", "images");
        match choose(ui, &format!("Import {images}"), ready, false, &mut true) {
            Asked::Yes => {
                self.start(list);
                false
            }
            Asked::Cancel => true,
            Asked::Open => false,
        }
    }

    /// The sizes of a pixel and the distance of the images, where they are typed.
    fn known(&self) -> Result<(Option<[f64; 2]>, Option<f64>), &'static str> {
        let read = |text: &String| match text.trim().replace(',', ".") {
            none if none.is_empty() => Ok(None),
            text => {
                let size = text.parse::<f64>().ok();
                let size = size.filter(|s| (0.0001..=10_000.0).contains(s));
                let wrong = "Sizes are numbers from 0.0001 to 10000 mm.";
                size.map(Some).ok_or(wrong)
            }
        };
        let [width, height, distance] = &self.sizes;
        let spacing = match (read(width)?, read(height)?) {
            (Some(width), Some(height)) => Some([width, height]),
            (None, None) => None,
            _ => return Err("Type both the width and the height of a pixel, or none of them."),
        };
        Ok((spacing, read(distance)?))
    }

    /// As if somebody had typed all of it. For the tests and `--flow`.
    pub fn type_all(&mut self, format: RawFormat) {
        self.format = format;
        let text = |size: Option<f64>| size.map_or(String::new(), |s| s.to_string());
        let [width, height] = [0, 1].map(|i| text(format.spacing.map(|s| s[i])));
        self.sizes = [width, height, text(format.distance)];
    }

    fn fields(&mut self, ui: &mut Ui) {
        let f = &mut self.format;
        number(ui, "Width", &mut f.width, 1..=65_535, " pixels");
        number(ui, "Height", &mut f.height, 1..=65_535, " pixels");
        number(ui, "Images", &mut f.frames, 1..=1_000_000, "");
        row(ui, "Type", |ui| {
            ComboBox::from_id_salt("raw-type")
                .selected_text(kind_name(f.kind))
                .width(160.0)
                .show_ui(ui, |ui| {
                    for kind in RawKind::ALL {
                        ui.selectable_value(&mut f.kind, kind, kind_name(kind));
                    }
                })
                .response
        });
        let order = |big| match big {
            true => "Big endian",
            false => "Little endian",
        };
        ui.add_enabled_ui(f.kind.sample() > 1, |ui| {
            row(ui, "Byte order", |ui| {
                ComboBox::from_id_salt("raw-order")
                    .selected_text(order(f.big_endian))
                    .width(160.0)
                    .show_ui(ui, |ui| {
                        for big in [false, true] {
                            ui.selectable_value(&mut f.big_endian, big, order(big));
                        }
                    })
                    .response
            });
        });
        number(ui, "Offset", &mut f.offset, 0..=u64::MAX / 4, " bytes");
        let names = ["Pixel width, mm", "Pixel height, mm", "Slice distance, mm"];
        for (name, text) in names.into_iter().zip(&mut self.sizes) {
            row(ui, name, |ui| input(ui, text, 130.0, "not known"));
        }
        if let Ok((spacing, distance)) = self.known() {
            (self.format.spacing, self.format.distance) = (spacing, distance);
        }
        ui.add_space(4.0);
        for (name, text) in [
            ("Patient name", &mut self.name),
            ("Patient ID", &mut self.id),
            ("Study description", &mut self.description),
        ] {
            row(ui, name, |ui| input(ui, text, 206.0, ""));
        }
    }

    fn picture_ui(&mut self, ui: &mut Ui) {
        self.frame = self.frame.min(self.format.frames - 1);
        // As large as the pixels are in the patient.
        let f = &self.format;
        let [width, height] = f.spacing.unwrap_or([1.0, 1.0]);
        let size = vec2(
            f.width as f32 * width as f32,
            f.height as f32 * height as f32,
        );
        let (texture, instead) = match &self.picture {
            Some(Ok((texture, _))) => (Some(texture), None),
            Some(Err(_)) => (None, Some("No picture with these sizes")),
            None => (None, None),
        };
        paint_preview(ui, PICTURE, texture, size, instead);
        if self.format.frames > 1 {
            let mut shown = self.frame + 1;
            ui.spacing_mut().slider_width = PICTURE - 120.0;
            let slider = egui::Slider::new(&mut shown, 1..=self.format.frames).text("Image");
            ui.add(slider);
            self.frame = shown - 1;
        }
        if let Some(Ok((_, [low, high]))) = &self.picture
            && self.format.kind != RawKind::Rgb8
        {
            let text = format!("Values from {} to {}", short(*low), short(*high));
            ui.colored_label(theme::DIM, text);
        }
    }

    /// Whether the sizes can be right, and what else they could be.
    fn fit_ui(&mut self, ui: &mut Ui, size: u64) {
        let fit = match self.format.fit(size) {
            Ok(fit) => fit,
            Err(e) => {
                ui.colored_label(theme::ERROR, sentence(&e));
                return;
            }
        };
        if fit.is_exact() {
            ui.label(format!(
                "The sizes fit the {} of the file exactly.",
                bytes(size)
            ));
            return;
        }
        let frames = self.format.frames;
        if fit.is_enough() {
            let left = bytes(fit.there - fit.needed);
            ui.colored_label(
                theme::WARN,
                format!("{left} of the file would be left over. The sizes may be wrong."),
            );
            let most = u32::try_from(fit.room).unwrap_or(u32::MAX).min(1_000_000);
            ui.horizontal(|ui| {
                if most > frames && ui.button(format!("Use {most} images")).clicked() {
                    self.format.frames = most;
                }
                let skip = fit.there - fit.frame_bytes * u64::from(frames);
                let text = format!("Skip {} at the beginning", bytes(skip));
                if self.format.offset != skip && ui.button(text).clicked() {
                    self.format.offset = skip;
                }
            });
        } else {
            let text = format!(
                "The file has {}, and {} would be needed. Something is too large.",
                bytes(fit.there),
                bytes(fit.needed)
            );
            ui.colored_label(theme::ERROR, text);
            let room = u32::try_from(fit.room).unwrap_or(u32::MAX);
            if room > 0 && ui.button(format!("Use {room} images")).clicked() {
                self.format.frames = room;
            }
        }
    }

    /// One after the other, and always for what is typed now.
    fn ask_picture(&mut self, list: &mut Browser) {
        let wanted = (self.format, self.frame);
        if self.busy || self.asked == Some(wanted) {
            return;
        }
        (self.busy, self.asked) = (true, Some(wanted));
        let path = self.path.clone();
        list.long(move |_| {
            let read = || raw_preview(&wanted.0, &mut File::open(&path)?, wanted.1);
            Done::RawPicture(read().map_err(|e| e.to_string()))
        });
    }

    pub fn arrived(&mut self, ctx: &egui::Context, picture: Result<RawPreview, String>) {
        self.busy = false;
        self.picture = Some(picture.map(|p| {
            let size = p.size.map(|n| n as usize);
            let image = ColorImage::from_rgb(size, &p.rgb);
            let texture = ctx.load_texture("raw-data", image, egui::TextureOptions::LINEAR);
            (texture, p.range)
        }));
    }

    pub fn start(&mut self, list: &mut Browser) {
        if list.incoming.is_some() {
            return;
        }
        (self.running, self.error) = (true, None);
        let progress = list.begin_incoming(Kind::Raw);
        let (path, format) = (self.path.clone(), self.format);
        let words = [&self.name, &self.id, &self.description].map(Clone::clone);
        let place = self.place;
        list.long(move |library| {
            let made = make(library, &path, &format, place, &words, &progress);
            Done::CameIn(match made {
                Err(RawError::Cancelled) => None,
                made => Some(made.map_err(|e| e.to_string())),
            })
        });
    }
}

/// The file with the pixels, and what a description says: the file itself when it is one, or
/// the one beside it with the same name.
fn described(path: PathBuf) -> (PathBuf, Option<Result<RawDescription, String>>) {
    let is_one = path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("mhd"));
    let beside = match is_one {
        true => path.clone(),
        false => path.with_extension("mhd"),
    };
    let read = || {
        let file = File::open(&beside).ok()?;
        let mut text = Vec::new();
        file.take(RAW_HEADER_MAX).read_to_end(&mut text).ok()?;
        let text = String::from_utf8_lossy(&text).into_owned();
        Some(RawDescription::read(&text).map_err(|e| e.to_string()))
    };
    match read() {
        Some(Ok(description)) => {
            let pixels = path.with_file_name(&description.file);
            // It may belong to another file.
            if !is_one && pixels != path {
                return (path, None);
            }
            (pixels, Some(Ok(description)))
        }
        other => (path, other),
    }
}

pub fn short(value: f64) -> String {
    match value.abs() {
        a if a != 0.0 && !(1e-3..1e7).contains(&a) => format!("{value:.3e}"),
        _ => ((value * 1000.0).round() / 1000.0).to_string(),
    }
}

fn bytes(n: u64) -> String {
    match n {
        0..10_000 => words::count(n, "byte", "bytes"),
        _ => words::size(n),
    }
}

fn sentence(e: &RawError) -> String {
    let text = e.to_string();
    let mut letters = text.chars();
    let first = letters.next().map(|c| c.to_ascii_uppercase());
    first.into_iter().chain(letters).chain(['.']).collect()
}

/// What goes on, for both kinds of files that come in.
pub fn running(ui: &mut Ui, list: &Browser) -> bool {
    let Some(incoming) = &list.incoming else {
        return true;
    };
    let activity = incoming.activity();
    ui.label(&activity.detail);
    theme::progress(ui, ui.available_width(), activity.part);
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        let cancel = &incoming.progress.cancel;
        let on = !cancel.load(Ordering::Relaxed);
        if ui.add_enabled(on, Button::new("Stop")).clicked() {
            cancel.store(true, Ordering::Relaxed);
        }
        ui.button("Go on in the background").clicked()
    })
    .inner
}

/// Runs on its own thread.
fn make(
    library: &Library,
    path: &Path,
    format: &RawFormat,
    place: Option<RawPlace>,
    [name, id, description]: &[String; 3],
    progress: &Arc<Progress>,
) -> Result<PathBuf, RawError> {
    let mut file = File::open(path)?;
    let state = |file: &File| file.metadata().map(|m| (m.len(), m.modified().ok()));
    let before = state(&file)?;
    let fit = format.fit(before.0)?;
    if !fit.is_enough() {
        return Err(RawError::TooShort {
            needed: fit.needed,
            there: fit.there,
        });
    }
    progress.all.store(format.frames.into(), Ordering::Relaxed);
    // They are written, and then copied by the import.
    let needed = fit.frame_bytes * u64::from(format.frames) * 2 + MIN_FREE;
    if library.available_space().is_ok_and(|free| free < needed) {
        return Err(RawError::Io(std::io::ErrorKind::StorageFull.into()));
    }
    let coming = Coming::begin(library)?;
    let now = chrono::Local::now();
    let (date, time) = (now.format("%Y%m%d"), now.format("%H%M%S"));
    let about = RawAbout {
        patient_name: name,
        patient_id: id,
        study_description: description,
        date: &date.to_string(),
        time: &time.to_string(),
        place,
    };
    let mut uid = || crate::volume3d::save::new_uid().map_err(std::io::Error::other);
    raw_to_dicom(
        format,
        &mut file,
        &about,
        coming.path(),
        &mut uid,
        &progress.cancel,
        &|n| progress.done.store(n.into(), Ordering::Relaxed),
    )?;
    // Somebody may be writing it still. Then the images are of no state that it ever had.
    if state(&file)? != before || state(&File::open(path)?)? != before {
        return Err(RawError::Changed);
    }
    Ok(coming.finish()?)
}

impl Browser {
    pub fn ask_raw(&mut self) {
        let dialog = rfd::AsyncFileDialog::new()
            .set_title("Import Raw Data")
            .pick_file();
        self.long(move |_| {
            let file = pollster::block_on(dialog);
            Done::RawFile(file.map(|f| f.path().to_owned()))
        });
    }

    /// Also for the tests and `--flow`.
    pub fn open_raw(&mut self, path: PathBuf) {
        self.dialog = Some(Dialog::Raw(Box::new(RawDialog::new(path))));
    }

    pub fn raw_dialog(&mut self) -> Option<&mut RawDialog> {
        match &mut self.dialog {
            Some(Dialog::Raw(d)) => Some(d),
            _ => None,
        }
    }
}
