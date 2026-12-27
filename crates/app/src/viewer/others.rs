//! The other studies of the patient, below the series of the open one. Each has a heading that
//! opens it beside this one, and unfolds its series. Their images are never shown among those of
//! the open study: each study has its own view, and what is here says which study it is of.

use super::controls::tile_mark;
use super::{Answer, DraggedOther, StudyView, Tile, ViewContext, ViewRequest};
use crate::browser::words::count;
use crate::browser::{Card, series_thumbnail};
use crate::look::{self, DIM, Glyph, INK, REST, SMALL, WARN, Weight, widgets};
use crate::tasks::{Bus, Message, Services};
use crate::{documents, roi};
use eframe::egui::{
    Align, Color32, Context, CursorIcon, Rect, Role, Sense, Ui, WidgetInfo, pos2, vec2,
};
use std::collections::BTreeMap;
use std::time::{Duration, Instant};
use viewer_library::{PatientDifference, SeriesRow, StudyId, StudyRow};

/// More are only in the list of studies. An ID such as "0" can be that of thousands.
const MOST: usize = 100;
/// An import changes the library all the time.
const AGAIN: Duration = Duration::from_secs(2);
/// Of the words in a heading.
const WORDS: f32 = 12.0;
/// The button that leads to the headings when they are out of sight.
const BAR: f32 = 28.0;

#[derive(Default)]
pub(super) struct Others {
    /// None until they are read for the first time.
    rows: Option<Result<Vec<StudyRow>, String>>,
    /// There are more than [`MOST`].
    more: bool,
    /// The request that is not answered yet.
    asked: Option<u64>,
    when: Option<Instant>,
    /// The state of the library that was asked for last.
    changes: Option<u64>,
    unfolded: BTreeMap<StudyId, Unfolded>,
    /// Not all of the list is in sight.
    overflows: bool,
    /// To the headings, in the next frame.
    go_there: bool,
}

#[derive(Default)]
struct Unfolded {
    request: u64,
    series: Option<Result<Vec<SeriesRow>, String>>,
}

impl Others {
    fn studies(&self) -> &[StudyRow] {
        match &self.rows {
            Some(Ok(rows)) => rows,
            _ => &[],
        }
    }

    pub fn arrived(&mut self, request: u64, rows: Result<Vec<StudyRow>, String>) {
        if self.asked != Some(request) {
            return;
        }
        self.asked = None;
        self.rows = Some(rows.map(|mut rows| {
            self.more = rows.len() > MOST;
            rows.truncate(MOST);
            rows
        }));
        let there: Vec<StudyId> = self.studies().iter().map(|r| r.id).collect();
        self.unfolded.retain(|id, _| there.contains(id));
    }

    pub fn series_arrived(
        &mut self,
        request: u64,
        study: StudyId,
        series: Result<Vec<SeriesRow>, String>,
    ) {
        // It may be folded again, or asked for once more since then.
        if let Some(unfolded) = self.unfolded.get_mut(&study)
            && unfolded.request == request
        {
            unfolded.series = Some(series);
        }
    }

    /// Below the list, when it is too long to show everything.
    pub fn bar_height(&self) -> f32 {
        if self.overflows && !self.studies().is_empty() {
            BAR + 4.0
        } else {
            0.0
        }
    }

    /// So that nobody has to scroll to see that there are other studies.
    pub fn bar(&mut self, ui: &mut Ui, width: f32, overflows: bool) {
        if self.bar_height() > 0.0 {
            ui.add_space(4.0);
            let (rect, response) = ui.allocate_exact_size(vec2(width, BAR), Sense::click());
            let n = self.studies().len();
            let more = if self.more { "+" } else { "" };
            let words = match n {
                1 => "1 other study".to_owned(),
                n => format!("{n}{more} other studies"),
            };
            let (enabled, name) = (ui.is_enabled(), format!("Go to {words} of the patient"));
            response.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, &name));
            let light = match response.hovered() {
                true => look::chosen(),
                false => look::hovered(),
            };
            ui.painter().rect_filled(rect, look::radius(10.0), light);
            let words = widgets::line(ui, &words, WORDS, Weight::Semi, INK, width - 4.0);
            let at = rect.center() - words.size() / 2.0;
            ui.painter().galley(at, words, INK);
            widgets::focus(ui, &response, rect, 10.0);
            self.go_there |= response.clicked();
            response.on_hover_cursor(CursorIcon::PointingHand);
        }
        if self.overflows != overflows {
            self.overflows = overflows;
            ui.ctx().request_repaint();
        }
    }
}

