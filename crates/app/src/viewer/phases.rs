//! Series in time ("4D"): a tile shows one phase of it at a time, as a series of its own, so
//! that scrolling, thick slabs, links and measurements never mix two phases.
//!
//! Which images are a phase is decided by [`viewer_engine::Phases`] alone. Some scanners' series
//! are divided by the library already; those come together here again for as long as they are
//! shown.

use super::arranged::is_own;
use super::cine::{MAX_RATE, Player, clock};
use super::controls::{Panel, word_button};
use super::key_images::KeyImages;
use super::link::Changed;
use super::{Content, StudyView, Tile, ViewContext, ViewRequest};
use crate::look::Glyph;
use crate::look::widgets::plain;
use crate::mpr::load::phases_with;
use crate::tasks::{Bus, Message, Services};
use crate::toolbar as bar;
use eframe::egui::{Context, DragValue, Slider, Ui};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;
use viewer_engine::{
    Cine, CineMode, CineTiming, Command, Direction, Focus, FrameHeader, FrameLoader, Grid,
    PhaseError, Phases, Series, WindowChoice,
};
use viewer_library::{FrameEntry, ImageId, SeriesId, SeriesRow};
use viewer_types::FrameRef;

/// Most tiles for all phases side by side. The others come by moving on.
const MOST_TILES: usize = 16;

/// The phases of a series, by image. The order in which a tile shows the images does not
/// matter.
pub struct InTime {
    phases: Phases,
    images: Vec<(ImageId, u32)>,
    frames: Vec<FrameRef>,
    places: HashMap<(ImageId, u32), [usize; 2]>,
    /// The series of each phase, when the library has them apart.
    rows: Vec<SeriesRow>,
}

impl InTime {
    fn new(phases: Phases, entries: &[FrameEntry], rows: Vec<SeriesRow>) -> Self {
        let images: Vec<_> = entries.iter().map(|e| (e.image, e.source.frame)).collect();
        let place = |(i, key): (usize, &(ImageId, u32))| Some((*key, phases.place(i)?));
        let places = images.iter().enumerate().filter_map(place).collect();
        Self {
            frames: entries.iter().map(|e| e.source.clone()).collect(),
            phases,
            images,
            places,
            rows,
        }
    }

    pub fn count(&self) -> usize {
        self.phases.count()
    }

    /// Phase and slice.
    pub fn place(&self, entry: &FrameEntry) -> Option<[usize; 2]> {
        let key = (entry.image, entry.source.frame);
        self.places.get(&key).copied()
    }

    /// The library has a series for each phase.
    pub fn joined(&self) -> bool {
        !self.rows.is_empty()
    }

    pub fn series(&self) -> impl Iterator<Item = SeriesId> {
        self.rows.iter().map(|r| r.id)
    }

    pub fn has_series(&self, id: SeriesId) -> bool {
        self.rows.iter().any(|r| r.id == id)
    }

    pub fn row(&self, phase: usize) -> Option<&SeriesRow> {
        self.rows.get(phase)
    }

    /// For the image and the controls. `None` for a phase that does not exist.
    pub fn label(&self, phase: usize) -> Option<String> {
        let count = self.count();
        (phase < count).then(|| {
            let value = self.phases.dimension().label(phase);
            format!("Phase {} of {count}: {value}", phase + 1)
        })
    }

    fn is_same(&self, other: &Self) -> bool {
        self.images.len() == other.images.len() && self.images.first() == other.images.first()
    }

    /// The images of one place, phase after phase.
    fn film(&self, slice: usize) -> Vec<FrameRef> {
        let image = |phase| Some(self.frames[self.phases.image(phase, slice)?].clone());
        (0..self.count()).filter_map(image).collect()
    }

    fn images_of(&self, phase: usize) -> HashSet<(i64, u32)> {
        let image = |i: &usize| (self.images[*i].0.0, self.images[*i].1);
        self.phases.images(phase).iter().map(image).collect()
    }
}

/// The phase that a tile shows, for printing and for when its images are read again.
#[derive(Clone, Debug, PartialEq)]
pub struct KeptPhase {
    /// Places of the image and of the first one of those side by side in the phase.
    pub shown: [usize; 2],
    /// The same among all images of the series.
    pub image: usize,
    pub first: usize,
    pub images: Arc<HashSet<(i64, u32)>>,
}

