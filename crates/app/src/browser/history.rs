//! All studies of the patient whose study is selected, beside the list.

use super::fit::RowSize;
use super::split::{self, PADDING};
use super::table::{NAME_HIDDEN, Reveal};
use super::{Browser, BrowserContext, dates, words};
use crate::look::{self, DIM, INK, Weight, widgets};
use crate::pacs::distant::{self, Spot};
use eframe::egui::{self, Color32, Rect, Role, Sense, Ui, WidgetInfo, pos2, vec2};
use std::collections::HashMap;
use viewer_library::{StudyFilter, StudyId, StudyRow, display_name};

/// Two lines of text and the room around them.
fn height(size: RowSize) -> f32 {
    2.0 * step(size) + 6.0
}

/// From one line of text to the next.
fn step(size: RowSize) -> f32 {
    size.text() + 3.0
}

impl Browser {
    /// Goes to a study in the list. Filters and albums that hide it are taken away.
    pub fn find(&mut self, study: StudyId) {
        self.finding = Some(study);
    }

    /// Studies in the list of the patient. For the tests and `--flow`.
    pub fn history_len(&self) -> usize {
        self.history.len()
    }

    /// The colour of a study among all of the patient who is selected, the newest first. The
    /// same beside its line in the list.
    pub(super) fn color_of(&self, study: StudyId) -> Option<Color32> {
        self.history
            .iter()
            .position(|r| r.id == study)
            .map(color_at)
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
            None if self.query.album.is_some()
                || self.query.only.is_some()
                || self.query.filter != StudyFilter::default() =>
            {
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
        let rows = std::mem::take(&mut self.history);
        let focus = self.selection.focus().map(|f| f.1);
        let shown = focus.is_some_and(|f| rows.iter().any(|r| r.id == f));
        let name = rows.first().filter(|_| shown);
        let hidden = self.names_hidden;
        let shown_name = |name: &str| match hidden {
            true => NAME_HIDDEN.to_owned(),
            false => display_name(name),
        };
        let name = name.map(|r| shown_name(&r.patient_name));
        let name = name.filter(|n| !n.trim().is_empty());
        let body = split::title(ui, rect, name.as_deref().unwrap_or("History"), "History");
        let away = &cx.distant.0;
        let times = rows.iter().rev();
        let times = times.map(|r| (r.study_date.as_str(), r.study_time.as_str()));
        let mut spots = distant::merge(&times.collect::<Vec<_>>(), away);
        spots.reverse();
        if shown {
            split::part(ui, body, "history-rows", |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show_rows(ui, height(self.rows), spots.len(), |ui, visible| {
                        for spot in &spots[visible] {
                            let i = match *spot {
                                // They begin with the oldest there.
                                Spot::Here(i) => rows.len() - 1 - i,
                                Spot::Away(i) => {
                                    let row = away[i].row(ui, height(self.rows));
                                    if row.double_clicked() {
                                        distant::fetch(&away[i], cx.services);
                                    } else if row.clicked() {
                                        distant::choose(ui, &away[i]);
                                    }
                                    continue;
                                }
                            };
                            let on = focus == Some(rows[i].id);
                            // Of a patient with several names: whose files these are.
                            let own = &rows[i].patient_name;
                            let own = (*own != rows[0].patient_name).then(|| shown_name(own));
                            let row = history_row(ui, &rows[i], own, color_at(i), on, self.rows);
                            if row.double_clicked() {
                                self.open(rows[i].id, None, &mut cx.requests);
                            } else if row.clicked() && !on {
                                self.find(rows[i].id);
                            }
                        }
                    });
            });
            distant::panel(ui, away, cx.services);
            distant::note(ui, body, cx.distant.1.as_ref());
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

fn color_at(place: usize) -> Color32 {
    look::STUDIES.get(place).copied().unwrap_or(look::REST)
}

fn history_row(
    ui: &mut Ui,
    row: &StudyRow,
    name: Option<String>,
    color: Color32,
    on: bool,
    lines: RowSize,
) -> egui::Response {
    let size = vec2(ui.available_width(), height(lines));
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let title = match row.description.trim() {
        "" => "unknown",
        text => text,
    };
    let title = match name {
        Some(name) => format!("{name}: {title}"),
        None => title.to_owned(),
    };
    let modality = row.modalities.join(", ");
    let date = dates::taken(&row.study_date, &row.study_time);
    let count = words::count(row.frame_count.into(), "image", "images");
    response.widget_info(|| {
        let text = format!("History: {title}, {modality}, {date}, {count}");
        WidgetInfo::selected(Role::Button, true, on, text)
    });
    split::ground(ui, rect, on, response.hovered());
    if response.has_focus() {
        split::frame(ui, rect);
    }
    let mut inner = rect.shrink2(vec2(PADDING, 3.0));
    let dot = pos2(inner.left() + 4.0, inner.top() + 8.5);
    ui.painter().circle_filled(dot, 4.0, color);
    inner.min.x += 14.0;
    let [top, bottom] = [inner.top(), inner.top() + step(lines)];
    // The date is never cut for the word behind the number.
    let small = |t: &str| {
        widgets::line(ui, t, lines.text() - 1.0, Weight::Medium, DIM, 400.0)
            .size()
            .x
    };
    let short = small(&date) + small(&count) + 2.0 * PADDING > inner.width();
    let shown = match short {
        true => format!("{} im", row.frame_count),
        false => count.clone(),
    };
    let fits = small(&date) + small(&shown) + 2.0 * PADDING <= inner.width();
    let shown = if fits { shown } else { String::new() };
    for (y, left, right, bold) in [
        (top, title.as_str(), modality.as_str(), true),
        (bottom, date.as_str(), shown.as_str(), false),
    ] {
        two_ends(ui, inner, y, left, right, bold, lines);
    }
    response
}

/// Text at the left and at the right of a line. The right one stays whole.
fn two_ends(ui: &Ui, rect: Rect, y: f32, left: &str, right: &str, bold: bool, lines: RowSize) {
    let small = lines.text() - 1.0;
    let (size, weight, color) = match bold {
        true => (lines.text(), Weight::Semi, INK),
        false => (small, Weight::Medium, DIM),
    };
    let end = widgets::line(ui, right, small, Weight::Medium, DIM, rect.width());
    let room = rect.width() - end.size().x - PADDING;
    let start = widgets::line(ui, left, size, weight, color, room);
    let painter = ui.painter();
    painter.galley(egui::pos2(rect.left(), y), start, color);
    let at = egui::pos2(rect.right() - end.size().x, y);
    painter.galley(at, end, DIM);
}
