//! Table of studies. Only the visible rows are loaded and drawn.

use super::albums::DraggedStudies;
use super::menus::columns_menu;
use super::work::Done;
use super::{Browser, BrowserContext, PAGE, icons, words};
use crate::theme::{self, Symbol};
use eframe::egui::{
    self, Align2, EventFilter, Key, Modifiers, Popup, Rect, Role, Sense, Stroke, StrokeKind, Ui,
    WidgetInfo, pos2, vec2,
};
use serde::{Deserialize, Serialize};
use viewer_library::{StudyId, StudyQuery, StudyRow, StudySort, StudyStatus, display_name};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Column {
    Name,
    Id,
    BirthDate,
    StudyDate,
    Modality,
    Description,
    Images,
    KeyImages,
    Accession,
    Status,
    Report,
    Comment,
    Added,
    Opened,
    Arrived,
}

pub struct ColumnInfo {
    pub title: &'static str,
    sort: Option<StudySort>,
    /// Points, before spare room is divided.
    width: f32,
    /// Share of the spare room.
    grow: f32,
    text: fn(&StudyRow) -> String,
    right: bool,
}

impl Column {
    /// In the order in which they are shown.
    pub const ALL: [Self; 15] = [
        Self::Name,
        Self::Id,
        Self::BirthDate,
        Self::StudyDate,
        Self::Modality,
        Self::Description,
        Self::Images,
        Self::KeyImages,
        Self::Accession,
        Self::Status,
        Self::Report,
        Self::Comment,
        Self::Added,
        Self::Opened,
        Self::Arrived,
    ];
    pub const DEFAULT: [Self; 9] = [
        Self::Name,
        Self::Id,
        Self::StudyDate,
        Self::Modality,
        Self::Description,
        Self::Images,
        Self::Status,
        Self::Report,
        Self::Added,
    ];

    pub fn info(self) -> ColumnInfo {
        let column = |title, sort, width, grow, text| ColumnInfo {
            title,
            sort,
            width,
            grow,
            text,
            right: false,
        };
        use StudySort as S;
        match self {
            Self::Name => column("Name", Some(S::PatientName), 130.0, 1.3, |r| {
                display_name(&r.patient_name)
            }),
            Self::Id => column("ID", Some(S::PatientId), 80.0, 0.7, |r| {
                r.patient_id.clone()
            }),
            Self::BirthDate => column("Born", Some(S::BirthDate), 88.0, 0.0, |r| {
                super::date(&r.patient_birth_date)
            }),
            Self::StudyDate => column("Study date", Some(S::StudyDate), 96.0, 0.0, |r| {
                super::date(&r.study_date)
            }),
            Self::Modality => column("Modality", Some(S::Modality), 72.0, 0.2, |r| {
                r.modalities.join(" ")
            }),
            Self::Description => column("Description", Some(S::Description), 130.0, 1.6, |r| {
                r.description.clone()
            }),
            Self::Images => ColumnInfo {
                right: true,
                ..column("Images", Some(S::ImageCount), 62.0, 0.0, |r| {
                    r.frame_count.to_string()
                })
            },
            Self::KeyImages => ColumnInfo {
                right: true,
                ..column("Key images", None, 78.0, 0.0, |r| match r.key_image_count {
                    0 => String::new(),
                    n => n.to_string(),
                })
            },
            Self::Accession => column("Accession", Some(S::AccessionNumber), 90.0, 0.4, |r| {
                r.accession_number.clone()
            }),
            Self::Status => column("Status", Some(S::Status), 76.0, 0.0, |r| match r.status {
                StudyStatus::Empty => String::new(),
                s => words::status(s).into(),
            }),
            // Not in the library, see `table_row`.
            Self::Report => column("Report", None, 76.0, 0.2, |_| String::new()),
            Self::Comment => column("Comment", Some(S::Comment), 110.0, 1.0, |r| {
                r.comment.replace('\n', " ")
            }),
            Self::Added => column("Added", Some(S::DateAdded), 122.0, 0.0, |r| {
                words::time(r.date_added)
            }),
            Self::Opened => column("Opened", Some(S::DateOpened), 122.0, 0.0, |r| {
                r.date_opened.map_or_else(String::new, words::time)
            }),
            // Another date than "added" for what was taken over from another program.
            Self::Arrived => column("In this library since", None, 142.0, 0.0, |r| {
                words::time(r.date_arrived)
            }),
        }
    }
}

