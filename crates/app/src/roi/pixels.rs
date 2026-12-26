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
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Weak};
use viewer_engine::{
    CancelToken, FrameSource, Phases, Region, ValueChange, ValuePlace, Work, with_change,
};
use viewer_library::SeriesId;
use viewer_roi::{Mask, Roi};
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

/// An image whose values are changed, and the one with the ROIs that say where. In a series in
/// time that can be the same slice of another phase.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Target {
    pub image: ImageKey,
    pub rois: ImageKey,
}

impl From<ImageKey> for Target {
    fn from(image: ImageKey) -> Self {
        Self { image, rois: image }
    }
}

/// "Set Pixel Values to...", for these images.
#[derive(Clone, Debug, PartialEq)]
pub struct Order {
    pub images: Vec<Target>,
    pub which: Which,
    pub outside: bool,
    pub work: Work,
}

/// What waits for the description of images.
pub enum Waiting {
    /// ROIs between those with this name.
    Missing(Images, String),
    /// Erase, or restore, what is in the ROIs with this name.
    Content(Images, String, bool),
    Set(Order),
}

/// Those of a series, or of one phase of it.
pub struct Images {
    pub series: SeriesId,
    pub all: Vec<ImageKey>,
    /// Of the phase that is meant, when the series has some.
    pub here: ImageKey,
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
    pub scope: Scope,
    /// In all phases, each one has the ROIs that say where in it. Otherwise those of the phase
    /// on the screen are for all of them.
    pub own_rois: bool,
    /// How many images change, and what that follows from.
    counted: Option<(Counted, usize)>,
    /// As if somebody had pressed the button.
    pub press: bool,
    /// The button was pressed before the phases of the series were known.
    pressed: Option<Pressed>,
    pub said: Option<Result<String, String>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    Image,
    /// In a series in time, the phase on the screen.
    Series,
    AllPhases,
}

/// What an order is made of, with the image on the screen and the name of the ROI.
#[derive(Clone, Debug, PartialEq)]
pub struct Pressed {
    here: Option<ImageKey>,
    name: Option<String>,
    which: Kind,
    outside: bool,
    limits: [Option<f64>; 2],
    restore: bool,
    value: Option<f64>,
    scope: Scope,
    own_rois: bool,
}

/// Revision of the ROIs and of the values, the choices, and the images.
type Counted = (u64, u64, Order, bool);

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
            scope: Scope::Series,
            own_rois: false,
            counted: None,
            press: false,
            pressed: None,
            said: None,
        }
    }
}

/// For all places of changed values together, those of steps that can be undone included.
pub const MOST_BYTES: u64 = 512 << 20;

/// The pixels of a mask, as the engine wants them, and the size of that in bytes.
pub(super) fn region(mask: &Mask, width: u32, height: u32) -> (Region, u64) {
    let mut inside = vec![false; width as usize * height as usize];
    let (left, top, columns, rows) = mask.bounds();
    let (left, top) = (i64::from(left), i64::from(top));
    for y in top.max(0)..(top + i64::from(rows)).min(height.into()) {
        for x in left.max(0)..(left + i64::from(columns)).min(width.into()) {
            inside[y as usize * width as usize + x as usize] = mask.contains(x, y);
        }
    }
    let runs = inside.chunks_exact((width as usize).max(1));
    let runs = runs.map(|row| {
        let begins = row.windows(2).filter(|w| !w[0] && w[1]).count();
        begins + usize::from(row.first() == Some(&true))
    });
    let bytes = runs.sum::<usize>() * size_of::<[u32; 3]>();
    (Region::of(width, &inside), bytes as u64)
}

impl Which {
    fn has(&self, roi: &Roi) -> bool {
        let named = match self {
            Which::Named(which) => roi.name == *which,
            Which::All => true,
            Which::Everything => false,
        };
        named && super::list::has_area(&roi.shape)
    }
}

impl Panel {
    /// For the phases of the series.
    pub fn waits(&self) -> bool {
        self.pressed.is_some()
    }

