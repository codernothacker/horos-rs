//! Below the list: small pictures of the series of the selected study, or of the images of the
//! selected series, and beside them one series in large.

use super::split::{self, divider, part};
use super::{Answer, Browser, BrowserContext, Request, View, words};
use crate::documents;
use crate::look::{self, DIM, INK, WARN, Weight};
use crate::roi::is_roi_series;
use crate::tasks::{Bus, Message, Services};
use crate::theme;
use crate::viewer::Single;
use eframe::egui::{
    self, CursorIcon, Rect, Response, Role, Sense, Stroke, StrokeKind, Ui, Vec2, WidgetInfo, pos2,
    vec2,
};
use std::time::{Duration, Instant};
use viewer_library::{FrameEntry, SeriesId, SeriesRow};

pub const CELL: Vec2 = vec2(105.0, 113.0);
const STEP: Vec2 = vec2(104.0, 112.0);
/// Two lines of the name, and one for the number of images.
const TEXTS: f32 = 34.0;
/// Room for the bar at the right of the small pictures.
const BAR: f32 = 10.0;
/// What the small pictures need besides.
const AROUND: f32 = BAR + 2.0 * split::PAD;
/// The large picture is never narrower.
const LEAST_PREVIEW: f32 = 200.0;
/// Slider below the large picture.
pub const STRIP: f32 = 26.0;
/// So long must a study be selected before its images are read, so that the keys can run
/// through the list.
const PAUSE: Duration = Duration::from_millis(120);

/// The series that is shown in large.
pub struct Large {
    row: SeriesRow,
    state: State,
}

enum State {
    Due(Instant),
    Asked,
    Arrived(Result<Vec<FrameEntry>, String>),
    Here(Vec<FrameEntry>, Box<Single>),
}

impl Browser {
    /// The series that belongs into the large picture: the one clicked last, or the first with
    /// images.
    pub fn shown_series(&self) -> Option<&SeriesRow> {
        let rows = self.preview()?;
        let fits = |s: &&SeriesRow| s.frame_count > 0 && !is_roi_series(s);
        let chosen = self.looked.and_then(|id| rows.iter().find(|s| s.id == id));
        let row = chosen.filter(fits).or_else(|| rows.iter().find(fits))?;
        (!self.deletes(row.study)).then_some(row)
    }

    /// Reads what the large picture needs. Images of a study that is not selected any more go
    /// at once.
    pub(super) fn follow_large(&mut self, services: Services) {
        // The page of a patient does not have it.
        let wanted = self.shown_series().filter(|_| self.view == View::Table);
        let Some(wanted) = wanted.cloned() else {
            self.large = None;
            return;
        };
        let same = |l: &Large| {
            let numbers = |s: &SeriesRow| (s.id, s.frame_count, s.image_count);
            numbers(&l.row) == numbers(&wanted) && l.row.representative == wanted.representative
        };
        if !self.large.as_ref().is_some_and(same) {
            self.large = Some(Large {
                row: wanted,
                state: State::Due(Instant::now()),
            });
        }
        let Some(large) = &mut self.large else {
            return;
        };
        if matches!(large.state, State::Arrived(_)) {
            let State::Arrived(entries) = std::mem::replace(&mut large.state, State::Asked) else {
                return;
            };
            let known = entries.clone().unwrap_or_default();
            let mut single = Single::new(large.row.clone(), entries, services.loader);
            if let Some((_, place)) = self.large_place.filter(|p| p.0 == large.row.id) {
                single.go_to(place);
            }
            self.large_starts = self.playing;
            large.state = State::Here(known, Box::new(single));
        }
        if let State::Due(since) = large.state {
            let passed = since.elapsed();
            if passed < PAUSE {
                let ctx = services.tasks.bus.ctx();
                ctx.request_repaint_after(PAUSE - passed);
                return;
            }
            large.state = State::Asked;
            let (library, series) = (services.library.clone(), large.row.id);
            services.tasks.query(move |bus: &Bus| {
                let entries = library.frame_entries(series).map_err(|e| e.to_string());
                bus.send(Message::Browser(Answer::Images(series, entries)));
            });
        }
    }

    pub(super) fn images_arrived(
        &mut self,
        series: SeriesId,
        entries: Result<Vec<FrameEntry>, String>,
    ) {
        if let Some(large) = &mut self.large
            && large.row.id == series
            && matches!(large.state, State::Asked)
        {
            large.state = State::Arrived(entries);
        }
    }