/// A column with its left edge and width.
struct Place {
    column: Column,
    info: ColumnInfo,
    left: f32,
    width: f32,
}

/// The columns side by side from 0. They are never narrower than they need, so the table can
/// be wider than its room.
fn places(chosen: &[Column], room: f32) -> Vec<Place> {
    let shown = |c: &Column| *c == Column::Name || chosen.contains(c);
    let infos = Column::ALL.into_iter().filter(shown);
    let infos: Vec<_> = infos.map(|c| (c, c.info())).collect();
    let fixed: f32 = infos.iter().map(|c| c.1.width).sum();
    let grow: f32 = infos.iter().map(|c| c.1.grow).sum();
    let spare = (room - fixed).max(0.0);
    let mut x = 0.0;
    let place = |(column, info): (Column, ColumnInfo)| {
        let width = info.width + spare * info.grow / grow;
        x += width;
        Place {
            column,
            info,
            left: x - width,
            width,
        }
    };
    infos.into_iter().map(place).collect()
}

const PADDING: f32 = 8.0;

/// How the selection follows the focus.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Reach {
    One,
    /// From the anchor to here.
    Extend,
    /// Only the focus moves.
    Move,
}

impl Browser {
    pub(super) fn table(&mut self, ui: &mut Ui, cx: &mut BrowserContext) {
        ui.painter().rect_filled(ui.max_rect(), 0.0, theme::WELL);
        // The scroll bar takes room beside the rows, not beside the header.
        let room = ui.available_width() - ui.spacing().scroll.allocated_width();
        let places = places(&cx.settings.columns, room);
        let width = places.last().map_or(room, |p| p.left + p.width);
        ui.spacing_mut().item_spacing.y = 0.0;
        let size = vec2(ui.available_width(), theme::ROW + 2.0);
        let (header, _) = ui.allocate_exact_size(size, Sense::hover());
        let body = ui.available_rect_before_wrap();
        let mut offset = 0.0;
        if let Some(error) = &self.error {
            let title = "The study list cannot be read";
            theme::notice(ui, body, title, error, theme::ERROR);
        } else if let Some(total) = self.total {
            if total == 0 {
                self.empty(ui, body);
            } else {
                self.focus_area(ui, body, total, cx);
                offset = self.rows(ui, total, width, &places, cx);
            }
        }
        // After the rows, so that it moves sideways together with them.
        self.header(ui, header, offset, &places, cx);
    }

    fn empty(&self, ui: &Ui, body: Rect) {
        let (title, detail) = match () {
            _ if self.query.filter != Default::default() => (
                "No study matches",
                "Conditions are active. They are listed above, and each can be removed there.",
            ),
            _ if self.manual_album().is_some() => (
                "The album is empty",
                "Drag studies from the list onto its name, or use \"Add to album\".",
            ),
            _ if self.query.album.is_some() => (
                "No study matches",
                "No study meets the conditions of this smart album.",
            ),
            _ => (
                "The library is empty",
                "Import a folder, or drop files and folders with DICOM images here.",
            ),
        };
        theme::notice(ui, body, title, detail, theme::TEXT);
    }

    /// Returns how far the rows are scrolled sideways.
    fn rows(
        &mut self,
        ui: &mut Ui,
        total: u32,
        width: f32,
        places: &[Place],
        cx: &mut BrowserContext,
    ) -> f32 {
        let height = ui.available_height();
        let mut area = egui::ScrollArea::both().auto_shrink([false, false]);
        if let Some(index) = self.scroll_to.take() {
            // Only as far as needed.
            let id = ui.make_persistent_id(egui::IdSalt::new("rows"));
            let offset =
                egui::scroll_area::State::load(ui.ctx(), id).map_or(0.0, |s| s.clamped_offset().y);
            let top = index as f32 * theme::ROW;
            let least = top + theme::ROW - height;
            area = area.vertical_scroll_offset(offset.clamp(least.max(0.0), top.max(least)));
        }
        let shown =
            area.id_salt("rows")
                .show_rows(ui, theme::ROW, total as usize, |ui, visible| {
                    self.visible = (visible.start as u32, visible.end.max(1) as u32 - 1);
                    for index in visible {
                        self.table_row(ui, index as u32, width, places, cx);
                    }
                });
        self.arrive();
        shown.state.clamped_offset().x
    }