/// Images that may be phases.
struct Candidate {
    /// All of them. It decodes nothing.
    series: Arc<Series>,
    entries: Vec<FrameEntry>,
    /// The series of the library with the number of their images, when there are several.
    rows: Vec<(SeriesRow, usize)>,
}

#[derive(Default)]
enum Look {
    #[default]
    Not,
    /// The library is asked for the other phases.
    Library(u64),
    /// Until all headers are read.
    Headers(Candidate),
    Asked(u64, Candidate),
    Done,
}

/// What came from another thread.
pub enum Answer {
    Library(Result<Vec<(SeriesRow, Vec<FrameEntry>)>, String>),
    Found(Result<Phases, PhaseError>),
}

/// The same image of all phases, in the order of time.
pub(super) struct Film {
    slice: usize,
    series: Series,
}

/// What a tile needs for phases.
#[derive(Default)]
pub(super) struct InTile {
    look: Look,
    /// All images of all phases. As long as it is open, no header is read twice.
    pub whole: Option<Arc<Series>>,
    /// Why images at the same places are no phases.
    pub refused: Option<String>,
    pub player: Option<Player>,
    /// Read ahead while phases play.
    pub film: Option<Film>,
    /// Another tile plays, and this one goes along.
    pub led: bool,
    /// The phase before, until the other tiles have followed.
    pub from: Option<usize>,
}

impl InTile {
    pub fn with(images: &KeyImages, loader: &FrameLoader) -> Self {
        if images.time().is_none() {
            return Self::default();
        }
        let phase = images.phase();
        Self {
            look: Look::Done,
            whole: phase.map(|_| Arc::new(loader.open(images.all_frames()))),
            ..Self::default()
        }
    }

    /// The series has other images than before.
    pub fn renew(&mut self, images: &KeyImages, loader: &FrameLoader) {
        self.look = Look::Not;
        self.film = None;
        if self.whole.is_some() {
            self.whole = Some(Arc::new(loader.open(images.all_frames())));
        }
    }

    /// An answer is on its way that can change what is shown.
    pub fn waits(&self) -> bool {
        matches!(self.look, Look::Library(_) | Look::Asked(..))
    }
}

impl Content {
    /// Number of phases, when one of them is shown.
    pub fn phase_count(&self) -> Option<usize> {
        self.key_images.phase()?;
        self.key_images.time().map(|t| t.count())
    }

    /// Which one is shown, from 0.
    pub fn phase(&self) -> Option<usize> {
        self.key_images.phase()
    }

    /// See [`InTime::label`].
    pub fn phase_label(&self) -> Option<String> {
        self.key_images.time()?.label(self.phase()?)
    }

    /// It is known whether the series has phases.
    pub fn is_looked_through(&self) -> bool {
        matches!(self.phases.look, Look::Done)
    }

    /// Marks the images on the screen, see [`super::cell::OnScreen::phase`].
    pub(super) fn phase_tag(&self) -> usize {
        self.key_images.phase().unwrap_or(0)
    }

    pub(super) fn keep_phase(&self) -> Option<KeptPhase> {
        let (time, phase) = self.key_images.time().zip(self.phase())?;
        let shown = [self.viewport.state().frame, self.first_shown()];
        let whole = |i: usize| self.key_images.number(i).map_or(0, |n| n - 1);
        // In the library these are the images of one series.
        let [image, first] = if time.joined() {
            shown
        } else {
            let image = whole(shown[0]);
            [
                image,
                image.saturating_sub(shown[0] - shown[1].min(shown[0])),
            ]
        };
        Some(KeptPhase {
            shown,
            image,
            first,
            images: Arc::new(time.images_of(phase)),
        })
    }

    /// The slice of the image, which is the same in all phases.
    fn slice(&self) -> Option<usize> {
        let entry = self.key_images.entry(self.viewport.state().frame)?;
        Some(self.key_images.time()?.place(entry)?[1])
    }

