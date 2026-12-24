//! One tile: a series, how it is shown, and what the mouse does to it.

use super::Settings;
use super::cell::Cell;
use super::gpu::Gfx;
use super::text::{ImageText, image_text};
use crate::theme;
use eframe::egui::{
    self, Align2, CursorIcon, PointerButton, Pos2, Rect, Response, Role, Sense, Stroke, StrokeKind,
    Ui, WidgetInfo, pos2, vec2,
};
use std::sync::Arc;
use viewer_engine::{
    Command, Focus, FrameLoader, ImageInfo, LoadedFrame, Rect as Area, Series, Tiling, ViewState,
    Viewport, Zoom, probe,
};
use viewer_library::{SeriesId, SeriesRow};
use viewer_types::FrameRef;

/// Scroll distance on a trackpad, in points, that counts as one step of a wheel.
const POINTS_PER_SLICE: f32 = 12.0;
/// Between images of one tile, in screen pixels.
const CELL_GAP: f64 = 1.0;

/// A series in a tile.
pub struct Content {
    pub row: SeriesRow,
    series: Series,
    /// Its frame is the current one, also when several images are shown.
    pub viewport: Viewport,
    tiling: Tiling,
    cells: Vec<Cell>,
    /// What the loader was last told. `None` while the tile is not visible.
    focus: Option<Focus>,
    /// Of the last step: positive, negative, or 0.
    direction: i32,
    wheel: f32,
}

/// What the image asked for is doing.
#[derive(Clone, Debug, PartialEq)]
pub enum State {
    Shown,
    Loading,
    Stalled,
    Failed(String),
}

#[derive(Default)]
pub enum Tile {
    #[default]
    Empty,
    /// The list of images is being read. The number identifies the request.
    Waiting(u64, SeriesRow),
    Failed(SeriesRow, String),
    Open(Box<Content>),
}

pub struct TileInput<'a> {
    pub gfx: Option<&'a Arc<Gfx>>,
    pub settings: &'a Settings,
    pub active: bool,
    /// Only with several tiles does the active one need a mark.
    pub mark_active: bool,
}

impl Tile {
    pub fn series(&self) -> Option<SeriesId> {
        match self {
            Self::Empty => None,
            Self::Waiting(_, row) | Self::Failed(row, _) => Some(row.id),
            Self::Open(content) => Some(content.row.id),
        }
    }

    pub fn content(&self) -> Option<&Content> {
        match self {
            Self::Open(content) => Some(content),
            _ => None,
        }
    }

    pub fn content_mut(&mut self) -> Option<&mut Content> {
        match self {
            Self::Open(content) => Some(content),
            _ => None,
        }
    }

    /// Nothing more will change without the user.
    pub fn settled(&self) -> bool {
        match self {
            Self::Empty | Self::Failed(..) => true,
            Self::Waiting(..) => false,
            Self::Open(content) => content.settled(),
        }
    }

    /// First what the mouse does to all tiles, then [`Self::draw`] for all, so that one frame
    /// shows everything that an input changes.
    pub fn input(&mut self, ui: &mut Ui, rect: Rect) -> Response {
        let response = ui.interact(rect, ui.scope_id(), Sense::click_and_drag());
        if let Self::Open(content) = self {
            content.input(ui, rect, &response);
        }
        response
    }

    pub fn draw(&mut self, ui: &mut Ui, rect: Rect, response: &Response, input: &TileInput) {
        if !matches!(self, Self::Open(_)) {
            ui.painter().rect_filled(rect, 0.0, theme::IMAGE);
        }
        match self {
            Self::Empty => {
                let text = "Drag a series here";
                theme::notice(ui, rect, text, "", theme::DIM);
            }
            Self::Waiting(..) => theme::notice(ui, rect, "Loading", "", theme::DIM),
            Self::Failed(_, reason) => {
                theme::notice(
                    ui,
                    rect,
                    "This series cannot be opened",
                    reason,
                    theme::ERROR,
                );
            }
            Self::Open(content) => content.draw(ui, rect, response, input),
        }
        if input.active && input.mark_active {
            let line = Stroke::new(1.0, theme::ACCENT);
            ui.painter()
                .rect_stroke(rect, 0.0, line, StrokeKind::Inside);
        }
    }
}

impl Content {
    pub fn new(row: SeriesRow, frames: Vec<FrameRef>, loader: &FrameLoader) -> Self {
        Self {
            viewport: Viewport::new(frames.len(), [1.0; 2]),
            series: loader.open(frames),
            row,
            tiling: Tiling::default(),
            cells: vec![Cell::default()],
            focus: None,
            direction: 0,
            wheel: 0.0,
        }
    }

