//! Region growing on one image or through a series, and in all phases of a series in time: a
//! window with the limits, a preview on the images, and brushes or a new series when the user
//! agrees. The search runs on its own thread.

use super::derived::{self, Grown};
use super::floating::{told, told_in};
use super::images::{Facts, Place};
use super::{Answer, Canvas, Rois, time, values};
use crate::tasks::{Message, lock};
use crate::theme;
use crate::viewer;
use eframe::egui::{self, DragValue, Pos2, Ui};
use std::collections::HashMap;
use std::ops::ControlFlow;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use viewer_engine::{CancelToken, FrameSource, LoadedFrame};
use viewer_roi::{Mask, Point, Roi, Shape};
use viewer_roi_tools::grow::{
    Connectivity, Criterion, Field, GrowError, Options as GrowOptions, grow,
};
use viewer_roi_tools::{Change, ImageKey};
use viewer_types::{Pixels, PlaneGeometry, dot};

/// For the values of a series. Larger ones are refused before anything is read.
const LARGEST: u64 = 2 << 30;

/// For the regions of all phases together.
const MOST_PIXELS: u64 = 1 << 30;

/// Their places in the patient contradict a size by hand.
const BY_HAND: &str = "The size of the pixels of this series is calibrated by hand, so its images \
                       are no volume. Regions can be found in single images.";

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Limits {
    pub through_series: bool,
    /// From the same pixel in every phase, each for itself.
    pub all_phases: bool,
    pub kind: Kind,
    pub below: f64,
    pub above: f64,
    pub low: f64,
    pub high: f64,
    /// Standard deviations.
    pub factor: f64,
    pub corners: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    AroundSeed,
    Range,
    Confidence,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            through_series: false,
            all_phases: false,
            kind: Kind::AroundSeed,
            below: 50.0,
            above: 50.0,
            low: 0.0,
            high: 100.0,
            factor: 2.5,
            corners: false,
        }
    }
}

impl Limits {
    fn options(&self) -> GrowOptions {
        let mut options = GrowOptions::new(match self.kind {
            Kind::AroundSeed => Criterion::AroundSeed {
                below: self.below,
                above: self.above,
            },
            Kind::Range => Criterion::Range {
                low: self.low,
                high: self.high,
            },
            Kind::Confidence => Criterion::Confidence {
                factor: self.factor,
                radius: 2,
                repeats: 4,
            },
        });
        if self.corners {
            options.connectivity = Connectivity::Corners;
        }
        options
    }

    /// A part of a sentence.
    fn words(&self, unit: &str) -> String {
        let how = match self.kind {
            Kind::AroundSeed => {
                format!(
                    "from {} {unit} below its value to {} above",
                    self.below, self.above
                )
            }
            Kind::Range => format!("values from {} to {} {unit}", self.low, self.high),
            Kind::Confidence => format!("{} standard deviations around the mean", self.factor),
        };
        match self.corners {
            true => format!("{how}, also over corners"),
            false => how,
        }
    }
}

/// The new series.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fill {
    pub inside: Option<f64>,
    pub outside: Option<f64>,
}

/// Where the user clicked.
#[derive(Clone)]
struct Seed {
    key: ImageKey,
    place: Place,
    frame: Arc<LoadedFrame>,
    at: [u32; 2],
}

/// The grey values of a series, kept for the next try.
pub struct Volume {
    keys: Vec<ImageKey>,
    dims: [u32; 3],
    values: Vec<f32>,
}

impl Volume {
    fn bytes(&self) -> u64 {
        self.values.len() as u64 * 4
    }
}

/// What was found, by image.
pub struct Found {
    /// What it was found with. Those of the panel can be others by now.
    limits: Limits,
    masks: Vec<(ImageKey, Mask)>,
    /// How many images have one.
    images: usize,
    /// All images that were looked at, in the order of the series.
    searched: Vec<ImageKey>,
    pixels: u64,
    range: [f64; 2],
    /// How many phases were looked at, and the numbers of those without a region.
    phases: usize,
    without: Vec<usize>,
}

