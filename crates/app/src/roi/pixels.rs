//! "Set Pixel Values to...", "Erase Content" and "Restore Content", and the ROIs between drawn
//! ones that the last two make first.
//!
//! The values are changed in memory only, see [`super::by_hand`], as a list of steps for each
//! image: the ones of the file are always there, and restoring gives exactly them. Every image
//! with changed values says so, and so do its statistics. All parts of the program get the
//! changed values: thick slabs, MPR, 3D, prints, films and reports are made of them, with the
//! same words on them. Windows with a volume that is already in memory keep it as it was when
//! they were opened.

use super::by_hand::{self, Values};
use super::calibrate::Step;
use super::derived::{self, Saving};
use super::floating::told;
use super::images::Place;
use super::store::count;
use super::{Answer, Rois, values};
use crate::films;
use crate::theme;
use crate::viewer;
use eframe::egui::{Button, DragValue, Ui};
use std::sync::Arc;
use viewer_engine::{CancelToken, FrameSource, Region, ValueChange, ValuePlace, Work, with_change};
use viewer_library::SeriesId;
use viewer_roi::Mask;
use viewer_roi_tools::edit::{self, Slice};
use viewer_roi_tools::{ImageKey, Refusal, RoiId};
use viewer_types::dot;

/// Which ROIs say where.
#[derive(Clone, Debug, PartialEq)]
pub enum Which {
    Named(String),
    All,
    /// Every pixel, without ROIs.
    Everything,
}

/// "Set Pixel Values to...", for these images.
#[derive(Clone, Debug, PartialEq)]
pub struct Order {
    pub images: Vec<ImageKey>,
    pub which: Which,
    pub outside: bool,
    pub work: Work,
}

/// What waits for the description of images.
pub enum Waiting {
    /// ROIs between those with this name.
    Missing(Vec<ImageKey>, String),
    /// Erase, or restore, what is in the ROIs with this name.
    Content(Vec<ImageKey>, SeriesId, String, bool),
    Set(Order),
}

/// The smallest value of a series.
pub enum Least {
    Asked,
    Is(f32),
    Unknown,
}

pub struct Panel {
    /// The ROIs with the name of the selected one.
    pub which: Kind,
    pub outside: bool,
    pub limited: [bool; 2],
    pub limits: [f64; 2],
    pub restore: bool,
    /// `None` until somebody types one, and then it is the smallest of the series.
    pub value: Option<f64>,
    pub series: bool,
    pub said: Option<Result<String, String>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Named,
    All,
    Everything,
}

impl Default for Panel {
    fn default() -> Self {
        Self {
            which: Kind::Named,
            outside: false,
            limited: [false; 2],
            limits: [0.0; 2],
            restore: false,
            value: None,
            series: true,
            said: None,
        }
    }
}

/// The pixels of a mask, as the engine wants them.
fn region(mask: &Mask, width: u32, height: u32) -> Region {
    let mut inside = vec![false; width as usize * height as usize];
    let (left, top, columns, rows) = mask.bounds();
    let (left, top) = (i64::from(left), i64::from(top));
    for y in top.max(0)..(top + i64::from(rows)).min(height.into()) {
        for x in left.max(0)..(left + i64::from(columns)).min(width.into()) {
            inside[y as usize * width as usize + x as usize] = mask.contains(x, y);
        }
    }
    Region::of(width, &inside)
}

impl Rois {
    /// The series of the active image, and its images.
    pub(super) fn active_series(&mut self) -> Option<(SeriesId, Vec<ImageKey>)> {
        let place = self.active_canvas()?.place.clone();
        let order = self.order.clone()?;
        let series = order.series_of(&place)?;
        let keys = series.places.iter().map(|p| self.images.key(p));
        Some((series.id, keys.collect()))
    }

    /// The name of the selected ROI, for commands that are for all of that name.
    fn selected_name(&self) -> Option<String> {
        let ids = self.editor.selection().iter();
        let mut rois = ids.filter_map(|id| self.document.get(*id));
        Some(rois.next()?.name.clone())
    }

    fn wait_for(&mut self, waiting: Waiting) {
        self.pending = Some(waiting);
        self.end_waiting();
    }

