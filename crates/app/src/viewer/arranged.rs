//! Several series as one, a part of a series, and a series divided by place or time.
//!
//! These are only looked at: the files and the library stay as they are. To a tile they are
//! series like any other, with a number that no series of the library can have. What they are
//! made of is saved with the view, so that they come back with it.

use super::fusion::other_patient;
use super::menu::entry;
use super::phases::grid_for;
use super::{Answer, Content, StudyView, Tile, ViewContext, is_shown};
use crate::look::search;
use crate::pacs::widgets::count;
use crate::tasks::{Bus, Message, Services};
use crate::theme;
use eframe::egui::{self, Button, DragValue, Key, ScrollArea, Ui};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use viewer_engine::{FrameHeader, PartsBy, Series, parts};
use viewer_library::{FrameEntry, ImageId, Library, SeriesId, SeriesRow, StudyId};

/// More parts than this are not laid out side by side.
const MOST_TILES: usize = 16;

/// Images of series of the library, in their order there.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Arranged {
    series: Vec<i64>,
    /// First place, step and number of images, counted through all of the series. Empty for
    /// all images.
    runs: Vec<[i64; 3]>,
    /// The images that these series had. With others the places would be wrong ones.
    of: usize,
    /// Which ones they are, without anything out of a file.
    name: String,
}

/// The numbers of arrangements. A number says only which images of which series are meant. What
/// these series are called and whose they are is always taken from the library as it is now.
#[derive(Default)]
struct Numbers {
    /// How many were forgotten. Their numbers are not given again, as an old answer or a page
    /// on paper may still ask for them.
    gone: usize,
    all: Vec<Arranged>,
}

impl Numbers {
    fn enter(&mut self, what: &Arranged) -> SeriesId {
        if let Some(id) = self.id(what) {
            return id;
        }
        self.all.push(what.clone());
        self.number(self.all.len() - 1)
    }

    fn number(&self, at: usize) -> SeriesId {
        SeriesId(-((self.gone + at) as i64 + 1) * STEP)
    }

    fn id(&self, what: &Arranged) -> Option<SeriesId> {
        let at = self.all.iter().position(|a| a == what)?;
        Some(self.number(at))
    }

    fn get(&self, id: SeriesId) -> Option<&Arranged> {
        let number = id.0.checked_neg().filter(|n| *n > 0 && n % STEP == 0)?;
        let at = usize::try_from(number / STEP - 1).ok()?;
        self.all.get(at.checked_sub(self.gone)?)
    }

    fn forget(&mut self) {
        self.gone += self.all.len();
        self.all.clear();
    }
}

/// For as long as the program runs, so that a saved view, a film and a page on paper all mean
/// the same images.
static KNOWN: Mutex<Numbers> = Mutex::new(Numbers {
    gone: 0,
    all: Vec::new(),
});

fn numbers() -> MutexGuard<'static, Numbers> {
    KNOWN.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Before another library is opened, where the same numbers of series mean other ones.
#[allow(dead_code, reason = "for the change of the database")]
pub fn forget_all() {
    numbers().forget();
}

/// Every fourth number below zero is none of [`super::marked::Marked`].
const STEP: i64 = 4;

/// Not a series of the library.
pub fn is_own(id: SeriesId) -> bool {
    id.0 < 0
}

/// What a tile calls it, from the series that the study has now.
pub fn row(id: SeriesId, study: StudyId, all: &[SeriesRow]) -> Option<SeriesRow> {
    Some(Arranged::of(id)?.row(id, study, all))
}

/// Why it cannot be shown with the series that the study has now.
pub fn refusal(id: SeriesId, all: &[SeriesRow]) -> Option<String> {
    Arranged::of(id)?.rows(all).err()
}

/// Images of several series, which need not have anything in common.
pub fn is_mixed(id: SeriesId) -> bool {
    match Arranged::of(id) {
        Some(arranged) => arranged.series.len() > 1,
        None => is_own(id),
    }
}

pub fn frame_entries(
    library: &Library,
    study: StudyId,
    id: SeriesId,
) -> Result<Vec<FrameEntry>, String> {
    let arranged = Arranged::of(id).ok_or("These images are not known any more.")?;
    arranged.read(library, study)
}

