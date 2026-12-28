//! The view "Patients": at the left everybody with a picture, and at the right the one that is
//! chosen, see [`super::page`]. The table with all columns is the other view.

use super::names::{Name, name};
use super::table::Reveal;
use super::work::Done;
use super::{Answer, Browser, BrowserContext, PAGE, Request, TOOLBAR, dates, icons, split, words};
use crate::guide;
use crate::look::{self, DIM, Glyph, INK, Size, WARN, Weight, widgets};
use crate::roi::is_roi_series;
use crate::tasks::{Bus, Message, Services};
use crate::theme::Symbol;
use eframe::egui::{
    self, Color32, Key, Margin, Mesh, Popup, Pos2, Rect, Role, Sense, Shape, Stroke, StrokeKind,
    Ui, Vec2, WidgetInfo, pos2, vec2,
};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use viewer_library::{PatientId, SeriesRow, StudyId, StudyQuery, StudyRow, StudySort};

/// How the studies are listed. The program remembers it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum View {
    /// Each patient once, and one of them in large.
    #[default]
    Patients,
    /// Every study with all columns.
    Table,
}

/// The first two of the words above the list, as intervals of the filter.
const TIMES: [(Option<&str>, &str); 3] = [(Some("0"), "Today"), (Some("6"), "Week"), (None, "All")];
/// Pictures of rows that were scrolled past are read again when they are needed.
const FACES: usize = 600;

/// What a row shows besides its study.
#[derive(Clone, Default)]
pub struct Face {
    /// The series with the most images.
    pub series: Option<SeriesRow>,
    /// Another patient has the same name.
    pub same_name: bool,
}

#[derive(Default)]
pub struct Faces {
    known: HashMap<StudyId, Face>,
    /// They may be out of date, but are shown until the new ones are here.
    old: bool,
    missing: Vec<(StudyId, PatientId)>,
    waits: bool,
}

impl Faces {
    pub fn read_again(&mut self) {
        self.old = true;
    }

    pub fn arrived(&mut self, faces: Vec<(StudyId, Face)>) {
        self.waits = false;
        if self.known.len() > FACES {
            self.known.clear();
        }
        self.known.extend(faces);
    }

    fn get(&mut self, row: &StudyRow) -> Face {
        let known = self.known.get(&row.id);
        if known.is_none() || self.old {
            self.missing.push((row.id, row.patient));
        }
        known.cloned().unwrap_or_default()
    }
}

/// Who it is, in one line for people and screen readers.
pub fn facts(row: &StudyRow) -> Vec<String> {
    let mut facts = Vec::new();
    if !row.patient_id.trim().is_empty() {
        facts.push(row.patient_id.trim().to_owned());
    }
    if !row.patient_birth_date.is_empty() {
        facts.push(format!("born {}", dates::long(&row.patient_birth_date)));
    }
    facts.extend(dates::age_in_words(&row.patient_birth_date, None));
    match row.patient_sex.trim() {
        "" => {}
        "F" => facts.push("female".into()),
        "M" => facts.push("male".into()),
        "O" => facts.push("other sex".into()),
        sex => facts.push(format!("sex {sex}")),
    }
    if row.other_spellings > 0 {
        let n = row.other_spellings.into();
        facts.push(format!(
            "and {}",
            words::count(n, "other name", "other names")
        ));
    }
    facts
}

/// What was done, or by which machine.
pub fn title(row: &StudyRow) -> String {
    match row.description.trim() {
        "" => match row.modalities.join(", ") {
            text if text.is_empty() => "Study".into(),
            text => text,
        },
        text => text.to_owned(),
    }
}

/// The places of the parts, for a window of any size.
struct Places {
    size: Size,
    search: Rect,
    panel: Rect,
    page: Rect,
}

impl Places {
    fn new(whole: Rect) -> Self {
        let size = Size::of(whole.size());
        let edge = size.edge();
        let width = match size {
            Size::Usual => 352.0,
            Size::Small => (whole.width() * 0.29).clamp(210.0, 300.0),
        };
        let inner = whole.shrink(edge);
        let search = Rect::from_min_size(inner.min, vec2(width, size.control()));
        let gap = if size == Size::Usual { 16.0 } else { 10.0 };
        let panel = Rect::from_min_max(
            pos2(inner.left(), search.bottom() + gap),
            pos2(search.right(), inner.bottom()),
        );
        let page = Rect::from_min_max(
            pos2(search.right() + 2.5 * edge, whole.top()),
            whole.max - vec2(edge, 0.0),
        );
        Self {
            size,
            search,
            panel,
            page,
        }
    }
}