impl Found {
    fn text(&self, unit: &str) -> String {
        let [low, high] = self.range.map(|v| format!("{v:.1}"));
        let images = super::store::count(self.images, "image", "images");
        let phases = match self.phases {
            0 | 1 => String::new(),
            n => format!(" in {} of {n} phases", n - self.without.len()),
        };
        let pixels = self.pixels;
        let mut text =
            format!("{pixels} pixels on {images}{phases}\nvalues from {low} to {high} {unit}");
        if !self.without.is_empty() {
            let some = self.without.iter().take(6).map(|n| (n + 1).to_string());
            let more = if self.without.len() > 6 {
                ", \u{2026}"
            } else {
                ""
            };
            let some: Vec<_> = some.collect();
            text += &format!("\nNot in phase {}{more}", some.join(", "));
        }
        text
    }
}

#[derive(Default)]
pub struct Progress {
    stop: AtomicBool,
    /// Images that are read, and all of them.
    read: AtomicU64,
    images: AtomicU64,
}

/// The open window.
#[derive(Default)]
pub struct Growing {
    pub limits: Limits,
    seed: Option<Seed>,
    /// Answers with another number are late.
    number: u64,
    running: Option<Arc<Progress>>,
    /// One for each phase.
    volumes: Arc<Mutex<Vec<Volume>>>,
    /// The preview, and the ROIs that draw it. These have the masks then.
    found: Option<Found>,
    shown: HashMap<ImageKey, Arc<Roi>>,
    error: Option<String>,
    /// `None` until somebody chooses, and then the smallest value of the image is outside.
    pub(super) fill: Option<Fill>,
}

impl Drop for Growing {
    fn drop(&mut self) {
        self.stop();
    }
}

impl Growing {
    fn stop(&mut self) {
        if let Some(progress) = self.running.take() {
            progress.stop.store(true, Ordering::Relaxed);
        }
        self.number += 1;
    }

    fn forget(&mut self) {
        self.stop();
        self.found = None;
        self.shown.clear();
        self.error = None;
    }

    pub fn preview(&self, key: ImageKey) -> Option<&Arc<Roi>> {
        self.shown.get(&key)
    }

    pub fn is_running(&self) -> bool {
        self.running.is_some()
    }

    fn fill(&self) -> Fill {
        let least = self.seed.as_ref().and_then(|s| s.frame.range);
        self.fill.unwrap_or(Fill {
            inside: None,
            outside: Some(least.map_or(0.0, |r| f64::from(r[0]))),
        })
    }

    #[cfg(test)]
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    #[cfg(test)]
    pub fn images(&self) -> usize {
        self.shown.len()
    }
}

/// For `--flow`.
impl Rois {
    /// Opens the window and clicks on a pixel. The first ROI with pixel values is selected.
    pub fn try_growing(&mut self, tile: usize, at: [f64; 2], width: f64) -> Result<(), String> {
        let on = self.on_screen.iter().find(|c| c.0 == tile);
        let canvas = on.ok_or("no image")?.1.clone();
        self.start_growing();
        if let Some(growing) = &mut self.growing {
            growing.limits.through_series = true;
            (growing.limits.below, growing.limits.above) = (width, width);
        }
        self.plant(&canvas, canvas.to_screen(Point::new(at[0], at[1])));
        let mut on_image = self.document.rois(canvas.key);
        let first = on_image.find(|r| super::list::has_area(&r.1.shape));
        let id = first.ok_or("no ROI")?.0;
        self.editor.select([id]);
        Ok(())
    }

