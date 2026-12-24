//! An open study: tools, series and image tiles. Lives in a tab or in its own window.

mod cell;
mod check;
mod cine;
mod gpu;
#[cfg(test)]
mod gpu_tests;
mod icons;
mod key_images;
mod keys;
mod link;
mod pair;
#[cfg(test)]
mod pair_tests;
mod session;
mod settings;
#[cfg(test)]
mod tests;
mod text;
mod tile;
mod toolbar;

pub use check::TileRecord;
pub use gpu::Gfx;
pub use pair::{Pair, Partner, SavedPair};
pub use session::SavedView;
pub use settings::Settings;
pub use tile::{Content, Kept, State, Tile};

use crate::browser::{CARD, Thumbnails, date, series_card};
use crate::feature;
use crate::tasks::{Bus, Message, Services};
use crate::theme;
use eframe::egui::{self, Key, Stroke, Ui, pos2, vec2};
use key_images::{KeyChange, KeyImages};
use std::sync::Arc;
use tile::TileInput;
use toolbar::settings_menu;
use viewer_engine::{
    Command, CursorHit, Grid, HangingProtocol, Rect as Area, Refusal, SeriesSummary, StudySummary,
    Zoom, hang, select_protocol,
};
use viewer_library::{FrameEntry, SeriesId, SeriesRow, StudyId, StudyRow, display_name};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ViewId(pub u32);

/// What only the application can do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ViewRequest {
    TearOff,
    Dock,
    Close,
    /// Something in the library is different now, so the study list reads it again.
    LibraryChanged,
    SaveSettings,
    /// The window with this view covers the screen, and the main window shows nothing else.
    FullScreen(bool),
    /// Opens the study beside this one and links them.
    OpenBeside(StudyId),
    /// With another open study.
    Link(ViewId),
    /// Both studies of the pair next to each other in the main window.
    Beside,
    EndLink,
}

/// Results of work on other threads. The numbers tell whether somebody still waits for them.
pub enum Answer {
    Study(u64, Result<Box<(StudyRow, Vec<SeriesRow>)>, String>),
    /// Images for a tile.
    Frames(u64, Result<Vec<FrameEntry>, String>),
    /// A mark was written, or not.
    KeyImage(KeyChange, Result<(), String>),
    /// Studies that can be compared with this one.
    Earlier(u64, Result<Vec<StudyRow>, String>),
}

/// Dragged from the list of series onto a tile.
#[derive(Clone, Copy)]
struct DraggedSeries(ViewId, SeriesId);

pub struct StudyView {
    pub id: ViewId,
    pub study: StudyId,
    row: Option<StudyRow>,
    series: Vec<SeriesRow>,
    /// Series to show first.
    start: Option<SeriesId>,
    grid: Grid,
    tiles: Vec<Tile>,
    active: usize,
    /// The only tile that is shown, until it goes back to its place.
    enlarged: Option<usize>,
    /// The layout was chosen, so none is made for the kind of study.
    laid_out: bool,
    /// Something could not be saved.
    problem: Option<String>,
    /// The list of keys is open.
    help: bool,
    /// How new tiles draw pixels.
    smooth: bool,
    /// To be told to the application.
    library_changed: bool,
    error: Option<String>,
    requests: u64,
    /// The request for the study and its series whose answer counts.
    reading: Option<u64>,
    /// How series that are read again were shown, by request.
    before: Vec<(u64, Kept)>,
    /// To be shown when the study has been read.
    saved: Option<SavedView>,
    /// Drawn in this frame.
    drawn: bool,
    pairing: pair::Pairing,
}

/// What a view needs from the application to draw itself.
pub struct ViewContext<'a> {
    pub gfx: Option<&'a Arc<Gfx>>,
    pub services: Services<'a>,
    pub thumbnails: &'a mut Thumbnails,
    pub settings: &'a mut Settings,
    pub own_window: bool,
    /// Keys go to one view per window.
    pub keys: bool,
    pub full_screen: bool,
    /// The study that is compared with this one.
    pub pair: Option<Partner<'a>>,
    /// The other open studies and their titles.
    pub others: Vec<(ViewId, String)>,
    /// For the application.
    pub requests: Vec<ViewRequest>,
}

