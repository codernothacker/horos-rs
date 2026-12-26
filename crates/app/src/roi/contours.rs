//! Contours of RT Structure Sets over the images they belong to. They are only shown: nothing
//! here is one of the ROIs of the study until the user makes a copy, and the file is never
//! written.

use super::images::Place;
use super::order::Order;
use super::paint::Pen;
use super::worker::Answer;
use super::{Canvas, Rois, Settings, store, values};
use crate::tasks::Message;
use crate::theme;
use crate::viewer::{self, image_text};
use eframe::egui::{self, Align, Align2, Color32, Label, Layout, Rect, RichText, Ui, vec2};
use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use viewer_dicom_core::DicomFile;
use viewer_library::ImageId;
use viewer_roi::{Point, Shape};
use viewer_roi_store::SourceImage;
use viewer_roi_store::rtstruct::{
    self, Contours, LeftOut, MAX_BYTES, Patient, STRUCTURE_SET, Slice, StructureSet,
};
use viewer_roi_tools::{Change, RoiId, Tool};

/// A frame, as [`super::images::Images`] knows it.
type At = (ImageId, u32);

/// On an image with more structures their names stand only in the panel.
const NAMES: usize = 12;

/// What the contours depend on. While it is the same, nothing is read again.
#[derive(Clone, Default, PartialEq)]
pub struct Files {
    sets: Vec<PathBuf>,
    images: Vec<(PathBuf, u32)>,
}

/// All structure sets of the study.
#[derive(Default)]
pub struct Found {
    files: Files,
    sets: Vec<Set>,
    /// What has to be said about them.
    notes: Vec<String>,
}

struct Set {
    uid: String,
    label: String,
    structures: Vec<One>,
    on: HashMap<At, Vec<Here>>,
    /// Contours on images, and without one.
    placed: usize,
    left_out: usize,
}

struct One {
    name: String,
    color: Color32,
    contours: usize,
    /// In the order of the series.
    images: Vec<Place>,
}

/// One structure on one image.
struct Here {
    structure: usize,
    contours: Contours,
    /// `None` when its contours cross each other, or none is closed.
    area: Option<String>,
    /// Of the image.
    size: [u32; 2],
}

/// The outlines of an image with only the points that can be seen at this scale.
struct Seen {
    scale: [f64; 2],
    paths: Vec<(bool, Vec<Point>)>,
}

/// By image, structure set and place in it.
type Outlines = HashMap<(At, usize, usize), Arc<Seen>>;

#[derive(Default)]
pub struct State {
    found: Arc<Found>,
    /// The number of the search that runs.
    runs: Option<u64>,
    searches: u64,
    /// Ends the search with the study.
    stop: Arc<AtomicBool>,
    /// Those that the user does not want to see, by set and number.
    hidden: HashSet<(String, usize)>,
    /// Those that lie below copies of them, with the copies. They are hidden for as long as
    /// one of these is there.
    copied: HashMap<(At, String, usize), Vec<RoiId>>,
    /// Those of the last frame and of this one.
    seen: Outlines,
    seen_now: Outlines,
    pub panel: bool,
    /// Copies are made on all images and not only on the one on the screen.
    everywhere: bool,
    pub notes: Vec<String>,
}

impl Drop for State {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl State {
    pub fn runs(&self) -> bool {
        self.runs.is_some()
    }

    fn is_shown(&self, set: &Set, structure: usize) -> bool {
        self.hidden.is_empty() || !self.hidden.contains(&(set.uid.clone(), structure))
    }

    pub fn end_frame(&mut self) {
        self.seen = std::mem::take(&mut self.seen_now);
    }
}

impl Rois {
    /// After the images of the study are known, or others than before.
    pub(super) fn find_contours(&mut self) {
        let Some(order) = self.order.clone() else {
            return;
        };
        self.contours.searches += 1;
        let number = self.contours.searches;
        self.contours.runs = Some(number);
        let (store, view) = (self.store.clone(), self.view);
        let before = Arc::clone(&self.contours.found);
        let stop = Arc::clone(&self.contours.stop);
        self.on_thread("contours", move |bus| {
            let work = std::panic::AssertUnwindSafe(|| find(&store, &order, &before.files, &stop));
            let found = std::panic::catch_unwind(work).unwrap_or_else(|_| {
                Some(Found {
                    notes: vec!["The structure sets of this study could not be read.".into()],
                    ..Found::default()
                })
            });
            let answer = Answer::Contours(number, found.map(Arc::new));
            bus.send(Message::View(view, viewer::Answer::Rois(answer)));
        });
    }