    /// Shows a phase, and the slices in the places that the same ones have there.
    fn show_phase(&mut self, phase: usize, slices: &[Option<usize>], loader: &FrameLoader) {
        let Some(time) = self.key_images.time().cloned() else {
            return;
        };
        self.key_images.set_phase(Some(phase));
        if let Some(row) = time.row(phase) {
            self.row = row.clone();
        }
        let frames = self.key_images.frames();
        let mut now = HashMap::new();
        for i in 0..frames.len() {
            let entry = self.key_images.entry(i);
            if let Some([_, slice]) = entry.and_then(|e| time.place(e)) {
                now.insert(slice, i);
            }
        }
        let last = frames.len().saturating_sub(1);
        let place = |(i, slice): (usize, &Option<usize>)| {
            let new = slice.and_then(|s| now.get(&s).copied());
            new.unwrap_or(i.min(last))
        };
        let places: Vec<usize> = slices.iter().enumerate().map(place).collect();
        self.reopen(frames, &places, loader);
    }

    /// Of each image of the tile.
    fn slices(&self, time: &InTime) -> Vec<Option<[usize; 2]>> {
        let shown = 0..self.viewport.frame_count();
        shown
            .map(|i| time.place(self.key_images.entry(i)?))
            .collect()
    }

    /// The slice stays, as in Horos, and so does all that the user has set.
    pub fn go_to_phase(&mut self, phase: usize, loader: &FrameLoader) {
        let (Some(now), Some(count)) = (self.phase(), self.phase_count()) else {
            return;
        };
        let phase = phase.min(count - 1);
        let Some(time) = self.key_images.time().cloned().filter(|_| phase != now) else {
            return;
        };
        let slices = self.slices(&time);
        let slices: Vec<_> = slices.into_iter().map(|p| Some(p?[1])).collect();
        self.show_phase(phase, &slices, loader);
        self.phases.from.get_or_insert(now);
        self.changed.phase = true;
    }

    /// The phases of this series are known now. The image on the screen stays there.
    fn begin_time(&mut self, time: InTime, candidate: &Candidate, loader: &FrameLoader) {
        let time = Arc::new(time);
        let places = self.slices(&time);
        let now = places.get(self.viewport.state().frame);
        let phase = now.copied().flatten().map_or(0, |p| p[0]);
        for cell in self.cells_mut() {
            cell.set_phase(|i, _| {
                places
                    .get(i)
                    .copied()
                    .flatten()
                    .map_or(usize::MAX, |p| p[0])
            });
        }
        let mut more = Vec::new();
        if time.joined() {
            let own: HashSet<_> = self.key_images.keys().collect();
            let new = candidate.entries.iter();
            let new = new.filter(|e| !own.contains(&(e.image, e.source.frame)));
            more.extend(new.cloned());
        }
        let again = self.order().by.filter(|_| !more.is_empty());
        self.key_images.set_time(Some(time), more);
        self.phases.whole = Some(Arc::clone(&candidate.series));
        self.phases.refused = None;
        let slices: Vec<_> = places.iter().map(|p| Some((*p)?[1])).collect();
        self.show_phase(phase, &slices, loader);
        if let Some(by) = again {
            self.sort_soon.get_or_insert((by, false));
        }
    }

    /// All images of the library's series in one row.
    fn end_time(&mut self, loader: &FrameLoader) {
        self.stop_phases();
        let now = self.phase_tag();
        for cell in self.cells_mut() {
            cell.set_phase(|_, phase| if phase == now { 0 } else { usize::MAX });
        }
        if self.key_images.time().is_some_and(|t| t.joined()) {
            self.key_images.part();
        }
        self.key_images.set_time(None, Vec::new());
        self.phases.whole = None;
        self.phases.film = None;
        self.phases.player = None;
        self.follow_frames(loader);
    }

    /// As the user wants it, for this tile.
    pub fn set_one_row(&mut self, on: bool, loader: &FrameLoader) {
        if on == self.one_row {
            return;
        }
        self.one_row = on;
        self.held = false;
        self.phases.look = Look::Not;
        if on {
            self.end_time(loader);
        }
    }

    // Playing

    pub fn plays_phases(&self) -> bool {
        self.phases.player.as_ref().is_some_and(Player::playing)
    }

    /// The current image in all phases. Empty without phases.
    pub fn slice_in_time(&self) -> Vec<FrameRef> {
        let entry = self.key_images.entry(self.viewport.state().frame);
        let time = self.key_images.time().zip(entry);
        let film = time.and_then(|(time, entry)| Some(time.film(time.place(entry)?[1])));
        film.unwrap_or_default()
    }