    fn header(
        &mut self,
        ui: &mut Ui,
        rect: Rect,
        offset: f32,
        places: &[Place],
        cx: &mut BrowserContext,
    ) {
        ui.painter().rect_filled(rect, 0.0, theme::PANEL);
        let line = Stroke::new(1.0, theme::LINE);
        ui.painter()
            .hline(rect.x_range(), rect.bottom() - 0.5, line);
        let whole = ui.interact(rect, ui.scope_id().with("header"), Sense::CLICK);
        whole.context_menu(|ui| columns_menu(ui, cx));
        let painter = ui.painter_at(rect);
        for Place {
            info, left, width, ..
        } in places
        {
            let at = pos2(rect.left() + left - offset, rect.top());
            let cell = Rect::from_min_size(at, vec2(*width, rect.height()));
            if !cell.intersects(rect) {
                continue;
            }
            let sense = match info.sort {
                Some(_) => Sense::click(),
                None => Sense::hover(),
            };
            let id = ui.scope_id().with(info.title);
            let response = ui.interact(cell.intersect(rect), id, sense);
            response.widget_info(|| match info.sort {
                Some(_) => {
                    WidgetInfo::labeled(Role::Button, true, format!("Sort by {}", info.title))
                }
                None => WidgetInfo::labeled(Role::Label, true, info.title),
            });
            response.context_menu(|ui| columns_menu(ui, cx));
            let sorted = info.sort == Some(self.query.sort);
            let marked = sorted || response.has_focus();
            let color = if marked || (response.hovered() && info.sort.is_some()) {
                theme::TEXT
            } else {
                theme::DIM
            };
            let arrow = if sorted { 12.0 } else { 0.0 };
            let room = width - 2.0 * PADDING - arrow;
            let galley = theme::line(ui, info.title, theme::SMALL, color, room);
            let text = galley.size();
            let left = if info.right {
                cell.right() - PADDING - text.x - arrow
            } else {
                cell.left() + PADDING
            };
            painter.galley(pos2(left, cell.center().y - text.y / 2.0), galley, color);
            if sorted {
                let c = pos2(left + text.x + 9.0, cell.center().y);
                let d = if self.query.descending { 1.0 } else { -1.0 };
                let points = vec![
                    c + vec2(-3.5, -2.0 * d),
                    c + vec2(3.5, -2.0 * d),
                    c + vec2(0.0, 2.5 * d),
                ];
                let mark = egui::Shape::convex_polygon(points, theme::ACCENT, Stroke::NONE);
                painter.add(mark);
            }
            if response.clicked()
                && let Some(sort) = info.sort
            {
                self.sort(sort);
            }
        }
    }

    fn table_row(
        &mut self,
        ui: &mut Ui,
        index: u32,
        width: f32,
        places: &[Place],
        cx: &mut BrowserContext,
    ) {
        // The table has the focus of the keyboard, not every row.
        let sense = Sense::CLICK | Sense::DRAG;
        let (rect, response) = ui.allocate_exact_size(vec2(width, theme::ROW), sense);
        let Some(row) = self.row(index) else {
            // Rows of the old list are not mixed with those of the new one.
            if self.settled() {
                self.want_page(index / PAGE, cx.services);
            }
            let bar = Rect::from_min_size(rect.min + vec2(PADDING, 9.0), vec2(120.0, 6.0));
            ui.painter().rect_filled(bar, 2.0, theme::PANEL);
            return;
        };
        let study = row.id;
        let selected = self.selection.contains(study);
        let focused = self.selection.focus().is_some_and(|f| f.1 == study);
        let report = cx.reports.of(row);
        let cell = |p: &Place| match p.column {
            Column::Report => report.to_owned(),
            _ => (p.info.text)(row),
        };
        let cells: Vec<String> = places.iter().map(cell).collect();
        let (locked, clash) = (row.locked, row.conflict_count > 0);
        response.widget_info(|| {
            let mut text = cells.join(", ");
            for (on, mark) in [(locked, ", locked"), (clash, ", needs a decision")] {
                text += if on { mark } else { "" };
            }
            WidgetInfo::selected(Role::Button, true, selected, text)
        });
        let fill = match () {
            _ if selected => Some(theme::SELECTED),
            _ if response.hovered() => Some(theme::RAISED),
            _ => None,
        };
        if let Some(fill) = fill {
            ui.painter().rect_filled(rect, 0.0, fill);
        }
        let line = Stroke::new(1.0, theme::PANEL);
        ui.painter()
            .hline(rect.x_range(), rect.bottom() - 0.5, line);
        if focused && (self.selection.len() != 1 || !selected) {
            let line = Stroke::new(1.0, theme::ACCENT);
            ui.painter()
                .rect_stroke(rect, 0.0, line, StrokeKind::Inside);
        }
        for (
            i,
            Place {
                info, left, width, ..
            },
        ) in places.iter().enumerate()
        {
            let color = if i == 0 || selected {
                theme::TEXT
            } else {
                theme::TEXT.gamma_multiply(0.85)
            };
            let at = pos2(rect.left() + left, rect.top());
            let mut cell = Rect::from_min_size(at, vec2(*width, theme::ROW));
            if !ui.is_rect_visible(cell) {
                continue;
            }
            cell = cell.shrink2(vec2(PADDING, 0.0));
            if i == 0 {
                let mut mark = |icon: &dyn Symbol, color| {
                    let center = pos2(cell.right() - 6.0, cell.center().y);
                    icon.draw(ui.painter(), center, color);
                    cell.max.x -= 16.0;
                };
                if locked {
                    mark(&icons::Lock, theme::DIM);
                }
                if clash {
                    mark(&icons::Attention, theme::WARN);
                }
            }
            let text = cells[i].as_str();
            let galley = theme::line(ui, text, theme::BODY, color, cell.width());
            let align = if info.right {
                Align2::RIGHT_CENTER
            } else {
                Align2::LEFT_CENTER
            };
            let place = align.align_size_within_rect(galley.size(), cell);
            ui.painter().galley(place.min, galley, color);
        }
        self.row_input(ui, &response, index, study, cx);
    }

