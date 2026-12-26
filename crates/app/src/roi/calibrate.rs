//! "Calibrate Resolution": somebody says how large a pixel is, by a line whose true length is
//! known, or as a number. The files stay as they are; see [`super::by_hand`] for where the size
//! is kept.
//!
//! Every length and area that is made with it says "calibrated by hand", on the screen, on
//! paper, in tables and in saved measurements. An image that has a true size already is only
//! calibrated after a question. The size at the detector and the one in the patient are two
//! different things here as well.
//!
//! The position of an image in the patient belongs to the size in its file. With another size
//! both would contradict each other, so MPR, 3D, curved planes, thick slabs, fusion and region
//! growing through the series refuse calibrated images, and say why. A volume of ROIs is
//! possible: it takes the area with the size by hand, and the distance of the images as it is.

use super::by_hand::{self, Calibration, Key, Line};
use super::floating::told;
use super::images::{Facts, InFile, Known};
use super::store::count;
use super::{Rois, values};
use crate::theme;
use eframe::egui::{Button, DragValue, Ui};
use std::sync::Arc;
use std::time::Instant;
use viewer_library::ImageId;
use viewer_roi::{LengthUnit, Point, Shape, Spacing, calibrated};
use viewer_roi_tools::{ImageKey, Tool};

pub type Before<T> = Vec<(Key, T)>;

/// How it was before a step, and the images it was about.
pub struct Step<T> {
    pub before: Before<T>,
    pub images: Vec<ImageKey>,
}

pub struct Panel {
    /// The size is typed, and not found with a line.
    pub typed: bool,
    /// The true length of the line. 0 until somebody has typed it.
    pub mm: f64,
    pub size: [f64; 2],
    /// Pixels are as high as wide.
    pub square: bool,
    pub at_detector: bool,
    pub series: bool,
    /// To replace the true size of the file, for this image.
    pub agreed: Option<(ImageId, u32)>,
    pub said: Option<Result<String, String>>,
    /// The button is pressed as soon as it can be, for `--flow`.
    pub(super) press: bool,
}

impl Default for Panel {
    fn default() -> Self {
        Self {
            typed: false,
            mm: 0.0,
            size: [0.0; 2],
            square: true,
            at_detector: false,
            series: false,
            agreed: None,
            said: None,
            press: false,
        }
    }
}

/// The images that a calibration is for.
#[derive(Default)]
struct Targets {
    images: Vec<(ImageKey, Key)>,
    /// They have another size, or another scale in their file.
    others: usize,
    unreadable: usize,
    /// With a true size in their file.
    with_true_size: bool,
    by_hand: bool,
}

pub fn size_text([col, row]: [f64; 2]) -> String {
    let number = |v: f64| {
        let digits = (3 - v.log10().floor() as i32).clamp(0, 9) as usize;
        let text = format!("{v:.digits$}");
        match text.contains('.') {
            true => text.trim_end_matches('0').trim_end_matches('.').to_owned(),
            false => text,
        }
    };
    if (col / row - 1.0).abs() < 1e-6 {
        format!("{} mm", number(col))
    } else {
        format!("{} mm wide, {} mm high", number(col), number(row))
    }
}

/// The scale to find the sides of pixels with: their form is that of the file.
fn form(facts: &Facts) -> Spacing {
    let spacing = facts.source.spacing;
    let aspect = facts.header.pixel_aspect;
    match spacing.unit() {
        LengthUnit::Millimetre => spacing,
        LengthUnit::Pixel => Spacing::by_hand(1.0, aspect, false).unwrap_or(spacing),
    }
}

fn now(facts: &Facts) -> String {
    let by_hand = facts.source.spacing;
    if by_hand.is_by_hand() {
        let place = if by_hand.may_be_magnified() {
            " at the detector"
        } else {
            ""
        };
        let size = size_text(by_hand.pixel());
        return format!("Now a pixel is {size}{place}, calibrated by hand.");
    }
    match facts.in_file {
        InFile::True(size) => format!("A pixel is {}, as the file says.", size_text(size)),
        InFile::Ultrasound => "The file has a scale for each region of the image.".into(),
        InFile::AtDetector(size) => format!(
            "A pixel is {} at the detector, as the file says. In the patient it is smaller.",
            size_text(size)
        ),
        InFile::Unknown => "The file does not say how large a pixel is.".into(),
    }
}