    /// Whether the entries of the large series are known.
    pub(super) fn large_is_read(&self) -> bool {
        let read = |l: &Large| matches!(l.state, State::Here(..));
        let none = || self.view == View::Patients || self.shown_series().is_none();
        self.large.as_ref().map_or_else(none, read)
    }

    /// Nothing in the large picture is on its way, or it is not on the screen.
    pub fn large_settled(&self) -> bool {
        let settled = |l: &Large| matches!(&l.state, State::Here(_, s) if s.settled());
        !(self.seen.0 || self.seen.1) || self.large.as_ref().is_none_or(settled)
    }

    /// Before each frame. What was not drawn in the last one gives its memory back.
    pub fn next_frame(&mut self) {
        self.seen = (false, self.seen.0);
        if !self.seen.1
            && let Some(single) = self.single()
        {
            single.hide();
        }
    }

    /// The large image from 0, and how many there are in its series.
    pub fn large_image(&mut self) -> Option<(usize, usize)> {
        self.single()?.place()
    }

    fn single(&mut self) -> Option<&mut Single> {
        match &mut self.large.as_mut()?.state {
            State::Here(_, single) => Some(single),
            _ => None,
        }
    }

    /// Small pictures at the left, the large one at the right.
    pub(super) fn lower(&mut self, ui: &mut Ui, rect: Rect, strip: bool, cx: &mut BrowserContext) {
        let edge = matrix_edge(rect, cx.settings.panes.matrix);
        let (left, right) = rect.split_left_right_at_x(edge);
        let right = right.with_min_x(right.left() + split::GAP);
        self.covered.push(split::inside(left));
        split::card(ui, left, "matrix", |ui| self.matrix(ui, cx));
        let bottom = if strip { STRIP } else { 0.0 };
        let (large, below) = right.split_top_bottom_at_y(right.bottom() - bottom);
        self.covered.push(split::inside(large));
        part(ui, large, "large", |ui| self.large_ui(ui, cx));
        if strip {
            let below = below.shrink2(vec2(8.0, 0.0));
            part(ui, below, "large-strip", |ui| self.slider(ui, cx));
        }
        let x = edge + split::GAP / 2.0;
        let line = Rect::from_x_y_ranges(x - 0.5..=x + 0.5, rect.y_range());
        let (_, d) = divider(ui, line, "Divider of small and large pictures");
        let panes = &mut cx.settings.panes;
        if d.dragged()
            && let Some(at) = d.interact_pointer_pos()
        {
            panes.matrix = at.x - rect.left();
        }
        if d.double_clicked() {
            panes.matrix = split::Panes::default().matrix;
        }
        if d.drag_stopped() || d.double_clicked() {
            panes.matrix = matrix_edge(rect, panes.matrix) - rect.left();
            cx.requests.push(Request::SaveSettings);
        }
    }

    fn matrix(&mut self, ui: &mut Ui, cx: &mut BrowserContext) {
        let rect = ui.max_rect();
        let rows = match &self.preview {
            Some((_, Ok(rows))) => rows.clone(),
            Some((_, Err(e))) => {
                let title = "The series cannot be read";
                theme::notice(ui, rect, title, e, theme::ERROR);
                return;
            }
            None if self.selection.focus().is_some() => return,
            None => {
                let text = "Select one study to see its series";
                theme::notice(ui, rect, text, "", theme::DIM);
                return;
            }
        };
        let columns = (((rect.width() - BAR + 1.0) / STEP.x) as usize).max(1);
        let line = self
            .on_series
            .and_then(|id| rows.iter().find(|s| s.id == id));
        match line {
            Some(series) => self.image_cells(ui, series, columns, cx),
            None => self.series_cells(ui, &rows, columns, cx),
        }
    }