impl StudyView {
    /// Reads them after the images of the open study are there, and again after changes.
    pub(super) fn follow_others(&mut self, ctx: &Context, cx: &ViewContext) {
        let others = &self.others;
        if others.asked.is_some() || others.changes == Some(cx.library_changes) || !self.answered()
        {
            return;
        }
        let since = others.when.map(|w| w.elapsed());
        if let Some(rest) = since.and_then(|s| AGAIN.checked_sub(s)) {
            ctx.request_repaint_after(rest);
            return;
        }
        self.requests += 1;
        let (view, request, study) = (self.id, self.requests, self.study);
        self.others.asked = Some(request);
        self.others.when = Some(Instant::now());
        self.others.changes = Some(cx.library_changes);
        let library = cx.services.library.clone();
        cx.services.tasks.query(move |bus: &Bus| {
            let rows = library.other_studies(study, MOST + 1);
            let answer = Answer::Others(request, rows.map_err(|e| e.to_string()));
            bus.send(Message::View(view, answer));
        });
        let unfolded: Vec<StudyId> = self.others.unfolded.keys().copied().collect();
        for study in unfolded {
            self.read_series_of(study, cx.services);
        }
    }

    /// What is known stays until the answer is there.
    fn read_series_of(&mut self, study: StudyId, services: Services) {
        self.requests += 1;
        let (view, request) = (self.id, self.requests);
        self.others.unfolded.entry(study).or_default().request = request;
        let library = services.library.clone();
        services.tasks.query(move |bus: &Bus| {
            let series = library.series(study).map_err(|e| e.to_string());
            let answer = Answer::OthersSeries(request, study, series);
            bus.send(Message::View(view, answer));
        });
    }

    /// The headings, and the series of those that are unfolded.
    pub(super) fn other_studies(
        &mut self,
        ui: &mut Ui,
        [width, side]: [f32; 2],
        cx: &mut ViewContext,
    ) {
        let Some(this) = &self.row else {
            return;
        };
        if let Some(Err(e)) = &self.others.rows {
            let words = "Other studies cannot be read";
            let words = widgets::lines(ui, words, WORDS, Weight::Medium, WARN, width, 3);
            ui.label(words).on_hover_text(e);
        }
        let mut fold = None;
        let mut go_there = std::mem::take(&mut self.others.go_there);
        for row in self.others.studies() {
            let place = cx.open.iter().find(|o| o.0 == row.id).map(|o| o.1);
            let unfolded = self.others.unfolded.get(&row.id);
            let about = About::new(this, row, place);
            let (rect, clicked) = heading(ui, width, &about, unfolded.is_some());
            if std::mem::take(&mut go_there) {
                ui.scroll_to_rect(rect, Some(Align::TOP));
            }
            match clicked {
                Some(Clicked::Open) => cx.requests.push(ViewRequest::OpenBeside(row.id)),
                Some(Clicked::Fold) => fold = Some(row.id),
                None => {}
            }
            let series = match unfolded.map(|u| &u.series) {
                Some(Some(Ok(series))) => series,
                Some(Some(Err(e))) => {
                    let words = "Its series cannot be read";
                    let words = widgets::lines(ui, words, WORDS, Weight::Medium, WARN, width, 3);
                    ui.label(words).on_hover_text(e);
                    continue;
                }
                _ => continue,
            };
            // Where it is on the screen now, in its own view.
            let partner = cx.pair.as_ref().map(|p| p.view);
            let partner = partner.filter(|v| v.study == row.id);
            for s in series {
                let is_it = |t: &Tile| t.series() == Some(s.id);
                let on = partner.and_then(|v| {
                    let tiles = v.tiles.iter().enumerate();
                    let mut there = tiles.filter(|(i, t)| v.is_visible(*i) && is_it(t));
                    there.next().map(|t| t.0)
                });
                let card = Card {
                    width,
                    side,
                    frame: on.map(|_| about.color),
                    of: Some((&about.date, about.ink)),
                };
                let (response, picture) = series_thumbnail(ui, s, card, cx.thumbnails);
                if let Some(tile) = on {
                    tile_mark(ui, picture, tile, false, about.color);
                }
                if roi::is_roi_series(s) {
                    continue;
                }
                if documents::may_have(s) && response.clicked() {
                    cx.services.ask(documents::ask(row.id, Some(s.id)));
                }
                if s.frame_count == 0 {
                    continue;
                }
                response.dnd_set_drag_payload(DraggedOther(row.id, s.id));
                if response.clicked() {
                    cx.requests.push(ViewRequest::SeriesBeside(row.id, s.id));
                }
            }
        }
        if self.others.more {
            let words = format!("Only the latest {MOST}. All are in the list of studies.");
            ui.label(widgets::lines(
                ui,
                &words,
                WORDS,
                Weight::Medium,
                DIM,
                width,
                5,
            ));
        }
        if let Some(study) = fold
            && self.others.unfolded.remove(&study).is_none()
        {
            self.read_series_of(study, cx.services);
        }
    }