    /// `None`: they are the same as before.
    pub(super) fn contours_found(&mut self, number: u64, found: Option<Arc<Found>>) {
        if self.contours.runs != Some(number) {
            return;
        }
        self.contours.runs = None;
        if let Some(found) = found {
            self.contours.notes.clone_from(&found.notes);
            self.contours.found = found;
            self.contours.seen.clear();
        }
    }

    /// Names and areas of the structures on the first image of a tile, for tests and `--flow`.
    pub fn structures_on(&self, tile: usize) -> Vec<(String, Option<String>)> {
        let on = self.on_screen.iter().find(|c| c.0 == tile);
        let Some(at) = on.map(|c| at(&c.1.place)) else {
            return Vec::new();
        };
        let sets = self.contours.found.sets.iter();
        let here = sets.flat_map(|set| Some((set, set.on.get(&at)?)));
        let here = here.flat_map(|(set, here)| here.iter().map(move |h| (set, h)));
        let one =
            |(set, h): (&Set, &Here)| (set.structures[h.structure].name.clone(), h.area.clone());
        here.map(one).collect()
    }

    /// Whether copies lie where this structure is on an image.
    fn is_below_copies(&self, at: At, set: &Set, structure: usize) -> bool {
        let copied = &self.contours.copied;
        !copied.is_empty()
            && copied
                .get(&(at, set.uid.clone(), structure))
                .is_some_and(|ids| ids.iter().any(|id| self.document.image_of(*id).is_some()))
    }

    /// How many structures of the active image are hidden as copies of them were made.
    pub fn below_copies(&self) -> usize {
        let Some(at) = self.active_canvas().map(|c| at(&c.place)) else {
            return 0;
        };
        let sets = self.contours.found.sets.iter();
        let here = sets.flat_map(|set| (0..set.structures.len()).map(move |i| (set, i)));
        here.filter(|(set, i)| self.is_below_copies(at, set, *i))
            .count()
    }

    /// Opens or closes the panel, and says where copies are made, for tests and `--flow`.
    pub fn show_structures(&mut self, panel: bool, everywhere: bool) {
        self.contours.panel = panel;
        self.contours.everywhere = everywhere;
    }

    /// How many outlines there are on an image, for its [`Pen`].
    pub(super) fn contours_on(&self, canvas: &Canvas) -> usize {
        let at = at(&canvas.place);
        let sets = self.contours.found.sets.iter();
        let here = sets.filter_map(|set| set.on.get(&at)).flatten();
        here.map(|h| h.contours.closed.len() + h.contours.open.len() + h.contours.points.len())
            .sum()
    }