/// Equal steps become one run.
fn runs(places: &[usize]) -> Vec<[i64; 3]> {
    let mut out: Vec<[i64; 3]> = Vec::new();
    for place in places.iter().map(|p| *p as i64) {
        match out.last_mut() {
            Some([first, step, count]) if *count == 1 => (*step, *count) = (place - *first, 2),
            Some([first, step, count]) if *first + *step * *count == place => *count += 1,
            _ => out.push([place, 1, 1]),
        }
    }
    out
}

impl Arranged {
    pub fn whole(series: &[SeriesId]) -> Self {
        Self {
            series: series.iter().map(|s| s.0).collect(),
            name: format!("{} series as one", series.len()),
            ..Self::default()
        }
    }

    fn some(series: &[SeriesId], places: &[usize], of: usize, name: String) -> Self {
        Self {
            series: series.iter().map(|s| s.0).collect(),
            runs: runs(places),
            of,
            name,
        }
    }

    fn ids(&self) -> impl Iterator<Item = SeriesId> {
        self.series.iter().map(|s| SeriesId(*s))
    }

    /// The first of its series.
    pub fn base(&self) -> Option<SeriesId> {
        self.ids().next()
    }

    /// The last one, or the first.
    pub fn end(&self, last: bool) -> Option<SeriesId> {
        if last { self.ids().last() } else { self.base() }
    }

    pub fn id(&self) -> Option<SeriesId> {
        numbers().id(self)
    }

    pub fn of(id: SeriesId) -> Option<Self> {
        numbers().get(id).cloned()
    }

    /// Gives it a number. `all` are the series of the study.
    fn enter(&self, all: &[SeriesRow]) -> Result<SeriesId, String> {
        if self.rows(all)?.is_empty() {
            return Err("No series is chosen.".into());
        }
        Ok(numbers().enter(self))
    }

    fn row(&self, id: SeriesId, study: StudyId, all: &[SeriesRow]) -> SeriesRow {
        let rows = self.rows(all).unwrap_or_default();
        let one = match rows.as_slice() {
            [one] => Some(*one),
            _ => None,
        };
        let text = |of: fn(&SeriesRow) -> &String| one.map(of).cloned().unwrap_or_default();
        SeriesRow {
            id,
            study,
            merged_from: rows.first().and_then(|r| r.merged_from.clone()),
            series_instance_uids: Vec::new(),
            split_label: String::new(),
            series_number: None,
            modality: text(|r| &r.modality),
            description: match one {
                Some(one) => format!("{} of {}", self.name, title(one)),
                None => self.name.clone(),
            },
            protocol: text(|r| &r.protocol),
            date: text(|r| &r.date),
            time: text(|r| &r.time),
            comment: String::new(),
            image_count: 1,
            // They are no volume.
            frame_count: 1,
            key_image_count: 0,
            representative: None,
        }
    }

    /// Its series, which are all of one patient.
    fn rows<'a>(&self, all: &'a [SeriesRow]) -> Result<Vec<&'a SeriesRow>, String> {
        let row = |id| all.iter().find(|r| r.id == id && is_shown(r));
        let rows: Option<Vec<_>> = self.ids().map(row).collect();
        let rows = rows.ok_or("A series of it is not in the study any more.")?;
        let whose = rows.first().map(|r| other_patient(r));
        if rows.iter().any(|r| Some(other_patient(r)) != whose) {
            return Err("Images of two patients are never shown as one series.".into());
        }
        Ok(rows)
    }

    fn read(&self, library: &Library, study: StudyId) -> Result<Vec<FrameEntry>, String> {
        let all = library.series(study).map_err(|e| e.to_string())?;
        self.rows(&all)?;
        let entries = read(library, self.ids())?;
        if self.runs.is_empty() {
            return Ok(entries);
        }
        if entries.len() != self.of {
            return Err(
                "The series has other images now than when this part of it was made.".into(),
            );
        }
        let places = self.runs.iter().flat_map(|[first, step, count]| {
            (0..*count).map(move |i| first.checked_add(step.checked_mul(i)?))
        });
        let entry = |place: Option<i64>| entries.get(usize::try_from(place?).ok()?).cloned();
        // The numbers can come out of a damaged file.
        let found: Option<Vec<_>> = places.take(self.of).map(entry).collect();
        found.ok_or_else(|| "The images of this part cannot be found.".into())
    }
}