pub const LAYOUTS: [(u32, u32); 3] = [(1, 1), (1, 2), (2, 2)];
const TILE_GAP: f64 = 2.0;

impl StudyView {
    pub fn open(id: ViewId, study: StudyId, start: Option<SeriesId>, services: Services) -> Self {
        let mut view = Self {
            id,
            study,
            row: None,
            series: Vec::new(),
            start,
            grid: Grid::new(1, 1),
            tiles: vec![Tile::Empty],
            active: 0,
            enlarged: None,
            laid_out: false,
            problem: None,
            help: false,
            smooth: true,
            library_changed: false,
            error: None,
            requests: 0,
            reading: None,
            before: Vec::new(),
            saved: None,
            drawn: false,
            pairing: pair::Pairing::default(),
        };
        view.read(services);
        let library = services.library.clone();
        services.tasks.query(move |_| {
            // Only a note for sorting; nothing is lost when it fails.
            let _ = library.mark_opened(study);
        });
        view
    }

    /// Reads the study and its series, again when its files or data have changed.
    pub fn read(&mut self, services: Services) {
        self.requests += 1;
        self.reading = Some(self.requests);
        let library = services.library.clone();
        let (view, request, study) = (self.id, self.requests, self.study);
        services.tasks.query(move |bus: &Bus| {
            let read = || -> Result<_, viewer_library::Error> {
                let row = library.study(study)?;
                let row = row.ok_or(viewer_library::Error::NotFound("study"))?;
                Ok((row, library.series(study)?))
            };
            let result = read().map(Box::new).map_err(|e| e.to_string());
            bus.send(Message::View(view, Answer::Study(request, result)));
        });
    }

    /// For the tab. It names the patient, so it must not be used as a window title.
    pub fn title(&self) -> String {
        let Some(row) = &self.row else {
            return "Study".into();
        };
        let name = display_name(&row.patient_name);
        let about = format!("{} {}", row.modalities.join(" "), date(&row.study_date));
        match (name.trim(), about.trim()) {
            ("", "") => "Unnamed study".into(),
            ("", text) | (text, "") => text.into(),
            (name, about) => format!("{name}  {about}"),
        }
    }

    // Results

    pub fn receive(&mut self, answer: Answer, services: Services) {
        match answer {
            Answer::Study(request, result) if self.reading == Some(request) => {
                self.reading = None;
                self.study_arrived(result, services);
            }
            // Asked for once more since then.
            Answer::Study(..) => {}
            Answer::Frames(request, frames) => self.frames_arrived(request, frames, services),
            Answer::KeyImage(change, result) => self.key_written(change, result),
            Answer::Earlier(request, rows) => self.pairing.earlier_arrived(request, rows),
        }
    }

    fn study_arrived(
        &mut self,
        result: Result<Box<(StudyRow, Vec<SeriesRow>)>, String>,
        services: Services,
    ) {
        match result {
            Ok(study) => {
                let (row, series) = *study;
                self.row = Some(row);
                self.series = series;
                self.error = None;
                self.read_tiles_again(services);
                if self.show_saved(services) {
                    return;
                }
                let known = |id: &SeriesId| self.series.iter().any(|s| s.id == *id);
                if let Some(first) = self.start.take().filter(known) {
                    self.show_series(0, first, services);
                } else if !std::mem::replace(&mut self.laid_out, true) {
                    self.hang(services);
                }
                self.fill_tiles(services);
            }
            Err(e) => self.error = Some(e),
        }
    }