    /// Below the ROIs. The places of the names are kept free by the values of ROIs.
    pub(super) fn paint_contours(
        &mut self,
        pen: &mut Pen,
        canvas: &mut Canvas,
        settings: &Settings,
        names: bool,
    ) {
        let found = Arc::clone(&self.contours.found);
        let at = at(&canvas.place);
        let mut labels = Vec::new();
        for (s, set) in found.sets.iter().enumerate() {
            for (i, here) in set.on.get(&at).into_iter().flatten().enumerate() {
                if !self.contours.is_shown(set, here.structure)
                    || self.is_below_copies(at, set, here.structure)
                {
                    continue;
                }
                let one = &set.structures[here.structure];
                let seen = self.outlines_of((at, s, i), &here.contours, canvas.scale());
                let mut top = Rect::NOTHING;
                for (closed, path) in &seen.paths {
                    let points: Vec<_> = path.iter().map(|p| canvas.to_screen(*p)).collect();
                    let of = Rect::from_points(&points);
                    if of.top() < top.top() {
                        top = of;
                    }
                    pen.stroke(points, *closed, 1.5, one.color);
                }
                for p in &here.contours.points {
                    let p = canvas.to_screen(*p);
                    top = if top.is_finite() {
                        top
                    } else {
                        Rect::from_min_max(p, p)
                    };
                    pen.point(p, 4.0, 1.5, one.color);
                }
                labels.push((top, one));
            }
        }
        if !names || settings.only_selected || labels.len() > NAMES {
            return;
        }
        let room = canvas.room.intersect(canvas.rect).shrink(4.0);
        let size = theme::SMALL * settings.letters() / super::settings::LETTERS;
        for (of, one) in labels.into_iter().filter(|(of, _)| of.is_finite()) {
            let words = short(&one.name, 24);
            let galley = pen
                .painter
                .layout_no_wrap(words.clone(), theme::font(size), one.color);
            let half = vec2(galley.size().x / 2.0, 0.0);
            // Above it, else below, never over other words.
            let above =
                Align2::CENTER_BOTTOM.anchor_size(of.center_top() - vec2(0.0, 3.0), galley.size());
            let below =
                Align2::CENTER_TOP.anchor_size(of.center_bottom() + vec2(0.0, 3.0), galley.size());
            let is_free =
                |r: &Rect| room.contains_rect(*r) && !canvas.texts.iter().any(|t| t.intersects(*r));
            if let Some(place) = [above, below].into_iter().find(is_free) {
                let at = place.left_top() + half;
                image_text(pen.painter, at, Align2::CENTER_TOP, words, size, one.color);
                canvas.texts.push(place);
            }
        }
    }

    fn outlines_of(
        &mut self,
        key: (At, usize, usize),
        of: &Contours,
        scale: [f64; 2],
    ) -> Arc<Seen> {
        let kept = self
            .contours
            .seen_now
            .get(&key)
            .or(self.contours.seen.get(&key));
        let kept = kept.filter(|seen| seen.scale == scale).cloned();
        let seen = kept.unwrap_or_else(|| {
            let closed = of.closed.iter().map(|p| (true, p));
            let open = of.open.iter().map(|p| (false, p));
            let paths = closed.chain(open);
            Arc::new(Seen {
                scale,
                paths: paths
                    .map(|(closed, p)| (closed, super::paint::as_seen(p, scale.map(|s| s * FINE))))
                    .collect(),
            })
        });
        self.contours.seen_now.insert(key, Arc::clone(&seen));
        seen
    }