    /// The images of the other phases are read ahead instead of those beside this one.
    pub(super) fn film_leads(&self) -> bool {
        self.phases.film.is_some() && self.grid().cells() == 1 && self.slab.is_none()
    }

    pub(super) fn stop_phases(&mut self) {
        if let Some(player) = &mut self.phases.player {
            player.stop();
        }
    }

    fn phase_player(&mut self, usual: f64) -> Option<&mut Player> {
        let count = self.phase_count()?;
        let header = self.header();
        Some(self.phases.player.get_or_insert_with(|| {
            let file = header.map_or(CineTiming::default(), |h| h.file.cine);
            let timing = CineTiming {
                rate: file.rate.or(Some(usual)),
                ..CineTiming::default()
            };
            Player::new(count, timing)
        }))
    }

    fn play_phases(&mut self, now: Duration, usual: f64) {
        let Some(phase) = self.phase().filter(|_| !self.held) else {
            return;
        };
        self.stop();
        if let Some(player) = self.phase_player(usual) {
            player.start(phase, now);
        }
    }

    /// Shows the phase of this moment. Returns the time until the next one.
    pub(super) fn tick_phases(&mut self, now: Duration, loader: &FrameLoader) -> Option<Duration> {
        let player = self.phases.player.as_mut().filter(|p| p.playing())?;
        let (phase, next) = player.tick(now);
        self.go_to_phase(phase, loader);
        if next.is_none() {
            self.stop_phases();
        }
        next
    }

    /// Call after the images were put on screen.
    pub(super) fn count_phases(&mut self) {
        let shown = self.shown_phase();
        if let Some(player) = &mut self.phases.player {
            player.count(shown);
        }
    }

    /// Says which phases are needed next, while they play.
    pub(super) fn aim_film(&mut self, loader: &FrameLoader) {
        let (plays, before) = (self.plays_phases(), self.film_leads());
        let place = self.slice().zip(self.phase()).zip(self.key_images.time());
        let place = place.filter(|_| plays || self.phases.led);
        let Some(((slice, phase), time)) = place else {
            self.phases.film = None;
            if before {
                self.aim_again();
            }
            return;
        };
        if self.phases.film.as_ref().is_none_or(|f| f.slice != slice) {
            let series = loader.open(time.film(slice));
            self.phases.film = Some(Film { slice, series });
        }
        let cine = self.phases.player.as_ref().map(|p| &p.cine);
        let back = cine.is_some_and(|c| c.direction() == Direction::Reverse);
        if let Some(film) = &self.phases.film {
            film.series.set_focus(Focus {
                first: phase,
                count: 1,
                direction: if back { -1 } else { 1 },
                wrap: cine.is_none_or(|c| c.mode() == CineMode::Loop),
            });
        }
        if !before {
            self.aim_again();
        }
    }

    /// Shows the phase that another tile shows now. As in Horos, series with another number of
    /// phases do not follow. Neither do tiles that show other phases of the same series: they
    /// are there to be compared.
    pub(super) fn follow_phase(&mut self, source: &Self, loader: &FrameLoader) {
        let (Some(theirs), Some(own)) = (source.key_images.time(), self.key_images.time()) else {
            return;
        };
        let (Some(phase), Some(now)) = (source.phase(), self.phase()) else {
            return;
        };
        let apart = own.is_same(theirs) && source.phases.from != Some(now);
        if own.count() != theirs.count() || apart || self.held || self.plays_phases() {
            return;
        }
        self.phases.led = source.plays_phases();
        self.go_to_phase(phase, loader);
        self.changed.phase = false;
        self.phases.from = None;
    }
}

/// So many rows and columns that the images get large in a view of this size.
pub(super) fn grid_for(count: usize, size: [f32; 2]) -> [u32; 2] {
    let count = count.clamp(1, MOST_TILES) as u32;
    let side = |[rows, columns]: [u32; 2]| (size[0] / columns as f32).min(size[1] / rows as f32);
    let grids = (1..=8).map(|columns| [count.div_ceil(columns), columns]);
    let best = grids.max_by(|a, b| {
        let cells = |g: &[u32; 2]| g[0] * g[1];
        let by_size = side(*a).total_cmp(&side(*b));
        by_size.then(cells(b).cmp(&cells(a))).then(b[1].cmp(&a[1]))
    });
    best.unwrap_or([1, 1])
}

