//! An open study: tools, series and image tiles. Lives in a tab or in its own window.

mod gpu;
mod tile;

pub use gpu::{Gfx, display, without_gaps};
pub use tile::{Content, State, Tile};

use crate::browser::{date, series_card};
use crate::settings::Settings;
use crate::tasks::{Bus, Message, Tasks, Thumbnails};
use crate::theme::{self, Icon};
use eframe::egui::{self, Align, Key, Layout, Modifiers, Stroke, Ui, pos2, vec2};
use std::f64::consts::FRAC_PI_2;
use std::sync::Arc;
use tile::TileInput;
use viewer_engine::{Command, FrameLoader, Grid, Rect as Area, WindowChoice, WindowPreset, Zoom};
use viewer_library::{Library, SeriesId, SeriesRow, StudyId, StudyRow, display_name};
use viewer_types::FrameRef;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ViewId(pub u32);

/// What only the application can do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ViewRequest {
    TearOff,
    Dock,
    Close,
    SaveSettings,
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
    places: Vec<[u32; 4]>,
    active: usize,
    error: Option<String>,
    requests: u64,
    /// Drawn in this frame.
    drawn: bool,
}

/// What a view needs from the application to draw itself.
pub struct ViewContext<'a> {
    pub gfx: Option<&'a Arc<Gfx>>,
    pub library: &'a Library,
    pub tasks: &'a Tasks,
    pub thumbnails: &'a mut Thumbnails,
    pub settings: &'a mut Settings,
    pub own_window: bool,
    /// Keys go to one view per window.
    pub keys: bool,
}

pub const LAYOUTS: [(u32, u32); 3] = [(1, 1), (1, 2), (2, 2)];
const TILE_GAP: f64 = 2.0;