    /// The layout and the first series for this kind of study.
    fn hang(&mut self, services: Services) {
        let Some(row) = &self.row else {
            return;
        };
        let study = StudySummary {
            modalities: row.modalities.clone(),
            description: Some(row.description.clone()),
        };
        let summary = |s: &SeriesRow| SeriesSummary {
            number: s.series_number,
            description: Some(s.description.clone()),
            modality: Some(s.modality.clone()),
            plane: None,
            frames: s.frame_count as usize,
        };
        let with_images = self.series.iter().filter(|s| s.frame_count > 0);
        let (ids, series): (Vec<_>, Vec<_>) = with_images.map(|s| (s.id, summary(s))).unzip();
        let protocols = HangingProtocol::defaults();
        let Some(protocol) = select_protocol(&protocols, &study).filter(|_| !ids.is_empty()) else {
            return;
        };
        // About the shape of the area beside the list of series on usual displays.
        let hanging = hang(protocol, &series, 1.6);
        self.grid = hanging.grid;
        self.tiles.clear();
        self.tiles.resize_with(self.grid.cells(), Tile::default);
        self.active = 0;
        for (i, place) in hanging.viewports.iter().enumerate() {
            if let Some(id) = place.series.and_then(|s| ids.get(s)) {
                self.show_series(i, *id, services);
            }
        }
    }

    /// Tiles whose series is gone become empty. The others show their images as before.
    fn read_tiles_again(&mut self, services: Services) {
        self.before.clear();
        let mut again = Vec::new();
        for (i, tile) in self.tiles.iter_mut().enumerate() {
            let Some(id) = tile.series() else {
                continue;
            };
            let shown = tile.content().map(Content::keep);
            // Closes the series, so that its images can be forgotten.
            *tile = Tile::Empty;
            again.push((i, id, shown));
        }
        if again.is_empty() {
            return;
        }
        // A file may have another content than before.
        services.loader.forget_closed();
        for (i, id, shown) in again {
            self.show_series(i, id, services);
            if let (Some(kept), Some(Tile::Waiting(request, _))) = (shown, self.tiles.get(i)) {
                self.before.push((*request, kept));
            }
        }
    }

    fn frames_arrived(
        &mut self,
        request: u64,
        entries: Result<Vec<FrameEntry>, String>,
        services: Services,
    ) {
        let before = self.before.iter().position(|b| b.0 == request);
        let before = before.map(|i| self.before.swap_remove(i));
        for tile in &mut self.tiles {
            if let Tile::Waiting(id, row) = tile
                && *id == request
            {
                let row = row.clone();
                *tile = match entries {
                    Ok(entries) if entries.is_empty() => {
                        Tile::Failed(row, "It has no images.".into())
                    }
                    Ok(entries) => {
                        let only = before.as_ref().is_some_and(|b| b.1.only_keys);
                        let images = KeyImages::new(entries, only);
                        let mut content = Content::with(row, images, services.loader);
                        content.set_smooth(self.smooth);
                        if let Some((_, kept)) = before {
                            content.restore(&kept);
                        }
                        Tile::Open(Box::new(content))
                    }
                    Err(e) => Tile::Failed(row, e),
                };
                return;
            }
        }
    }

    // Commands, used by the widgets, the tests and `--flow`.

    pub fn show_series(&mut self, tile: usize, id: SeriesId, services: Services) {
        let Some(row) = self.series.iter().find(|s| s.id == id && s.frame_count > 0) else {
            return;
        };
        let Some(place) = self.tiles.get_mut(tile) else {
            return;
        };
        self.requests += 1;
        *place = Tile::Waiting(self.requests, row.clone());
        let (view, request, library) = (self.id, self.requests, services.library.clone());
        services.tasks.query(move |bus: &Bus| {
            let frames = library.frame_entries(id).map_err(|e| e.to_string());
            bus.send(Message::View(view, Answer::Frames(request, frames)));
        });
    }