impl StudyView {
    pub(super) fn has_phases(&self) -> bool {
        self.active().is_some_and(|c| c.phase_count().is_some())
    }

    /// Once in each frame. The work itself is done once for each series, on another thread.
    pub(super) fn look_for_phases(&mut self, cx: &ViewContext) {
        let loader = cx.services.loader;
        for i in 0..self.tiles.len() {
            let Some(content) = self.tiles[i].content_mut() else {
                continue;
            };
            let look = std::mem::take(&mut content.phases.look);
            content.phases.look = match look {
                Look::Not if content.one_row || content.key_images.only() => Look::Not,
                Look::Not if is_own(content.row.id) => Look::Done,
                Look::Not => {
                    let parts = phases_with(&self.series, content.row.id);
                    if parts.len() > 1 {
                        self.requests += 1;
                        let rows = parts.iter();
                        let rows = rows.filter_map(|id| self.series.iter().find(|s| s.id == *id));
                        let rows: Vec<SeriesRow> = rows.cloned().collect();
                        let (view, request) = (self.id, self.requests);
                        let library = cx.services.library.clone();
                        cx.services.tasks.query(move |bus: &Bus| {
                            let read = |row: SeriesRow| {
                                let entries = library.frame_entries(row.id)?;
                                Ok((row, entries))
                            };
                            let all: Result<_, viewer_library::Error> =
                                rows.into_iter().map(read).collect();
                            let answer = Answer::Library(all.map_err(|e| e.to_string()));
                            let answer = super::Answer::Phases(request, answer);
                            bus.send(Message::View(view, answer));
                        });
                        Look::Library(request)
                    } else {
                        let entries = content.key_images.entries();
                        if entries.len() < 4 {
                            Look::Done
                        } else {
                            let frames = content.key_images.all_frames();
                            Look::Headers(Candidate {
                                series: Arc::new(loader.open(frames)),
                                entries,
                                rows: Vec::new(),
                            })
                        }
                    }
                }
                Look::Headers(c) if c.series.headers_done() == c.series.len() => {
                    let headers = (0..c.series.len()).map(|i| c.series.header(i)?.ok());
                    match headers.collect::<Option<Vec<Arc<FrameHeader>>>>() {
                        Some(headers) => {
                            self.requests += 1;
                            let (view, request) = (self.id, self.requests);
                            cx.services.tasks.query(move |bus: &Bus| {
                                let found = Answer::Found(Phases::of(&headers));
                                let answer = super::Answer::Phases(request, found);
                                bus.send(Message::View(view, answer));
                            });
                            Look::Asked(request, c)
                        }
                        None => {
                            if content.phase().is_some() {
                                content.end_time(loader);
                            }
                            Look::Done
                        }
                    }
                }
                look => look,
            };
        }
    }

    pub(super) fn phases_arrived(&mut self, request: u64, answer: Answer, services: Services) {
        let loader = services.loader;
        let asked = |c: &Content| match c.phases.look {
            Look::Library(r) | Look::Asked(r, _) => r == request,
            _ => false,
        };
        let mut tiles = self.tiles.iter_mut().enumerate();
        let tile = tiles.find_map(|(i, t)| Some((i, t.content_mut().filter(|c| asked(c))?)));
        let Some((tile, content)) = tile else {
            // The tile shows something else now.
            return;
        };
        let look = std::mem::replace(&mut content.phases.look, Look::Done);
        match (answer, look) {
            (Answer::Library(Ok(all)), _) => {
                let rows = all.iter().map(|a| (a.0.clone(), a.1.len())).collect();
                let entries: Vec<_> = all.into_iter().flat_map(|a| a.1).collect();
                let frames = entries.iter().map(|e| e.source.clone()).collect();
                content.phases.look = Look::Headers(Candidate {
                    series: Arc::new(loader.open(frames)),
                    entries,
                    rows,
                });
            }
            (Answer::Library(Err(e)), _) => {
                self.problem = Some(format!("The other phases cannot be read: {e}"));
            }
            (Answer::Found(found), Look::Asked(_, candidate)) => {
                let time = found.and_then(|phases| {
                    // One image that changes: scrolling goes through the phases already.
                    if phases.slices() < 2 {
                        return Err(PhaseError::OnePhase);
                    }
                    let rows = rows_of(&phases, &candidate).ok_or(PhaseError::Unknown)?;
                    Ok(InTime::new(phases, &candidate.entries, rows))
                });
                match time {
                    Ok(time) => {
                        content.begin_time(time, &candidate, loader);
                        if tile == self.active && self.extra.is_none() {
                            self.extra = Some(Panel::Phases);
                        }
                    }
                    Err(why) => {
                        if content.phase().is_some() {
                            content.end_time(loader);
                        }
                        let told =
                            !matches!(why, PhaseError::OnePhase | PhaseError::NoPosition { .. });
                        content.phases.refused = told.then(|| why.to_string());
                    }
                }
            }
            _ => {}
        }
    }

