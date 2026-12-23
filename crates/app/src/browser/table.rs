//! Table of studies. Only the visible rows are loaded and drawn.

use super::{Browser, PAGE, Request, date};
use crate::tasks::Tasks;
use crate::theme;
use chrono::TimeZone;
use eframe::egui::{
    self, Align2, Key, Modifiers, Rect, Role, Sense, Stroke, Ui, WidgetInfo, pos2, vec2,
};
use viewer_library::{Library, StudyRow, StudySort, display_name};

struct Column {
    title: &'static str,
    sort: StudySort,
    /// Points, before spare room is divided.
    width: f32,
    /// Share of the spare room.
    grow: f32,
    text: fn(&StudyRow) -> String,
    right: bool,
}

const COLUMNS: [Column; 7] = [
    Column {
        title: "Name",
        sort: StudySort::PatientName,
        width: 130.0,
        grow: 1.3,
        text: |r| display_name(&r.patient_name),
        right: false,
    },
    Column {
        title: "ID",
        sort: StudySort::PatientId,
        width: 80.0,
        grow: 0.7,
        text: |r| r.patient_id.clone(),
        right: false,
    },
    Column {
        title: "Study date",
        sort: StudySort::StudyDate,
        width: 96.0,
        grow: 0.0,
        text: |r| date(&r.study_date),
        right: false,
    },
    Column {
        title: "Modality",
        sort: StudySort::Modality,
        width: 72.0,
        grow: 0.2,
        text: |r| r.modalities.join(" "),
        right: false,
    },
    Column {
        title: "Description",
        sort: StudySort::Description,
        width: 130.0,
        grow: 1.6,
        text: |r| r.description.clone(),
        right: false,
    },
    Column {
        title: "Images",
        sort: StudySort::ImageCount,
        width: 62.0,
        grow: 0.0,
        text: |r| r.frame_count.to_string(),
        right: true,
    },
    Column {
        title: "Added",
        sort: StudySort::DateAdded,
        width: 122.0,
        grow: 0.0,
        text: |r| added(r.date_added),
        right: false,
    },
];

const PADDING: f32 = 8.0;

/// Local date and time of an import.
fn added(seconds: i64) -> String {
    match chrono::Local.timestamp_opt(seconds, 0).single() {
        Some(t) => t.format("%Y-%m-%d %H:%M").to_string(),
        None => String::new(),
    }
}

/// Left edge and width of each column.
fn columns(left: f32, width: f32) -> [(f32, f32); COLUMNS.len()] {
    let fixed: f32 = COLUMNS.iter().map(|c| c.width).sum();
    let grow: f32 = COLUMNS.iter().map(|c| c.grow).sum();
    let spare = (width - fixed).max(0.0);
    let mut x = left;
    COLUMNS.each_ref().map(|c| {
        let w = c.width + spare * c.grow / grow;
        x += w;
        (x - w, w)
    })
}

impl Browser {
    pub(super) fn table(
        &mut self,
        ui: &mut Ui,
        library: &Library,
        tasks: &Tasks,
        requests: &mut Vec<Request>,
    ) {
        ui.painter().rect_filled(ui.max_rect(), 0.0, theme::WELL);
        // The scroll bar takes room beside the rows, not beside the header.
        let width = ui.available_width() - ui.spacing().scroll.allocated_width();
        let places = columns(ui.max_rect().left(), width);
        ui.spacing_mut().item_spacing.y = 0.0;
        self.header(ui, &places);
        let body = ui.available_rect_before_wrap();
        if let Some(error) = &self.error {
            theme::notice(
                ui,
                body,
                "The study list cannot be read",
                error,
                theme::ERROR,
            );
            return;
        }
        let Some(total) = self.total else {
            return;
        };
        if total == 0 {
            let filtered = self.query.filter != Default::default();
            let (title, detail) = if filtered {
                (
                    "No study matches",
                    "Change the search text or the modality.",
                )
            } else {
                (
                    "The library is empty",
                    "Import a folder, or drop files and folders with DICOM images here.",
                )
            };
            theme::notice(ui, body, title, detail, theme::TEXT);
            return;
        }
        self.keys(ui, total, requests);
        let mut area = egui::ScrollArea::vertical().auto_shrink([false, false]);
        if let Some(index) = self.scroll_to.take() {
            // Only as far as needed.
            let id = ui.make_persistent_id(egui::IdSalt::new("rows"));
            let offset =
                egui::scroll_area::State::load(ui.ctx(), id).map_or(0.0, |s| s.clamped_offset().y);
            let top = index as f32 * theme::ROW;
            let least = top + theme::ROW - body.height();
            area = area.vertical_scroll_offset(offset.clamp(least.max(0.0), top.max(least)));
        }
        area.id_salt("rows")
            .show_rows(ui, theme::ROW, total as usize, |ui, visible| {
                for index in visible {
                    self.table_row(ui, index as u32, &places, library, tasks, requests);
                }
            });
    }

