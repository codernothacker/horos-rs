//! All studies of the patient whose study is selected, beside the list.

use super::split::{self, PADDING};
use super::{Browser, BrowserContext, dates, table::Reveal, words};
use crate::theme;
use eframe::egui::{self, Rect, Role, Sense, Stroke, StrokeKind, Ui, WidgetInfo, vec2};
use std::collections::HashMap;
use viewer_library::{StudyFilter, StudyId, StudyRow, display_name};

/// Two lines of text.
const ROW: f32 = 34.0;

impl Browser {
    /// Goes to a study in the list. Filters and albums that hide it are taken away.
    pub fn find(&mut self, study: StudyId) {
        self.finding = Some(study);
    }

    /// Looks for the study when the list is there.
    pub(super) fn go_on_finding(&mut self) {
        let Some(study) = self.finding.filter(|_| self.settled() && !self.asked_place) else {
            return;
        };
        if let Some(index) = self.loaded_places().get(&study) {
            self.found_place(study, Some(*index));
            return;
        }
        self.asked_place = true;
        self.ask_place(study);
    }

    pub(super) fn found_place(&mut self, study: StudyId, place: Option<u32>) {
        if self.finding != Some(study) {
            return;
        }
        match place {
            Some(index) => {
                self.finding = None;
                self.select(index, study);
                self.scroll_to = Some(Reveal::Study(index));
            }
            None if self.query.album.is_some() || self.query.filter != StudyFilter::default() => {
                self.clear_filters();
                self.show_album(None);
            }
            // Deleted meanwhile.
            None => self.finding = None,
        }
    }

    /// Answers of work that looked at every study of the list.
    pub(super) fn place_answer(&mut self, generation: u64, study: StudyId, place: Option<u32>) {
        self.asked_place = false;
        if generation == self.generation {
            self.found_place(study, place);
        }
    }

    pub(super) fn history_ui(&mut self, ui: &mut Ui, cx: &mut BrowserContext) {
        let rect = ui.max_rect();
        ui.painter().rect_filled(rect, 0.0, theme::WELL);
        let rows = std::mem::take(&mut self.history);
        let focus = self.selection.focus().map(|f| f.1);
        let shown = focus.is_some_and(|f| rows.iter().any(|r| r.id == f));
        let name = rows.first().filter(|_| shown);
        let name = name.map(|r| display_name(&r.patient_name));
        let name = name.filter(|n| !n.trim().is_empty());
        let body = split::title(ui, rect, name.as_deref().unwrap_or("History"), "History");
        if shown {
            split::part(ui, body, "history-rows", |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show_rows(ui, ROW, rows.len(), |ui, visible| {
                        for i in visible {
                            let on = focus == Some(rows[i].id);
                            let row = history_row(ui, &rows[i], i as u32, on);
                            if row.double_clicked() {
                                self.open(rows[i].id, None, &mut cx.requests);
                            } else if row.clicked() && !on {
                                self.find(rows[i].id);
                            }
                        }
                    });
            });
        }
        self.history = rows;
    }

    /// For looking up what is on the screen now.
    pub(super) fn loaded_places(&self) -> HashMap<StudyId, u32> {
        let rows = self.pages.iter().flat_map(|(page, rows)| {
            let places = page * super::PAGE..;
            rows.iter().map(|r| r.id).zip(places)
        });
        rows.collect()
    }

    /// As [`Self::loaded_places`], and in the list of patients also for the other studies of the
    /// one who is selected: they are where the patient is. Not after studies were deleted.
    pub(super) fn places_with_history(&self) -> HashMap<StudyId, u32> {
        let mut places = self.loaded_places();
        if self.view == super::View::Patients
            && let Some(patient) = self.history.first().map(|r| r.patient)
        {
            let mut rows = self
                .pages
                .iter()
                .flat_map(|(p, rows)| rows.iter().zip(p * super::PAGE..));
            if let Some((_, place)) = rows.find(|(r, _)| r.patient == patient) {
                for row in &self.history {
                    places.entry(row.id).or_insert(place);
                }
            }
        }
        places
    }
}

fn history_row(ui: &mut Ui, row: &StudyRow, line: u32, on: bool) -> egui::Response {
    let size = vec2(ui.available_width(), ROW);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let title = match row.description.trim() {
        "" => "unknown",
        text => text,
    };
    let modality = row.modalities.join("\\");
    let date = dates::taken(&row.study_date, &row.study_time);
    let count = words::count(row.frame_count.into(), "image", "images");
    response.widget_info(|| {
        let text = format!("History: {title}, {modality}, {date}, {count}");
        WidgetInfo::selected(Role::Button, true, on, text)
    });
    let fill = if on {
        Some(theme::SELECTED)
    } else {
        split::stripe(line)
    };
    let painter = ui.painter();
    if let Some(fill) = fill {
        painter.rect_filled(rect, 0.0, fill);
    }
    if response.hovered() || response.has_focus() {
        let stroke = Stroke::new(1.0, theme::LINE);
        painter.rect_stroke(rect, 0.0, stroke, StrokeKind::Inside);
    }
    let inner = rect.shrink2(vec2(PADDING, 3.0));
    let [top, bottom] = [inner.top(), inner.top() + 14.0];
    for (y, left, right, bold) in [
        (top, title, modality.as_str(), true),
        (bottom, date.as_str(), count.as_str(), false),
    ] {
        two_ends(ui, inner, y, left, right, bold, on);
    }
    response
}

/// Text at the left and at the right of a line. The right one stays whole.
fn two_ends(ui: &Ui, rect: Rect, y: f32, left: &str, right: &str, bold: bool, on: bool) {
    let dim = if on { theme::TEXT } else { theme::DIM };
    let color = if bold { theme::TEXT } else { dim };
    let end = theme::line(ui, right, theme::SMALL, dim, rect.width());
    let room = rect.width() - end.size().x - PADDING;
    let start = if bold {
        theme::bold_line(ui, left, theme::SMALL, color, room)
    } else {
        theme::line(ui, left, theme::SMALL, color, room)
    };
    let painter = ui.painter();
    painter.galley(egui::pos2(rect.left(), y), start, color);
    let at = egui::pos2(rect.right() - end.size().x, y);
    painter.galley(at, end, dim);
}