    /// Opens the window and clicks on a pixel, for all phases of the series.
    pub fn grow_in_time(&mut self, tile: usize, at: [f64; 2], width: f64) -> Result<(), String> {
        let on = self.on_screen.iter().find(|c| c.0 == tile);
        let canvas = on.ok_or("no image")?.1.clone();
        self.start_growing();
        if let Some(growing) = &mut self.growing {
            let limits = &mut growing.limits;
            (limits.through_series, limits.all_phases) = (true, true);
            (limits.below, limits.above) = (width, width);
        }
        self.plant(&canvas, canvas.to_screen(Point::new(at[0], at[1])));
        Ok(())
    }

    pub fn end_growing(&mut self) {
        self.growing = None;
    }

    pub fn has_region(&self) -> bool {
        self.growing.as_ref().is_some_and(|g| !g.shown.is_empty())
    }

    pub fn has_details(&self) -> bool {
        self.measured.values().any(|m| m.histogram.is_some())
    }
}

impl Rois {
    /// A click on an image while the window is open. False when it is not.
    pub(super) fn plant(&mut self, canvas: &Canvas, pos: Pos2) -> bool {
        let Some(growing) = &mut self.growing else {
            return false;
        };
        if canvas.frame.header.slab.is_some() {
            growing.forget();
            let text = "This is a thick slab, and regions are found in single images. Switch the \
                        thick slab off first.";
            growing.error = Some(text.into());
            return true;
        }
        let Point { x, y } = canvas.to_image(pos);
        let (x, y) = ((x + 0.5).floor(), (y + 0.5).floor());
        let frame = &canvas.frame.frame;
        let inside = |v: f64, size: u32| v >= 0.0 && v < f64::from(size);
        if inside(x, frame.width) && inside(y, frame.height) {
            growing.seed = Some(Seed {
                key: canvas.key,
                place: canvas.place.clone(),
                frame: Arc::clone(&canvas.frame),
                at: [x as u32, y as u32],
            });
            self.search();
        }
        true
    }

    /// Starts again with the limits as they are.
    pub(super) fn search(&mut self) {
        let Some(growing) = &mut self.growing else {
            return;
        };
        growing.forget();
        let Some(seed) = growing.seed.clone() else {
            return;
        };
        let limits = growing.limits;
        let mut places = Vec::new();
        let mut phases = None;
        if limits.through_series || limits.all_phases {
            let order = self.order.as_ref();
            let Some(series) = order.and_then(|o| o.series_of(&seed.place)) else {
                growing.error = Some("The series is not known yet. Try again.".into());
                return;
            };
            let place = |p: &Place| (self.images.key(p), p.clone());
            places = series.places.iter().map(place).collect();
            phases = self.phases.get(&series.id).cloned().flatten();
        }
        let progress = Arc::new(Progress::default());
        let (number, volume) = (growing.number, Arc::clone(&growing.volumes));
        let (view, bus, state) = (self.view, self.bus.clone(), Arc::clone(&progress));
        let work = move || {
            let result = if places.is_empty() {
                one_image(&seed, &limits, &state)
            } else {
                through_series(&seed, &places, phases, &limits, &volume, &state)
            };
            let answer = Answer::Grown(number, result.map(Box::new));
            bus.send(Message::View(view, viewer::Answer::Rois(answer)));
        };
        let thread = std::thread::Builder::new().name("region-growing".into());
        match thread.spawn(work) {
            Ok(_) => growing.running = Some(progress),
            Err(e) => growing.error = Some(format!("No thread could be started: {}", e.kind())),
        }
    }

    pub(super) fn grown(&mut self, number: u64, result: Result<Box<Found>, String>) {
        let style = self.editor.settings.style.clone();
        let Some(growing) = self.growing.as_mut().filter(|g| g.number == number) else {
            return;
        };
        growing.running = None;
        match result {
            Ok(mut found) => {
                let roi =
                    |(key, mask): (ImageKey, Mask)| (key, Arc::new(style.roi(Shape::Brush(mask))));
                growing.shown = std::mem::take(&mut found.masks)
                    .into_iter()
                    .map(roi)
                    .collect();
                growing.found = Some(*found);
            }
            Err(why) => growing.error = Some(why),
        }
    }