    pub(super) fn contours_window(&mut self, ui: &Ui, settings: &mut Settings) {
        if !self.contours.panel {
            return;
        }
        let found = Arc::clone(&self.contours.found);
        let here = self.active_canvas().map(|c| at(&c.place));
        let mut hidden = std::mem::take(&mut self.contours.hidden);
        let mut everywhere = self.contours.everywhere;
        let edits = self.can_edit();
        let (mut copy, mut jump) = (None, None);
        let (below, mut again) = (self.below_copies(), false);
        let runs = self.contours.runs();
        let content = |ui: &mut Ui, _: &mut bool| {
            if found.sets.is_empty() {
                let text = match runs {
                    true => "The structure sets are being read.",
                    false => "This study has no RT Structure Set.",
                };
                super::floating::told(ui, text, theme::DIM);
                return;
            }
            ui.checkbox(&mut settings.contours, "Show them on the images");
            if below > 0 {
                ui.add_space(4.0);
                let text = match below {
                    1 => "1 structure is hidden on this image, as its copy lies there.".into(),
                    n => format!("{n} structures are hidden on this image, as copies lie there."),
                };
                super::floating::told(ui, text, theme::WARN);
                let hint = "On all images, below the copies";
                again = ui
                    .link("Show the originals again")
                    .on_hover_text(hint)
                    .clicked();
            }
            for set in &found.sets {
                ui.add_space(4.0);
                let label = match set.label.as_str() {
                    "" => "Structure set",
                    label => label,
                };
                ui.add(Label::new(RichText::new(label).strong()).truncate());
                let of = match set.left_out {
                    0 => store::count(set.placed, "contour", "contours"),
                    n => format!("{} of {} contours", set.placed, set.placed + n),
                };
                let text = format!("{of} on the images. Read only; copies can be changed.");
                super::floating::told(ui, text, theme::DIM);
                let on = here.and_then(|at| set.on.get(&at));
                for (i, one) in set.structures.iter().enumerate() {
                    let now = on.into_iter().flatten().find(|h| h.structure == i);
                    let key = (set.uid.clone(), i);
                    let mut shown = !hidden.contains(&key);
                    if row(ui, one, now, &mut shown) {
                        jump = one.images.get(one.images.len() / 2).cloned();
                    }
                    if shown {
                        hidden.remove(&key);
                    } else {
                        hidden.insert(key);
                    }
                }
            }
            ui.horizontal(|ui| {
                if ui.link("Show all").clicked() {
                    hidden.clear();
                }
                if ui.link("Hide all").clicked() {
                    for set in &found.sets {
                        hidden.extend((0..set.structures.len()).map(|i| (set.uid.clone(), i)));
                    }
                }
            });
        };
        let foot = |ui: &mut Ui, everywhere: &mut bool| {
            if found.sets.is_empty() {
                return;
            }
            ui.add_space(6.0);
            ui.label("Copy those that are ticked as ROIs");
            ui.horizontal(|ui| {
                ui.selectable_value(everywhere, false, "This image");
                ui.selectable_value(everywhere, true, "All images");
            });
            ui.add_enabled_ui(edits, |ui| {
                ui.horizontal(|ui| {
                    if ui
                        .button("As Polygons")
                        .on_hover_text("With all points. A line goes in and out of each hole.")
                        .clicked()
                    {
                        copy = Some(false);
                    }
                    if ui
                        .button("As Brushes")
                        .on_hover_text("The pixels inside, without the holes")
                        .clicked()
                    {
                        copy = Some(true);
                    }
                });
            });
        };
        let titles = ["structures", "Contours of Structure Sets"];
        let side = eframe::egui::Align::Min;
        let open = self.floating_with_foot(ui, side, titles, &mut everywhere, content, foot);
        self.contours.hidden = hidden;
        if again {
            self.contours.copied.clear();
        }
        self.contours.everywhere = everywhere;
        self.contours.panel = open;
        if let Some(place) = jump
            && here != Some(at(&place))
            && let Some(series) = self
                .order
                .as_ref()
                .and_then(|o| Some(o.series_of(&place)?.id))
        {
            self.jump = Some((series, place));
        }
        if let Some(brushes) = copy {
            self.copy_contours(ui, settings, brushes);
        }
    }