    // Commands

    /// Another phase in the active tile. When all are side by side, the tile that shows it
    /// becomes the active one.
    pub fn show_phase(&mut self, phase: usize, loader: &FrameLoader) {
        let Some(content) = self.active_mut() else {
            return;
        };
        if !content.held {
            content.stop_phases();
            content.go_to_phase(phase, loader);
            return;
        }
        let Some(count) = content.phase_count() else {
            return;
        };
        let held = |t: &Tile| t.content().filter(|c| c.held).and_then(Content::phase);
        let places: Vec<usize> = (0..self.tiles.len())
            .filter(|i| held(&self.tiles[*i]).is_some())
            .collect();
        let shows = |i: &&usize| held(&self.tiles[**i]) == Some(phase);
        if let Some(tile) = places.iter().find(shows).copied() {
            self.activate(tile);
            return;
        }
        // The whole row of them moves.
        let first = held(&self.tiles[places[0]]).unwrap_or(0);
        let last = (count - 1).min(phase);
        let new = if last < first {
            last
        } else {
            (last + 1).saturating_sub(places.len())
        };
        for (k, i) in places.iter().enumerate() {
            if let Some(content) = self.tiles[*i].content_mut() {
                content.go_to_phase((new + k).min(count - 1), loader);
                content.changed.phase = false;
            }
        }
        let shows = |i: &&usize| held(&self.tiles[**i]) == Some(last);
        if let Some(tile) = places.iter().find(shows).copied() {
            self.activate(tile);
        }
    }

    /// After the last one comes the first, as in Horos.
    pub fn step_phase(&mut self, forward: bool, loader: &FrameLoader) {
        let place = |c: &Content| Some((c.phase()?, c.phase_count()?));
        if let Some((now, count)) = self.active().and_then(place) {
            let by = if forward { 1 } else { count - 1 };
            self.show_phase((now + by) % count, loader);
        }
    }

    pub fn toggle_phases(&mut self, ctx: &Context, usual: f64) {
        let now = clock(ctx);
        if let Some(content) = self.active_mut() {
            if content.plays_phases() {
                content.stop_phases();
            } else {
                content.play_phases(now, usual);
            }
        }
    }

    pub fn toggle_one_row(&mut self, services: Services) {
        if self.active().is_some_and(|c| c.held) {
            self.toggle_all_phases(services);
        }
        if let Some(content) = self.active_mut() {
            content.set_one_row(!content.one_row, services.loader);
        }
    }

    /// A tile for each phase, or what was there before.
    pub fn toggle_all_phases(&mut self, services: Services) {
        match self.active() {
            Some(content) if content.held => self.one_phase(services),
            Some(content) if content.phase().is_some() => self.all_phases(services),
            _ => {}
        }
    }