    /// The preview becomes ROIs, as one step.
    fn keep_grown(&mut self) {
        if !self.can_edit() {
            return;
        }
        let Some(growing) = self.growing.as_mut().filter(|g| g.found.is_some()) else {
            return;
        };
        let shown = std::mem::take(&mut growing.shown);
        let mut changes: Vec<(ImageKey, Arc<Roi>)> = shown.into_iter().collect();
        changes.sort_by_key(|c| c.0);
        let style = &self.editor.settings.style;
        let changes = changes.into_iter().map(|(image, roi)| Change::Add {
            image,
            roi: style.roi(Arc::unwrap_or_clone(roi).shape),
        });
        let changes: Vec<_> = changes.collect();
        if let Ok(applied) = self.document.apply(changes) {
            if !applied.undoable {
                self.notes
                    .push("Region growing: this step is too large to be undone.".into());
            }
            let on = |id: &_| self.document.image_of(*id);
            let first = self
                .growing
                .as_ref()
                .and_then(|g| Some(g.seed.as_ref()?.key));
            let here = applied.added.iter().filter(|id| on(id) == first).copied();
            self.editor.select(here.collect::<Vec<_>>());
        }
        self.growing = None;
    }

    /// The images that were looked at, with the values that the user has chosen inside and
    /// outside the region, as derived images. The original ones stay.
    pub fn save_grown(&mut self) -> Result<(), String> {
        let growing = self.growing.as_ref().ok_or("no region growing")?;
        let (Some(found), Some(seed)) = (&growing.found, &growing.seed) else {
            return Err("There is no region yet.".into());
        };
        let fill = growing.fill();
        if fill.inside.is_none() && fill.outside.is_none() {
            return Err("Choose a value for the pixels inside or outside.".into());
        }
        let order = self.order.clone().ok_or("The series is not known yet.")?;
        let series = order
            .series_of(&seed.place)
            .ok_or("The series is not known any more.")?;
        let unit = self.images.facts(seed.key).cloned();
        let unit = unit.as_deref().map_or("", values::unit_of);
        let number = series.places.iter().position(|p| *p == seed.place);
        let mut words = format!(
            "from column {} and row {} of image {} of the series, {}",
            seed.at[0] + 1,
            seed.at[1] + 1,
            number.map_or(0, |n| n + 1),
            found.limits.words(unit)
        );
        if found.phases > 1 {
            words += &format!(", in each of {} phases for itself", found.phases);
        }
        let place = |key: &ImageKey| self.images.place(*key).cloned();
        let places: Option<Vec<Place>> = found.searched.iter().map(place).collect();
        let places = places.ok_or("An image is not in the series any more.")?;
        let region = |(key, roi): (&ImageKey, &Arc<Roi>)| {
            Some((self.images.place(*key)?.source.clone(), Arc::clone(roi)))
        };
        let order = derived::Order {
            study: self.store.study,
            title: series.title.clone(),
            places,
            view: None,
            grown: Some(Grown {
                regions: growing.shown.iter().filter_map(region).collect(),
                inside: fill.inside.map(|v| v as f32),
                outside: fill.outside.map(|v| v as f32),
                words,
            }),
        };
        let library = self.store.library.clone();
        self.saving_series.start(order, library, &self.bus);
        Ok(())
    }