    /// Shows the images in the same way as before they were read again. `last` is the image
    /// that was on screen.
    pub fn restore(&mut self, before: &Viewport, last: Option<&FrameRef>) {
        let at = |i: &usize| self.series.frame_ref(*i);
        let place = (0..self.series.len()).find(|i| last.is_some() && at(i) == last);
        let old = before.state();
        if before.frame_count() == self.viewport.frame_count() {
            self.viewport = before.clone();
        } else {
            if old.flip_h {
                self.viewport.apply(Command::FlipHorizontal);
            }
            if old.flip_v {
                self.viewport.apply(Command::FlipVertical);
            }
            for command in [
                Command::SetWindow(old.window),
                Command::SetInvert(old.invert),
                Command::SetRotation(old.rotation),
                Command::SetInterpolation(old.interpolation),
                Command::SetClut(old.clut.clone()),
                Command::SetZoom(old.zoom),
            ] {
                self.viewport.apply(command);
            }
        }
        self.apply(Command::GoTo(place.unwrap_or(old.frame)));
    }

    /// The file and frame asked for.
    pub fn source(&self) -> Option<&FrameRef> {
        self.series.frame_ref(self.viewport.state().frame)
    }

    /// Something that the user does. A step of several images is a row of them.
    pub fn apply(&mut self, command: Command) {
        let before = self.viewport.state().clone();
        let count = self.viewport.frame_count();
        let command = match command {
            Command::Scroll(by) if self.tiling.grid.cells() > 1 => {
                let by = by.saturating_mul(self.tiling.grid.columns().into());
                self.tiling.scroll(by, count);
                Command::Scroll(by)
            }
            command => command,
        };
        self.viewport.apply(command);
        self.changed_from(&before);
    }

    /// Follows up on a change of the viewport.
    fn changed_from(&mut self, before: &ViewState) {
        let (old, new) = (before.frame, self.viewport.state().frame);
        if old != new {
            self.direction = if new > old { 1 } else { -1 };
            self.tiling.show(new, self.viewport.frame_count());
            if self.focus.is_some() {
                self.aim();
            }
        }
    }

    /// Tells the loader what is visible.
    fn aim(&mut self) {
        let focus = Focus {
            first: self.tiling.first,
            count: self.tiling.grid.cells(),
            direction: self.direction,
            wrap: false,
        };
        if self.focus != Some(focus) {
            self.focus = Some(focus);
            self.series.set_focus(focus);
        }
    }

    /// The tile is not visible any more: it needs no memory, neither for decoded images nor on
    /// the graphics card.
    pub fn hide(&mut self) {
        if self.focus.take().is_some() {
            self.series.set_focus(Focus::default());
            for cell in &mut self.cells {
                cell.clear();
            }
        }
    }

    pub fn retry(&mut self) {
        for (i, _) in self.wanted() {
            self.series.retry(i);
        }
    }

    /// Frames to show, with the number of their cell.
    fn wanted(&self) -> Vec<(usize, usize)> {
        let frames = self.tiling.frames(self.viewport.frame_count());
        let cells = frames.into_iter().enumerate();
        cells.filter_map(|(cell, i)| Some((i?, cell))).collect()
    }

    /// Of the current image.
    pub fn state(&self) -> State {
        let frame = self.viewport.state().frame;
        match self.current() {
            Some(cell) => cell.state(&self.series, frame),
            None => State::Failed("the series has no images".into()),
        }
    }

    /// Nothing more will change without the user.
    pub fn settled(&self) -> bool {
        let done = |s| matches!(s, State::Shown | State::Failed(_));
        self.wanted()
            .iter()
            .all(|(i, cell)| done(self.cells[*cell].state(&self.series, *i)))
    }

    /// The cell of the current image.
    fn current(&self) -> Option<&Cell> {
        let at = self.viewport.state().frame.checked_sub(self.tiling.first)?;
        self.cells.get(at)
    }

    /// The current image, if it or an older one is on screen, and its index.
    pub fn shown(&self) -> Option<(usize, &Arc<LoadedFrame>)> {
        let shown = self.current()?.on_screen()?;
        Some((shown.index, &shown.frame))
    }

    pub fn cells(&self) -> &[Cell] {
        &self.cells
    }