    fn all_phases(&mut self, services: Services) {
        let before = self.save();
        let size = self.own.size();
        let Some(content) = self.active_mut() else {
            return;
        };
        content.stop();
        content.stop_phases();
        let (Some(now), Some(count)) = (content.phase(), content.phase_count()) else {
            return;
        };
        let mut kept = content.keep();
        // One window for all, so that a change in brightness is one of the tissue.
        let window = content.viewport.windowing().map(WindowChoice::Fixed);
        (kept.source, kept.grid, kept.first, kept.over) = (None, Grid::default(), 0, None);
        let slice = content.slice();
        let own = content.row.clone();
        let images = content.key_images.clone();
        let Some(time) = images.time().cloned() else {
            return;
        };
        let [rows, columns] = grid_for(count, [size.x, size.y]);
        let shown = count.min(MOST_TILES).min((rows * columns) as usize);
        let first = now.saturating_sub(shown - 1);
        let mut tiles = Vec::new();
        for phase in first..first + shown {
            let mut images = images.clone();
            images.set_phase(Some(phase));
            let row = time.row(phase).unwrap_or(&own).clone();
            let mut content = Content::with(row, images, services.loader);
            content.held = true;
            content.restore(&kept, services.loader);
            if let Some(window) = window {
                content
                    .viewport
                    .apply_unrecorded(Command::SetWindow(window));
            }
            let is_it = |i: &usize| {
                let entry = content.key_images.entry(*i);
                entry.and_then(|e| time.place(e)).map(|p| p[1]) == slice
            };
            if let Some(at) = (0..content.viewport.frame_count()).find(is_it) {
                content.go_to(at);
            }
            content.changed = Changed::NOTHING;
            tiles.push(Tile::Open(Box::new(content)));
        }
        tiles.resize_with((rows * columns) as usize, Tile::default);
        self.grid = Grid::new(rows, columns);
        self.tiles = tiles;
        self.active = now - first;
        self.enlarged = None;
        self.laid_out = true;
        self.hung.shown_as_saved();
        self.hung.keeps_empty = true;
        self.before_phases = Some(before);
    }

    fn one_phase(&mut self, services: Services) {
        let Some(content) = self.active() else {
            return;
        };
        let (mut kept, series) = (content.keep(), content.row.id);
        kept.held = false;
        let Some(before) = self.before_phases.take() else {
            // It was like this when the program started.
            self.set_layout(1, 1, services);
            if let Some(content) = self.active_mut() {
                content.held = false;
            }
            return;
        };
        self.saved = Some(before);
        self.show_saved(services);
        let old = match &self.tiles[self.active] {
            Tile::Waiting(request, _) => {
                let old = self.before.iter().position(|b| b.0 == *request);
                old.map(|i| self.before.swap_remove(i).1)
            }
            _ => None,
        };
        if let Some(old) = old {
            (kept.over, kept.grid) = (old.over, old.grid);
        }
        self.show_series(self.active, series, services);
        if let Tile::Waiting(request, _) = &self.tiles[self.active] {
            self.before.push((*request, kept));
        }
    }

    // Controls

    /// The pill above the dock.
    pub(super) fn phase_group(&mut self, ui: &mut Ui, height: f32, cx: &mut ViewContext) {
        let Some(content) = self.active() else {
            return;
        };
        let (Some(phase), Some(count)) = (content.phase(), content.phase_count()) else {
            return;
        };
        let (plays, held) = (content.plays_phases(), content.held);
        let label = content.phase_label().unwrap_or_default();
        let usual = cx.settings.cine_rate;
        let glyph = if plays { Glyph::Stop } else { Glyph::Play };
        let hint = if plays {
            "Stop the phases"
        } else {
            "Play the phases"
        };
        ui.add_enabled_ui(!held, |ui| {
            if plain(ui, height, glyph, plays, hint, "").clicked() {
                self.toggle_phases(ui.ctx(), usual);
            }
        });
        let mut number = phase + 1;
        let narrow = ui.ctx().content_rect().width() < 900.0;
        ui.spacing_mut().slider_width = if narrow { 90.0 } else { 160.0 };
        let slider = Slider::new(&mut number, 1..=count).show_value(false);
        let slider = ui.add(slider);
        let enabled = ui.is_enabled();
        slider
            .widget_info(|| eframe::egui::WidgetInfo::slider(enabled, (phase + 1) as f64, "Phase"));
        let hint = "Phase (Ctrl+Up, Ctrl+Down)";
        if slider.on_hover_text(hint).changed() && number != phase + 1 {
            self.show_phase(number - 1, cx.services.loader);
        }
        ui.add_space(4.0);
        ui.label(label);
        ui.add_space(8.0);
        if !held {
            self.phase_rate(ui, cx);
        }
        let (word, hint) = if held {
            ("One phase", "Show one phase again")
        } else {
            ("Side by side", "All phases side by side")
        };
        if word_button(ui, height, word, hint).clicked() {
            self.toggle_all_phases(cx.services);
        }
        let hint = "All images of the series in one row, without phases";
        if !held && word_button(ui, height, "One row", hint).clicked() {
            self.toggle_one_row(cx.services);
        }
    }