    /// "Generate Missing ROIs".
    pub fn start_missing(&mut self, ui: &Ui) {
        if let Some(why) = self.refusal() {
            return self.tell(ui, why);
        }
        self.finish_form();
        match (self.active_series(), self.selected_name()) {
            (Some((_, images)), Some(name)) => self.wait_for(Waiting::Missing(images, name)),
            (_, None) => self.tell(ui, "Select one of the ROIs first."),
            (None, _) => self.tell(ui, "The series is not known yet."),
        }
    }

    /// "Erase Content" and "Restore Content".
    pub fn start_content(&mut self, ui: &Ui, restore: bool) {
        if let Some(why) = self.refusal() {
            return self.tell(ui, why);
        }
        self.finish_form();
        match (self.active_series(), self.selected_name()) {
            (Some((series, images)), Some(name)) => {
                self.wait_for(Waiting::Content(images, series, name, restore));
            }
            (_, None) => self.tell(ui, "Select one of the ROIs first."),
            (None, _) => self.tell(ui, "The series is not known yet."),
        }
    }

    /// "Set Pixel Values to..." for all ROIs with the name of the selected one, without the
    /// panel.
    pub fn set_values_inside(&mut self, value: f32) -> Result<(), String> {
        let (_, images) = self.active_series().ok_or("the series is not known")?;
        let name = self.selected_name().ok_or("no ROI is selected")?;
        let limits = [None; 2];
        self.wait_for(Waiting::Set(Order {
            images,
            which: Which::Named(name),
            outside: false,
            work: Work::Set { value, limits },
        }));
        Ok(())
    }

    pub fn generated_rois(&mut self) -> Vec<RoiId> {
        let images = self.active_series().map(|s| s.1).unwrap_or_default();
        let name = self.selected_name();
        edit::generated(&self.document, &images, name.as_deref())
    }

    /// Asks for it. `None` while it is not known.
    fn least(&mut self, series: SeriesId) -> Option<Option<f32>> {
        match self.least.get(&series) {
            Some(Least::Asked) => return None,
            Some(Least::Is(v)) => return Some(Some(*v)),
            Some(Least::Unknown) => return Some(None),
            None => {}
        }
        self.least.insert(series, Least::Asked);
        let order = self.order.clone()?;
        let places = order.series.iter().find(|s| s.id == series)?.places.clone();
        let view = self.view;
        self.on_thread("least-value", move |bus| {
            let answer = Answer::Least(series, smallest(&places));
            let answer = viewer::Answer::Rois(answer);
            bus.send(crate::tasks::Message::View(view, answer));
        });
        None
    }

    pub(super) fn least_found(&mut self, series: SeriesId, value: Option<f32>) {
        let known = value.map_or(Least::Unknown, Least::Is);
        self.least.insert(series, known);
    }

    /// Goes on as soon as all is known that it needs.
    pub(super) fn end_waiting(&mut self) {
        let Some(waiting) = &self.pending else {
            return;
        };
        let (images, least) = match waiting {
            Waiting::Missing(images, _) => (images.clone(), None),
            Waiting::Content(images, series, _, restore) => {
                (images.clone(), (!restore).then_some(*series))
            }
            Waiting::Set(order) => (order.images.clone(), None),
        };
        let known = self.know(&images);
        let least = match least {
            Some(series) => match self.least(series) {
                Some(value) => value,
                None => return,
            },
            None => None,
        };
        if !known || self.editor.is_active() || !self.can_edit() {
            return;
        }
        match self.pending.take() {
            Some(Waiting::Missing(images, name)) => {
                let made = self.make_missing(&images, &name);
                self.notes.push(match made {
                    Ok(n) => format!(
                        "{} between the drawn ones. They are marked, and \u{201c}Delete \
                         Generated ROIs\u{201d} removes them.",
                        count(n, "ROI was made", "ROIs were made")
                    ),
                    Err(why) => format!("No ROIs were made: {why}"),
                });
            }
            Some(Waiting::Content(images, _, name, restore)) => {
                let made = match self.make_missing(&images, &name) {
                    Ok(n) => n,
                    Err(why) if why == Refusal::NothingMissing.to_string() => 0,
                    Err(why) => {
                        self.notes.push(format!("Nothing was changed: {why}"));
                        return;
                    }
                };
                let work = match (restore, least) {
                    (true, _) => Work::Restore,
                    (false, Some(value)) => Work::Set {
                        value,
                        limits: [None; 2],
                    },
                    (false, None) => {
                        let why = "Nothing was erased: the images cannot be read.";
                        self.notes.push(why.into());
                        return;
                    }
                };
                let result = self.set_values(&Order {
                    images,
                    which: Which::Named(name),
                    outside: false,
                    work,
                });
                let mut text = result.unwrap_or_else(|why| why);
                if made > 0 {
                    let made = count(made, "ROI was", "ROIs were");
                    text += &format!(" {made} made between the drawn ones for this.");
                }
                self.notes.push(text);
            }
            Some(Waiting::Set(order)) => {
                let said = self.set_values(&order);
                if let Some(panel) = &mut self.set_pixels {
                    panel.said = Some(said);
                }
            }
            None => {}
        }
    }