    /// Makes ROIs of the contours that are shown. One undo step.
    pub fn copy_contours(&mut self, ui: &Ui, settings: &Settings, brushes: bool) {
        if let Some(why) = self.refusal() {
            self.tell(ui, why);
            return;
        }
        self.finish_form();
        let Some(canvas) = self.active_canvas() else {
            return;
        };
        let (key, here) = (canvas.key, at(&canvas.place));
        let found = Arc::clone(&self.contours.found);
        let style = settings.style();
        let (mut changes, mut of) = (Vec::new(), Vec::new());
        let mut has_copy = false;
        for set in &found.sets {
            for (i, one) in set.structures.iter().enumerate() {
                if !self.contours.is_shown(set, i) {
                    continue;
                }
                let images = one.images.iter();
                let images = images.filter(|p| self.contours.everywhere || at(p) == here);
                for place in images {
                    if self.is_below_copies(at(place), set, i) {
                        has_copy = true;
                        continue;
                    }
                    let on = set.on.get(&at(place)).into_iter().flatten();
                    let image = self.images.key(place);
                    for on in on.filter(|h| h.structure == i) {
                        let shapes = shapes(&on.contours, on.size, brushes);
                        changes.extend(shapes.into_iter().map(|shape| {
                            let mut roi = style.roi(shape);
                            roi.name.clone_from(&one.name);
                            roi.color = one.color.to_array().map(|c| f32::from(c) / 255.0)[..3]
                                .try_into()
                                .unwrap_or(style.color);
                            roi.smooth = Some(false);
                            roi.comments = COPIED.into();
                            of.push((at(place), set.uid.clone(), i));
                            Change::Add { image, roi }
                        }));
                    }
                }
            }
        }
        if changes.is_empty() {
            let text = match self.contours.everywhere {
                _ if has_copy => "Nothing to copy: copies of the contours are there.",
                true => "Nothing to copy: no structure is ticked.",
                false => "Nothing to copy: this image has no contour that is ticked.",
            };
            self.tell(ui, text);
            return;
        }
        let n = changes.len();
        match self.document.apply(changes) {
            Ok(applied) => {
                if self.tool.is_none() {
                    self.set_tool(Some(Tool::Select));
                }
                let on = |id: &viewer_roi_tools::RoiId| self.document.image_of(*id) == Some(key);
                self.contours.copied.retain(|_, ids| {
                    ids.retain(|id| self.document.image_of(*id).is_some());
                    !ids.is_empty()
                });
                for (of, id) in of.into_iter().zip(&applied.added) {
                    self.contours.copied.entry(of).or_default().push(*id);
                }
                let here: Vec<_> = applied.added.into_iter().filter(on).collect();
                self.editor.select(here);
                // It would lie on the copies and their values.
                self.contours.panel = false;
                let copies = store::count(n, "ROI", "ROIs");
                let undo = if applied.undoable {
                    ""
                } else {
                    " This step is too large to be undone."
                };
                self.tell(
                    ui,
                    format!("{copies} copied. The originals are hidden there.{undo}"),
                );
            }
            Err(why) => self.tell(ui, why.to_string()),
        }
    }
}

/// How much closer they are drawn than ROIs: within 0.1 points of the screen.
const FINE: f64 = 4.0;

/// The comment of a copy.
const COPIED: &str = "Copied from an RT Structure Set";

fn shapes(contours: &Contours, [width, height]: [u32; 2], brushes: bool) -> Vec<Shape> {
    let open = contours.open.iter().cloned().map(Shape::OpenPolygon);
    let points = contours.points.iter().copied().map(Shape::Point);
    let closed: Vec<Shape> = if brushes {
        let mask = contours.mask(width, height);
        mask.into_iter().map(Shape::Brush).collect()
    } else {
        let rings = contours.outlines().into_iter();
        rings.map(Shape::ClosedPolygon).collect()
    };
    closed.into_iter().chain(open).chain(points).collect()
}

fn at(place: &Place) -> At {
    (place.image, place.source.frame)
}

/// The first line of a name, and not all of a long one.
fn short(name: &str, most: usize) -> String {
    let name = name.lines().next().unwrap_or_default();
    match name.char_indices().nth(most) {
        Some((i, _)) => format!("{}\u{2026}", &name[..i]),
        None => name.to_owned(),
    }
}

/// Colour, name, and the area on the image on the screen. True when the user wants to see it.
fn row(ui: &mut Ui, one: &One, now: Option<&Here>, shown: &mut bool) -> bool {
    let mut go = false;
    ui.horizontal(|ui| {
        let (dot, _) = ui.allocate_exact_size(vec2(12.0, 12.0), egui::Sense::hover());
        ui.painter().circle_filled(dot.center(), 5.0, one.color);
        let name = match short(&one.name, 60) {
            name if name.trim().is_empty() => "No name".into(),
            name => name,
        };
        let tick = ui.checkbox(shown, "").on_hover_text(format!("Show {name}"));
        let (on, enabled) = (*shown, ui.is_enabled());
        tick.widget_info(|| {
            let what = egui::Role::CheckBox;
            egui::WidgetInfo::selected(what, enabled, on, format!("Show {name}"))
        });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let text = match now {
                Some(here) => here.area.clone().unwrap_or_else(|| "on this image".into()),
                None if one.images.is_empty() => "on no image".into(),
                None => {
                    go = ui.link("Go to").on_hover_text("Its middle image").clicked();
                    String::new()
                }
            };
            ui.weak(text);
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                let n = store::count(one.contours, "contour", "contours");
                let label = ui.add(Label::new(name).truncate());
                label.on_hover_text(n);
            });
        });
    });
    go
}