    pub fn set_layout(&mut self, rows: u32, columns: u32, services: Services) {
        let grid = Grid::new(rows, columns);
        self.laid_out = true;
        self.enlarged = None;
        if grid == self.grid {
            return;
        }
        // The active tile stays when there are fewer.
        if self.active >= grid.cells() {
            self.tiles.swap(0, self.active);
            self.active = 0;
        }
        self.grid = grid;
        self.tiles.resize_with(grid.cells(), Tile::default);
        self.fill_tiles(services);
    }

    /// Puts series that are not visible yet into empty tiles.
    fn fill_tiles(&mut self, services: Services) {
        for i in 0..self.tiles.len() {
            if self.tiles[i].series().is_none() {
                let shown: Vec<_> = self.tiles.iter().filter_map(Tile::series).collect();
                let next = self
                    .series
                    .iter()
                    .find(|s| s.frame_count > 0 && !shown.contains(&s.id));
                if let Some(id) = next.map(|s| s.id) {
                    self.show_series(i, id, services);
                }
            }
        }
    }

    pub fn activate(&mut self, tile: usize) {
        if tile < self.tiles.len() {
            self.active = tile;
            self.enlarged = self.enlarged.map(|_| tile);
        }
    }

    fn set_smooth(&mut self, on: bool) {
        self.smooth = on;
        for content in self.tiles.iter_mut().filter_map(Tile::content_mut) {
            content.set_smooth(on);
        }
    }

    fn toggle_smooth(&mut self, cx: &mut ViewContext) {
        let on = !self.active().map_or(self.smooth, Content::is_smooth);
        self.set_smooth(on);
        cx.settings.smooth = on;
        cx.requests.push(ViewRequest::SaveSettings);
    }

    fn undo(&mut self, back: bool) {
        match self.active_mut() {
            Some(content) if back => content.undo(),
            Some(content) => content.redo(),
            None => {}
        }
    }

    /// Images of the series side by side in the active tile.
    pub fn set_images(&mut self, rows: u32, columns: u32) {
        if let Some(content) = self.active_mut() {
            content.set_grid(Grid::new(rows, columns));
        }
    }

    /// Shows the active tile alone, or all of them again.
    pub fn toggle_enlarged(&mut self) {
        let several = self.tiles.len() > 1 && self.enlarged.is_none();
        self.enlarged = several.then_some(self.active);
    }

    fn is_visible(&self, tile: usize) -> bool {
        self.enlarged.is_none_or(|e| e == tile)
    }

    /// Changes the active tile. Others follow when they are drawn, if they are linked.
    pub fn apply(&mut self, command: Command) {
        if let Some(content) = self.active_mut() {
            content.apply(command);
        }
    }

    pub fn apply_to_all(&mut self, command: &Command) {
        for content in self.tiles.iter_mut().filter_map(Tile::content_mut) {
            content.apply_alone(command.clone());
        }
    }

    // State

    pub fn active(&self) -> Option<&Content> {
        self.tiles.get(self.active)?.content()
    }

    fn active_mut(&mut self) -> Option<&mut Content> {
        self.tiles.get_mut(self.active)?.content_mut()
    }