    #[cfg(test)]
    pub fn asks_for_others(&self) -> bool {
        self.others.asked.is_some()
    }

    /// For `--flow`, as a click on its line does it.
    pub fn unfold_other(&mut self, study: StudyId, services: Services) {
        self.read_series_of(study, services);
    }

    /// For `--flow` and tests: the other studies, and how many series of each are unfolded.
    pub fn others_shown(&self) -> Option<Vec<(StudyId, Option<usize>)>> {
        let rows = self.others.rows.as_ref()?.as_ref().ok()?;
        let series = |id: &StudyId| match &self.others.unfolded.get(id)?.series {
            Some(Ok(series)) => Some(series.len()),
            _ => Some(0),
        };
        Some(rows.iter().map(|r| (r.id, series(&r.id))).collect())
    }
}

/// What a heading says.
struct About {
    id: StudyId,
    date: String,
    age: Option<String>,
    what: String,
    series: String,
    /// What speaks against one patient.
    differs: Option<String>,
    is_open: bool,
    /// Of the study on its images, or that of studies that are not in sight.
    color: Color32,
    /// Of its date on each of its series.
    ink: Color32,
}

impl About {
    fn new(this: &StudyRow, row: &StudyRow, place: Option<usize>) -> Self {
        let date = match look::day(&row.study_date) {
            none if none.is_empty() => "No study date".to_owned(),
            date => date,
        };
        let d = PatientDifference::between(this, row);
        let parts = [(d.id, "ID"), (d.name, "name"), (d.birth_date, "birth date")];
        let parts: Vec<&str> = parts.iter().filter(|p| p.0).map(|p| p.1).collect();
        let differs = (!parts.is_empty()).then(|| format!("Other {}", parts.join(", ")));
        let color = place.map_or(REST, look::of_study);
        let what = [row.modalities.join(" "), row.description.clone()];
        let what: Vec<String> = what.into_iter().filter(|w| !w.is_empty()).collect();
        Self {
            id: row.id,
            date,
            age: look::apart(&this.study_date, &row.study_date),
            what: what.join("  "),
            series: count(row.series_count.into(), "series", "series"),
            ink: if differs.is_some() { WARN } else { color },
            differs,
            is_open: place.is_some(),
            color,
        }
    }

    fn spoken(&self) -> String {
        let mut all = vec![format!("Compare with the study of {}", self.date)];
        all.extend(self.age.clone());
        all.push(self.what.replace("  ", " "));
        all.push(self.series.clone());
        all.extend(self.differs.clone());
        all.extend(self.is_open.then(|| "is open".to_owned()));
        all.retain(|p| !p.is_empty());
        all.join(", ")
    }
}

enum Clicked {
    Open,
    Fold,
}