fn read(
    library: &Library,
    series: impl Iterator<Item = SeriesId>,
) -> Result<Vec<FrameEntry>, String> {
    let mut out = Vec::new();
    for id in series {
        out.extend(library.frame_entries(id).map_err(|e| e.to_string())?);
    }
    Ok(out)
}

/// As in the list of series.
fn title(row: &SeriesRow) -> String {
    let number = row.series_number.map(|n| n.to_string()).unwrap_or_default();
    let title = format!("{number} {}", row.description);
    match title.trim() {
        "" => "the series".into(),
        title => title.into(),
    }
}

/// An image, by file and frame.
type Place = (ImageId, u32);

fn place(entry: &FrameEntry) -> Place {
    (entry.image, entry.source.frame)
}

/// The images of a tile, as they are counted there.
pub(super) struct Images {
    base: Vec<SeriesId>,
    entries: Vec<FrameEntry>,
}

impl Images {
    /// All of them, also those of the other phases.
    fn all(content: &Content) -> Self {
        Self {
            base: base(content),
            entries: content.key_images.entries(),
        }
    }

    /// Reads the library, because the user may have sorted the images.
    fn parts(&self, library: &Library, parts: Vec<(String, Vec<usize>)>) -> Found {
        let all = read(library, self.base.iter().copied())?;
        let at: HashMap<Place, usize> = all.iter().map(place).zip(0..).collect();
        let part = |(name, images): (String, Vec<usize>)| {
            let places = images.iter().map(|i| at.get(&place(self.entries.get(*i)?)));
            let places: Option<Vec<usize>> = places.map(|p| p.copied()).collect();
            let places = places.ok_or("The series has other images now.")?;
            Ok(Arranged::some(&self.base, &places, all.len(), name))
        };
        parts.into_iter().map(part).collect()
    }
}

/// The series of the library whose images a tile shows.
fn base(content: &Content) -> Vec<SeriesId> {
    if let Some(arranged) = Arranged::of(content.row.id) {
        return arranged.ids().collect();
    }
    let time = content.key_images.time();
    let joined: Vec<_> = time.into_iter().flat_map(|t| t.series()).collect();
    if joined.is_empty() {
        vec![content.row.id]
    } else {
        joined
    }
}

type Found = Result<Vec<Arranged>, String>;

/// Parts that were made on another thread.
pub struct Parts {
    /// Not to be asked for: they are shown at once.
    at_once: bool,
    found: Found,
}

pub(super) enum Work {
    /// Until all headers are read.
    Headers(Arc<Series>, Images),
    /// They are on their way.
    Asked,
    Found(Found),
}

pub(super) enum Sheet {
    /// Whether each series of the study is chosen.
    Join(Vec<(SeriesId, bool)>),
    /// The first and last image, counted from one, and one of how many.
    Part([usize; 3]),
    Split(PartsBy, Work),
}

pub const SPLITS: [(PartsBy, &str, &str); 3] = [
    (PartsBy::Time, "By Time, Echo or b-Value", "split.time"),
    (PartsBy::Place, "By Place", "split.place"),
    (PartsBy::Stack, "By Stack", "split.stack"),
];

fn told(by: PartsBy) -> &'static str {
    match by {
        PartsBy::Time => "One part for each phase, echo or b-value.",
        PartsBy::Place => "One part for each place in the patient, with all of its images.",
        PartsBy::Stack => {
            "A part ends where the images turn back, jump, or lie in another direction."
        }
    }
}

impl StudyView {
    /// Shows it in a tile.
    pub(super) fn arrange(&mut self, tile: usize, what: &Arranged, services: Services) {
        match what.enter(&self.series) {
            Ok(id) => self.show_series(tile, id, services),
            Err(e) => self.problem = Some(e),
        }
    }

    pub fn show_as_one(&mut self, series: &[SeriesId], services: Services) {
        self.arrange(self.active, &Arranged::whole(series), services);
    }

