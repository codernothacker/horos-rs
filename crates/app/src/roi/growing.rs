//! Region growing on one image or through a series: a window with the limits, a preview on the
//! images, and brushes when the user agrees. The search runs on its own thread.

use super::images::{Facts, Place};
use super::{Answer, Canvas, Rois, values};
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

/// Their places in the patient contradict a size by hand.
const BY_HAND: &str = "The size of the pixels of this series is calibrated by hand, so its images \
                       are no volume. Regions can be found in single images.";

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Limits {
    pub through_series: bool,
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

/// What was found, by image.
pub struct Found {
    masks: Vec<(ImageKey, Mask)>,
    pixels: u64,
    range: [f64; 2],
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
    volume: Arc<Mutex<Option<Volume>>>,
    /// The preview, and the ROIs that draw it.
    found: Option<Found>,
    shown: HashMap<ImageKey, Arc<Roi>>,
    error: Option<String>,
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
    fn search(&mut self) {
        let Some(growing) = &mut self.growing else {
            return;
        };
        growing.forget();
        let Some(seed) = growing.seed.clone() else {
            return;
        };
        let limits = growing.limits;
        let mut places = Vec::new();
        if limits.through_series {
            let order = self.order.as_ref();
            let Some(series) = order.and_then(|o| o.series_of(&seed.place)) else {
                growing.error = Some("The series is not known yet. Try again.".into());
                return;
            };
            let place = |p: &Place| (self.images.key(p), p.clone());
            places = series.places.iter().map(place).collect();
        }
        let progress = Arc::new(Progress::default());
        let (number, volume) = (growing.number, Arc::clone(&growing.volume));
        let (view, bus, state) = (self.view, self.bus.clone(), Arc::clone(&progress));
        let work = move || {
            let result = if places.is_empty() {
                one_image(&seed, &limits, &state)
            } else {
                through_series(&seed, &places, &limits, &volume, &state)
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
            Ok(found) => {
                let roi = |(key, mask): &(ImageKey, Mask)| {
                    (*key, Arc::new(style.roi(Shape::Brush(mask.clone()))))
                };
                growing.shown = found.masks.iter().map(roi).collect();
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
        let Some(found) = self.growing.as_mut().and_then(|g| g.found.take()) else {
            return;
        };
        let style = &self.editor.settings.style;
        let changes = found.masks.into_iter().map(|(image, mask)| Change::Add {
            image,
            roi: style.roi(Shape::Brush(mask)),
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

    pub(super) fn growing_window(&mut self, ui: &Ui) {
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
        let mut open = true;
        let (mut keep, mut stop) = (false, false);
        let mut limits = growing.limits;
        let editable = self.refusal();
        let window = egui::Window::new("Region growing")
            .id(ui.scope_id().with("region-growing"))
            .collapsible(false)
            .resizable(false)
            .open(&mut open)
            .default_pos(ui.max_rect().right_top() + egui::vec2(-330.0 - super::LIST_WIDTH, 130.0));
        window.show(ui.ctx(), |ui| {
            ui.set_width(300.0);
            fields(ui, &mut limits, &unit);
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
                Growing { found: Some(f), .. } => {
                    let [low, high] = f.range.map(|v| format!("{v:.1}"));
                    let images = super::store::count(f.masks.len(), "image", "images");
                    let text = format!(
                        "{} pixels on {images}\nvalues from {low} to {high} {unit}",
                        f.pixels
                    );
                    (text, theme::TEXT)
                }
                _ => ("Click where the region is".into(), theme::TEXT),
            };
            ui.colored_label(color, text);
            if let Some(why) = &editable {
                ui.colored_label(theme::WARN, why);
            }
            ui.horizontal(|ui| {
                let ready = growing.found.is_some() && editable.is_none();
                let button = egui::Button::new("Make ROIs");
                keep = ui.add_enabled(ready, button).clicked();
                stop = growing.is_running() && ui.button("Stop").clicked();
            });
        });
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
        if stop {
            growing.forget();
            growing.seed = None;
        } else if limits != growing.limits {
            growing.limits = limits;
            self.search();
        }
    }
}

fn fields(ui: &mut Ui, limits: &mut Limits, unit: &str) {
    ui.horizontal(|ui| {
        ui.selectable_value(&mut limits.through_series, false, "This image");
        ui.selectable_value(&mut limits.through_series, true, "Through the series");
    });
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

fn search_in(
    field: Field<'_>,
    seed: [u32; 3],
    limits: &Limits,
    keys: &[ImageKey],
    state: &Progress,
) -> Result<Found, String> {
    let mut go_on = |_| match state.stop.load(Ordering::Relaxed) {
        true => ControlFlow::Break(()),
        false => ControlFlow::Continue(()),
    };
    let region = grow(field, seed, &limits.options(), &mut go_on);
    let region = region.map_err(|e: GrowError| e.to_string())?;
    let masks = keys.iter().zip(0..);
    let masks = masks.filter_map(|(key, z)| Some((*key, region.mask(z)?)));
    Ok(Found {
        masks: masks.collect(),
        pixels: region.count(),
        range: region.range(),
    })
}

fn one_image(seed: &Seed, limits: &Limits, state: &Progress) -> Result<Found, String> {
    let field = Field::of_frame(&seed.frame.frame).map_err(|e| e.to_string())?;
    let at = [seed.at[0], seed.at[1], 0];
    search_in(field, at, limits, &[seed.key], state)
}

fn through_series(
    seed: &Seed,
    places: &[(ImageKey, Place)],
    limits: &Limits,
    kept: &Mutex<Option<Volume>>,
    state: &Progress,
) -> Result<Found, String> {
    let mut kept = lock(kept);
    let same = |v: &Volume| {
        v.keys.len() == places.len() && places.iter().all(|(key, _)| v.keys.contains(key))
    };
    if !kept.as_ref().is_some_and(same) {
        *kept = None;
        *kept = Some(read(places, state)?);
    }
    let Some(volume) = kept.as_ref() else {
        return Err("The series could not be read.".into());
    };
    let z = volume.keys.iter().position(|key| *key == seed.key);
    let z = z.ok_or("The image is not in the series any more.")?;
    let field = Field::new(volume.dims, &volume.values).map_err(|e| e.to_string())?;
    let at = [seed.at[0], seed.at[1], z as u32];
    search_in(field, at, limits, &volume.keys, state)
}

/// Images in the order of their position. Anything else is no volume, and neighbours in it
/// would mean nothing.
fn read(places: &[(ImageKey, Place)], state: &Progress) -> Result<Volume, String> {
    let source = crate::films::source();
    state.images.store(places.len() as u64, Ordering::Relaxed);
    let mut slices: Vec<(f64, usize)> = Vec::with_capacity(places.len());
    let mut first: Option<(PlaneGeometry, [u32; 2])> = None;
    for (i, (_, place)) in places.iter().enumerate() {
        let header = source.header(&place.source);
        let header = header.map_err(|_| format!("Image {} cannot be read.", i + 1))?;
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
        return Err("Several images of the series are at the same position.".into());
    }
    let count = u64::from(width) * u64::from(height) * slices.len() as u64;
    if count.saturating_mul(4) > LARGEST {
        return Err(format!(
            "The series needs more than the {} GB that region growing may use.",
            LARGEST >> 30
        ));
    }
    let mut values = Vec::new();
    let reserved = values.try_reserve_exact(count as usize);
    reserved.map_err(|_| GrowError::OutOfMemory.to_string())?;
    let mut keys = Vec::with_capacity(slices.len());
    for (_, i) in slices {
        if state.stop.load(Ordering::Relaxed) {
            return Err(GrowError::Cancelled.to_string());
        }
        let (key, place) = &places[i];
        let frame = source.decode(&place.source, &CancelToken::default());
        let frame = frame.map_err(|_| format!("Image {} cannot be read.", i + 1))?;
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