    fn make_missing(&mut self, images: &[ImageKey], name: &str) -> Result<usize, String> {
        let facts = |key: &ImageKey| self.images.facts(*key);
        let first = images.iter().find_map(facts);
        let first = first.ok_or("The images cannot be read.")?;
        let size = [first.source.columns, first.source.rows];
        let normal = first.source.geometry.map(|g| g.normal());
        // Along the way through the patient, or by number where that is not known.
        let place = |key: &ImageKey| {
            let plane = facts(key)?.source.geometry?;
            Some((plane.normal(), plane.origin))
        };
        let places: Option<Vec<_>> = images.iter().map(place).collect();
        let positions: Vec<f64> = match (places, normal) {
            (Some(places), Some(normal)) => {
                if places.iter().any(|p| dot(p.0, normal) < 0.9999) {
                    return Err("The images of the series are not parallel.".into());
                }
                places.iter().map(|p| dot(p.1, normal)).collect()
            }
            _ => (0..images.len()).map(|i| i as f64).collect(),
        };
        let same =
            |key: &ImageKey| facts(key).is_none_or(|f| [f.source.columns, f.source.rows] == size);
        if !images.iter().all(same) {
            return Err("The images of the series differ in size.".into());
        }
        let slices = images.iter().zip(positions);
        let slices = slices.map(|(image, position)| Slice {
            image: *image,
            position,
        });
        let mut slices: Vec<Slice> = slices.collect();
        slices.sort_by(|a, b| a.position.total_cmp(&b.position));
        let made = edit::generate_missing(&mut self.document, &slices, name, size);
        made.map(|a| a.added.len()).map_err(|e| e.to_string())
    }

    /// All images have to be described. Gives what has happened, for the user.
    fn set_values(&mut self, order: &Order) -> Result<String, String> {
        let mut new = Vec::new();
        let mut images = Vec::new();
        for image in &order.images {
            let (Some(facts), Some(place)) = (self.images.facts(*image), self.images.place(*image))
            else {
                continue;
            };
            let Some(key) = by_hand::key(facts, place) else {
                continue;
            };
            let (width, height) = (facts.source.columns, facts.source.rows);
            let wanted = |name: &str| match &order.which {
                Which::Named(which) => name == which,
                Which::All => true,
                Which::Everything => false,
            };
            let rois = self.document.rois(*image).map(|r| r.1);
            let rois = rois.filter(|r| wanted(&r.name) && super::list::has_area(&r.shape));
            let mask = Mask::union(rois.filter_map(|r| r.mask(width, height)));
            let region = region(&mask, width, height);
            let place = match (&order.which, order.outside) {
                (Which::Everything, _) => ValuePlace::Everywhere,
                (_, false) if region.is_empty() => continue,
                (_, false) => ValuePlace::Inside(Arc::new(region)),
                (_, true) if region.is_empty() => ValuePlace::Everywhere,
                (_, true) => ValuePlace::Outside(Arc::new(region)),
            };
            let before = self.book.values(&key);
            let work = order.work;
            let after: Values = with_change(&before, ValueChange { place, work }).into();
            if after != before {
                new.push((key, after));
                images.push(*image);
            }
        }
        if new.is_empty() {
            return Err(match (&order.which, order.work) {
                (_, Work::Restore) => "There was nothing to restore.".into(),
                (Which::Everything, _) => "No image could be changed.".into(),
                _ => "Nothing was changed: no such ROI has an area on these images.".into(),
            });
        }
        let changed = new.iter().filter(|n| !n.1.is_empty()).count();
        let before = self.book.set_values(new);
        self.images_have_changed(&images);
        let n = count(images.len(), "image", "images");
        self.value_steps.push(Step { before, images });
        Ok(match order.work {
            Work::Restore if changed == 0 => format!("{n}: the values of the file again."),
            Work::Restore => format!("Values of the file were brought back on {n}."),
            Work::Set { .. } => format!("Pixel values were changed on {n}. The files were not."),
        })
    }