impl Rois {
    pub fn start_calibration(&mut self) {
        self.finish_form();
        let mut panel = Panel::default();
        if let Some(facts) = self.active_facts() {
            // A line at a catheter or a ruler tells the size in its own plane.
            let size = facts.source.spacing;
            if size.unit() == LengthUnit::Millimetre {
                panel.size = size.pixel();
                panel.square = (panel.size[0] / panel.size[1] - 1.0).abs() < 1e-6;
            }
        }
        self.calibrate = Some(panel);
        // The line that is there stays selected.
        if self.tool.is_none() || self.selected_line().is_none() {
            self.set_tool(Some(Tool::Length));
        }
    }

    /// The only selected ROI, when it is a line on the active image.
    fn selected_line(&self) -> Option<[Point; 2]> {
        let mut ids = self.editor.selection().iter();
        let (id, None) = (*ids.next()?, ids.next()) else {
            return None;
        };
        let here = self.document.image_of(id) == Some(self.active_canvas()?.key);
        match self.document.get(id)?.shape {
            Shape::Length { a, b } if here => Some([a, b]),
            _ => None,
        }
    }

    /// `None` until all of them are described.
    fn targets(&mut self, series: bool) -> Option<Targets> {
        let active = self.active_canvas()?;
        let (here, place) = (active.key, active.place.clone());
        let keys = match self.order.as_ref().and_then(|o| o.series_of(&place)) {
            Some(all) if series => all.places.iter().map(|p| self.images.key(p)).collect(),
            _ => vec![here],
        };
        if !self.know(&keys) {
            return None;
        }
        let first = Arc::clone(self.images.facts(here)?);
        let alike = |a: InFile, b: InFile| match (a, b) {
            (InFile::True(a), InFile::True(b)) | (InFile::AtDetector(a), InFile::AtDetector(b)) => {
                a.iter().zip(b).all(|(a, b)| (a / b - 1.0).abs() < 1e-4)
            }
            (a, b) => a == b,
        };
        let mut out = Targets::default();
        for key in keys {
            let (Some(place), Some(Known::Yes(facts))) =
                (self.images.place(key), self.images.known(key))
            else {
                out.unreadable += 1;
                continue;
            };
            let size = |f: &Facts| (f.source.columns, f.source.rows);
            if size(facts) != size(&first) || !alike(facts.in_file, first.in_file) {
                out.others += 1;
                continue;
            }
            let Some(id) = by_hand::key(facts, place) else {
                out.unreadable += 1;
                continue;
            };
            out.with_true_size |= facts.in_file.is_true();
            out.by_hand |= facts.header.by_hand;
            out.images.push((key, id));
        }
        Some(out)
    }

    /// Everything that is made of these images is made again.
    pub(super) fn images_have_changed(&mut self, images: &[ImageKey]) {
        let places = images.iter().filter_map(|k| self.images.place(*k));
        self.to_reload.extend(places.map(|p| p.source.clone()));
        // Their measurements are in the files with the ROIs.
        let has = |key: &ImageKey| self.document.rois(*key).next().is_some();
        if images.iter().any(has) {
            self.must_save = true;
            self.changed = Instant::now();
        }
    }

    fn calibrate(&mut self, size: Option<Calibration>, targets: Targets) {
        let size = size.map(Arc::new);
        let new = targets.images.iter().map(|t| (t.1.clone(), size.clone()));
        let result = self.book.calibrate(new.collect());
        let said = result.map(|before| {
            let images: Vec<ImageKey> = targets.images.iter().map(|t| t.0).collect();
            self.images_have_changed(&images);
            self.size_steps.push(Step { before, images });
            let n = count(targets.images.len(), "image", "images");
            let mut text = match &size {
                Some(size) => format!("A pixel is now {} on {n}.", size_text(size.spacing)),
                None => format!("{n}: the size of the file again."),
            };
            if targets.others > 0 {
                let others = count(targets.others, "image has", "images have");
                text += &format!(" {others} another size or scale and stay as they are.");
            }
            if targets.unreadable > 0 {
                let left = count(targets.unreadable, "image", "images");
                text += &format!(" {left} could not be calibrated.");
            }
            text
        });
        if let Some(panel) = &mut self.calibrate {
            panel.said = Some(said);
        }
    }

    pub(super) fn undo_calibration(&mut self) {
        let Some(step) = self.size_steps.pop() else {
            return;
        };
        let said = match self.book.calibrate(step.before.clone()) {
            Ok(_) => {
                self.images_have_changed(&step.images);
                Ok("As before the last calibration.".to_owned())
            }
            Err(why) => {
                self.size_steps.push(step);
                Err(why)
            }
        };
        if let Some(panel) = &mut self.calibrate {
            panel.said = Some(said);
        }
    }