impl Browser {
    /// The patients or the table. What is selected stays so.
    pub fn show_view(&mut self, view: View) {
        if self.view == view {
            return;
        }
        self.view = view;
        self.outline = Default::default();
        self.leave_series();
        self.read_again(super::Again::Data);
        self.scroll_to = None;
        self.to_selection = true;
    }

    /// The query as the view needs it.
    pub(super) fn asked(&self) -> StudyQuery {
        let mut query = self.query.clone();
        query.filter = self.active_filter();
        if self.view == View::Patients {
            query.one_of_each_patient = true;
            (query.sort, query.descending) = (StudySort::StudyDate, true);
            // One searches for somebody without knowing when.
            if !query.filter.text.trim().is_empty() {
                query.filter.study_date = None;
            }
        }
        query
    }

    /// There is always somebody on the page.
    pub(super) fn choose_somebody(&mut self) {
        if self.view != View::Patients || !self.settled() || self.locating {
            return;
        }
        if self.selection.focus().is_some() || self.finding.is_some() || self.go_to.is_some() {
            return;
        }
        let last = self.total.unwrap_or(0).saturating_sub(1);
        let index = self.selection.place().unwrap_or(0).min(last);
        if let Some(study) = self.row(index).map(|r| r.id) {
            self.select(index, study);
        }
    }

    /// Reads what the visible rows need.
    pub(super) fn follow_faces(&mut self, services: Services) {
        if self.faces.waits || self.faces.missing.is_empty() {
            self.faces.missing.clear();
            return;
        }
        let missing = std::mem::take(&mut self.faces.missing);
        (self.faces.waits, self.faces.old) = (true, false);
        let library = services.library.clone();
        services.tasks.query(move |bus: &Bus| {
            let patients: Vec<PatientId> = missing.iter().map(|m| m.1).collect();
            // Without them nobody is warned, so rather warn too often.
            let same = library.namesakes(&patients).unwrap_or(patients);
            let face = |(study, patient): (StudyId, PatientId)| {
                let rows = library.series(study).unwrap_or_default();
                let rows = rows.into_iter().filter(|s| !is_roi_series(s));
                let series = rows.max_by_key(|s| (s.frame_count, std::cmp::Reverse(s.id)));
                let same_name = same.contains(&patient);
                (study, Face { series, same_name })
            };
            let faces = missing.into_iter().map(face).collect();
            bus.send(Message::Browser(Answer::Faces(faces)));
        });
    }

    pub(super) fn faces_settled(&self) -> bool {
        !self.faces.waits
    }

    /// For the flow.
    pub fn show_drawer(&mut self, open: bool) {
        self.drawer = open;
    }

    /// For the flow.
    pub fn step_to_oldest(&mut self) {
        let oldest = self.history.last().map(|r| r.id);
        if let (Some((place, _)), Some(oldest)) = (self.selection.focus(), oldest) {
            self.select(place, oldest);
        }
    }

    /// Goes to another study of the patient on the page: 1 is the one before in time.
    pub(super) fn step_in_time(&mut self, by: isize) {
        let Some((place, study)) = self.selection.focus() else {
            return;
        };
        let at = self.history.iter().position(|r| r.id == study);
        let to = at.and_then(|i| self.history.get(i.checked_add_signed(by)?));
        if let Some(to) = to.map(|r| r.id) {
            self.select(place, to);
        }
    }

    pub(super) fn patients_ui(&mut self, ui: &mut Ui, cx: &mut BrowserContext) {
        let whole = ui.available_rect_before_wrap();
        ground(ui, whole);
        let places = Places::new(whole);
        self.page_ui(ui, places.page, places.size, cx);
        split::free(ui, places.search, "find", |ui| {
            self.find_ui(ui, places.size)
        });
        look::float(ui.painter(), places.panel, 30.0);
        split::part(ui, places.panel, "patients", |ui| {
            self.panel(ui, places.size, cx)
        });
        let edge = places.size.edge();
        let top = Rect::from_min_max(
            pos2(places.page.left(), whole.top() + edge),
            pos2(
                whole.right() - edge,
                whole.top() + edge + places.size.control(),
            ),
        );
        let lower = (places.size.control() - places.size.segments()) / 2.0;
        let switch = top.translate(vec2(0.0, lower));
        split::free(ui, switch, "switch", |ui| {
            self.view_switch(ui, places.size, cx)
        });
        split::free(ui, top, "top", |ui| self.top_ui(ui, places.size, cx));
    }