    fn pressed_with(&self, here: Option<ImageKey>, name: Option<String>) -> Pressed {
        let limit = |i: usize| self.limited[i].then_some(self.limits[i]);
        Pressed {
            here,
            name,
            which: self.which,
            outside: self.outside,
            limits: [limit(0), limit(1)],
            restore: self.restore,
            value: self.value,
            scope: self.scope,
            own_rois: self.own_rois,
        }
    }

    /// What it asks for now. `all` are the images of the series, and `time` its phases with the
    /// place of the image on the screen.
    fn order(
        &self,
        all: &[ImageKey],
        here: Option<ImageKey>,
        time: Option<(&Phases, [usize; 2])>,
        name: Option<String>,
        least: Option<Option<f32>>,
    ) -> Order {
        let one = |phase: usize, rois: usize, phases: &Phases| -> Vec<Target> {
            let both = phases.images(phase).iter().zip(phases.images(rois));
            let target = |(image, rois): (&usize, &usize)| {
                Some(Target {
                    image: *all.get(*image)?,
                    rois: *all.get(*rois)?,
                })
            };
            both.filter_map(target).collect()
        };
        let images = match (self.scope, time) {
            (Scope::Image, _) => here.into_iter().map(Target::from).collect(),
            (_, None) => all.iter().copied().map(Target::from).collect(),
            (Scope::Series, Some((phases, [phase, _]))) => one(phase, phase, phases),
            (Scope::AllPhases, Some((phases, [here, _]))) => (0..phases.count())
                .flat_map(|phase| one(phase, if self.own_rois { phase } else { here }, phases))
                .collect(),
        };
        let usual = least.flatten().unwrap_or(0.0);
        let limit = |i: usize| self.limited[i].then_some(self.limits[i] as f32);
        Order {
            images,
            which: match (self.which, name) {
                (Kind::Named, Some(name)) => Which::Named(name),
                (Kind::Everything, _) => Which::Everything,
                _ => Which::All,
            },
            outside: self.outside,
            work: match self.restore {
                true => Work::Restore,
                false => Work::Set {
                    value: self.value.map_or(usual, |v| v as f32),
                    limits: [limit(0), limit(1)],
                },
            },
        }
    }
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

    /// The series of the active image, for commands that are about one phase.
    fn active_images(&mut self) -> Option<Images> {
        let here = self.active_canvas()?.key;
        let (series, all) = self.active_series()?;
        Some(Images { series, all, here })
    }

    /// The name of the selected ROI, for commands that are for all of that name.
    pub(super) fn selected_name(&self) -> Option<String> {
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
        match (self.active_images(), self.selected_name()) {
            (Some(images), Some(name)) => self.wait_for(Waiting::Missing(images, name)),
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
        match (self.active_images(), self.selected_name()) {
            (Some(images), Some(name)) => {
                self.wait_for(Waiting::Content(images, name, restore));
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
            images: images.into_iter().map(Target::from).collect(),
            which: Which::Named(name),
            outside: false,
            work: Work::Set { value, limits },
        }));
        Ok(())
    }

    /// The panel, for all phases with the ROIs of the one on the screen. For `--flow`.
    pub fn start_pixels_in_time(&mut self, value: f64) {
        self.start_pixels();
        if let Some(panel) = &mut self.set_pixels {
            (panel.value, panel.scope) = (Some(value), Scope::AllPhases);
        }
    }

    /// What the panel said last, `None` while it waits.
    pub fn said_of_pixels(&self) -> Option<Result<String, String>> {
        self.set_pixels.as_ref()?.said.clone()
    }