    pub fn tiles(&self) -> &[Tile] {
        &self.tiles
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// Everything that can be shown is on screen.
    pub fn settled(&self) -> bool {
        let read = self.row.is_some() && self.reading.is_none();
        let mut visible = self.tiles.iter().enumerate();
        let done =
            visible.all(|(i, t)| t.settled() || (!self.is_visible(i) && t.content().is_some()));
        self.error.is_some() || (read && done && self.pair_settled())
    }

    /// Call after all windows are drawn. A view behind another tab gives its memory back.
    pub fn end_frame(&mut self) {
        if !std::mem::take(&mut self.drawn) {
            for content in self.tiles.iter_mut().filter_map(Tile::content_mut) {
                content.hide();
            }
        }
    }

    // Drawing

    pub fn ui(&mut self, ui: &mut Ui, cx: &mut ViewContext) {
        self.drawn = true;
        if cx.gfx.is_some_and(|g| g.is_lost()) {
            cx.services.ask(feature::Request::DeviceLost);
        }
        if self.smooth != cx.settings.smooth {
            self.set_smooth(cx.settings.smooth);
        }
        if std::mem::take(&mut self.library_changed) {
            cx.requests.push(ViewRequest::LibraryChanged);
        }
        let salt = ("view", self.id);
        if cx.keys && !ui.ctx().egui_wants_keyboard_input() {
            self.keys(ui, cx);
        }
        egui::Panel::top(ui.scope_id().with((salt, "tools")))
            .frame(theme::bar(cx.own_window))
            .show_separator_line(true)
            .show(ui, |ui| self.tools(ui, cx));
        if cx.pair.is_some() {
            self.pair_bar(ui, cx);
        }
        if !cx.full_screen {
            egui::Panel::left(ui.scope_id().with((salt, "series")))
                .frame(theme::well().inner_margin(6))
                .exact_size(CARD.x + 26.0)
                .resizable(false)
                .show(ui, |ui| self.series_list(ui, cx));
        }
        if let Some(problem) = self.problem.clone() {
            egui::Panel::bottom(ui.scope_id().with((salt, "problem")))
                .frame(theme::bar(cx.own_window))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.colored_label(theme::ERROR, problem);
                        if theme::tool(ui, theme::Close, false, "Close message").clicked() {
                            self.problem = None;
                        }
                    });
                });
        }
        egui::CentralPanel::no_frame().show(ui, |ui| {
            if let Some(error) = &self.error {
                let rect = ui.max_rect();
                theme::notice(ui, rect, "The study cannot be opened", error, theme::ERROR);
                return;
            }
            self.tile_grid(ui, cx);
        });
        self.help_window(ui);
        if self.error.is_some() && ui.input(|i| i.key_pressed(Key::Escape)) {
            cx.requests.push(ViewRequest::Close);
        }
    }

    fn series_list(&mut self, ui: &mut Ui, cx: &mut ViewContext) {
        let mut open = None;
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for s in &self.series {
                    let on = self.tiles.iter().any(|t| t.series() == Some(s.id));
                    let response = series_card(ui, s, on, cx.thumbnails);
                    if s.frame_count == 0 {
                        continue;
                    }
                    response.context_menu(|ui| {
                        feature::series_entries(ui, cx.services, std::slice::from_ref(s));
                    });
                    response.dnd_set_drag_payload(DraggedSeries(self.id, s.id));
                    if response.clicked() {
                        open = Some(s.id);
                    }
                }
            });
        if let Some(id) = open {
            self.show_series(self.active, id, cx.services);
        }
    }

    /// Lines between the tiles. The tiles fill the rest.
    fn gaps(&self, ui: &Ui) {
        let area = ui.max_rect();
        let line = Stroke::new(3.0 * TILE_GAP as f32, theme::LINE);
        let (rows, columns) = (self.grid.rows(), self.grid.columns());
        for i in 1..columns {
            let x = area.left() + area.width() * i as f32 / columns as f32;
            ui.painter().vline(x, area.y_range(), line);
        }
        for i in 1..rows {
            let y = area.top() + area.height() * i as f32 / rows as f32;
            ui.painter().hline(area.x_range(), y, line);
        }
    }

    /// With the shift key held, all tiles show the point under the pointer.
    fn points(
        &mut self,
        ui: &Ui,
        tiles: &[(usize, egui::Rect, egui::Response)],
    ) -> Vec<Option<Result<CursorHit, Refusal>>> {
        let shift = ui.input(|i| i.modifiers.shift_only() && !i.pointer.any_down());
        let under = |t: &&(usize, egui::Rect, egui::Response)| t.2.hover_pos().is_some();
        let Some((tile, rect, response)) = tiles.iter().find(under).filter(|_| shift) else {
            return Vec::new();
        };
        let at = response.hover_pos().and_then(|pointer| {
            let content = self.tiles[*tile].content()?;
            content.point_at(pointer, *rect, ui.pixels_per_point().into())
        });
        self.show_point(*tile, at)
    }

    fn tile_grid(&mut self, ui: &mut Ui, cx: &mut ViewContext) {
        // Tiles begin and end on whole pixels, so that images are not resampled.
        let scale = f64::from(ui.pixels_per_point());
        let area = ui.max_rect();
        let px = |v: f32| (f64::from(v) * scale).round();
        let area = Area {
            x: px(area.left()),
            y: px(area.top()),
            width: px(area.right()) - px(area.left()),
            height: px(area.bottom()) - px(area.top()),
        };
        let mut dropped = None;
        let mark_active = self.tiles.len() > 1 && self.enlarged.is_none();
        let places: Vec<(usize, Area)> = match self.enlarged {
            Some(tile) => vec![(tile, area)],
            None => {
                let cells = self.grid.split(area, TILE_GAP);
                cells.into_iter().enumerate().collect()
            }
        };
        if mark_active {
            self.gaps(ui);
        }
        for i in (0..self.tiles.len()).filter(|i| !places.iter().any(|p| p.0 == *i)) {
            if let Some(content) = self.tiles[i].content_mut() {
                content.hide();
            }
        }
        let mut drawn = Vec::new();
        for (i, r) in places {
            let pt = |v: f64| (v / scale) as f32;
            let rect =
                egui::Rect::from_min_size(pos2(pt(r.x), pt(r.y)), vec2(pt(r.width), pt(r.height)));
            if rect.width() < 1.0 || rect.height() < 1.0 {
                continue;
            }
            let tile = &mut self.tiles[i];
            let response = ui
                .push_id(("tile", self.id, i), |ui| tile.input(ui, rect))
                .inner;
            if response.is_pointer_button_down_on() || response.clicked() {
                self.active = i;
                self.pairing.touched = true;
            }
            drawn.push((i, rect, response));
        }
        if drawn
            .iter()
            .any(|(_, _, response)| response.double_clicked())
        {
            if self.tiles.len() > 1 {
                self.toggle_enlarged();
                // The other tiles are drawn or left out from the next frame on.
                ui.ctx().request_repaint();
            } else {
                self.apply(Command::SetZoom(Zoom::Fit));
            }
        }
        self.tick(ui.ctx());
        // One frame shows all that follows from the input.
        self.follow(cx.settings);
        self.follow_partner(ui, cx);
        let points = self.points(ui, &drawn);
        for (i, ..) in &drawn {
            if let Some(content) = self.tiles[*i].content_mut() {
                content.update(ui, cx.gfx);
            }
        }
        for (i, rect, response) in drawn {
            let point = points.get(i).and_then(Option::as_ref);
            let mut marks = self.marks(i, point, cx.settings);
            self.partner_marks(i, &mut marks, cx);
            if let Some(content) = self.tiles[i].content_mut() {
                content.marks = marks;
            }
            let input = TileInput {
                gfx: cx.gfx,
                settings: cx.settings,
                active: i == self.active,
                mark_active,
            };
            let tile = &mut self.tiles[i];
            ui.push_id(("tile", self.id, i), |ui| {
                tile.draw(ui, rect, &response, &input);
            });
            let mine = |d: &DraggedSeries| d.0 == self.id;
            if response
                .dnd_hover_payload::<DraggedSeries>()
                .is_some_and(|d| mine(&d))
            {
                ui.painter()
                    .rect_filled(rect, 0.0, theme::ACCENT.gamma_multiply(0.25));
            }
            if let Some(d) = response.dnd_release_payload::<DraggedSeries>()
                && mine(&d)
            {
                dropped = Some((i, d.1));
            }
        }
        self.check_status(ui, cx);
        if let Some((tile, series)) = dropped {
            self.active = tile;
            self.show_series(tile, series, cx.services);
        }
    }
}