    fn series_cells(
        &mut self,
        ui: &mut Ui,
        rows: &[SeriesRow],
        columns: usize,
        cx: &mut BrowserContext,
    ) {
        let shown = self.shown_series().map(|s| s.id);
        let study = rows.first().and_then(|s| self.color_of(s.study));
        let color = study.unwrap_or(look::NOW);
        let area = egui::ScrollArea::vertical().id_salt(("series", rows.first().map(|s| s.study)));
        cells(ui, area, rows.len(), columns, |ui, i, rect| {
            let series = &rows[i];
            let on = self.series_selected.contains(&series.id)
                || (self.series_selected.is_empty() && shown == Some(series.id));
            let cell = series_cell(ui, rect, series, (on, color), cx);
            if cell.clicked() {
                let add = ui.input(|i| i.modifiers.command);
                if !add {
                    self.series_selected.clear();
                }
                if !self.series_selected.remove(&series.id) {
                    self.series_selected.insert(series.id);
                }
                self.looked = Some(series.id);
            }
            if cell.secondary_clicked() && !self.series_selected.contains(&series.id) {
                self.series_selected = [series.id].into();
                self.looked = Some(series.id);
            }
            if cell.double_clicked() && documents::may_have(series) {
                cx.services
                    .ask(documents::ask(series.study, Some(series.id)));
            }
            if cell.double_clicked() && series.frame_count > 0 && !is_roi_series(series) {
                self.open(series.study, Some(series.id), &mut cx.requests);
            }
            cell.context_menu(|ui| look::search::in_reach(ui, |ui| self.series_actions(ui, cx)));
        });
    }

    fn image_cells(
        &mut self,
        ui: &mut Ui,
        series: &SeriesRow,
        columns: usize,
        cx: &mut BrowserContext,
    ) {
        let place = self.large_image().map(|p| p.0);
        let color = self.color_of(series.study).unwrap_or(look::NOW);
        let entries = match &mut self.large {
            Some(Large {
                row,
                state: State::Here(entries, _),
            }) if row.id == series.id => std::mem::take(entries),
            _ => return,
        };
        let id = egui::IdSalt::new(("images", series.id));
        let mut area = egui::ScrollArea::vertical().id_salt(id);
        let now = place.map(|p| (series.id, p));
        if now != self.large_place {
            self.large_place = now;
            // The wheel and the slider take the small pictures along.
            let id = ui.make_persistent_id(id);
            let state = egui::scroll_area::State::load(ui.ctx(), id);
            let offset = state.map_or(0.0, |s| s.clamped_offset().y);
            let top = (place.unwrap_or(0) / columns) as f32 * STEP.y;
            let least = (top + CELL.y - ui.available_height()).max(0.0);
            area = area.vertical_scroll_offset(offset.clamp(least.min(top), top));
        }
        let mut go = None;
        cells(ui, area, entries.len(), columns, |ui, i, rect| {
            let on = place == Some(i);
            let cell = image_cell(ui, rect, series, &entries[i], i, (on, color), cx);
            if cell.clicked() {
                go = Some(i);
            }
            if cell.double_clicked() {
                self.open(series.study, Some(series.id), &mut cx.requests);
            }
            cell.context_menu(|ui| look::search::in_reach(ui, |ui| self.series_actions(ui, cx)));
        });
        if let Some(Large {
            state: State::Here(old, single),
            ..
        }) = &mut self.large
        {
            *old = entries;
            if let Some(image) = go {
                single.go_to(image);
            }
        }
    }

    /// Plays the large picture, or stops it.
    pub(super) fn toggle_play(&mut self) {
        self.playing = !self.playing;
        (self.large_starts, self.large_stops) = (self.playing, !self.playing);
    }

    fn large_ui(&mut self, ui: &mut Ui, cx: &mut BrowserContext) {
        let rect = ui.max_rect();
        ui.painter()
            .rect_filled(rect, look::radius(split::ROUND), theme::IMAGE);
        self.seen.0 = true;
        let starts = std::mem::take(&mut self.large_starts);
        let stops = std::mem::take(&mut self.large_stops);
        let response = ui.interact(rect, ui.scope_id().with("image"), Sense::click_and_drag());
        let (gfx, settings) = (cx.gfx, cx.viewer);
        let Some(single) = self.single() else {
            return;
        };
        if starts || stops {
            single.play(ui, starts, settings.cine_rate);
        }
        single.ui(ui, rect, &response, gfx, settings);
        if response.double_clicked()
            && let Some(large) = &self.large
        {
            let (study, series) = (large.row.study, large.row.id);
            self.open(study, Some(series), &mut cx.requests);
        }
    }