    /// The field that looks through everything.
    fn find_ui(&mut self, ui: &mut Ui, size: Size) {
        let rect = ui.max_rect();
        guide::seen(ui, TOOLBAR, "search", rect);
        let height = rect.height();
        look::float(ui.painter(), rect, height / 2.0);
        let left = rect.left() + height * 0.4;
        let y = rect.center().y;
        Glyph::Find.paint(ui.painter(), pos2(left + 10.0, y), 20.0, DIM);
        let mut text = self.form.plain.text.clone();
        let end = if text.is_empty() {
            let keys = widgets::line(
                ui,
                &crate::keys::for_search(),
                look::SMALL,
                Weight::Medium,
                DIM,
                60.0,
            );
            let at = pos2(
                rect.right() - height * 0.4 - keys.size().x,
                y - keys.size().y / 2.0,
            );
            ui.painter().galley(at, keys, DIM);
            at.x
        } else {
            let at = Rect::from_center_size(
                pos2(rect.right() - height * 0.5, y),
                Vec2::splat(size.control() - 14.0),
            );
            split::part(ui, at, "clear", |ui| {
                let side = at.width();
                if widgets::plain(ui, side, Glyph::Close, false, "Clear search", "").clicked() {
                    self.search("");
                }
            });
            at.left()
        };
        let place = Rect::from_min_max(
            pos2(left + 32.0, y - 12.0),
            pos2((end - 6.0).max(left + 40.0), y + 12.0),
        );
        let field = egui::TextEdit::singleline(&mut text)
            .font(look::text(look::BODY, Weight::Medium))
            .text_color(INK)
            .frame(egui::Frame::NONE)
            .margin(Margin::ZERO)
            .min_size(vec2(0.0, 24.0))
            .align(egui::Align2::LEFT_CENTER)
            .hint_text("Find any patient or study");
        let field = ui.put(place, field);
        if std::mem::take(&mut self.focus_search) {
            field.request_focus();
        }
        if field.has_focus() {
            let line = Stroke::new(1.5, Color32::from_white_alpha(0x80));
            let round = look::radius(height / 2.0);
            let inside = StrokeKind::Inside;
            ui.painter().rect_stroke(rect, round, line, inside);
        }
        if field.changed() {
            self.search(&text);
        }
        if ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, Key::F)) {
            self.focus_search = true;
            ui.ctx().request_repaint();
        }
    }

    /// The patients, or in their place the albums, sources and activity.
    fn panel(&mut self, ui: &mut Ui, size: Size, cx: &mut BrowserContext) {
        let rect = ui.max_rect();
        let side = if size == Size::Usual { 24.0 } else { 14.0 };
        let head = Rect::from_min_size(
            rect.min + vec2(side, 10.0),
            vec2(rect.width() - side - 10.0, 40.0),
        );
        split::part(ui, head, "panel-head", |ui| self.panel_head(ui, size));
        let mut top = head.bottom() + 4.0;
        let inner = |top: f32, bottom: f32| {
            Rect::from_x_y_ranges(rect.left() + 12.0..=rect.right() - 12.0, top..=bottom)
        };
        if self.drawer {
            let place = inner(top, rect.bottom() - 16.0);
            split::part(ui, place, "drawer", |ui| self.side(ui, cx));
            return;
        }
        // What is left out, or found beyond the words, must be seen. The words above say the
        // interval themselves.
        let mut filter = self.active_filter();
        if !filter.sounds_alike {
            // It is in the box above.
            filter.text.clear();
            filter.all_texts = false;
        }
        if self.interval().is_some() {
            filter.study_date = None;
        }
        let only = self.query.only.is_some();
        if only || self.query.album.is_some() || filter != Default::default() {
            let place = inner(top, rect.bottom()).shrink2(vec2(side - 12.0, 0.0));
            split::part(ui, place, "chips", |ui| {
                self.active_filters(ui);
                top = ui.min_rect().bottom() + 8.0;
            });
        }
        let foot = self.panel_foot(ui, inner(top, rect.bottom() - 10.0), cx);
        let list = inner(top, foot - 4.0);
        split::part(ui, list, "patient-rows", |ui| {
            let body = ui.max_rect();
            guide::seen(ui, TOOLBAR, "rows", body);
            if let Some(error) = &self.error {
                let title = "The study list cannot be read";
                crate::theme::notice(ui, body, title, error, crate::theme::ERROR);
                return;
            }
            match self.total {
                None => {}
                Some(0) => self.nobody(ui, body),
                Some(total) => {
                    let row = row_height(size);
                    self.focus_area(ui, body, total, row, cx);
                    self.patient_rows(ui, total, size, cx);
                    self.jump_note(ui, body);
                }
            }
        });
    }

    fn interval(&self) -> Option<&'static str> {
        let last = self.form.last_days()?;
        let found = TIMES.iter().find(|t| t.0 == Some(last));
        found.map(|t| t.1)
    }

    fn panel_head(&mut self, ui: &mut Ui, size: Size) {
        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = if size == Size::Usual { 18.0 } else { 12.0 };
            let font = if size == Size::Usual {
                19.0
            } else {
                look::LARGE
            };
            if self.drawer {
                let words = widgets::line(ui, "Albums & sources", font, Weight::Bold, INK, 200.0);
                let (at, _) = ui.allocate_exact_size(words.size(), Sense::hover());
                ui.painter().galley(at.min, words, INK);
            } else {
                let everything = !self.form.plain.text.trim().is_empty();
                let now = match self.interval() {
                    _ if everything => Some("All"),
                    None if self.form.interval().is_some() => None,
                    None => Some("All"),
                    name => name,
                };
                for (last, name) in TIMES {
                    if word(ui, name, font, now == Some(name)).clicked() {
                        if everything {
                            self.form.plain.text.clear();
                        }
                        self.form.set_last(last);
                        self.apply_filter();
                        self.show_all_again();
                    }
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let hint = "Albums, Sources and Activity";
                if widgets::plain(ui, 34.0, Glyph::Library, self.drawer, hint, "").clicked() {
                    self.drawer ^= true;
                }
                if let Some(total) = self.total.filter(|_| !self.drawer) {
                    let room = (ui.available_width() - 4.0).max(0.0);
                    let lay = |ui: &Ui, text: &str| {
                        widgets::line(ui, text, look::NOTE, Weight::Medium, DIM, room)
                    };
                    let mut text = lay(ui, &words::count(total.into(), "patient", "patients"));
                    if text.elided {
                        text = lay(ui, &total.to_string());
                    }
                    let (at, _) = ui.allocate_exact_size(text.size(), Sense::hover());
                    ui.painter().galley(at.min, text, DIM);
                }
            });
        });
    }

    /// What goes on and what waits for the user. Returns where it begins.
    fn panel_foot(&mut self, ui: &mut Ui, rect: Rect, cx: &mut BrowserContext) -> f32 {
        let undecided = self.overview.undecided();
        let mut top = rect.bottom();
        if undecided > 0 {
            top -= 36.0;
            let place = Rect::from_min_size(pos2(rect.left(), top), vec2(rect.width(), 32.0));
            let words = words::count(
                undecided as u64,
                "file needs a decision",
                "files need a decision",
            );
            let response = ui.interact(place, ui.scope_id().with("undecided"), Sense::click());
            response.widget_info(|| WidgetInfo::labeled(Role::Button, true, &words));
            let round = look::radius(16.0);
            let line = Stroke::new(1.0, WARN.gamma_multiply(0.7));
            if response.hovered() || response.has_focus() {
                ui.painter().rect_filled(place, round, look::hovered());
            }
            ui.painter()
                .rect_stroke(place, round, line, StrokeKind::Inside);
            icons::Attention.draw(ui.painter(), place.left_center() + vec2(18.0, 0.0), WARN);
            let room = place.width() - 40.0;
            let words = widgets::line(ui, &words, look::NOTE, Weight::Medium, WARN, room);
            let at = place.left_center() + vec2(32.0, -words.size().y / 2.0);
            ui.painter().galley(at, words, WARN);
            if response.clicked() {
                self.decide();
            }
        }
        // The rest is in the drawer.
        if let Some(activity) = cx.activity.first() {
            top -= 46.0;
            let place = Rect::from_min_size(pos2(rect.left(), top), vec2(rect.width(), 42.0));
            split::part(ui, place, "goes-on", |ui| {
                super::side::activity_row(ui, activity, cx);
            });
        }
        top
    }

    fn nobody(&self, ui: &Ui, body: Rect) {
        let text = !self.query.filter.text.trim().is_empty();
        let (title, detail) = match () {
            _ if text => (
                "No study matches",
                "Names, IDs, accession numbers, descriptions and comments were searched.",
            ),
            _ if self.interval() == Some("Today") => {
                ("Nothing from today", "\"All\" shows every patient.")
            }
            _ if self.query.filter != Default::default()
                || self.query.album.is_some()
                || self.query.only.is_some() =>
            {
                (
                    "No study matches",
                    "\"All\" and the crosses above show more.",
                )
            }
            _ => (
                "The library is empty",
                "Import a folder, or drop files and folders with DICOM images here.",
            ),
        };
        crate::theme::notice(ui, body, title, detail, INK);
    }

    fn patient_rows(&mut self, ui: &mut Ui, total: u32, size: Size, cx: &mut BrowserContext) {
        let row = row_height(size);
        ui.spacing_mut().item_spacing.y = 0.0;
        thin_bars(ui);
        let height = ui.available_height();
        let mut area = egui::ScrollArea::vertical().auto_shrink([false, false]);
        if let Some(Reveal::Study(index) | Reveal::Line(index)) = self.scroll_to.take() {
            let id = ui.make_persistent_id(egui::IdSalt::new("patients"));
            let state = egui::scroll_area::State::load(ui.ctx(), id);
            let offset = state.map_or(0.0, |s| s.clamped_offset().y);
            let top = index as f32 * row;
            let least = (top + row - height).max(0.0);
            area = area.vertical_scroll_offset(offset.clamp(least.min(top), top));
        }
        let now = chrono::Utc::now().timestamp();
        area.id_salt("patients")
            .show_rows(ui, row, total as usize, |ui, visible| {
                let last = visible.end.saturating_sub(1);
                self.visible = (visible.start as u32, last as u32);
                for index in visible {
                    self.patient_row(ui, index as u32, size, now, cx);
                }
            });
        self.arrive();
    }

    fn patient_row(
        &mut self,
        ui: &mut Ui,
        index: u32,
        size: Size,
        now: i64,
        cx: &mut BrowserContext,
    ) {
        let space = vec2(ui.available_width(), row_height(size));
        let (rect, response) = ui.allocate_exact_size(space, Sense::click_and_drag());
        let Some(row) = self.row(index).cloned() else {
            if self.settled() {
                self.want_page(index / PAGE, cx.services);
            }
            let bar = Rect::from_min_size(rect.min + vec2(78.0, 24.0), vec2(120.0, 8.0));
            let round = look::radius(4.0);
            ui.painter().rect_filled(bar, round, look::hovered());
            return;
        };
        let face = self.faces.get(&row);
        let focus = self.selection.focus();
        // Another study of the same patient may be on the page.
        let here = focus.is_some_and(|(place, study)| study == row.id || place == index);
        let on = self.selection.contains(row.id)
            || (here && focus.is_some_and(|f| self.selection.contains(f.1)));
        let who = name(&row.patient_name);
        let title = title(&row);
        let when = dates::short(&row.study_date, &row.study_time);
        let report = cx.reports.of(&row);
        let clash = row.conflict_count > 0;
        let age = dates::since(&row.study_date, &row.study_time, now);
        let fresh = icons::Fresh::of(age, now - row.date_arrived);
        response.widget_info(|| {
            let mut words = vec![who.line()];
            words.extend(facts(&row));
            words.extend([title.clone(), when.clone()]);
            for (is, mark) in [
                (row.locked, "locked"),
                (clash, "needs a decision"),
                (!report.is_empty(), report),
                (face.same_name, "another patient has this name"),
            ] {
                if is {
                    words.push(mark.to_owned());
                }
            }
            WidgetInfo::selected(Role::Button, true, on, words.join(", "))
        });
        let round = look::radius(look::CARD);
        if on {
            ui.painter().rect_filled(rect, round, look::chosen());
        } else if response.hovered() {
            ui.painter().rect_filled(rect, round, look::hovered());
        }
        if here && (!on || self.selection.len() > 1) || response.has_focus() {
            let line = Stroke::new(1.0, Color32::from_white_alpha(0x60));
            let inside = StrokeKind::Inside;
            ui.painter().rect_stroke(rect, round, line, inside);
        }
        let small = size == Size::Small;
        let side = if small { 40.0 } else { 52.0 };
        let left = rect.left() + if small { 8.0 } else { 12.0 };
        let middle = rect.center().y;
        let place = Rect::from_center_size(pos2(left + side / 2.0, middle), Vec2::splat(side));
        let pixels = (side * ui.pixels_per_point()) as u32;
        let view = match &face.series {
            Some(series) => cx.thumbnails.get(series, [pixels; 2]),
            None => Default::default(),
        };
        let kind = row.modalities.first().map_or("", String::as_str);
        let instead = if view.failed { "No preview" } else { kind };
        widgets::picture(ui, place, view.texture, instead);

        // The time at the right, and below it the signs.
        let right = rect.right() - 12.0;
        let time = widgets::line(ui, &when, look::NOTE, Weight::Medium, DIM, 76.0);
        let words = time.size().x;
        let mut signs: Vec<(&dyn Symbol, Color32)> = Vec::new();
        if clash {
            signs.push((&icons::Attention, WARN));
        }
        if row.locked {
            signs.push((&icons::Lock, DIM));
        }
        if row.merged_count > 0 {
            let color = if row.merged_patients { WARN } else { DIM };
            signs.push((&icons::Merged, color));
        }
        let signs_wide = 16.0 * signs.len() as f32 + if report.is_empty() { 0.0 } else { 20.0 };
        let high = if signs_wide > 0.0 { 10.0 } else { 0.0 };
        let at = pos2(right - words, middle - high - time.size().y / 2.0);
        ui.painter().galley(at, time, DIM);
        let mut x = right - 7.0;
        for (sign, color) in signs {
            sign.draw(ui.painter(), pos2(x, middle + 11.0), color);
            x -= 16.0;
        }
        if !report.is_empty() {
            Glyph::Report.paint(ui.painter(), pos2(x, middle + 11.0), 14.0, DIM);
        }

        let from = place.right() + if small { 10.0 } else { 14.0 };
        let end = right - words.max(signs_wide) - 10.0;
        let room = (end - from).max(20.0);
        let [large, note] = if small {
            [look::BODY, look::SMALL]
        } else {
            [look::LARGE, look::NOTE]
        };
        let mut lines = vec![
            widgets::line(ui, &who.line(), large, Weight::Semi, INK, room),
            widgets::line(ui, &title, note, Weight::Medium, DIM, room),
        ];
        if face.same_name {
            // Told apart at a glance.
            let born = dates::day(&row.patient_birth_date);
            let which = [row.patient_id.trim(), born.as_str()];
            let which = which.into_iter().filter(|w| !w.is_empty());
            let which = match which.collect::<Vec<_>>().join(", ") {
                text if text.is_empty() => "No ID and no birth date".into(),
                text => text,
            };
            let wide = right - from;
            let line = widgets::line(ui, &which, note - 1.0, Weight::Semi, WARN, wide.min(room));
            lines.insert(1, line);
        }
        let all: f32 = lines.iter().map(|l| l.size().y).sum();
        let mut y = middle - all / 2.0;
        for line in lines {
            let step = line.size().y;
            ui.painter().galley(pos2(from, y), line, INK);
            y += step;
        }
        self.row_input(ui, &response, index, row.id, cx);
        // Not while it is dragged or its menu is open.
        if !response.dragged() && !response.context_menu_opened() {
            let report = (!report.is_empty()).then(|| format!("Report: {}", report.to_lowercase()));
            let notes = [
                (face.same_name).then(|| ("Another patient has the same name".into(), WARN)),
                clash.then(|| ("Files of this study need a decision".into(), WARN)),
                fresh.map(|f| (f.words().into(), DIM)),
                (row.locked).then(|| ("Locked: it cannot be deleted".into(), DIM)),
                (row.merged_count > 0).then(|| {
                    let words = super::table::merged_words(row.merged_count, row.merged_patients);
                    let color = if row.merged_patients { WARN } else { DIM };
                    (words.trim_start_matches(", ").to_owned(), color)
                }),
                report.map(|r| (r, DIM)),
            ];
            response.on_hover_ui(|ui| hint(ui, &who, &row, notes.into_iter().flatten()));
        }
    }

    /// Where the views are changed, and what is not about a patient.
    fn top_ui(&mut self, ui: &mut Ui, size: Size, cx: &mut BrowserContext) {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = look::GAP;
            let more = widgets::round(ui, size, Glyph::More, false, "More", "");
            Popup::menu(&more).show(|ui| look::search::in_reach(ui, |ui| self.more_menu(ui, cx)));
            if widgets::pill(ui, size, Some(Glyph::Network), "PACS").clicked() {
                self.query_window(cx);
            }
            let ready = cx.importing.is_none();
            let import = ui.add_enabled_ui(ready, |ui| {
                widgets::pill(ui, size, Some(Glyph::Import), "Import")
            });
            guide::seen(ui, TOOLBAR, "import", import.inner.rect);
            Popup::menu(&import.inner)
                .show(|ui| look::search::in_reach(ui, |ui| self.import_entries(ui, cx)));
        });
    }

    /// "Patients" and "Table".
    pub(super) fn view_switch(&mut self, ui: &mut Ui, size: Size, cx: &mut BrowserContext) {
        let options = [(View::Patients, "Patients"), (View::Table, "Table")];
        let height = size.segments();
        // In the middle of its line it would begin a little lower than what is beside it.
        let space = vec2(ui.available_width(), height);
        let layout = egui::Layout::left_to_right(egui::Align::Min);
        ui.allocate_ui_with_layout(space, layout, |ui| {
            let now = Some(cx.settings.view);
            let chosen = widgets::segments(ui, size, &options, now, |_| {});
            guide::seen(ui, TOOLBAR, "view", ui.min_rect());
            if let Some(view) = chosen {
                cx.settings.view = view;
                self.show_view(view);
                cx.requests.push(Request::SaveSettings);
            }
        });
    }

    fn more_menu(&mut self, ui: &mut Ui, cx: &mut BrowserContext) {
        let some = !self.selected().is_empty();
        ui.add_enabled_ui(some, |ui| {
            look::search::sub(ui, "Selected Exam", |ui| self.page_menu(ui, cx));
        });
        ui.separator();
        ui.add_enabled_ui(!cx.open_studies.is_empty(), |ui| {
            if ui.button("Bring Viewers windows to the front").clicked() {
                cx.requests.push(Request::ShowViewers);
            }
        });
        if ui.button("Menu bar").clicked() {
            cx.requests.push(Request::ShowMenu);
        }
        let mut filters = self.show_filters;
        if ui.checkbox(&mut filters, "More filters").clicked() {
            self.show_filters = filters;
        }
        if ui
            .checkbox(&mut self.drawer, "Albums, Sources and Activity")
            .clicked()
        {
            ui.close();
        }
        self.list_menu(ui, cx);
        ui.separator();
        if ui.button(guide::MENU).clicked() {
            cx.requests.push(Request::Tour);
        }
    }

    /// What can be done with the study on the page or with all that are selected.
    pub(super) fn page_menu(&mut self, ui: &mut Ui, cx: &mut BrowserContext) {
        self.actions(ui, cx);
        if self.selected().is_empty() {
            return;
        }
        ui.separator();
        if ui.button("Anonymize…").clicked() {
            self.anonymize(cx);
        }
        if ui.button("Burn…").clicked() {
            self.burn(cx);
        }
    }

    /// A study that the list does not have is where the row of its patient is.
    pub(super) fn places_of_patients(
        library: &viewer_library::Library,
        rows: &[StudyRow],
        wanted: &[StudyId],
        places: &mut HashMap<StudyId, u32>,
    ) {
        for study in wanted {
            // One that was merged into another is nowhere, or a command would be for it as well.
            if places.contains_key(study) || library.shown_in(*study) != *study {
                continue;
            }
            let row = library.study(*study).ok().flatten();
            let place = row.and_then(|r| rows.iter().position(|p| p.patient == r.patient));
            if let Some(place) = place {
                places.insert(*study, place as u32);
            }
        }
    }

    /// Where a study is, as [`Done::Found`].
    pub(super) fn ask_place(&mut self, study: StudyId) {
        let (query, generation) = (self.whole_query(), self.generation);
        self.long(move |library| {
            let page = library.studies(&query).map_err(|e| e.to_string());
            let place = page.map(|p| {
                let direct = p.rows.iter().position(|r| r.id == study).map(|p| p as u32);
                direct.or_else(|| {
                    let mut places = HashMap::new();
                    if query.one_of_each_patient {
                        Self::places_of_patients(library, &p.rows, &[study], &mut places);
                    }
                    places.get(&study).copied()
                })
            });
            Done::Found {
                generation,
                study,
                place,
            }
        });
    }
}