    /// Puts the wanted images on screen.
    fn update(&mut self, ui: &Ui, gfx: Option<&Arc<Gfx>>) {
        self.aim();
        self.cells
            .resize_with(self.tiling.grid.cells(), Cell::default);
        let frames = self.tiling.frames(self.viewport.frame_count());
        // Images that only move to another place are not sent to the GPU again.
        for i in 0..frames.len() {
            let is_at = |cell: &Cell, frame: Option<usize>| {
                frame.is_some() && cell.on_screen().map(|o| o.index) == frame
            };
            if !is_at(&self.cells[i], frames[i])
                && let Some(from) = (0..frames.len()).find(|j| {
                    is_at(&self.cells[*j], frames[i]) && !is_at(&self.cells[*j], frames[*j])
                })
            {
                self.cells.swap(i, from);
            }
        }
        for (cell, frame) in self.cells.iter_mut().zip(&frames) {
            match frame {
                Some(frame) => cell.update(&self.series, *frame, gfx, ui),
                None => {
                    cell.clear();
                }
            }
        }
        // The window for the series comes from the current image, or from another one when that
        // cannot be shown.
        let failed = matches!(self.state(), State::Failed(_));
        let mut info = self.shown().map(|(_, frame)| ImageInfo::of(frame));
        if info.is_none() && failed && self.viewport.image().is_none() {
            let any = self.cells.iter().find_map(Cell::on_screen);
            info = any.map(|o| ImageInfo::of(&o.frame));
        }
        if let Some(info) = info.filter(|i| self.viewport.image() != Some(i)) {
            self.viewport.set_image(info);
        }
    }

    /// Places of the cells in points, and in screen pixels.
    fn places(&self, rect: Rect, scale: f64) -> Vec<(Rect, Area)> {
        let px = |v: f32| (f64::from(v) * scale).round();
        let area = Area {
            x: px(rect.left()),
            y: px(rect.top()),
            width: px(rect.width()),
            height: px(rect.height()),
        };
        let pt = |v: f64| (v / scale) as f32;
        let place = |r: Area| {
            let at = pos2(pt(r.x), pt(r.y));
            (Rect::from_min_size(at, vec2(pt(r.width), pt(r.height))), r)
        };
        let cells = self.tiling.grid.split(area, CELL_GAP);
        cells.into_iter().map(place).collect()
    }

    fn input(&mut self, ui: &Ui, rect: Rect, response: &Response) {
        let scale = f64::from(ui.pixels_per_point());
        let places = self.places(rect, scale);
        if let Some((_, first)) = places.first() {
            self.viewport
                .resize([first.width, first.height].map(|v| v.max(1.0)));
        }
        let under = |p: Pos2| places.iter().position(|(r, _)| r.contains(p));
        if self.cells.len() > 1
            && response.is_pointer_button_down_on()
            && let Some(at) = response.interact_pointer_pos().and_then(under)
            && let Some((frame, _)) = self.wanted().get(at)
        {
            self.apply(Command::GoTo(*frame));
        }
        let origin = response
            .hover_pos()
            .and_then(under)
            .map(|i| places[i].0.min);
        self.mouse(ui, origin.unwrap_or(rect.min), response, scale);
    }

    fn draw(&mut self, ui: &mut Ui, rect: Rect, response: &Response, input: &TileInput) {
        let scale = f64::from(ui.pixels_per_point());
        self.update(ui, input.gfx);
        response.widget_info(|| {
            let text = format!(
                "Image {} of {}",
                self.viewport.state().frame + 1,
                self.viewport.frame_count()
            );
            WidgetInfo::labeled(Role::Image, true, text)
        });
        let places = self.places(rect, scale);
        let current = self.viewport.state().frame.checked_sub(self.tiling.first);
        for (i, (rect, place)) in places.iter().enumerate() {
            let cell = &mut self.cells[i];
            cell.place = [place.x, place.y, place.width, place.height].map(|v| v as u32);
            #[cfg(test)]
            cell.written.clear();
            let viewport = cell.viewport(&self.viewport, [place.width, place.height]);
            let drawn = viewport
                .as_ref()
                .is_some_and(|v| cell.paint(ui, *rect, v, input.gfx));
            if !drawn {
                ui.painter().rect_filled(*rect, 0.0, theme::IMAGE);
            }
            if input.settings.annotations
                && let Some(viewport) = &viewport
            {
                self.annotate(ui, i, *rect, viewport, response, scale, input.settings);
            }
            if places.len() > 1 && current == Some(i) {
                let line = Stroke::new(1.0, theme::DIM);
                ui.painter()
                    .rect_stroke(*rect, 0.0, line, StrokeKind::Inside);
            }
        }
        self.position_mark(ui, rect);
        self.status(ui, &places, response);
    }