    pub(super) fn growing_window(&mut self, ui: &Ui) {
        if self.growing.is_none() {
            return;
        }
        let series = match self.growing.as_ref().and_then(|g| g.seed.as_ref()) {
            Some(seed) => Some(seed.place.clone()),
            None => self.active_canvas().map(|c| c.place.clone()),
        };
        let series = series.and_then(|place| {
            let series = self.order.as_ref()?.series_of(&place)?;
            Some((series.id, series.places.len()))
        });
        let phases = series.and_then(|s| self.phases(s.0)).and_then(Result::ok);
        let phases = phases.map_or(0, |p| p.count());
        let Some(growing) = &self.growing else {
            return;
        };
        let facts = growing
            .seed
            .as_ref()
            .and_then(|s| self.images.facts(s.key).cloned())
            .or_else(|| self.active_facts());
        let unit = facts
            .as_deref()
            .map_or("", |f: &Facts| values::unit_of(f))
            .to_owned();
        let (mut keep, mut stop, mut save, mut cancel) = (false, false, false, false);
        let mut fill = growing.fill();
        let saving = &self.saving_series;
        let mut limits = growing.limits;
        let editable = self.refusal();
        let side = egui::Align::Max;
        let content = |ui: &mut Ui, fill: &mut Fill| {
            fields(ui, &mut limits, &unit, phases);
            // Also before there is a region, so that nothing moves when it is found.
            ui.separator();
            ui.add_enabled_ui(growing.found.is_some(), |ui| {
                ui.label("Values in a new series");
                value(ui, &mut fill.inside, "Inside", &unit);
                value(ui, &mut fill.outside, "Outside", &unit);
            });
        };
        let foot = |ui: &mut Ui, fill: &mut Fill| {
            ui.separator();
            // Always the same number of lines, so that the window keeps its size.
            let (text, color) = match growing {
                Growing { error: Some(e), .. } => (e.clone(), theme::ERROR),
                Growing {
                    running: Some(p), ..
                } => {
                    let [read, all] = [&p.read, &p.images].map(|v| v.load(Ordering::Relaxed));
                    ui.ctx().request_repaint_after_secs(0.1);
                    let text = match all {
                        0 => "Searching\u{2026}".into(),
                        _ if read < all => format!("Reading image {} of {all}", read + 1),
                        _ => "Searching\u{2026}".into(),
                    };
                    (text, theme::DIM)
                }
                Growing { found: Some(f), .. } => (f.text(&unit), theme::TEXT),
                _ => ("Click where the region is".into(), theme::TEXT),
            };
            told_in(ui, 2, text, color);
            ui.horizontal(|ui| {
                let ready = growing.found.is_some() && editable.is_none();
                let button = egui::Button::new("Make ROIs");
                keep = ui.add_enabled(ready, button).clicked();
                stop = growing.is_running() && ui.button("Stop").clicked();
            });
            if let Some((done, all)) = saving.progress() {
                ui.horizontal(|ui| {
                    ui.label(format!("Saving image {} of {all}", (done + 1).min(all)));
                    cancel = ui.button("Cancel").clicked();
                });
                ui.ctx().request_repaint_after_secs(0.1);
            } else {
                let images = growing.found.as_ref().map(|f| f.searched.len());
                let some = fill.inside.is_some() || fill.outside.is_some();
                let some = some && images.is_some();
                let images = images.map(|n| super::store::count(n, "Image", "Images") + " ");
                let text = format!("Save {}as a New Series", images.unwrap_or_default());
                let button = egui::Button::new(text);
                save = ui
                    .add_enabled(some, button)
                    .on_hover_text("Derived images in this study. The original ones stay.")
                    .clicked();
            }
            if let Some(why) = &editable {
                told(ui, why, theme::WARN);
            }
            match &saving.said {
                Some(Ok(text)) => told(ui, text.as_str(), theme::TEXT),
                Some(Err(text)) => told(ui, text.as_str(), theme::ERROR),
                None => {}
            }
        };
        let titles = ["growing", "Region growing"];
        let open = self.floating_with_foot(ui, side, titles, &mut fill, content, foot);
        if cancel {
            self.saving_series.cancel();
        }
        if keep {
            self.keep_grown();
            return;
        }
        if !open {
            self.growing = None;
            return;
        }
        let Some(growing) = &mut self.growing else {
            return;
        };
        if fill != growing.fill() {
            growing.fill = Some(fill);
        }
        if save && let Err(why) = self.save_grown() {
            self.saving_series.said = Some(Err(why));
        }
        let Some(growing) = &mut self.growing else {
            return;
        };
        if stop {
            growing.forget();
            growing.seed = None;
        } else if limits != growing.limits {
            growing.limits = limits;
            self.search();
        }
    }
}