/// Reads all structure sets, and the headers of all images if there are any. `None` when the
/// files are those of before, or nobody waits any more.
fn find(store: &store::Store, order: &Order, before: &Files, stop: &AtomicBool) -> Option<Found> {
    let Ok(files) = store.library.study_files(store.study) else {
        return None;
    };
    let is_set = |f: &viewer_library::StoredFile| f.sop_class_uid.as_deref() == Some(STRUCTURE_SET);
    let sets: Vec<PathBuf> = files.into_iter().filter(is_set).map(|f| f.path).collect();
    let places: Vec<&Place> = match sets.is_empty() {
        true => Vec::new(),
        false => order.series.iter().flat_map(|s| &s.places).collect(),
    };
    let images = places
        .iter()
        .map(|p| (p.source.path.clone(), p.source.frame));
    let files = Files {
        sets,
        images: images.collect(),
    };
    if files == *before {
        return None;
    }
    let mut out = Found::default();
    let read: Vec<StructureSet> = files
        .sets
        .iter()
        .filter_map(|path| {
            read_set(path)
                .map_err(|why| {
                    out.notes
                        .push(format!("A structure set is not shown: {why}."))
                })
                .ok()
        })
        .collect();
    let (mut slices, mut of, mut sizes) = (Vec::new(), Vec::new(), Vec::new());
    let mut open: Option<(&Path, DicomFile, Patient)> = None;
    for place in places.into_iter().filter(|_| !read.is_empty()) {
        if stop.load(Ordering::Relaxed) {
            return None;
        }
        let path = place.source.path.as_path();
        if open.as_ref().is_none_or(|o| o.0 != path) {
            open = DicomFile::open(path).ok().map(|file| {
                let patient = Patient::of_file(&file);
                (path, file, patient)
            });
        }
        let Some((_, file, patient)) = &open else {
            continue;
        };
        if let Ok(source) = SourceImage::of_file(file, place.source.frame) {
            slices.push(Slice::of(&source, patient.clone()));
            sizes.push(([source.columns, source.rows], source.spacing));
            of.push(place);
        }
    }
    for set in read {
        let placed = rtstruct::place(&set, &slices);
        out.notes.extend(notes(&set, &placed));
        let mut structures: Vec<One> = set.structures.iter().map(One::of).collect();
        let mut on: HashMap<At, Vec<Here>> = HashMap::new();
        for here in placed.on {
            let place = of[here.slice];
            let (size, spacing) = sizes[here.slice];
            structures[here.structure].images.push(place.clone());
            on.entry(at(place)).or_default().push(Here {
                structure: here.structure,
                area: here
                    .contours
                    .area(spacing)
                    .map(|area| values::area(area, spacing)),
                contours: here.contours,
                size,
            });
        }
        out.sets.push(Set {
            uid: set.sop_instance_uid,
            label: set.label,
            structures,
            on,
            placed: placed.placed,
            left_out: placed.left_out.values().sum(),
        });
    }
    out.files = files;
    Some(out)
}

impl One {
    fn of(structure: &rtstruct::Structure) -> Self {
        let color = structure.color.map(|[r, g, b]| Color32::from_rgb(r, g, b));
        Self {
            name: structure.name.clone(),
            color: color.unwrap_or(theme::ANNOTATION),
            contours: structure.contours(),
            images: Vec::new(),
        }
    }
}

fn read_set(path: &Path) -> Result<StructureSet, String> {
    let failed = |e: std::io::Error| format!("the file cannot be read, {}", e.kind());
    let file = std::fs::File::open(path).map_err(failed)?;
    let mut bytes = Vec::new();
    let read = file.take(MAX_BYTES + 1).read_to_end(&mut bytes);
    if read.map_err(failed)? as u64 > MAX_BYTES {
        return Err("the file is too large".into());
    }
    rtstruct::read_structures(bytes).map_err(|e| e.to_string())
}

/// What the user has to know about contours that are not where the file has them.
fn notes(set: &StructureSet, placed: &rtstruct::Placed) -> Vec<String> {
    let name = match set.label.as_str() {
        "" => "A structure set".to_owned(),
        label => format!("The structure set \u{201c}{label}\u{201d}"),
    };
    let mut out = Vec::new();
    let all: usize = placed.left_out.values().sum();
    if all > 0 {
        let why = |(why, n): (&LeftOut, &usize)| format!("{n} {why}");
        let why: Vec<String> = placed.left_out.iter().map(why).collect();
        let n = store::count(all, "contour that is", "contours that are");
        out.push(format!("{name} has {n} not shown: {}.", why.join("; ")));
    }
    if placed.on_another > 0 {
        let n = store::count(placed.on_another, "contour names", "contours name");
        out.push(format!(
            "{name}: {n} an image that is not here: shown on the one at the same place."
        ));
    }
    out
}