    fn phase_rate(&mut self, ui: &mut Ui, cx: &mut ViewContext) {
        let (now, usual) = (clock(ui.ctx()), cx.settings.cine_rate);
        let Some(player) = self.active_mut().and_then(|c| c.phase_player(usual)) else {
            return;
        };
        let mut rate = player.cine.rate();
        let field = DragValue::new(&mut rate)
            .range(Cine::MIN_RATE..=MAX_RATE)
            .max_decimals(1)
            .speed(0.2)
            .suffix(" /s");
        if ui.add(field).on_hover_text("Phases per second").changed() {
            player.set_rate(rate, now);
            cx.settings.cine_rate = rate;
            cx.requests.push(ViewRequest::SaveSettings);
        }
    }

    /// In the menu with all tools.
    pub(super) fn phase_tools(&mut self, ui: &mut Ui, cx: &mut ViewContext) {
        bar::group(ui, "4D Player", |ui| {
            if self.has_phases() {
                ui.horizontal(|ui| self.phase_group(ui, 28.0, cx));
            } else {
                self.phase_entries(ui, cx);
            }
        });
    }

    pub(super) fn phase_entries(&mut self, ui: &mut Ui, cx: &mut ViewContext) {
        use super::menu::entry;
        let active = self.active();
        let refused = active.and_then(|c| c.phases.refused.clone());
        let mut one_row = active.is_some_and(|c| c.one_row);
        let (plays, held) = active.map_or((false, false), |c| (c.plays_phases(), c.held));
        let any = self.has_phases();
        ui.add_enabled_ui(any, |ui| {
            if entry(ui, "Next Phase", "phase.next") {
                self.step_phase(true, cx.services.loader);
            }
            if entry(ui, "Previous Phase", "phase.before") {
                self.step_phase(false, cx.services.loader);
            }
            let text = if plays { "Stop Phases" } else { "Play Phases" };
            ui.add_enabled_ui(!held, |ui| {
                if entry(ui, text, "phase.play") {
                    self.toggle_phases(ui.ctx(), cx.settings.cine_rate);
                }
            });
            let text = if held {
                "One Phase"
            } else {
                "All Phases Side by Side"
            };
            if entry(ui, text, "phase.all") {
                self.toggle_all_phases(cx.services);
                ui.close();
            }
        });
        ui.add_enabled_ui(any || one_row, |ui| {
            if ui.checkbox(&mut one_row, "All Images in One Row").clicked() {
                self.toggle_one_row(cx.services);
            }
        });
        if let Some(why) = refused.filter(|_| !any) {
            ui.label(format!("No phases: {why}"));
        }
    }
}

/// The library's series of each phase, or none for one series. `None` when what it has apart
/// are no phases.
fn rows_of(phases: &Phases, candidate: &Candidate) -> Option<Vec<SeriesRow>> {
    if candidate.rows.is_empty() {
        return Some(Vec::new());
    }
    let mut from = Vec::new();
    for (row, images) in &candidate.rows {
        from.extend(std::iter::repeat_n(row, *images));
    }
    let row = |phase: usize| {
        let mut rows = phases.images(phase).iter().map(|i| from.get(*i).copied());
        let first = rows.next()??;
        rows.all(|r| r.is_some_and(|r| r.id == first.id))
            .then(|| first.clone())
    };
    (0..phases.count()).map(row).collect()
}

#[cfg(test)]
mod tests {
    use super::grid_for;

    #[test]
    fn the_images_get_as_large_as_they_can() {
        let wide = [1600.0, 800.0];
        for (count, grid) in [(2, [1, 2]), (4, [2, 2]), (8, [2, 4]), (16, [3, 6])] {
            assert_eq!(grid_for(count, wide), grid, "{count}");
        }
        assert_eq!(grid_for(3, [600.0, 1500.0]), [3, 1]);
        // More than there are places for.
        assert_eq!(grid_for(60, wide), grid_for(16, wide));
    }
}