/// A value that is only set when it is ticked.
fn value(ui: &mut Ui, value: &mut Option<f64>, what: &str, unit: &str) {
    ui.horizontal(|ui| {
        let (mut on, mut number) = (value.is_some(), value.unwrap_or(0.0));
        ui.checkbox(&mut on, what);
        let field = DragValue::new(&mut number).speed(1.0).max_decimals(3);
        ui.add_enabled(on, field);
        ui.label(if on { unit } else { "as they are" });
        *value = on.then_some(number);
    });
}

/// `phases` are those of the series, or 0.
fn fields(ui: &mut Ui, limits: &mut Limits, unit: &str, phases: usize) {
    ui.horizontal(|ui| {
        ui.selectable_value(&mut limits.through_series, false, "This image");
        let text = match phases {
            0 => "Through the series",
            _ => "Through this phase",
        };
        ui.selectable_value(&mut limits.through_series, true, text);
    });
    if phases > 0 {
        ui.checkbox(&mut limits.all_phases, format!("In all {phases} phases"))
            .on_hover_text("From the same pixel in every phase, each for itself");
    }
    ui.add_space(4.0);
    let number = |ui: &mut Ui, value: &mut f64, what: &str| {
        ui.horizontal(|ui| {
            ui.add(DragValue::new(value).speed(1.0).max_decimals(3))
                .on_hover_text(what);
            ui.label(format!("{unit} {what}"));
        });
    };
    ui.radio_value(
        &mut limits.kind,
        Kind::AroundSeed,
        "Around the value clicked",
    );
    if limits.kind == Kind::AroundSeed {
        number(ui, &mut limits.below, "below it");
        number(ui, &mut limits.above, "above it");
        limits.below = limits.below.max(0.0);
        limits.above = limits.above.max(0.0);
    }
    ui.radio_value(&mut limits.kind, Kind::Range, "Between two values");
    if limits.kind == Kind::Range {
        number(ui, &mut limits.low, "at least");
        number(ui, &mut limits.high, "at most");
    }
    ui.radio_value(&mut limits.kind, Kind::Confidence, "Like what is around");
    if limits.kind == Kind::Confidence {
        ui.horizontal(|ui| {
            let field = DragValue::new(&mut limits.factor).range(0.1..=20.0);
            ui.add(field.speed(0.02).max_decimals(2));
            ui.label("standard deviations around the mean");
        });
    }
    ui.checkbox(&mut limits.corners, "Also over corners of pixels");
}

/// Adds what is found in one volume.
fn search_in(
    field: Field<'_>,
    seed: [u32; 3],
    limits: &Limits,
    keys: &[ImageKey],
    state: &Progress,
    found: &mut Found,
) -> Result<(), GrowError> {
    let mut go_on = |_| match state.stop.load(Ordering::Relaxed) {
        true => ControlFlow::Break(()),
        false => ControlFlow::Continue(()),
    };
    let region = grow(field, seed, &limits.options(), &mut go_on)?;
    let masks = keys.iter().zip(0..);
    let masks = masks.filter_map(|(key, z)| Some((*key, region.mask(z)?)));
    found.masks.extend(masks);
    found.images = found.masks.len();
    found.pixels += region.count();
    let [low, high] = region.range();
    found.range = [found.range[0].min(low), found.range[1].max(high)];
    Ok(())
}

impl Found {
    fn new(limits: &Limits, searched: Vec<ImageKey>, phases: usize) -> Self {
        Self {
            limits: *limits,
            masks: Vec::new(),
            images: 0,
            searched,
            pixels: 0,
            range: [f64::INFINITY, f64::NEG_INFINITY],
            phases,
            without: Vec::new(),
        }
    }
}