/// Bars that lie on the content and are only there while they are needed.
pub(super) fn thin_bars(ui: &mut Ui) {
    ui.spacing_mut().scroll = egui::style::ScrollStyle {
        bar_width: 8.0,
        floating_width: 3.0,
        ..egui::style::ScrollStyle::floating()
    };
}

fn row_height(size: Size) -> f32 {
    match size {
        Size::Usual => 70.0,
        Size::Small => 56.0,
    }
}

fn hint(ui: &mut Ui, who: &Name, row: &StudyRow, notes: impl Iterator<Item = (String, Color32)>) {
    let line = |ui: &mut Ui, words: &str, weight, color| {
        let words = egui::RichText::new(words).font(look::text(look::NOTE, weight));
        ui.label(words.color(color));
    };
    line(ui, &who.line(), Weight::Semi, INK);
    for other in &who.also {
        line(ui, other, Weight::Medium, INK);
    }
    line(ui, &facts(row).join(", "), Weight::Medium, INK);
    let when = dates::at(&row.study_date, &row.study_time);
    line(ui, &format!("{}, {when}", title(row)), Weight::Medium, DIM);
    for (words, color) in notes {
        line(ui, &words, Weight::Medium, color);
    }
}

/// One of the words above the list.
fn word(ui: &mut Ui, name: &str, size: f32, on: bool) -> egui::Response {
    let weight = if on { Weight::Bold } else { Weight::Medium };
    // As wide as when it is chosen, so that the others stay where they are.
    let widest = widgets::line(ui, name, size, Weight::Bold, INK, 200.0).size();
    let space = vec2(widest.x, widest.y.max(34.0));
    let (rect, response) = ui.allocate_exact_size(space, Sense::click());
    response.widget_info(|| WidgetInfo::selected(Role::RadioButton, true, on, name));
    let color = if on || response.hovered() { INK } else { DIM };
    let words = widgets::line(ui, name, size, weight, color, 200.0);
    let at = pos2(rect.left(), rect.center().y - words.size().y / 2.0);
    ui.painter().galley(at, words, color);
    if response.has_focus() {
        let line = Stroke::new(1.5, INK);
        let y = rect.center().y + widest.y / 2.0 + 2.0;
        ui.painter().hline(rect.x_range(), y, line);
    }
    response
}