    fn row_input(
        &mut self,
        ui: &Ui,
        response: &egui::Response,
        index: u32,
        study: StudyId,
        cx: &mut BrowserContext,
    ) {
        let modifiers = ui.input(|i| i.modifiers);
        if response.clicked() {
            ui.memory_mut(|m| m.request_focus(focus_id()));
            if modifiers.shift {
                self.select_to(index, modifiers.command);
            } else if modifiers.command {
                self.toggle(index, study);
            } else {
                self.select(index, study);
            }
        }
        if (response.secondary_clicked() || response.drag_started())
            && !self.selection.contains(study)
        {
            self.select(index, study);
        }
        if response.drag_started() {
            response.dnd_set_drag_payload(DraggedStudies(self.selected()));
        }
        if response.double_clicked() && !modifiers.command && !modifiers.shift {
            self.open(study, None, &mut cx.requests);
        }
        response.context_menu(|ui| self.actions(ui, cx));
    }

    // Selection

    pub fn toggle(&mut self, index: u32, study: StudyId) {
        self.selection.toggle(index, study);
        self.show_series_of_focus();
    }

    /// Everything from the last click to here, also what is not loaded yet.
    pub fn select_to(&mut self, index: u32, add: bool) {
        let from = self.selection.anchor();
        self.select_range(from.min(index), from.max(index), add);
        self.move_focus(index);
    }

    pub fn select_all(&mut self) {
        if let Some(last) = self.total.and_then(|n| n.checked_sub(1)) {
            self.select_range(0, last, false);
        }
    }

    fn select_range(&mut self, first: u32, last: u32, add: bool) {
        let loaded: Option<Vec<StudyId>> = (first..=last).map(|i| Some(self.row(i)?.id)).collect();
        // What is shown may still be the answer to an older question.
        if let Some(ids) = loaded.filter(|_| self.settled()) {
            self.selection.range(ids, add);
            return;
        }
        let generation = self.generation;
        let query = StudyQuery {
            offset: first,
            limit: Some(last - first + 1),
            ..self.query.clone()
        };
        self.long(move |library| {
            let page = library.studies(&query).map_err(|e| e.to_string());
            Done::Range {
                generation,
                add,
                result: page.map(|p| p.rows.iter().map(|r| r.id).collect()),
            }
        });
    }

    fn move_focus(&mut self, index: u32) {
        match self.row(index).map(|r| r.id) {
            Some(study) => {
                self.selection.move_to(index, study);
                self.show_series_of_focus();
            }
            None => self.go_to = Some((index, Reach::Move)),
        }
    }

    /// Goes to a place in the list that may not be loaded yet.
    fn go(&mut self, index: u32, reach: Reach) {
        self.reveal(index);
        if reach == Reach::Extend {
            self.select_to(index, false);
        } else {
            self.go_to = Some((index, reach));
            self.arrive();
        }
    }