    /// From one image to another, counted from one as they are in the tile, every so many.
    pub fn show_part(&mut self, [from, to, every]: [usize; 3], services: Services) {
        let Some(content) = self.active() else {
            return;
        };
        let count = content.viewport.frame_count();
        let (from, to) = (from.max(1), to.min(count));
        let shown = (from..=to).step_by(every.max(1));
        let keys: Vec<_> = shown
            .filter_map(|i| content.key_images.entry(i - 1).cloned())
            .collect();
        if keys.is_empty() {
            return;
        }
        let mut name = format!("Images {from} to {to}");
        if every > 1 {
            name += &format!(", one of {every},");
        }
        let images = Images {
            base: base(content),
            entries: keys,
        };
        let part = vec![(name, (0..images.entries.len()).collect())];
        self.ask_parts(images, true, move || Ok(part), services);
    }

    pub fn split(&mut self, by: PartsBy, services: Services) {
        let Some(content) = self.active() else {
            return;
        };
        let series = Arc::new(services.loader.open(content.key_images.all_frames()));
        let work = Work::Headers(series, Images::all(content));
        self.arranging = Some(Sheet::Split(by, work));
    }

    /// `parts` runs on another thread.
    fn ask_parts(
        &mut self,
        images: Images,
        at_once: bool,
        parts: impl FnOnce() -> Result<Vec<(String, Vec<usize>)>, String> + Send + 'static,
        services: Services,
    ) {
        self.requests += 1;
        self.parts_asked = Some(self.requests);
        let (view, request, library) = (self.id, self.requests, services.library.clone());
        services.tasks.query(move |bus: &Bus| {
            let found = parts().and_then(|parts| images.parts(&library, parts));
            let answer = Answer::Parts(request, Box::new(Parts { at_once, found }));
            bus.send(Message::View(view, answer));
        });
    }

    pub(super) fn parts_arrived(&mut self, request: u64, parts: Parts, services: Services) {
        if self.parts_asked != Some(request) {
            return;
        }
        self.parts_asked = None;
        if parts.at_once {
            match parts.found {
                Ok(found) => {
                    if let Some(first) = found.first() {
                        self.arrange(self.active, first, services);
                    }
                }
                Err(e) => self.problem = Some(e),
            }
        } else if let Some(Sheet::Split(_, work @ Work::Asked)) = &mut self.arranging {
            *work = Work::Found(parts.found);
        }
    }

    /// The parts that the sheet offers, or why there are none.
    pub fn parts_found(&self) -> Option<Result<usize, &str>> {
        match &self.arranging {
            Some(Sheet::Split(_, Work::Found(found))) => {
                Some(found.as_ref().map(Vec::len).map_err(String::as_str))
            }
            _ => None,
        }
    }

    /// Of those that were found.
    pub fn open_part(&mut self, part: usize, services: Services) {
        let Some(Sheet::Split(_, Work::Found(Ok(found)))) = self.arranging.take() else {
            return;
        };
        if let Some(part) = found.get(part) {
            self.arrange(self.active, part, services);
        }
    }

    pub fn open_all_parts(&mut self, services: Services) {
        let Some(Sheet::Split(_, Work::Found(Ok(found)))) = self.arranging.take() else {
            return;
        };
        let size = self.own.size();
        let [rows, columns] = grid_for(found.len(), [size.x, size.y]);
        self.set_layout(rows, columns, services);
        self.active = 0;
        for i in 0..self.tiles.len() {
            match found.get(i) {
                Some(part) => self.arrange(i, part, services),
                None => self.tiles[i] = Tile::Empty,
            }
        }
    }

    /// The first series of those that a tile shows a part of.
    pub fn show_whole_series(&mut self, services: Services) {
        let own = self.tile_series(self.active).and_then(Arranged::of);
        if let Some(id) = own.and_then(|a| a.base()) {
            self.show_series(self.active, id, services);
        }
    }

    pub fn ask_to_join(&mut self) {
        let shown: Vec<_> = self.tiles.iter().filter_map(Tile::series).collect();
        let rows = self.series.iter().filter(|s| is_shown(s));
        let rows = rows.map(|s| (s.id, shown.contains(&s.id)));
        self.arranging = Some(Sheet::Join(rows.collect()));
    }