    /// Does what the panel asks for. For `--flow`.
    pub fn press_set(&mut self) {
        if let Some(panel) = &mut self.set_pixels {
            panel.press = true;
        }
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
            Waiting::Missing(images, _) => (Some(images), None),
            Waiting::Content(images, _, restore) => {
                (Some(images), (!restore).then_some(images.series))
            }
            Waiting::Set(_) => (None, None),
        };
        let images = match (images, waiting) {
            (Some(of), _) => {
                let (series, all, here) = (of.series, of.all.clone(), of.here);
                match self.of_one_phase(series, &all, here) {
                    Some(images) => images,
                    None => return,
                }
            }
            (None, Waiting::Set(order)) => {
                let both = order.images.iter().flat_map(|t| [t.image, t.rois]);
                both.collect()
            }
            (None, _) => return,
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
            Some(Waiting::Missing(_, name)) => {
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
            Some(Waiting::Content(_, name, restore)) => {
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
                    images: images.into_iter().map(Target::from).collect(),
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
        // The same for all phases, by the image with the ROIs and the size.
        let mut regions: HashMap<(ImageKey, [u32; 2]), Arc<Region>> = HashMap::new();
        let mut sizes = Vec::new();
        for Target { image, rois } in &order.images {
            let (Some(facts), Some(place)) = (self.images.facts(*image), self.images.place(*image))
            else {
                continue;
            };
            let Some(key) = by_hand::key(facts, place) else {
                continue;
            };
            let (width, height) = (facts.source.columns, facts.source.rows);
            let region = regions.entry((*rois, [width, height])).or_insert_with(|| {
                let rois = self.document.rois(*rois).map(|r| r.1);
                let rois = rois.filter(|r| order.which.has(r));
                let mask = Mask::union(rois.filter_map(|r| r.mask(width, height)));
                let (region, bytes) = region(&mask, width, height);
                let region = Arc::new(region);
                sizes.push((Arc::downgrade(&region), bytes));
                region
            });
            let place = match (&order.which, order.outside) {
                (Which::Everything, _) => ValuePlace::Everywhere,
                (_, false) if region.is_empty() => continue,
                (_, false) => ValuePlace::Inside(Arc::clone(region)),
                (_, true) if region.is_empty() => ValuePlace::Everywhere,
                (_, true) => ValuePlace::Outside(Arc::clone(region)),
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
        drop(regions);
        self.make_room(sizes)?;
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

    /// The oldest steps cannot be undone any more when there is no room for the new places.
    fn make_room(&mut self, sizes: Vec<(Weak<Region>, u64)>) -> Result<(), String> {
        let sum = |all: &mut Vec<(Weak<Region>, u64)>| {
            all.retain(|r| r.0.strong_count() > 0);
            all.iter().map(|r| r.1).sum::<u64>()
        };
        let mut sizes = sizes;
        let new = sum(&mut sizes);
        let steps = std::mem::take(&mut self.value_steps);
        let mut steps = VecDeque::from(steps);
        let mut room = new + sum(&mut self.regions) <= self.value_bytes;
        while !room && new <= self.value_bytes && steps.pop_front().is_some() {
            room = new + sum(&mut self.regions) <= self.value_bytes;
        }
        self.value_steps = steps.into();
        if !room {
            return Err(format!(
                "Nothing was changed: the places of all changed pixels would need more than the \
                 {} MB that they may use.",
                self.value_bytes >> 20
            ));
        }
        self.regions.extend(sizes);
        Ok(())
    }

    /// How many images an order is about.
    fn count_images(&self, order: &Order) -> usize {
        let restores = order.work == Work::Restore;
        let mut known: HashMap<ImageKey, bool> = HashMap::new();
        let mut is_one = |target: &Target| {
            let facts = self.images.facts(target.image);
            if restores && !facts.is_some_and(|f| f.header.changed) {
                return false;
            }
            order.outside
                || order.which == Which::Everything
                || *known.entry(target.rois).or_insert_with(|| {
                    let mut rois = self.document.rois(target.rois);
                    rois.any(|r| order.which.has(r.1))
                })
        };
        order.images.iter().filter(|t| is_one(t)).count()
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
        self.saving_series.said = None;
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
        let phases = series.as_ref().map(|s| self.phases(s.0));
        // Until it is known, "the series" could be more than one phase.
        let looks = matches!(phases, Some(None));
        let phases = phases.flatten().and_then(Result::ok);
        let here = self.active_canvas().map(|c| c.key);
        let place = series.as_ref().and_then(|s| {
            let image = s.1.iter().position(|key| Some(*key) == here)?;
            phases.as_ref()?.place(image)
        });
        let timed = phases.filter(|_| place.is_some());
        let facts = self.active_facts();
        let unit = facts.as_deref().map_or("", values::unit_of).to_owned();
        let whole = facts.as_ref().is_some_and(|f| f.header.color);
        // Their descriptions say which have been changed.
        let all: Vec<ImageKey> = series.iter().flat_map(|s| s.1.clone()).collect();
        let known = self.know(&all) && !looks;
        if timed.is_none() && !looks && panel.scope == Scope::AllPhases {
            panel.scope = Scope::Series;
        }
        let order = panel.order(&all, here, timed.as_deref().zip(place), name.clone(), least);
        let of = (self.document.revision(), self.book.revision(), order, known);
        if panel.counted.as_ref().is_none_or(|c| c.0 != of) {
            let n = self.count_images(&of.2);
            panel.counted = Some((of, n));
        }
        let count_now = panel.counted.as_ref().map_or(0, |c| c.1);
        let changed = all.iter().filter_map(|k| self.images.facts(*k));
        let changed = changed.filter(|f| f.header.changed).count();
        let refusal = self.refusal();
        let steps = self.value_steps.len();
        let waits = matches!(self.pending, Some(Waiting::Set(_))) || panel.pressed.is_some();
        let saving = &self.saving_series;
        let (mut go, mut undo, mut restore, mut save, mut cancel) =
            (false, false, false, false, false);
        let content = |ui: &mut Ui, panel: &mut Panel| {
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
                if panel.outside && panel.scope != Scope::Image {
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
                ui.selectable_value(&mut panel.scope, Scope::Image, "This image");
                let Some(phases) = &timed else {
                    let text = format!("The series, {}", count(all.len(), "image", "images"));
                    ui.selectable_value(&mut panel.scope, Scope::Series, text);
                    return;
                };
                ui.selectable_value(&mut panel.scope, Scope::Series, "This phase");
                let text = format!("All {} phases", phases.count());
                ui.selectable_value(&mut panel.scope, Scope::AllPhases, text);
            });
            if panel.scope == Scope::AllPhases && panel.which != Kind::Everything {
                ui.horizontal(|ui| {
                    ui.label("ROIs");
                    ui.selectable_value(&mut panel.own_rois, false, "of this phase")
                        .on_hover_text("They say where in every phase");
                    ui.selectable_value(&mut panel.own_rois, true, "of each phase")
                        .on_hover_text("Every image has its own");
                });
            }
        };
        let foot = |ui: &mut Ui, panel: &mut Panel| {
            // One line, whatever becomes known: the buttons below stay where they are.
            let what = if panel.restore { "restored" } else { "changed" };
            match count_now {
                _ if waits || !known => told(ui, "Reading the images\u{2026}", theme::DIM),
                0 => told(ui, format!("No image would be {what}."), theme::TEXT),
                n => {
                    let images = count(n, "image", "images");
                    told(ui, format!("{images} would be {what}."), theme::TEXT);
                }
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
            if let Some(why) = &refusal {
                told(ui, why.as_str(), theme::WARN);
            }
            match &panel.said {
                _ if waits => {}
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
        };
        let titles = ["set-pixels", "Set Pixel Values to\u{2026}"];
        let side = eframe::egui::Align::Min;
        if !self.floating_with_foot(ui, side, titles, &mut panel, content, foot) {
            return;
        }
        if panel.press && !waits && known {
            panel.press = false;
            go = true;
        }
        let now = panel.pressed_with(here, name.clone());
        let order = panel.order(&all, here, timed.as_deref().zip(place), name, least);
        if go && looks {
            // It is not known yet which images that are.
            panel.pressed = Some(now);
            go = false;
        } else if !looks && let Some(pressed) = panel.pressed.take() {
            go = pressed == now;
            if !go {
                let why = "Nothing was changed: another image or something else was chosen \
                           before the images were read.";
                panel.said = Some(Err(why.into()));
            }
        }
        self.set_pixels = Some(panel);
        if go {
            self.wait_for(Waiting::Set(order));
        } else if undo {
            self.undo_values();
        } else if restore {
            self.wait_for(Waiting::Set(Order {
                images: all.into_iter().map(Target::from).collect(),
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
                grown: None,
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