    pub(super) fn calibrate_window(&mut self, ui: &Ui) {
        let Some(mut panel) = self.calibrate.take() else {
            return;
        };
        let series = panel.series;
        let facts = self.active_facts();
        let line = self.selected_line();
        let targets = facts.as_ref().and_then(|_| self.targets(series));
        let refusal = self.refusal();
        let here = self.active_canvas();
        let here = here.map(|c| (c.place.image, c.place.source.frame));
        let all = here.and_then(|_| {
            let order = self.order.as_ref()?;
            Some(order.series_of(&self.active_canvas()?.place)?.places.len())
        });
        let steps = self.size_steps.len();
        let (mut go, mut back, mut undo, mut draw) = (None, false, false, false);
        let open = self.floating(ui, "calibrate", "Calibrate Resolution", |ui| {
            let Some(facts) = &facts else {
                told(
                    ui,
                    "Reading the description of the image\u{2026}",
                    theme::DIM,
                );
                return;
            };
            told(ui, now(facts), theme::TEXT);
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.selectable_value(&mut panel.typed, false, "With a line");
                ui.selectable_value(&mut panel.typed, true, "Type the size");
            });
            let mut size = None;
            let mut by = None;
            if panel.typed {
                ui.horizontal(|ui| {
                    fn field(v: &mut f64) -> DragValue<'_> {
                        let field = DragValue::new(v).range(0.0..=1000.0).speed(0.001);
                        field.max_decimals(6).suffix(" mm")
                    }
                    ui.label("Width");
                    ui.add(field(&mut panel.size[0]));
                    if panel.square {
                        panel.size[1] = panel.size[0];
                    }
                    ui.add_enabled_ui(!panel.square, |ui| {
                        ui.label("Height");
                        ui.add(field(&mut panel.size[1]));
                    });
                });
                ui.checkbox(&mut panel.square, "Pixels are as high as wide");
                size = Some(panel.size).filter(|s| s.iter().all(|v| *v > 0.0));
            } else if let Some(line) = line {
                let scale = form(facts);
                let [col, row] = scale.pixel();
                let pixels = [line[1].x - line[0].x, line[1].y - line[0].y];
                let long = pixels[0].hypot(pixels[1] * row / col);
                ui.horizontal(|ui| {
                    ui.label(format!("The line of {long:.1} pixels is"));
                    let field = DragValue::new(&mut panel.mm).range(0.0..=10_000.0);
                    let field = field.speed(0.1).max_decimals(4).suffix(" mm");
                    ui.add(field).on_hover_text("Its true length");
                });
                size = calibrated(line, panel.mm, scale);
                by = Some(Line {
                    mm: panel.mm,
                    pixels,
                });
                let text = match size {
                    Some(size) => format!("So a pixel is {}.", size_text(size)),
                    None if long < 1.0 => "The line is too short.".into(),
                    None => "Type its true length.".into(),
                };
                told(ui, text, theme::TEXT);
            } else {
                told(
                    ui,
                    "Draw or select a line along something whose true length you know.",
                    theme::TEXT,
                );
                draw = ui.button("Draw a line").clicked();
            }
            // A slip of the comma.
            if size.is_some_and(|s| s.iter().any(|v| *v < 0.002 || *v > 10.0)) {
                told(ui, "That is unusual for a medical image.", theme::WARN);
            }
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.selectable_value(&mut panel.at_detector, false, "In the patient");
                ui.selectable_value(&mut panel.at_detector, true, "At the detector");
            });
            let projection = !facts.in_file.is_true() && facts.source.geometry.is_none();
            if projection && !panel.at_detector {
                told(
                    ui,
                    "In a projection the size holds only as far from the detector as the thing \
                     that you measured.",
                    theme::DIM,
                );
            }
            ui.horizontal(|ui| {
                ui.selectable_value(&mut panel.series, false, "This image");
                let all = all.unwrap_or(1);
                let text = format!("The series, {}", count(all, "image", "images"));
                ui.add_enabled_ui(all > 1, |ui| {
                    ui.selectable_value(&mut panel.series, true, text);
                });
            });
            let ready = targets.as_ref().filter(|_| series == panel.series);
            let mut allowed = refusal.is_none();
            match ready {
                Some(targets) if targets.with_true_size => {
                    ui.add_space(4.0);
                    told(
                        ui,
                        "The file has a true size already, from the device. With one by hand all \
                         lengths and areas change, and the image can no longer be used for MPR, \
                         3D, thick slabs and fusion.",
                        theme::WARN,
                    );
                    let mut agreed = panel.agreed == here;
                    ui.checkbox(&mut agreed, "Replace the true size by mine");
                    panel.agreed = here.filter(|_| agreed);
                    allowed &= agreed;
                }
                _ => {}
            }
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let fits = allowed && size.is_some() && ready.is_some();
                let button = ui.add_enabled(fits, Button::new("Calibrate"));
                if button.clicked() || (fits && std::mem::take(&mut panel.press)) {
                    go = size.map(|size| (size, by));
                }
                let can = refusal.is_none();
                undo = ui
                    .add_enabled(can && steps > 0, Button::new("Undo"))
                    .on_hover_text("The size as it was before the last calibration")
                    .clicked();
                let some = can && ready.is_some_and(|t| t.by_hand);
                back = ui
                    .add_enabled(some, Button::new("Size of the File"))
                    .on_hover_text("Forget the calibration")
                    .clicked();
            });
            // Below the buttons, which stay where they are.
            if ready.is_none() {
                told(ui, "Reading the images\u{2026}", theme::DIM);
            }
            if let Some(why) = &refusal {
                told(ui, why.as_str(), theme::WARN);
            }
            match &panel.said {
                Some(Ok(text)) => told(ui, text.as_str(), theme::TEXT),
                Some(Err(text)) => told(ui, text.as_str(), theme::ERROR),
                None => {}
            }
            told(
                ui,
                format!(
                    "The files are not changed. Every length and area says \u{201c}{}\u{201d}.",
                    values::BY_HAND
                ),
                theme::DIM,
            );
        });
        if !open {
            return;
        }
        let at_detector = panel.at_detector;
        self.calibrate = Some(panel);
        if draw {
            self.set_tool(Some(Tool::Length));
        } else if undo {
            self.undo_calibration();
        } else if let (Some((spacing, line)), Some(targets)) = (go, targets) {
            let when = chrono::Local::now().format("%Y-%m-%d %H:%M").to_string();
            let size = Calibration {
                spacing,
                at_detector,
                line,
                when,
            };
            self.calibrate(Some(size), targets);
        } else if back && let Some(targets) = self.targets(series) {
            self.calibrate(None, targets);
        }
    }
}