    /// `origin` is the corner of the image under the pointer.
    fn mouse(&mut self, ui: &Ui, origin: Pos2, response: &Response, scale: f64) {
        if response.drag_started() {
            self.viewport.begin_gesture();
        }
        let drag = response.drag_delta();
        if drag != egui::Vec2::ZERO {
            if response.dragged_by(PointerButton::Primary) {
                self.apply(Command::DragWindow {
                    dx: drag.x.into(),
                    dy: drag.y.into(),
                });
            } else if response.dragged_by(PointerButton::Secondary) {
                self.apply(Command::Pan {
                    dx: f64::from(drag.x) * scale,
                    dy: f64::from(drag.y) * scale,
                });
            }
        }
        if response.drag_stopped() {
            self.viewport.end_gesture();
        }
        if response.double_clicked() {
            self.apply(Command::SetZoom(Zoom::Fit));
        }
        if response.dragged_by(PointerButton::Secondary) {
            ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
        }
        let Some(pointer) = response.hover_pos() else {
            return;
        };
        let zoom = ui.input(|i| i.zoom_delta());
        if zoom != 1.0 {
            let anchor = (pointer - origin) * scale as f32;
            self.apply(Command::ZoomAbout {
                factor: zoom.into(),
                anchor: [anchor.x, anchor.y].map(f64::from),
            });
        }
        // Raw events, because egui smooths scrolling over several frames and one notch of a
        // mouse wheel must move exactly one slice.
        ui.input(|i| {
            for event in &i.events {
                if let egui::Event::MouseWheel {
                    unit,
                    delta,
                    modifiers,
                    ..
                } = event
                    && !modifiers.command
                    && !modifiers.ctrl
                {
                    self.wheel -= match unit {
                        egui::MouseWheelUnit::Point => delta.y / POINTS_PER_SLICE,
                        egui::MouseWheelUnit::Line => delta.y,
                        egui::MouseWheelUnit::Page => delta.y * 10.0,
                    };
                }
            }
        });
        let whole = self.wheel.trunc();
        if whole != 0.0 {
            self.wheel -= whole;
            self.apply(Command::Scroll(whole as i64));
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn annotate(
        &mut self,
        ui: &Ui,
        at: usize,
        rect: Rect,
        viewport: &Viewport,
        response: &Response,
        scale: f64,
        settings: &Settings,
    ) {
        let cell = &mut self.cells[at];
        let Some(o) = cell.on_screen() else {
            return;
        };
        let pointer = response.hover_pos().filter(|p| rect.contains(*p));
        let probe = pointer.map(|p| {
            let at = (p - rect.min) * scale as f32;
            let pixel = viewport.screen_to_pixel([at.x, at.y].map(f64::from));
            let value = pixel.and_then(|pixel| probe(&o.frame, pixel));
            value.map_or(String::new(), |v| v.to_string())
        });
        let text = ImageText {
            header: &o.frame.header,
            viewport,
            settings,
            repeated: at > 0,
            probe,
            more: Vec::new(),
            taken: Vec::new(),
            right: 0.0,
            scale,
        };
        let written = text.draw(&ui.painter().with_clip_rect(rect), rect);
        #[cfg(test)]
        cell.written.extend(written);
        #[cfg(not(test))]
        drop(written);
    }

    /// Where the image is in the series, along the right edge.
    fn position_mark(&self, ui: &Ui, rect: Rect) {
        let count = self.viewport.frame_count();
        if count < 2 {
            return;
        }
        let at = self.viewport.state().frame as f32 / (count - 1) as f32;
        let length = (rect.height() / count as f32).clamp(6.0, 60.0);
        let top = rect.top() + at * (rect.height() - length);
        let mark = Rect::from_min_size(pos2(rect.right() - 3.0, top), vec2(2.0, length));
        ui.painter().rect_filled(mark, 0.0, theme::ACCENT);
    }

    fn status(&mut self, ui: &mut Ui, places: &[(Rect, Area)], response: &Response) {
        let count = self.viewport.frame_count();
        let mut failed = false;
        for (index, cell) in self.wanted() {
            let (rect, number) = (places[cell].0, index + 1);
            match self.cells[cell].state(&self.series, index) {
                State::Shown => {}
                State::Failed(reason) => {
                    let title = format!("Image {number} of {count} cannot be shown");
                    theme::notice(ui, rect, &title, &reason, theme::ERROR);
                    failed = true;
                }
                state => {
                    let text = match state {
                        State::Stalled => "The disk does not answer",
                        _ => "Loading",
                    };
                    let at = rect.center_bottom() - vec2(0.0, 26.0);
                    image_text(
                        &ui.painter().with_clip_rect(rect),
                        at,
                        Align2::CENTER_BOTTOM,
                        format!("{text}: image {number} of {count}"),
                        12.0,
                        theme::WARN,
                    );
                }
            }
        }
        if failed {
            response.context_menu(|ui| {
                if ui.button("Try again").clicked() {
                    self.retry();
                    ui.close();
                }
            });
        }
    }
}