/// Nearly black, with a glow where the picture is. A processor paints one colour only.
pub(super) fn ground(ui: &Ui, rect: Rect) {
    ui.painter().rect_filled(rect, 0.0, look::GROUND);
    if look::is_software(ui.ctx()) {
        return;
    }
    const GLOW: [(f32, Color32); 3] = [
        (0.0, Color32::from_rgb(0x34, 0x1b, 0x1a)),
        (0.5, Color32::from_rgb(0x17, 0x13, 0x1a)),
        (1.0, look::GROUND),
    ];
    const PARTS: u32 = 48;
    let center = rect.lerp_inside(vec2(0.78, 0.44));
    let reach = vec2(rect.width() * 0.62, rect.height() * 0.85);
    let mut mesh = Mesh::default();
    mesh.colored_vertex(center, GLOW[0].1);
    for (far, color) in &GLOW[1..] {
        for i in 0..PARTS {
            let turn = i as f32 / PARTS as f32 * std::f32::consts::TAU;
            let at: Pos2 = center + reach * *far * vec2(turn.cos(), turn.sin());
            mesh.colored_vertex(at, *color);
        }
    }
    for i in 0..PARTS {
        let next = (i + 1) % PARTS;
        mesh.add_triangle(0, 1 + i, 1 + next);
        let (a, b) = (1 + i, 1 + next);
        mesh.add_triangle(a, b, a + PARTS);
        mesh.add_triangle(b, b + PARTS, a + PARTS);
    }
    let painter = ui.painter_at(rect);
    painter.add(Shape::mesh(mesh));
}