    fn header(&mut self, ui: &mut Ui, places: &[(f32, f32)]) {
        let (rect, _) =
            ui.allocate_exact_size(vec2(ui.available_width(), theme::ROW + 2.0), Sense::hover());
        ui.painter().rect_filled(rect, 0.0, theme::PANEL);
        let line = Stroke::new(1.0, theme::LINE);
        ui.painter()
            .hline(rect.x_range(), rect.bottom() - 0.5, line);
        for (column, (x, width)) in COLUMNS.iter().zip(places) {
            let cell = Rect::from_min_size(pos2(*x, rect.top()), vec2(*width, rect.height()));
            let response = ui.interact(cell, ui.scope_id().with(column.title), Sense::click());
            response.widget_info(|| {
                WidgetInfo::labeled(Role::Button, true, format!("Sort by {}", column.title))
            });
            let sorted = self.query.sort == column.sort;
            let color = if sorted || response.hovered() {
                theme::TEXT
            } else {
                theme::DIM
            };
            let arrow = if sorted { 12.0 } else { 0.0 };
            let galley = theme::line(
                ui,
                column.title,
                theme::SMALL,
                color,
                width - 2.0 * PADDING - arrow,
            );
            let text = galley.size();
            let left = if column.right {
                cell.right() - PADDING - text.x - arrow
            } else {
                cell.left() + PADDING
            };
            ui.painter()
                .galley(pos2(left, cell.center().y - text.y / 2.0), galley, color);
            if sorted {
                let c = pos2(left + text.x + 9.0, cell.center().y);
                let d = if self.query.descending { 1.0 } else { -1.0 };
                let points = vec![
                    c + vec2(-3.5, -2.0 * d),
                    c + vec2(3.5, -2.0 * d),
                    c + vec2(0.0, 2.5 * d),
                ];
                let mark = egui::Shape::convex_polygon(points, theme::ACCENT, Stroke::NONE);
                ui.painter().add(mark);
            }
            if response.clicked() {
                self.sort(column.sort);
            }
        }
    }

    fn table_row(
        &mut self,
        ui: &mut Ui,
        index: u32,
        places: &[(f32, f32)],
        library: &Library,
        tasks: &Tasks,
        requests: &mut Vec<Request>,
    ) {
        let (rect, response) =
            ui.allocate_exact_size(vec2(ui.available_width(), theme::ROW), Sense::click());
        let Some(row) = self.row(index) else {
            // Rows of the old list are not mixed with those of the new one.
            if self.settled() {
                self.want_page(index / PAGE, library, tasks);
            }
            let bar = Rect::from_min_size(rect.min + vec2(PADDING, 9.0), vec2(120.0, 6.0));
            ui.painter().rect_filled(bar, 2.0, theme::PANEL);
            return;
        };
        let study = row.id;
        let selected = self.selected.is_some_and(|(_, s)| s == study);
        let cells = COLUMNS.each_ref().map(|c| (c.text)(row));
        response
            .widget_info(|| WidgetInfo::selected(Role::Button, true, selected, cells.join(", ")));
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
        for (i, (column, (x, width))) in COLUMNS.iter().zip(places).enumerate() {
            let color = if i == 0 || selected {
                theme::TEXT
            } else {
                theme::TEXT.gamma_multiply(0.85)
            };
            let text = cells[i].as_str();
            let galley = theme::line(ui, text, theme::BODY, color, width - 2.0 * PADDING);
            let align = if column.right {
                Align2::RIGHT_CENTER
            } else {
                Align2::LEFT_CENTER
            };
            let cell = Rect::from_min_size(pos2(*x, rect.top()), vec2(*width, theme::ROW));
            let cell = cell.shrink2(vec2(PADDING, 0.0));
            let place = align.align_size_within_rect(galley.size(), cell);
            ui.painter().galley(place.min, galley, color);
        }
        if response.clicked() {
            self.select(index, study);
        }
        if response.double_clicked() {
            requests.push(Request::Open {
                study,
                series: None,
            });
        }
    }

    fn keys(&mut self, ui: &Ui, total: u32, requests: &mut Vec<Request>) {
        // The search field keeps its focus, so that one can type, go down and open.
        let pressed = |key| ui.input_mut(|i| i.consume_key(Modifiers::NONE, key));
        let current = self.selected;
        let to = match current {
            None if pressed(Key::ArrowDown) => Some(0),
            Some((i, _)) if pressed(Key::ArrowDown) => Some((i + 1).min(total - 1)),
            Some((i, _)) if pressed(Key::ArrowUp) => Some(i.saturating_sub(1)),
            _ => None,
        };
        if let Some(index) = to
            && let Some(study) = self.row(index).map(|r| r.id)
        {
            self.select(index, study);
            self.scroll_to = Some(index);
        }
        if let Some((_, study)) = self.selected
            && pressed(Key::Enter)
        {
            requests.push(Request::Open {
                study,
                series: None,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn columns_fill_the_width_and_keep_their_least() {
        for width in [300.0, 680.0, 2000.0] {
            let c = columns(10.0, width);
            assert_eq!(c[0].0, 10.0);
            for (i, column) in COLUMNS.iter().enumerate() {
                assert!(c[i].1 >= column.width);
                if i > 0 {
                    assert!((c[i].0 - c[i - 1].0 - c[i - 1].1).abs() < 0.01);
                }
            }
            if width > 680.0 {
                assert!((c[6].0 + c[6].1 - 10.0 - width).abs() < 0.1);
            }
        }
    }
}