fn one_image(seed: &Seed, limits: &Limits, state: &Progress) -> Result<Found, String> {
    let field = Field::of_frame(&seed.frame.frame).map_err(|e| e.to_string())?;
    let at = [seed.at[0], seed.at[1], 0];
    let mut found = Found::new(limits, vec![seed.key], 1);
    search_in(field, at, limits, &[seed.key], state, &mut found).map_err(|e| e.to_string())?;
    Ok(found)
}

/// Images that are one volume, by their numbers in the series, and the one with the seed.
type Stack = (Vec<usize>, usize);

fn stacks(
    phases: &time::Known,
    here: usize,
    images: usize,
    limits: &Limits,
) -> Result<Vec<Stack>, String> {
    let known = match phases {
        Ok(phases) => phases.place(here).map(|at| (phases, at)),
        Err(why) if limits.all_phases => return Err(why.clone()),
        Err(_) => None,
    };
    let Some((phases, [phase, slice])) = known else {
        return Ok(vec![((0..images).collect(), here)]);
    };
    if !limits.all_phases {
        return Ok(vec![(phases.images(phase).to_vec(), here)]);
    }
    let one = |phase| {
        let image = phases.image(phase, slice)?;
        let all = match limits.through_series {
            true => phases.images(phase).to_vec(),
            false => vec![image],
        };
        Some((all, image))
    };
    let all: Option<Vec<Stack>> = (0..phases.count()).map(one).collect();
    all.ok_or_else(|| "The phases of the series are not alike.".into())
}

/// Through the series, or in all of its phases.
fn through_series(
    seed: &Seed,
    places: &[(ImageKey, Place)],
    phases: Option<time::Known>,
    limits: &Limits,
    kept: &Mutex<Vec<Volume>>,
    state: &Progress,
) -> Result<Found, String> {
    let phases = phases.unwrap_or_else(|| time::find(places.iter().map(|p| &p.1)));
    let here = places.iter().position(|p| p.0 == seed.key);
    let here = here.ok_or("The image is not in the series any more.")?;
    let stacks = stacks(&phases, here, places.len(), limits)?;
    let mut searched: Vec<usize> = stacks.iter().flat_map(|s| &s.0).copied().collect();
    searched.sort_unstable();
    state.images.store(searched.len() as u64, Ordering::Relaxed);
    let searched = searched.into_iter().map(|i| places[i].0).collect();
    let mut found = Found::new(limits, searched, stacks.len());
    let mut kept = lock(kept);
    // Of another series.
    kept.retain(|v| v.keys.iter().all(|key| places.iter().any(|p| p.0 == *key)));
    for (phase, (images, image)) in stacks.iter().enumerate() {
        let same = |v: &Volume| {
            v.keys.len() == images.len() && images.iter().all(|i| v.keys.contains(&places[*i].0))
        };
        let at = match kept.iter().position(same) {
            Some(at) => {
                let read = images.len() as u64;
                state.read.fetch_add(read, Ordering::Relaxed);
                at
            }
            None => {
                let images: Vec<_> = images.iter().map(|i| (*i, &places[*i])).collect();
                let volume = read(&images, &mut kept, state).map_err(|why| match &phases {
                    Err(reason) if why == SAME_PLACE => format!("{why} {reason}"),
                    _ => why,
                })?;
                kept.push(volume);
                kept.len() - 1
            }
        };
        let volume = &kept[at];
        let z = volume.keys.iter().position(|key| *key == places[*image].0);
        let z = z.ok_or("The image is not in the series any more.")?;
        let field = Field::new(volume.dims, &volume.values).map_err(|e| e.to_string())?;
        let at = [seed.at[0], seed.at[1], z as u32];
        match search_in(field, at, limits, &volume.keys, state, &mut found) {
            Ok(()) => {}
            Err(GrowError::SeedNotIncluded) if stacks.len() > 1 => found.without.push(phase),
            Err(e) => return Err(e.to_string()),
        }
        let pixels = found.masks.iter().map(|m| m.1.data().len() as u64);
        if pixels.sum::<u64>() > MOST_PIXELS {
            return Err(format!(
                "The regions of all phases need more than the {} MB that they may use.",
                MOST_PIXELS >> 20
            ));
        }
    }
    if found.masks.is_empty() {
        return Err(GrowError::SeedNotIncluded.to_string());
    }
    Ok(found)
}