/// For `--flow`.
impl Rois {
    pub fn fill_calibration(&mut self, mm: f64) {
        self.start_calibration();
        if let Some(panel) = &mut self.calibrate {
            panel.mm = mm;
        }
    }

    pub fn press_calibrate(&mut self) {
        if let Some(panel) = &mut self.calibrate {
            panel.press = true;
        }
    }

    /// In the whole series, with the answer to the question.
    pub fn replace_true_size(&mut self, size: [f64; 2]) {
        let here = self.active_canvas();
        let here = here.map(|c| (c.place.image, c.place.source.frame));
        self.calibrate = Some(Panel {
            typed: true,
            size,
            square: size[0] == size[1],
            series: true,
            agreed: here,
            press: true,
            ..Panel::default()
        });
    }

    pub fn is_calibrating(&self) -> bool {
        self.calibrate.is_some()
    }

    pub fn take_calibration_back(&mut self) {
        self.undo_calibration();
    }

    pub fn close_panels(&mut self) {
        self.calibrate = None;
        self.set_pixels = None;
        self.volume = None;
        self.table = None;
        self.growing = None;
        self.graphs = [None, None];
    }

    /// An ROI of the first image of a tile, from 0.
    pub fn select_on(&mut self, tile: usize, number: usize) {
        let on = self.on_screen.iter().find(|c| c.0 == tile);
        let first = on.and_then(|c| self.document.rois(c.1.key).nth(number));
        if let Some(id) = first.map(|r| r.0) {
            self.set_tool(Some(Tool::Select));
            self.editor.select([id]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::size_text;

    #[test]
    fn a_size_has_the_digits_that_count() {
        assert_eq!(size_text([0.5, 0.5]), "0.5 mm");
        assert_eq!(size_text([0.143, 0.143]), "0.143 mm");
        assert_eq!(size_text([1.0 / 3.0; 2]), "0.3333 mm");
        assert_eq!(size_text([12.0, 6.0]), "12 mm wide, 6 mm high");
        assert_eq!(size_text([0.001_234_56; 2]), "0.001235 mm");
    }
}