    /// The place that the keys went to is loaded now.
    fn arrive(&mut self) {
        if let Some((index, reach)) = self.go_to
            && let Some(study) = self.row(index).map(|r| r.id)
        {
            self.go_to = None;
            match reach {
                Reach::One => self.select(index, study),
                Reach::Extend | Reach::Move => self.move_focus(index),
            }
        }
    }

    // Keys

    /// The table as one widget that can have the focus.
    fn focus_area(&mut self, ui: &mut Ui, body: Rect, total: u32, cx: &mut BrowserContext) {
        let area = ui.interact(body, focus_id(), Sense::focusable_noninteractive());
        area.widget_info(|| WidgetInfo::labeled(Role::Unknown, true, "List of studies"));
        let arrows = EventFilter {
            horizontal_arrows: false,
            vertical_arrows: true,
            tab: false,
            escape: false,
        };
        ui.memory_mut(|m| m.set_focus_lock_filter(focus_id(), arrows));
        let focus = ui.memory(|m| m.focused());
        let typing = ui.ctx().text_edit_focused();
        // Keys belong to a button or menu that has the focus. The search field keeps its own
        // too, but one can type, go down and open.
        let elsewhere = focus.is_some_and(|f| f != focus_id()) && !typing;
        if !cx.keys || elsewhere || self.dialog.is_some() || Popup::is_any_open(ui.ctx()) {
            return;
        }
        let page = (body.height() / theme::ROW).max(2.0) as u32 - 1;
        self.move_keys(ui, total, page, typing);
        let pressed = |modifiers, key| ui.input_mut(|i| i.consume_key(modifiers, key));
        if let Some((_, study)) = self.selection.focus()
            && pressed(Modifiers::NONE, Key::Enter)
        {
            self.open(study, None, &mut cx.requests);
        }
        if typing {
            return;
        }
        if pressed(Modifiers::COMMAND, Key::A) {
            self.select_all();
        }
        if let Some((index, study)) = self.selection.focus() {
            if pressed(Modifiers::COMMAND, Key::Space) {
                self.toggle(index, study);
            } else if pressed(Modifiers::NONE, Key::Space) {
                self.select(index, study);
            }
        }
        if pressed(Modifiers::NONE, Key::Delete) {
            self.ask_delete();
        }
        self.menu_key(ui);
    }

    fn move_keys(&mut self, ui: &Ui, total: u32, page: u32, typing: bool) {
        let last = total - 1;
        let at = self.selection.place();
        let from = at.unwrap_or(0).min(last);
        let to = |key| match key {
            Key::ArrowDown if at.is_none() => 0,
            Key::ArrowDown => (from + 1).min(last),
            Key::ArrowUp => from.saturating_sub(1),
            Key::PageDown => (from + page).min(last),
            Key::PageUp => from.saturating_sub(page),
            Key::End => last,
            _ => 0,
        };
        let keys = [
            Key::ArrowDown,
            Key::ArrowUp,
            Key::PageDown,
            Key::PageUp,
            Key::End,
            Key::Home,
        ];
        // These two mean something else in a text.
        let keys = if typing { &keys[..4] } else { &keys[..] };
        for key in keys {
            // More modifiers first, because fewer match as well.
            for (modifiers, reach) in [
                (Modifiers::SHIFT, Reach::Extend),
                (Modifiers::COMMAND, Reach::Move),
                (Modifiers::NONE, Reach::One),
            ] {
                if ui.input_mut(|i| i.consume_key(modifiers, *key)) {
                    self.go(to(*key), reach);
                    return;
                }
            }
        }
    }
}

fn focus_id() -> egui::Id {
    egui::Id::unique("list-of-studies")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn columns_fill_the_width_and_keep_their_least() {
        let all = Column::ALL;
        for chosen in [&Column::DEFAULT[..], &all[..], &[], &[Column::Added]] {
            for room in [300.0, 780.0, 2000.0] {
                let p = places(chosen, room);
                assert_eq!((p[0].info.title, p[0].left), ("Name", 0.0));
                let least: f32 = p.iter().map(|p| p.info.width).sum();
                let mut x = 0.0;
                for p in &p {
                    assert!((p.left - x).abs() < 0.01 && p.width >= p.info.width);
                    x += p.width;
                }
                assert!((x - room.max(least)).abs() < 0.1);
            }
        }
        assert_eq!(places(&all, 100.0).len(), all.len());
    }
}