    pub fn ask_for_part(&mut self) {
        let count = self.active().map_or(0, |c| c.viewport.frame_count());
        if count > 1 {
            self.arranging = Some(Sheet::Part([1, count, 1]));
        }
    }

    /// The sheet is open and does not wait for anything.
    pub fn asks_to_arrange(&self) -> bool {
        match &self.arranging {
            Some(Sheet::Split(_, work)) => matches!(work, Work::Found(_)),
            sheet => sheet.is_some(),
        }
    }

    pub(super) fn arrange_entries(&mut self, ui: &mut Ui, cx: &ViewContext) {
        let several = self.series.iter().filter(|s| is_shown(s)).count() > 1;
        ui.add_enabled_ui(several, |ui| {
            if entry(ui, "Open Several Series as One\u{2026}", "series.join") {
                self.ask_to_join();
            }
        });
        let images = self.active().map_or(0, |c| c.viewport.frame_count());
        ui.add_enabled_ui(images > 1, |ui| {
            if entry(ui, "Open a Part of the Series\u{2026}", "series.part") {
                self.ask_for_part();
            }
            search::sub(ui, "Split Series", |ui| {
                for (by, name, key) in SPLITS {
                    if entry(ui, &format!("{name}\u{2026}"), key) {
                        self.split(by, cx.services);
                    }
                }
            });
            if entry(ui, "Matrix of All Images\u{2026}", "matrix") {
                self.toggle_matrix();
            }
        });
        let own = self.tile_series(self.active).and_then(Arranged::of);
        ui.add_enabled_ui(own.is_some(), |ui| {
            if entry(ui, "Back to the Whole Series", "series.whole") {
                self.show_whole_series(cx.services);
            }
        });
    }

    /// When all headers are there, the parts are looked for.
    fn go_on_splitting(&mut self, ui: &Ui, services: Services) {
        let Some(Sheet::Split(by, Work::Headers(series, _))) = &self.arranging else {
            return;
        };
        if series.headers_done() < series.len() {
            let soon = std::time::Duration::from_millis(100);
            return ui.ctx().request_repaint_after(soon);
        }
        let by = *by;
        let headers = (0..series.len()).map(|i| series.header(i)?.ok());
        let headers: Option<Vec<Arc<FrameHeader>>> = headers.collect();
        let Some(Sheet::Split(_, Work::Headers(_, images))) = self.arranging.take() else {
            return;
        };
        let work = match headers {
            Some(headers) => {
                let find = move || {
                    let found = parts(&headers, by).map_err(|e| e.to_string())?;
                    Ok(found.into_iter().map(|p| (p.name, p.images)).collect())
                };
                self.ask_parts(images, false, find, services);
                Work::Asked
            }
            None => Work::Found(Err("Some images of the series cannot be read.".into())),
        };
        self.arranging = Some(Sheet::Split(by, work));
    }

    pub(super) fn arrange_sheet(&mut self, ui: &Ui, services: Services) {
        self.go_on_splitting(ui, services);
        let Some(mut sheet) = self.arranging.take() else {
            return;
        };
        let images = self.active().map_or(0, |c| c.viewport.frame_count());
        let id = ui.scope_id().with("arrange");
        let modal = egui::Modal::new(id).show(ui.ctx(), |ui| {
            ui.set_width(440.0);
            match &mut sheet {
                Sheet::Join(rows) => join(ui, rows, &self.series),
                Sheet::Part(part) => some(ui, part, images),
                Sheet::Split(by, work) => split(ui, *by, work),
            }
        });
        let done = match modal.inner {
            Done::Open if modal.should_close() => Done::Close,
            done => done,
        };
        match (done, sheet) {
            (Done::Open, sheet) => self.arranging = Some(sheet),
            (Done::Yes, Sheet::Join(rows)) => {
                let chosen = rows.iter().filter(|r| r.1).map(|r| r.0);
                self.show_as_one(&chosen.collect::<Vec<_>>(), services);
            }
            (Done::Yes, Sheet::Part(part)) => self.show_part(part, services),
            (Done::Part(part), sheet) => {
                self.arranging = Some(sheet);
                self.open_part(part, services);
            }
            (Done::Yes, sheet) => {
                self.arranging = Some(sheet);
                self.open_all_parts(services);
            }
            (Done::Close, _) => {}
        }
    }
}