/// The upper part opens the study, and the line below it unfolds its series.
fn heading(ui: &mut Ui, width: f32, about: &About, unfolded: bool) -> (Rect, Option<Clicked>) {
    const FOLD: f32 = 24.0;
    let (left, right) = (10.0, 4.0);
    let room = width - left - right;
    let line = |ui: &Ui, words: &str, color, rows| {
        widgets::lines(ui, words, WORDS, Weight::Medium, color, room, rows)
    };
    let mut texts = vec![widgets::line(
        ui,
        &about.date,
        SMALL,
        Weight::Semi,
        INK,
        room,
    )];
    // Never without its end, which says whether it is earlier or later.
    texts.extend(about.age.as_ref().map(|a| line(ui, a, DIM, 2)));
    if !about.what.is_empty() {
        texts.push(line(ui, &about.what, INK, 2));
    }
    texts.extend(about.differs.as_ref().map(|d| line(ui, d, WARN, 2)));
    let height = 10.0 + texts.iter().map(|t| t.size().y).sum::<f32>();
    let (all, _) = ui.allocate_exact_size(vec2(width, height + FOLD), Sense::hover());
    let split = all.top() + height;
    let (above, below) = (all.with_max_y(split), all.with_min_y(split));
    // By what it is, and not by its place: another study may come in above it.
    let id = ui.scope_id().with(("other study", about.id));
    let open = ui.interact(above, id.with("open"), Sense::click());
    let fold = ui.interact(below, id.with("fold"), Sense::click());
    let (enabled, spoken) = (ui.is_enabled(), about.spoken());
    open.widget_info(|| WidgetInfo::selected(Role::Button, enabled, about.is_open, &spoken));
    let series = format!("Series of the study of {}", about.date);
    fold.widget_info(|| WidgetInfo::selected(Role::Button, enabled, unfolded, &series));
    for response in [&open, &fold] {
        if response.gained_focus() {
            ui.scroll_to_rect(all, None);
        }
    }
    if ui.is_rect_visible(all) {
        let painter = ui.painter();
        painter.rect_filled(all, look::radius(10.0), look::hovered());
        for (response, rect) in [(&open, above), (&fold, below)] {
            if response.hovered() {
                painter.rect_filled(rect, look::radius(10.0), look::hovered());
            }
        }
        let bar = Rect::from_min_max(
            pos2(all.left() + 3.0, all.top() + 8.0),
            pos2(all.left() + 6.0, all.bottom() - 8.0),
        );
        painter.rect_filled(bar, look::radius(1.5), about.color);
        let mut at = all.min + vec2(left, 6.0);
        for text in texts {
            let height = text.size().y;
            painter.galley(at, text, INK);
            at.y += height;
        }
        let words = widgets::line(ui, &about.series, WORDS, Weight::Semi, DIM, room - 18.0);
        let middle = below.center().y - 2.0;
        painter.galley(pos2(at.x, middle - words.size().y / 2.0), words, DIM);
        let glyph = if unfolded { Glyph::Down } else { Glyph::Next };
        glyph.paint(painter, pos2(all.right() - 12.0, middle), 13.0, DIM);
        widgets::focus(ui, &open, above, 10.0);
        widgets::focus(ui, &fold, below, 10.0);
    }
    let clicked = match () {
        _ if open.clicked() => Some(Clicked::Open),
        _ if fold.clicked() => Some(Clicked::Fold),
        _ => None,
    };
    let about_it = [&about.what, &about.series].map(String::as_str).join(", ");
    let words = match about.is_open {
        true => format!("{about_it}\nIs open. Click to see it beside this study"),
        false => format!("{about_it}\nClick to open it beside this study"),
    };
    let hand = CursorIcon::PointingHand;
    open.on_hover_cursor(hand).on_hover_text(words);
    let words = if unfolded {
        "Hide its series"
    } else {
        "Show its series"
    };
    fold.on_hover_cursor(hand).on_hover_text(words);
    (all, clicked)
}

/// On the image below a dragged series of another study.
pub(super) fn drop_hint(ui: &Ui, rect: Rect, own: bool) {
    ui.painter()
        .rect_filled(rect, 0.0, crate::theme::ACCENT.gamma_multiply(0.25));
    if own {
        return;
    }
    let words = "Opens beside this study";
    let words = widgets::line(
        ui,
        words,
        look::BODY,
        Weight::Semi,
        INK,
        rect.width() - 24.0,
    );
    let ground = Rect::from_center_size(rect.center(), words.size() + vec2(24.0, 14.0));
    look::float(ui.painter(), ground, ground.height() / 2.0);
    let at = ground.center() - words.size() / 2.0;
    ui.painter().galley(at, words, INK);
}