impl StudyView {
    pub fn open(
        id: ViewId,
        study: StudyId,
        start: Option<SeriesId>,
        library: &Library,
        tasks: &Tasks,
    ) -> Self {
        let library = library.clone();
        tasks.query(move |bus: &Bus| {
            let read = || -> Result<_, viewer_library::Error> {
                let row = library.study(study)?;
                let row = row.ok_or(viewer_library::Error::NotFound("study"))?;
                Ok((row, library.series(study)?))
            };
            bus.send(Message::Opened(
                id,
                read().map(Box::new).map_err(|e| e.to_string()),
            ));
            // Only a note for sorting; nothing is lost when it fails.
            let _ = library.mark_opened(study);
        });
        Self {
            id,
            study,
            row: None,
            series: Vec::new(),
            start,
            grid: Grid::new(1, 1),
            tiles: vec![Tile::Empty],
            places: Vec::new(),
            active: 0,
            error: None,
            requests: 0,
            drawn: false,
        }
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

    pub fn opened(
        &mut self,
        result: Result<Box<(StudyRow, Vec<SeriesRow>)>, String>,
        library: &Library,
        tasks: &Tasks,
    ) {
        match result {
            Ok(study) => {
                let (row, series) = *study;
                self.row = Some(row);
                self.series = series;
                let known = |id: &SeriesId| self.series.iter().any(|s| s.id == *id);
                if let Some(first) = self.start.take().filter(known) {
                    self.show_series(0, first, library, tasks);
                }
                self.fill_tiles(library, tasks);
            }
            Err(e) => self.error = Some(e),
        }
    }

    pub fn frames_arrived(
        &mut self,
        request: u64,
        frames: Result<Vec<FrameRef>, String>,
        loader: &FrameLoader,
    ) {
        for tile in &mut self.tiles {
            if let Tile::Waiting(id, row) = tile
                && *id == request
            {
                let row = row.clone();
                *tile = match frames {
                    Ok(frames) if frames.is_empty() => {
                        Tile::Failed(row, "It has no images.".into())
                    }
                    Ok(frames) => Tile::Open(Box::new(Content::new(row, frames, loader))),
                    Err(e) => Tile::Failed(row, e),
                };
                return;
            }
        }
    }

    // Commands, used by the widgets, the tests and `--flow`.

    pub fn show_series(&mut self, tile: usize, id: SeriesId, library: &Library, tasks: &Tasks) {
        let Some(row) = self.series.iter().find(|s| s.id == id && s.frame_count > 0) else {
            return;
        };
        let Some(place) = self.tiles.get_mut(tile) else {
            return;
        };
        self.requests += 1;
        *place = Tile::Waiting(self.requests, row.clone());
        let (view, request, library) = (self.id, self.requests, library.clone());
        tasks.query(move |bus: &Bus| {
            let frames = library.frames(id).map_err(|e| e.to_string());
            bus.send(Message::Frames(view, request, frames));
        });
    }

    pub fn set_layout(&mut self, rows: u32, columns: u32, library: &Library, tasks: &Tasks) {
        let grid = Grid::new(rows, columns);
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
        self.fill_tiles(library, tasks);
    }

    /// Puts series that are not visible yet into empty tiles.
    fn fill_tiles(&mut self, library: &Library, tasks: &Tasks) {
        for i in 0..self.tiles.len() {
            if self.tiles[i].series().is_none() {
                let shown: Vec<_> = self.tiles.iter().filter_map(Tile::series).collect();
                let next = self
                    .series
                    .iter()
                    .find(|s| s.frame_count > 0 && !shown.contains(&s.id));
                if let Some(id) = next.map(|s| s.id) {
                    self.show_series(i, id, library, tasks);
                }
            }
        }
    }

    pub fn activate(&mut self, tile: usize) {
        if tile < self.tiles.len() {
            self.active = tile;
        }
    }

    /// Changes the active tile.
    pub fn apply(&mut self, command: Command) {
        if let Some(content) = self.active_mut() {
            content.apply(command);
        }
    }

    pub fn apply_to_all(&mut self, command: &Command) {
        for content in self.tiles.iter_mut().filter_map(Tile::content_mut) {
            content.apply(command.clone());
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

    /// Left, top, width and height of each tile in screen pixels, when it was last drawn.
    pub fn places(&self) -> &[[u32; 4]] {
        &self.places
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// Everything that can be shown is on screen.
    pub fn settled(&self) -> bool {
        self.error.is_some() || (self.row.is_some() && self.tiles.iter().all(Tile::settled))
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

    pub fn ui(&mut self, ui: &mut Ui, cx: &mut ViewContext) -> Option<ViewRequest> {
        self.drawn = true;
        let salt = ("view", self.id);
        if cx.keys && !ui.ctx().egui_wants_keyboard_input() {
            self.keys(ui);
        }
        let mut request = egui::Panel::top(ui.scope_id().with((salt, "tools")))
            .frame(theme::bar(cx.own_window))
            .show_separator_line(true)
            .show(ui, |ui| self.tools(ui, cx))
            .inner;
        egui::Panel::left(ui.scope_id().with((salt, "series")))
            .frame(theme::well().inner_margin(6))
            .exact_size(theme::CARD.x + 26.0)
            .resizable(false)
            .show(ui, |ui| self.series_list(ui, cx));
        egui::CentralPanel::no_frame().show(ui, |ui| {
            if let Some(error) = &self.error {
                let rect = ui.max_rect();
                theme::notice(ui, rect, "The study cannot be opened", error, theme::ERROR);
                return;
            }
            self.tile_grid(ui, cx);
        });
        if self.error.is_some() && request.is_none() && ui.input(|i| i.key_pressed(Key::Escape)) {
            request = Some(ViewRequest::Close);
        }
        request
    }

    fn tools(&mut self, ui: &mut Ui, cx: &mut ViewContext) -> Option<ViewRequest> {
        let mut request = None;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            for (rows, columns) in LAYOUTS {
                let on = self.grid == Grid::new(rows, columns);
                let hint = format!("Layout {rows} x {columns}");
                if theme::tool(ui, Icon::Grid(rows, columns), on, &hint).clicked() {
                    self.set_layout(rows, columns, cx.library, cx.tasks);
                }
            }
            theme::gap(ui);
            let inverted = self.active().is_some_and(|c| c.viewport.state().invert);
            ui.add_enabled_ui(self.active().is_some(), |ui| {
                self.window_menu(ui);
                for (icon, on, hint, command) in [
                    (Icon::Invert, inverted, "Invert (I)", Command::ToggleInvert),
                    (
                        Icon::FlipHorizontal,
                        false,
                        "Flip left to right (H)",
                        Command::FlipHorizontal,
                    ),
                    (
                        Icon::FlipVertical,
                        false,
                        "Flip top to bottom (V)",
                        Command::FlipVertical,
                    ),
                    (
                        Icon::Rotate,
                        false,
                        "Rotate clockwise",
                        Command::Rotate(FRAC_PI_2),
                    ),
                    (Icon::Fit, false, "Fit (F)", Command::SetZoom(Zoom::Fit)),
                    (
                        Icon::Actual,
                        false,
                        "One screen pixel per image pixel",
                        Command::SetZoom(Zoom::Scale(1.0)),
                    ),
                    (Icon::Reset, false, "Reset (R)", Command::Reset),
                ] {
                    if theme::tool(ui, icon, on, hint).clicked() {
                        self.apply(command);
                    }
                }
            });
            theme::gap(ui);
            let hint = "Text on images";
            if theme::tool(ui, Icon::Text, cx.settings.annotations, hint).clicked() {
                cx.settings.annotations = !cx.settings.annotations;
                request = Some(ViewRequest::SaveSettings);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                if theme::tool(ui, Icon::Close, false, "Close study").clicked() {
                    request = Some(ViewRequest::Close);
                }
                let (icon, hint, wish) = if cx.own_window {
                    (Icon::Dock, "Back to the main window", ViewRequest::Dock)
                } else {
                    (Icon::OwnWindow, "Own window", ViewRequest::TearOff)
                };
                if theme::tool(ui, icon, false, hint).clicked() {
                    request = Some(wish);
                }
            });
        });
        request
    }

    fn window_menu(&mut self, ui: &mut Ui) {
        let mut chosen = None;
        ui.menu_button("Window", |ui| {
            for (name, choice) in [
                ("As in the file", WindowChoice::Default),
                ("Full range of each image", WindowChoice::AutoRange),
            ] {
                if ui.button(name).clicked() {
                    chosen = Some(Command::SetWindow(choice));
                }
            }
            let Some(content) = self.active() else {
                return;
            };
            let from_file = content.shown().map(|(_, f)| f.header.presets.clone());
            for list in [
                WindowPreset::for_modality(&content.row.modality),
                from_file.unwrap_or_default(),
            ] {
                if list.is_empty() {
                    continue;
                }
                ui.separator();
                for p in list {
                    let text = format!("{}   {} / {}", p.name, p.center, p.width);
                    if ui.button(text).clicked() {
                        chosen = Some(Command::SetWindowValues(p.window()));
                    }
                }
            }
        });
        if let Some(command) = chosen {
            self.apply(command);
            ui.close();
        }
    }

    fn keys(&mut self, ui: &Ui) {
        let commands = [
            (Key::ArrowUp, Command::Scroll(-1)),
            (Key::ArrowLeft, Command::Scroll(-1)),
            (Key::ArrowDown, Command::Scroll(1)),
            (Key::ArrowRight, Command::Scroll(1)),
            (Key::PageUp, Command::Scroll(-10)),
            (Key::PageDown, Command::Scroll(10)),
            (Key::Home, Command::GoTo(0)),
            (Key::End, Command::GoTo(usize::MAX)),
            (Key::I, Command::ToggleInvert),
            (Key::H, Command::FlipHorizontal),
            (Key::V, Command::FlipVertical),
            (Key::F, Command::SetZoom(Zoom::Fit)),
            (Key::R, Command::Reset),
        ];
        for (key, command) in commands {
            let times = ui.input_mut(|i| i.count_and_consume_key(Modifiers::NONE, key));
            for _ in 0..times {
                self.apply(command.clone());
            }
        }
        let Some(content) = self.active_mut() else {
            return;
        };
        let redo = Modifiers::COMMAND | Modifiers::SHIFT;
        if ui
            .input_mut(|i| i.consume_key(redo, Key::Z) || i.consume_key(Modifiers::COMMAND, Key::Y))
        {
            content.viewport.redo();
        } else if ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Z)) {
            content.viewport.undo();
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
                    response.dnd_set_drag_payload(DraggedSeries(self.id, s.id));
                    if response.clicked() {
                        open = Some(s.id);
                    }
                }
            });
        if let Some(id) = open {
            self.show_series(self.active, id, cx.library, cx.tasks);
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
        let mark_active = self.tiles.len() > 1;
        self.places.clear();
        if self.tiles.len() > 1 {
            self.gaps(ui);
        }
        for (i, r) in self.grid.split(area, TILE_GAP).into_iter().enumerate() {
            self.places
                .push([r.x, r.y, r.width, r.height].map(|v| v as u32));
            let pt = |v: f64| (v / scale) as f32;
            let rect =
                egui::Rect::from_min_size(pos2(pt(r.x), pt(r.y)), vec2(pt(r.width), pt(r.height)));
            if rect.width() < 1.0 || rect.height() < 1.0 {
                continue;
            }
            let input = TileInput {
                gfx: cx.gfx,
                settings: cx.settings,
                active: i == self.active,
                mark_active,
            };
            let tile = &mut self.tiles[i];
            let response = ui
                .push_id(("tile", self.id, i), |ui| tile.ui(ui, rect, &input))
                .inner;
            if response.is_pointer_button_down_on() || response.clicked() {
                self.active = i;
            }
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
        if let Some((tile, series)) = dropped {
            self.active = tile;
            self.show_series(tile, series, cx.library, cx.tasks);
        }
    }
}