enum Done {
    Open,
    Close,
    Yes,
    Part(usize),
}

/// `None` leaves the second button out.
fn buttons(ui: &mut Ui, yes: Option<&str>, on: bool) -> Done {
    ui.add_space(8.0);
    let mut done = Done::Open;
    ui.horizontal(|ui| {
        if ui.button("Cancel").clicked() {
            done = Done::Close;
        }
        if let Some(yes) = yes {
            let clicked = ui.add_enabled(on, Button::new(yes)).clicked();
            // Enter belongs to the button that has the focus, if one has it.
            let free = ui.memory(|m| m.focused().is_none());
            if clicked || (on && free && ui.input(|i| i.key_pressed(Key::Enter))) {
                done = Done::Yes;
            }
        }
    });
    done
}

fn join(ui: &mut Ui, rows: &mut [(SeriesId, bool)], all: &[SeriesRow]) -> Done {
    ui.heading("Open Several Series as One");
    ui.label("They follow each other as in the list. The files stay as they are.");
    ui.add_space(4.0);
    let row = |id: SeriesId| all.iter().find(|r| r.id == id);
    let first = rows.iter().find(|r| r.1).and_then(|r| row(r.0));
    let whose = first.map(other_patient);
    let (mut chosen, mut images) = (0, 0);
    let height = ui.spacing().interact_size.y;
    let area = ScrollArea::vertical().max_height(320.0);
    let total = rows.len();
    area.show_rows(ui, height, total, |ui, seen| {
        ui.set_width(ui.available_width());
        for (id, on) in &mut rows[seen] {
            let Some(row) = row(*id) else {
                continue;
            };
            let same = whose.as_ref().is_none_or(|w| *w == other_patient(row));
            let text = format!(
                "{}, {}",
                title(row),
                count(row.frame_count as usize, "image", "images")
            );
            let response = ui.add_enabled(same, egui::Checkbox::new(on, text));
            response.on_disabled_hover_text("Images of another patient");
        }
    });
    for (id, _) in rows.iter().filter(|r| r.1) {
        chosen += 1;
        images += row(*id).map_or(0, |r| r.frame_count as usize);
    }
    let text = match chosen {
        0 | 1 => "Choose two series or more.".into(),
        _ => format!("{chosen} series, {images} images"),
    };
    ui.colored_label(theme::DIM, text);
    buttons(ui, Some("Open"), chosen > 1)
}

fn some(ui: &mut Ui, [from, to, every]: &mut [usize; 3], images: usize) -> Done {
    ui.heading("Open a Part of the Series");
    ui.label("The images as they are counted now. The files stay as they are.");
    ui.add_space(4.0);
    egui::Grid::new("part").num_columns(2).show(ui, |ui| {
        let mut line = |name: &str, value: &mut usize, range| {
            let label = ui.label(name);
            let drag = DragValue::new(value).range(range).speed(0.2);
            ui.add(drag).labelled_by(label.id);
            ui.end_row();
        };
        line("From image", from, 1..=images);
        line("To image", to, 1..=images);
        line("One image of", every, 1..=images);
    });
    let chosen = (*from..=*to).step_by((*every).max(1)).count();
    let text = format!("{} of {images}", count(chosen, "image", "images"));
    ui.colored_label(theme::DIM, text);
    buttons(ui, Some("Open"), chosen > 0)
}