    pub(super) fn undo_values(&mut self) {
        let Some(step) = self.value_steps.pop() else {
            return;
        };
        self.book.set_values(step.before);
        self.images_have_changed(&step.images);
        if let Some(panel) = &mut self.set_pixels {
            panel.said = Some(Ok("As before the last change.".into()));
        }
    }

    pub fn start_pixels(&mut self) {
        self.finish_form();
        let panel = Panel {
            which: match self.editor.selection().is_empty() {
                true => Kind::All,
                false => Kind::Named,
            },
            ..Panel::default()
        };
        self.set_pixels = Some(panel);
    }

    pub(super) fn pixels_window(&mut self, ui: &Ui) {
        self.saving_series.logic();
        let Some(mut panel) = self.set_pixels.take() else {
            return;
        };
        let series = self.active_series();
        let least = series.as_ref().and_then(|s| self.least(s.0));
        let name = self.selected_name();
        let facts = self.active_facts();
        let unit = facts.as_deref().map_or("", values::unit_of).to_owned();
        let whole = facts.as_ref().is_some_and(|f| f.header.color);
        // Their descriptions say which have been changed.
        let all: Vec<ImageKey> = series.iter().flat_map(|s| s.1.clone()).collect();
        let known = self.know(&all);
        let changed = all.iter().filter_map(|k| self.images.facts(*k));
        let changed = changed.filter(|f| f.header.changed).count();
        let refusal = self.refusal();
        let steps = self.value_steps.len();
        let waits = matches!(self.pending, Some(Waiting::Set(_)));
        let saving = &self.saving_series;
        let (mut go, mut undo, mut restore, mut save, mut cancel) =
            (false, false, false, false, false);
        let open = self.floating(ui, "set-pixels", "Set Pixel Values to\u{2026}", |ui| {
            if panel.which == Kind::Named && name.is_none() {
                panel.which = Kind::All;
            }
            let short = |name: &str| match name.char_indices().nth(16) {
                Some((end, _)) => format!("{}\u{2026}", &name[..end]),
                None => name.to_owned(),
            };
            let named = match name.as_deref() {
                None => "Same name".into(),
                Some("") => "Without a name".into(),
                Some(name) => format!("\u{201c}{}\u{201d}", short(name)),
            };
            ui.horizontal(|ui| {
                ui.add_enabled_ui(name.is_some(), |ui| {
                    ui.selectable_value(&mut panel.which, Kind::Named, named)
                        .on_hover_text("ROIs named like the selected one");
                });
                ui.selectable_value(&mut panel.which, Kind::All, "All ROIs");
                ui.selectable_value(&mut panel.which, Kind::Everything, "All pixels")
                    .on_hover_text("Without looking at ROIs");
            });
            if panel.which != Kind::Everything {
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut panel.outside, false, "Inside");
                    ui.selectable_value(&mut panel.outside, true, "Outside");
                });
                if panel.outside && panel.series {
                    told(
                        ui,
                        "Images without such an ROI are changed as a whole.",
                        theme::DIM,
                    );
                }
            }
            ui.horizontal(|ui| {
                ui.selectable_value(&mut panel.restore, false, "New value");
                ui.selectable_value(&mut panel.restore, true, "Values of the file");
            });
            if !panel.restore {
                let usual = least.map(|value| value.map_or(0.0, f64::from));
                let mut value = panel.value.or(usual).unwrap_or(0.0);
                ui.horizontal(|ui| {
                    ui.label("Set to");
                    let known = panel.value.or(usual).is_some();
                    let field = DragValue::new(&mut value).speed(1.0).max_decimals(4);
                    if ui.add_enabled(known, field).changed() {
                        panel.value = Some(value);
                    }
                    ui.label(&unit);
                    if !known {
                        ui.label("Looking for the smallest\u{2026}");
                    }
                });
                ui.horizontal(|ui| {
                    ui.label("Only values");
                    for (i, words) in ["from", "up to"].into_iter().enumerate() {
                        ui.checkbox(&mut panel.limited[i], words);
                        ui.add_enabled_ui(panel.limited[i], |ui| {
                            let field = DragValue::new(&mut panel.limits[i]);
                            ui.add(field.speed(1.0).max_decimals(4));
                        });
                    }
                });
                if whole {
                    told(
                        ui,
                        "Colours: red, green and blue each for itself, from 0 to 255.",
                        theme::DIM,
                    );
                }
            }
            ui.horizontal(|ui| {
                ui.selectable_value(&mut panel.series, false, "This image");
                let text = format!("The series, {}", count(all.len(), "image", "images"));
                ui.selectable_value(&mut panel.series, true, text);
            });
            if let Some(why) = &refusal {
                told(ui, why.as_str(), theme::WARN);
            }
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let can = refusal.is_none() && !waits;
                let ready = panel.restore || panel.value.is_some() || least.is_some();
                let button = Button::new(if panel.restore { "Restore" } else { "Set" });
                go = ui.add_enabled(can && ready, button).clicked();
                undo = ui
                    .add_enabled(can && steps > 0, Button::new("Undo"))
                    .clicked();
                restore = ui
                    .add_enabled(can && changed > 0, Button::new("Restore All"))
                    .on_hover_text("The values of the file, on the whole series")
                    .clicked();
            });
            match &panel.said {
                _ if waits || !known => told(ui, "Reading the images\u{2026}", theme::DIM),
                Some(Ok(text)) => told(ui, text.as_str(), theme::TEXT),
                Some(Err(text)) => told(ui, text.as_str(), theme::ERROR),
                None => {}
            }
            let state = match changed {
                0 => "The files are not changed.".to_owned(),
                n => format!(
                    "{} changed until the program ends. The files are not.",
                    count(n, "image is", "images are")
                ),
            };
            told(ui, state, theme::DIM);
            if let Some((done, all)) = saving.progress() {
                ui.horizontal(|ui| {
                    ui.label(format!("Saving image {} of {all}", (done + 1).min(all)));
                    cancel = ui.button("Cancel").clicked();
                });
                ui.ctx().request_repaint_after_secs(0.1);
            } else if changed > 0 {
                save = ui
                    .add(Button::new("Save as a New Series"))
                    .on_hover_text("Derived images in this study, with the changed values")
                    .clicked();
            }
            match &saving.said {
                Some(Ok(text)) => told(ui, text.as_str(), theme::TEXT),
                Some(Err(text)) => told(ui, text.as_str(), theme::ERROR),
                None => {}
            }
        });
        if !open {
            return;
        }
        let here = self.active_canvas().map(|c| c.key);
        let images = match panel.series {
            true => all.clone(),
            false => here.into_iter().collect(),
        };
        let usual = least.flatten().unwrap_or(0.0);
        let limit = |i: usize| panel.limited[i].then_some(panel.limits[i] as f32);
        let order = Order {
            images,
            which: match (panel.which, name) {
                (Kind::Named, Some(name)) => Which::Named(name),
                (Kind::Everything, _) => Which::Everything,
                _ => Which::All,
            },
            outside: panel.outside,
            work: match panel.restore {
                true => Work::Restore,
                false => Work::Set {
                    value: panel.value.map_or(usual, |v| v as f32),
                    limits: [limit(0), limit(1)],
                },
            },
        };
        self.set_pixels = Some(panel);
        if go {
            self.wait_for(Waiting::Set(order));
        } else if undo {
            self.undo_values();
        } else if restore {
            self.wait_for(Waiting::Set(Order {
                images: all,
                which: Which::Everything,
                outside: false,
                work: Work::Restore,
            }));
        }
        if cancel {
            self.saving_series.cancel();
        }
        if save {
            self.save_series();
        }
    }

    /// The active series with its changed values, as a new one.
    pub fn save_series(&mut self) {
        let Some((id, _)) = self.active_series() else {
            return;
        };
        let order = self.order.clone();
        let series = order.and_then(|o| o.series.iter().find(|s| s.id == id).cloned());
        if let Some(series) = series {
            let order = derived::Order {
                study: self.store.study,
                title: series.title,
                places: series.places,
                view: None,
            };
            let library = self.store.library.clone();
            self.saving_series.start(order, library, &self.bus);
        }
    }

    pub fn saving_series(&self) -> &Saving {
        &self.saving_series
    }
}

/// Of all pixels. `None` when an image cannot be read.
fn smallest(places: &[Place]) -> Option<f32> {
    let source = films::source();
    let mut least = f32::INFINITY;
    for place in places {
        let loaded = source.decode(&place.source, &CancelToken::default());
        // Colours begin with 0.
        least = least.min(loaded.ok()?.range.map_or(0.0, |r| r[0]));
    }
    least.is_finite().then_some(least)
}