    /// Goes through the images of the large picture.
    pub(super) fn slider(&mut self, ui: &mut Ui, cx: &mut BrowserContext) {
        let place = self.large_image();
        let (image, count) = place.unwrap_or((0, 1));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let mut play = self.playing;
            let button = ui.add_enabled(count > 1, egui::Checkbox::new(&mut play, "Play"));
            if button.on_hover_text("Play the images as a loop").changed() {
                self.playing = play;
                if let Some(single) = self.single() {
                    single.play(ui, play, cx.viewer.cine_rate);
                }
            }
            if count < 2 {
                return;
            }
            ui.spacing_mut().slider_width = (ui.available_width() - 4.0).max(20.0);
            let mut number = image + 1;
            let slider = egui::Slider::new(&mut number, 1..=count).show_value(false);
            let slider = ui.add(slider);
            slider.widget_info(|| {
                WidgetInfo::slider(true, number as f64, "Image of the large picture")
            });
            if slider.changed()
                && let Some(single) = self.single()
            {
                single.go_to(number - 1);
            }
        });
    }
}

/// The left edge of the large picture, so that the small ones are whole.
pub fn matrix_edge(rect: Rect, wanted: f32) -> f32 {
    let room = rect.width() - LEAST_PREVIEW - AROUND - split::GAP;
    let most = (room / STEP.x).floor().max(1.0);
    let columns = ((wanted - AROUND) / STEP.x).round().clamp(1.0, most);
    rect.left() + columns * STEP.x + 1.0 + AROUND
}

/// Lays out cells and draws those that can be seen.
fn cells(
    ui: &mut Ui,
    area: egui::ScrollArea,
    count: usize,
    columns: usize,
    mut draw: impl FnMut(&mut Ui, usize, Rect),
) {
    ui.spacing_mut().item_spacing = Vec2::ZERO;
    let rows = count.div_ceil(columns);
    area.auto_shrink([false, false])
        .show_viewport(ui, |ui, visible| {
            let origin = ui.max_rect().min;
            ui.set_height(rows as f32 * STEP.y + 1.0);
            let first = (visible.top() / STEP.y).max(0.0) as usize;
            let last = ((visible.bottom() / STEP.y) as usize + 1).min(rows);
            for i in (first * columns)..(last * columns).min(count) {
                let at = vec2((i % columns) as f32, (i / columns) as f32) * STEP;
                draw(ui, i, Rect::from_min_size(origin + at, CELL));
            }
        });
}

/// Ground, name and place of the picture.
fn cell_frame(ui: &Ui, rect: Rect, response: &Response, on: bool, name: &str) -> Rect {
    let painter = ui.painter();
    let ground = rect.shrink(1.5);
    let light = match () {
        _ if on => Some(look::chosen()),
        _ if response.hovered() || response.has_focus() => Some(look::hovered()),
        _ => None,
    };
    if let Some(light) = light {
        painter.rect_filled(ground, look::radius(12.0), light);
    }
    // Long names are smaller and have two lines, as in Horos.
    let long = name.chars().count() > 16;
    let (size, weight) = match long {
        true => (9.5, Weight::Medium),
        false => (12.0, Weight::Semi),
    };
    let short: String = name.chars().take(36).collect();
    let mut job =
        egui::text::LayoutJob::simple(short, look::text(size, weight), INK, rect.width() - 10.0);
    job.halign = egui::Align::Center;
    job.wrap.max_rows = if long { 2 } else { 1 };
    job.wrap.break_anywhere = true;
    let galley = ui.painter().layout_job(job);
    let top = if long { 2.0 } else { 6.0 };
    painter.galley(rect.center_top() + vec2(0.0, top), galley, INK);
    let space = rect.with_min_y(rect.top() + TEXTS + 2.0);
    let side = space.height() - 6.0;
    Rect::from_center_size(space.center() - vec2(0.0, 1.0), Vec2::splat(side))
}

/// Around the picture of what is shown, in the colour of its study.
fn picture_frame(ui: &Ui, space: Rect, color: Option<egui::Color32>) {
    let (width, color) = match color {
        Some(color) => (2.0, color),
        None => (1.0, egui::Color32::from_white_alpha(0x29)),
    };
    let round = look::radius(space.width() * look::ROUND);
    let line = Stroke::new(width, color);
    ui.painter()
        .rect_stroke(space, round, line, StrokeKind::Outside);
}