fn split(ui: &mut Ui, by: PartsBy, work: &Work) -> Done {
    let name = SPLITS.iter().find(|s| s.0 == by).map_or("", |s| s.1);
    ui.heading(format!("Split Series {name}"));
    ui.label(told(by));
    ui.add_space(4.0);
    let mut part = None;
    let mut all = None;
    match work {
        Work::Headers(series, _) => {
            let (done, of) = (series.headers_done(), series.len());
            ui.colored_label(theme::DIM, format!("Reading image {done} of {of}"));
        }
        Work::Asked => {
            ui.colored_label(theme::DIM, "Looking for the parts");
        }
        Work::Found(Err(why)) => {
            ui.colored_label(theme::WARN, why);
        }
        Work::Found(Ok(found)) => {
            let height = ui.spacing().interact_size.y;
            let area = ScrollArea::vertical().max_height(320.0);
            area.show_rows(ui, height, found.len(), |ui, seen| {
                ui.set_width(ui.available_width());
                for i in seen {
                    let images: i64 = found[i].runs.iter().map(|r| r[2]).sum();
                    let images = count(images as usize, "image", "images");
                    let text = format!("{}, {images}", found[i].name);
                    if ui.button(text).clicked() {
                        part = Some(i);
                    }
                }
            });
            all = (found.len() <= MOST_TILES).then_some("All Side by Side");
        }
    }
    match part {
        Some(part) => Done::Part(part),
        None => buttons(ui, all, true),
    }
}

impl Content {
    /// What the image is part of, for the chip on it, and whether something is to be known
    /// about its place.
    pub(super) fn arranged_text(&self, header: &FrameHeader) -> Option<(String, bool)> {
        let arranged = self.arranged.as_ref()?;
        if arranged.series.len() < 2 {
            return Some((self.row.description.clone(), false));
        }
        let file = &header.file;
        let number = file.series_number.map(|n| n.to_string());
        let words = [number, file.series_description.clone()];
        let from: Vec<_> = words.into_iter().flatten().collect();
        let from = match from.join(" ").trim() {
            "" => String::new(),
            from => format!(". This image: {from}"),
        };
        let apart = self.spaces == Some(true);
        let apart_text = if apart {
            ". The series have different or unknown frames of reference, so their places cannot \
             be compared"
        } else {
            ""
        };
        Some((format!("{}{from}{apart_text}", arranged.name), apart))
    }

    /// Once, when all headers are there.
    pub(super) fn compare_spaces(&mut self) {
        let mixed = self.arranged.as_ref().is_some_and(|a| a.series.len() > 1);
        if !mixed || self.spaces.is_some() || !self.is_placed() {
            return;
        }
        let space = |i| {
            let header = self.series.header(i)?.ok()?;
            header.file.frame_of_reference_uid.clone()
        };
        let mut all = (0..self.series.len()).map(space);
        let first = all.next().flatten();
        self.spaces = Some(first.is_none() || all.any(|s| s != first));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_become_runs_and_come_back() {
        let wanted: [&[usize]; 5] = [
            &[],
            &[4],
            &[0, 1, 2, 3],
            &[2, 14, 26, 38, 39, 40, 7],
            &[9, 6, 3, 0],
        ];
        for places in wanted {
            let runs = runs(places);
            let back = runs
                .iter()
                .flat_map(|[a, s, n]| (0..*n).map(move |i| a + s * i));
            let back: Vec<usize> = back.map(|p| p as usize).collect();
            assert_eq!(back, places, "{runs:?}");
        }
        assert_eq!(runs(&(0..5000).step_by(12).collect::<Vec<_>>()).len(), 1);
    }

    #[test]
    fn forgotten_numbers_are_not_given_again() {
        let [one, two] = [[1, 2], [1, 3]].map(|s| Arranged::whole(&s.map(SeriesId)));
        let mut numbers = Numbers::default();
        let before = [&one, &two].map(|a| numbers.enter(a));
        assert_eq!(numbers.enter(&one), before[0]);
        assert_eq!(
            before.map(|id| numbers.get(id).cloned()),
            [Some(one), Some(two.clone())]
        );
        numbers.forget();
        assert_eq!(before.map(|id| numbers.get(id)), [None, None]);
        assert_eq!(numbers.id(&two), None);
        // In another library the same series are others.
        let now = numbers.enter(&two);
        assert!(!before.contains(&now) && is_own(now));
        assert_eq!(numbers.get(now), Some(&two));
        assert_eq!(before.map(|id| numbers.get(id)), [None, None]);
    }

    #[test]
    fn a_number_belongs_to_one_arrangement() {
        assert!(is_own(SeriesId(-1)) && !is_own(SeriesId(0)));
        for id in [i64::MIN, -3, 0, 4, -4 * 1_000_000] {
            assert_eq!(Arranged::of(SeriesId(id)), None, "{id}");
        }
    }
}