const SAME_PLACE: &str = "Several images of the series are at the same position.";

/// Images in the order of their position. Anything else is no volume, and neighbours in it
/// would mean nothing. With the number of each in the series. Volumes that were kept go when
/// there is no room for both.
fn read(
    places: &[(usize, &(ImageKey, Place))],
    kept: &mut Vec<Volume>,
    state: &Progress,
) -> Result<Volume, String> {
    let source = crate::films::source();
    let mut slices: Vec<(f64, usize)> = Vec::with_capacity(places.len());
    let mut first: Option<(PlaneGeometry, [u32; 2])> = None;
    for (i, (number, (_, place))) in places.iter().enumerate() {
        let header = source.header(&place.source);
        let header = header.map_err(|_| format!("Image {} cannot be read.", number + 1))?;
        if header.color {
            return Err(GrowError::Colour.to_string());
        }
        if header.by_hand {
            return Err(BY_HAND.into());
        }
        let plane = header
            .geometry
            .ok_or("The images have no position, so they are no volume.")?;
        let size = [header.width, header.height];
        let (one, its) = first.get_or_insert((plane, size));
        if *its != size {
            return Err("The images of the series differ in size.".into());
        }
        // The same pixel has to be at the same place of the next slice.
        let turned =
            dot(one.row_dir, plane.row_dir) < 0.9999 || dot(one.col_dir, plane.col_dir) < 0.9999;
        let near = |a: f64, b: f64| (a / b - 1.0).abs() < 1e-3;
        if turned
            || !near(one.col_spacing, plane.col_spacing)
            || !near(one.row_spacing, plane.row_spacing)
        {
            return Err("The images of the series are not parallel and alike.".into());
        }
        slices.push((dot(plane.origin, one.normal()), i));
    }
    let (_, [width, height]) = first.ok_or("The series has no images.")?;
    slices.sort_by(|a, b| a.0.total_cmp(&b.0));
    if slices.windows(2).any(|w| w[1].0 - w[0].0 < 1e-4) {
        return Err(SAME_PLACE.into());
    }
    let count = u64::from(width) * u64::from(height) * slices.len() as u64;
    if count.saturating_mul(4) > LARGEST {
        return Err(format!(
            "The series needs more than the {} GB that region growing may use.",
            LARGEST >> 30
        ));
    }
    if kept.iter().map(Volume::bytes).sum::<u64>() + count * 4 > LARGEST {
        kept.clear();
    }
    let mut values = Vec::new();
    let reserved = values.try_reserve_exact(count as usize);
    reserved.map_err(|_| GrowError::OutOfMemory.to_string())?;
    let mut keys = Vec::with_capacity(slices.len());
    for (_, i) in slices {
        if state.stop.load(Ordering::Relaxed) {
            return Err(GrowError::Cancelled.to_string());
        }
        let (number, (key, place)) = &places[i];
        let frame = source.decode(&place.source, &CancelToken::default());
        let frame = frame.map_err(|_| format!("Image {} cannot be read.", number + 1))?;
        match &frame.frame.pixels {
            Pixels::Gray(p) if p.len() as u64 * places.len() as u64 == count => {
                values.extend_from_slice(p);
            }
            Pixels::Gray(_) => return Err("The images of the series differ in size.".into()),
            Pixels::Rgba8(_) => return Err(GrowError::Colour.to_string()),
        }
        keys.push(*key);
        state.read.fetch_add(1, Ordering::Relaxed);
    }
    Ok(Volume {
        dims: [width, height, keys.len() as u32],
        keys,
        values,
    })
}