fn series_cell(
    ui: &Ui,
    rect: Rect,
    series: &SeriesRow,
    (on, color): (bool, egui::Color32),
    cx: &mut BrowserContext,
) -> Response {
    let id = ui.scope_id().with(series.id);
    let response = ui.interact(rect.intersect(ui.clip_rect()), id, Sense::CLICK);
    let is_rois = is_roi_series(series);
    let title = words::series(series);
    let count = match series.frame_count {
        n if n > 0 && !is_rois => words::count(n.into(), "image", "images"),
        _ => words::count(series.image_count.into(), "object", "objects"),
    };
    let space = cell_frame(ui, rect, &response, on, &title);
    let scale = ui.pixels_per_point();
    let view = if is_rois {
        // Their pixels are masks, and no image.
        Default::default()
    } else {
        let size = [space.width(), space.height()].map(|v| (v * scale) as u32);
        cx.thumbnails.get(series, size)
    };
    response.widget_info(|| {
        let rois = if is_rois { ", ROIs" } else { "" };
        let note = view.note.map(|n| format!(", picture shows {n}"));
        let note = note.unwrap_or_default();
        let detail = format!("{} {count}", series.modality);
        let text = format!("{title} {}{rois}{note}", detail.trim());
        WidgetInfo::selected(Role::Button, true, on, text)
    });
    // Which image it is, when it is not the middle one.
    let (below, ink) = match view.note {
        Some(note) => (note.to_owned(), WARN),
        None => (count, DIM),
    };
    under_name(ui, rect, &below, ink);
    let instead = match series.frame_count {
        _ if is_rois => "ROIs",
        0 if documents::may_have(series) => "Document",
        0 => "No images",
        _ if view.failed => "No preview",
        _ => "",
    };
    look::widgets::picture(ui, space, view.texture, instead);
    picture_frame(ui, space, on.then_some(color));
    let mut hint = String::new();
    if let Some(note) = view.note {
        hint = format!("The picture shows {note}. The middle image cannot be read.");
    }
    if !series.comment.is_empty() {
        let gap = if hint.is_empty() { "" } else { "\n" };
        hint += &format!("{gap}Comment: {}", series.comment);
    }
    let response = response.on_hover_cursor(CursorIcon::PointingHand);
    if hint.is_empty() {
        response
    } else {
        response.on_hover_text(hint)
    }
}

fn image_cell(
    ui: &Ui,
    rect: Rect,
    series: &SeriesRow,
    image: &FrameEntry,
    index: usize,
    (on, color): (bool, egui::Color32),
    cx: &mut BrowserContext,
) -> Response {
    let id = ui.scope_id().with(index);
    let response = ui.interact(rect.intersect(ui.clip_rect()), id, Sense::CLICK);
    let name = format!("Image {}", index + 1);
    response.widget_info(|| {
        WidgetInfo::selected(
            Role::Button,
            true,
            on,
            format!("Small picture {}", index + 1),
        )
    });
    let space = cell_frame(ui, rect, &response, on, &name);
    let scale = ui.pixels_per_point();
    let size = [space.width(), space.height()].map(|v| (v * scale) as u32);
    let view = cx.thumbnails.image(series.id, image, size);
    let instead = if view.failed { "No preview" } else { "" };
    look::widgets::picture(ui, space, view.texture, instead);
    picture_frame(ui, space, on.then_some(color));
    response.on_hover_cursor(CursorIcon::PointingHand)
}

fn under_name(ui: &Ui, rect: Rect, text: &str, color: egui::Color32) {
    let room = rect.width() - 10.0;
    let galley = look::widgets::line(ui, text, 10.0, Weight::Medium, color, room);
    let at = pos2(rect.center().x - galley.size().x / 2.0, rect.top() + 23.0);
    ui.painter().galley(at, galley, color);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_pictures_are_whole_and_leave_room_for_the_large_one() {
        for width in [320.0, 480.0, 1000.0, 1700.0] {
            let rect = Rect::from_min_size(pos2(50.0, 0.0), vec2(width, 300.0));
            for wanted in [0.0, 300.0, 430.0, 5000.0] {
                let matrix = matrix_edge(rect, wanted) - 50.0;
                let cells = (matrix - AROUND - 1.0) / STEP.x;
                assert!((cells - cells.round()).abs() < 1e-3 && cells >= 1.0);
                assert!(cells == 1.0 || width - matrix - split::GAP >= LEAST_PREVIEW - 1.0);
            }
        }
    }
}
