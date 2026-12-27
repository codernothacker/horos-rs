//! The patient on the start screen: the name in large, the study with what can be done with
//! it, all other studies on a line of time, the series, and a large picture.

use super::names::{Name, name};
use super::patients::{facts, title};
use super::{Browser, BrowserContext, Request, dates, split, words};
use crate::documents;
use crate::feature::{self, Command, Kind};
use crate::guide;
use crate::hero::{Hero, Seen};
use crate::look::widgets::{self, Moment};
use crate::look::{self, DIM, Glyph, INK, Size, WARN, Weight};
use crate::pacs::distant::{self, Spot};
use crate::roi::is_roi_series;
use eframe::egui::text::{LayoutJob, TextFormat};
use eframe::egui::{
    self, Align2, Color32, CursorIcon, Galley, Popup, Pos2, Rect, Role, Sense, Ui, UiBuilder,
    WidgetInfo, pos2, vec2,
};
use std::sync::Arc;
use viewer_library::{SeriesRow, StudyRow};

/// From one line of the name to the next, as a part of its size.
const LEADING: f32 = 0.98;
/// Names are not smaller than this. What is still too long goes on in more lines.
const LEAST_NAME: f32 = 30.0;

/// Heights of the parts of the page, in points.
struct Heights {
    top: f32,
    before_buttons: f32,
    before_time: f32,
    before_series: f32,
    /// Side of the pictures of series.
    series: f32,
    bottom: f32,
}

impl Heights {
    fn of(size: Size) -> Self {
        match size {
            Size::Usual => Self {
                top: 46.0,
                before_buttons: 24.0,
                before_time: 40.0,
                before_series: 24.0,
                series: 148.0,
                bottom: 24.0,
            },
            Size::Small => Self {
                top: 14.0,
                before_buttons: 12.0,
                before_time: 18.0,
                before_series: 6.0,
                series: 92.0,
                bottom: 8.0,
            },
        }
    }

    /// Without the name.
    fn rest(&self, size: Size) -> f32 {
        let texts = 24.0 + 32.0 + 26.0;
        let edges = self.top + self.before_buttons + self.before_time + self.before_series;
        texts + edges + size.control() + 72.0 + self.series_row() + self.bottom
    }

    fn series_row(&self) -> f32 {
        self.series + 46.0
    }
}

impl Browser {
    /// The study that the page is about.
    pub fn page_row(&self) -> Option<&StudyRow> {
        let (index, study) = self.selection.focus()?;
        let past = self.history.iter().find(|r| r.id == study);
        past.or_else(|| self.row(index).filter(|r| r.id == study))
    }

    pub(super) fn page_ui(&mut self, ui: &mut Ui, rect: Rect, size: Size, cx: &mut BrowserContext) {
        let Some(row) = self.page_row().cloned() else {
            if self.settled() && self.total == Some(0) && self.query.filter == Default::default() {
                let title = "Nothing here yet";
                let detail = "Drop files or folders with DICOM images here, or use \"Import\".";
                crate::theme::notice(ui, rect, title, detail, INK);
            }
            self.hero_caption = None;
            self.say_what_it_is_for(ui, rect, size);
            return;
        };
        self.page_seen = true;
        // The picture ends at the edge of the window. Around a body there is air.
        let high = rect.height() - size.control() - size.edge() - 24.0;
        let wide = (rect.width() * 0.68).min(high * 10.0 / 9.0).max(1.0);
        let top = rect.top() + size.edge() + size.control() * 0.75;
        let air = (rect.bottom() - 40.0 - top - wide * 0.9).max(0.0);
        let place = Rect::from_min_size(
            pos2(rect.right() - wide + 0.03 * wide, top + 0.4 * air),
            vec2(wide, wide * 0.9),
        );
        let column = (rect.width() - 0.80 * wide).max(180.0);
        // The buttons and the line of time need that much, also beside a large picture.
        let text = rect.left() + column.clamp(LEAST_TEXT, 1.6 * LEAST_TEXT);
        let letters = self.hero_ui(ui, place, &row, size, text, cx);

        let heights = Heights::of(size);
        let start = rect.top() + size.edge() + size.control();
        let low = rect.bottom() - self.room_for_notice(ui, rect, size);
        let body = Rect::from_min_max(pos2(rect.left(), start), pos2(rect.right(), low));
        let who = name(&row.patient_name);
        let room = body.height() - heights.rest(size);
        let most = (room / (2.0 * LEADING + 0.2)).clamp(LEAST_NAME, look::NAME);
        let lines = name_lines(ui, &who, column, most);
        let step = lines.size * LEADING;
        let name_high = step * lines.rows.len() as f32 + 0.2 * lines.size;
        let needed = heights.rest(size) + name_high;
        let builder = UiBuilder::new().id_salt("page").max_rect(body);
        ui.scope_builder(builder, |ui| {
            ui.set_clip_rect(body.expand2(vec2(8.0, 0.0)).intersect(ui.clip_rect()));
            super::patients::thin_bars(ui);
            egui::ScrollArea::vertical()
                .id_salt("page")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    let least = needed.max(body.height());
                    let space = vec2(ui.available_width(), least);
                    let (all, _) = ui.allocate_exact_size(space, Sense::hover());
                    let left = all.left();
                    let mut y = all.top() + heights.top;
                    let mut facts = facts(&row);
                    facts.extend(who.also.iter().cloned());
                    let wide = rect.width();
                    let line = |ui: &Ui, y: f32, words: &str, size, weight, color, room| {
                        let words = widgets::line(ui, words, size, weight, color, room);
                        ui.painter().galley(pos2(left, y), words, color);
                    };
                    let facts = facts.join(", ");
                    line(ui, y, &facts, look::LARGE, Weight::Medium, DIM, wide);
                    y += 24.0;
                    let spoken = Rect::from_min_size(pos2(left, y), vec2(column, name_high));
                    let spoken = ui.interact(spoken, ui.scope_id().with("name"), Sense::hover());
                    spoken.widget_info(|| {
                        let words = format!("{}. {facts}", who.line());
                        WidgetInfo::labeled(Role::Label, true, words)
                    });
                    for (i, galley) in lines.rows.iter().enumerate() {
                        let air = (galley.size().y - lines.size) / 2.0;
                        let at = pos2(left - 0.04 * lines.size, y + step * i as f32 - air);
                        ui.painter().galley(at, Arc::clone(galley), INK);
                    }
                    y += name_high;
                    let words = title(&row);
                    let large = if size == Size::Usual { 21.0 } else { 18.0 };
                    let room = column.max(wide * 0.5);
                    line(ui, y, &words, large, Weight::Semi, INK, room);
                    y += 32.0;
                    let (words, color) = self.details(&row, cx);
                    line(ui, y, &words, look::LARGE, Weight::Medium, color, room);
                    y += 26.0 + heights.before_buttons;
                    let place = Rect::from_min_size(pos2(left, y), vec2(wide, size.control()));
                    split::free(ui, place, "buttons", |ui| self.buttons(ui, &row, size, cx));
                    y += size.control() + heights.before_time;
                    let time = (column + 16.0).max(360.0).min(wide);
                    let place = Rect::from_min_size(pos2(left, y), vec2(time, 84.0));
                    split::part(ui, place, "time", |ui| self.time_line(ui, &row, cx));
                    let top = all.bottom() - heights.bottom - heights.series_row();
                    let place = Rect::from_min_max(
                        pos2(left - 4.0, top - 4.0),
                        pos2(all.right(), all.bottom()),
                    );
                    split::part(ui, place, "series", |ui| {
                        self.series_cards(ui, heights.series, cx)
                    });
                });
        });
        // Above everything, as nothing may hide them.
        for (at, text) in letters {
            let middle = Align2::CENTER_CENTER;
            crate::viewer::image_text(ui.painter(), at, middle, text, look::LARGE, INK);
        }
        self.say_what_it_is_for(ui, rect, size);
    }

    fn notice(&self) -> String {
        match &self.hero_caption {
            Some(caption) => format!("{caption}. Not for diagnostic use"),
            None => "Not for diagnostic use".into(),
        }
    }

    /// Below the names of the series, when these go on to where the notice is.
    fn room_for_notice(&self, ui: &Ui, rect: Rect, size: Size) -> f32 {
        let heights = Heights::of(size);
        let count = match &self.preview {
            Some((_, Ok(rows))) => rows.len(),
            _ => 0,
        };
        let series = rect.left() + count as f32 * (heights.series + 16.0);
        let words = self.notice();
        let words = widgets::line(ui, &words, look::SMALL, Weight::Medium, WARN, f32::INFINITY);
        if series < rect.right() - words.size().x - 12.0 {
            return 0.0;
        }
        (notice_low(size) + words.size().y + 6.0 - heights.bottom).max(0.0)
    }

    /// Always there, as the bar at the bottom does not say it below a patient.
    fn say_what_it_is_for(&mut self, ui: &Ui, rect: Rect, size: Size) {
        let low = rect.bottom() - notice_low(size);
        let words = self.notice();
        self.hero_caption = None;
        widgets::warning(ui, pos2(rect.right(), low), Align2::RIGHT_BOTTOM, &words);
    }

    /// The large picture. Returns the letters of its sides.
    fn hero_ui(
        &mut self,
        ui: &mut Ui,
        place: Rect,
        row: &StudyRow,
        size: Size,
        text: f32,
        cx: &mut BrowserContext,
    ) -> Vec<(Pos2, String)> {
        self.hero_caption = None;
        let Some((study, Ok(series))) = &self.preview else {
            return Vec::new();
        };
        if *study != row.id || self.deletes(row.id) {
            return Vec::new();
        }
        let library = cx.services.library;
        let seen = cx.heroes.get(ui.ctx(), library, *study, series, cx.quiet);
        let Seen::Picture(hero) = seen else {
            return Vec::new();
        };
        let (shown, seen) = hero_place(hero, place, size, text);
        let response = ui.interact(seen, ui.scope_id().with("hero"), Sense::click());
        let words = format!("{}, not for diagnostic use", hero.caption());
        response.widget_info(|| WidgetInfo::labeled(Role::Image, true, &words));
        let texture = hero.texture.id();
        if hero.is_body() {
            dimmed(ui.painter(), texture, shown, text);
        } else {
            let image = egui::Image::new((texture, shown.size()));
            image.corner_radius(look::radius(28.0)).paint_at(ui, shown);
        }
        // Beside a body, and inside of an image.
        let out = if hero.is_body() {
            0.5 * SIDE_LETTER
        } else {
            -14.0
        };
        let sides = &hero.sides;
        let y = shown.top() + 0.36 * shown.height();
        let letters = [
            (pos2(seen.left() - out, y), &sides.left),
            (pos2(seen.right() + out, y), &sides.right),
        ];
        let letters = letters.into_iter().filter(|l| !l.1.is_empty());
        let letters: Vec<_> = letters.map(|(at, t)| (at, t.clone())).collect();
        self.hero_caption = Some(hero.caption());
        let (series, body) = (hero.series, hero.is_body());
        if response.double_clicked() {
            if body {
                let command = Command::OpenRendering(series);
                let wish = feature::Request::To(Kind::Volume3d, command);
                cx.services.ask(wish);
            } else {
                self.open(row.id, Some(series), &mut cx.requests);
            }
        }
        letters
    }

    /// When it was, how much there is, and what is to be known about it.
    fn details(&self, row: &StudyRow, cx: &mut BrowserContext) -> (String, Color32) {
        let mut parts = vec![dates::at(&row.study_date, &row.study_time)];
        parts.push(words::count(row.series_count.into(), "series", "series"));
        let images = grouped(row.frame_count.into());
        let one = row.frame_count == 1;
        parts.push(format!("{images} {}", if one { "image" } else { "images" }));
        let born = &row.patient_birth_date;
        let then = dates::age_in_words(born, Some(&row.study_date));
        if let Some(then) = then.filter(|t| Some(t) != dates::age_in_words(born, None).as_ref()) {
            parts.push(format!("{then} old then"));
        }
        if row.status != Default::default() {
            parts.push(words::status(row.status).to_lowercase());
        }
        let report = cx.reports.of(row);
        if !report.is_empty() {
            parts.push(report.to_lowercase());
        }
        if row.locked {
            parts.push("locked".into());
        }
        if row.merged_count > 0 {
            let words = super::table::merged_words(row.merged_count, false);
            parts.push(words.trim_start_matches(", ").to_owned());
        }
        parts.retain(|p| !p.is_empty());
        if row.conflict_count > 0 {
            parts.push("files need a decision".into());
        }
        if row.merged_patients {
            // First, because a narrow window has no room for all of it.
            parts.insert(0, "Different patients merged".into());
        }
        let warned = row.conflict_count > 0 || row.merged_patients;
        (parts.join(", "), if warned { WARN } else { DIM })
    }

    fn buttons(&mut self, ui: &mut Ui, row: &StudyRow, size: Size, cx: &mut BrowserContext) {
        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = look::GAP;
            let free = !self.deletes(row.id);
            let several = self.selected().len();
            let words = match several {
                0 | 1 => "Open".to_owned(),
                n => format!("Open {}", words::studies(n)),
            };
            let open = ui.add_enabled_ui(free, |ui| widgets::main_button(ui, size, &words));
            if open.inner.clicked() {
                self.open_selection();
            }
            let earlier = self.earlier.filter(|e| free && e.0 == row.id);
            let earlier = earlier.and_then(|e| self.history.iter().find(|r| r.id == e.1));
            if let Some(earlier) = earlier {
                let when = match size {
                    Size::Usual => dates::month(&earlier.study_date).unwrap_or_default(),
                    Size::Small => dates::brief(&earlier.study_date, false),
                };
                let words = format!("Compare with {when}");
                let compare = widgets::pill(ui, size, Some(Glyph::Layout), &words);
                let hint = format!(
                    "{}, {}",
                    title(earlier),
                    dates::at(&earlier.study_date, &earlier.study_time)
                );
                guide::seen(ui, guide::chapters::PAGE, "compare", compare.rect);
                if compare.on_hover_text(hint).clicked() {
                    cx.requests.push(Request::Compare(row.id, earlier.id));
                }
            }
            let more = if several > 1 {
                let words = format!("{several} studies selected");
                widgets::pill(ui, size, Some(Glyph::More), &words)
            } else {
                let name = "What can be done with this study";
                widgets::round(ui, size, Glyph::More, false, name, "")
            };
            if std::mem::take(&mut self.open_actions) {
                Popup::toggle_id(ui.ctx(), Popup::default_response_id(&more));
            }
            Popup::menu(&more).show(|ui| look::search::in_reach(ui, |ui| self.page_menu(ui, cx)));
        });
    }

    /// All studies of the patient. The one on the page has a ring, and the one that it would be
    /// compared with has its own colour.
    fn time_line(&mut self, ui: &mut Ui, row: &StudyRow, cx: &BrowserContext) {
        let known = self.history.iter().any(|r| r.id == row.id);
        let rows: Vec<&StudyRow> = match known {
            true => self.history.iter().rev().collect(),
            false => vec![row],
        };
        let earlier = self.earlier.filter(|e| e.0 == row.id).map(|e| e.1);
        let away = &cx.distant.0;
        let days = rows.iter().map(|r| &r.study_date);
        let days = days.chain(away.iter().map(|d| &d.date));
        let days = days.filter_map(|d| dates::number(d));
        let (first, last) = days.fold((i32::MAX, i32::MIN), |(a, b), d| (a.min(d), b.max(d)));
        let count = |text: &str| {
            let same = rows
                .iter()
                .filter(|r| dates::brief(&r.study_date, false) == text);
            same.count()
        };
        let place = |date: &str| match last - first {
            ..=0 => 0.0,
            all => (dates::number(date).unwrap_or(first) - first) as f32 / all as f32,
        };
        let times = rows.iter();
        let times = times.map(|r| (r.study_date.as_str(), r.study_time.as_str()));
        let spots = distant::merge(&times.collect::<Vec<_>>(), away);
        let moments: Vec<Moment> = spots
            .iter()
            .map(|spot| {
                let r = match spot {
                    Spot::Here(i) => rows[*i],
                    Spot::Away(i) => {
                        let when = dates::brief(&away[*i].date, false);
                        return away[*i].moment(when, place(&away[*i].date));
                    }
                };
                let when = dates::brief(&r.study_date, false);
                let exact = count(&when) > 1;
                Moment {
                    when: if exact {
                        dates::brief(&r.study_date, true)
                    } else {
                        when
                    },
                    what: r.modalities.join(" "),
                    place: place(&r.study_date),
                    color: match () {
                        _ if r.id == row.id => look::NOW,
                        _ if earlier == Some(r.id) => look::BEFORE,
                        _ => look::REST,
                    },
                    chosen: r.id == row.id,
                    away: false,
                }
            })
            .collect();
        let ids: Vec<_> = rows.iter().map(|r| r.id).collect();
        let width = ui.available_width();
        // Many studies need more room than there is.
        let needed = moments.len() as f32 * 84.0 + away.len() as f32 * 70.0;
        let clicked = egui::ScrollArea::horizontal()
            .id_salt(("time", ids.first()))
            .stick_to_right(true)
            .auto_shrink([false, true])
            .show(ui, |ui| widgets::timeline(ui, &moments, width.max(needed)));
        match clicked.inner.and_then(|i| spots.get(i).copied()) {
            Some(Spot::Away(i)) => distant::choose(ui, &away[i]),
            Some(Spot::Here(i)) => {
                if let Some((place, _)) = self.selection.focus() {
                    self.select(place, ids[i]);
                }
            }
            None => {}
        }
        distant::panel(ui, away, cx.services);
        distant::note(ui, ui.max_rect(), cx.distant.1.as_ref());
    }

    fn series_cards(&mut self, ui: &mut Ui, side: f32, cx: &mut BrowserContext) {
        let rows = match &self.preview {
            Some((_, Ok(rows))) => rows.clone(),
            Some((_, Err(e))) => {
                let words = format!("The series cannot be read: {e}");
                ui.colored_label(crate::theme::ERROR, words);
                return;
            }
            None => return,
        };
        egui::ScrollArea::horizontal()
            .id_salt(("cards", rows.first().map(|s| s.study)))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.x = 16.0;
                ui.horizontal_top(|ui| {
                    ui.add_space(4.0);
                    for series in &rows {
                        self.card(ui, series, side, cx);
                    }
                });
            });
    }

    fn card(&mut self, ui: &mut Ui, series: &SeriesRow, side: f32, cx: &mut BrowserContext) {
        let rois = is_roi_series(series);
        let title = series_name(series);
        let count = match series.frame_count {
            0 => words::count(series.image_count.into(), "file", "files"),
            n => words::count(n.into(), "image", "images"),
        };
        let pixels = (side * ui.pixels_per_point()) as u32;
        let view = if rois {
            Default::default()
        } else {
            cx.thumbnails.get(series, [pixels; 2])
        };
        let instead = match series.frame_count {
            _ if rois => "ROIs",
            0 if documents::may_have(series) => "Document",
            0 => "No images",
            _ if view.failed => "No preview",
            _ => "",
        };
        let on = self.series_selected.contains(&series.id);
        let frame = on.then_some(INK);
        let spoken = format!("{}, {} {count}", words::series(series), series.modality);
        let (texture, note) = (view.texture.cloned(), view.note.map(str::to_owned));
        let shown = ui.vertical(|ui| {
            ui.set_width(side);
            ui.spacing_mut().item_spacing.y = 0.0;
            ui.add_space(4.0);
            let card = widgets::thumbnail(ui, side, texture.as_ref(), frame, instead, &spoken);
            let space = vec2(side, 40.0);
            let (words, _) = ui.allocate_exact_size(space, Sense::hover());
            let name = widgets::line(ui, &title, look::BODY, Weight::Semi, INK, side);
            let (note, color) = match &note {
                // Which image it is, when it is not the middle one.
                Some(note) => (note.clone(), WARN),
                None => (count.clone(), DIM),
            };
            let note = widgets::line(ui, &note, look::NOTE, Weight::Medium, color, side);
            let at = words.min + vec2(0.0, 6.0);
            let below = at + vec2(0.0, name.size().y);
            ui.painter().galley(at, name, INK);
            ui.painter().galley(below, note, color);
            card
        });
        let card = shown.inner;
        if card.clicked() {
            let add = ui.input(|i| i.modifiers.command);
            if !add {
                self.series_selected.clear();
            }
            if !self.series_selected.remove(&series.id) {
                self.series_selected.insert(series.id);
            }
            self.looked = Some(series.id);
        }
        if card.secondary_clicked() && !on {
            self.series_selected = [series.id].into();
            self.looked = Some(series.id);
        }
        if card.double_clicked() && documents::may_have(series) {
            let request = documents::ask(series.study, Some(series.id));
            cx.services.ask(request);
        }
        if card.double_clicked() && series.frame_count > 0 && !rois {
            self.open(series.study, Some(series.id), &mut cx.requests);
        }
        card.context_menu(|ui| look::search::in_reach(ui, |ui| self.series_actions(ui, cx)));
        let card = card.on_hover_cursor(CursorIcon::PointingHand);
        let mut hint = words::series(series);
        if let Some(note) = note {
            hint += &format!("\nThe picture shows {note}. The middle image cannot be read.");
        }
        if !series.comment.is_empty() {
            hint += &format!("\nComment: {}", series.comment);
        }
        card.on_hover_text(hint);
    }
}

/// Below the notice.
fn notice_low(size: Size) -> f32 {
    if size == Size::Usual { 28.0 } else { 6.0 }
}

/// Without its number, which is in the hint.
fn series_name(series: &SeriesRow) -> String {
    let unnumbered = SeriesRow {
        series_number: None,
        ..series.clone()
    };
    words::series(&unnumbered)
}

/// All of a single image, or the body with the air around it.
/// Where the picture is, and what of it can be seen. It keeps out of the way of the text up to
/// `text`, but becomes only a little smaller for that.
fn hero_place(hero: &Hero, place: Rect, size: Size, text: f32) -> (Rect, Rect) {
    let edge = place.right() - 0.03 * place.width();
    if hero.is_body() {
        let [from, to] = hero.span;
        let right = edge - SIDE_LETTER;
        let room = (right - text - SIDE_LETTER).max(1.0);
        let scale = (room / ((to - from) * place.width())).clamp(0.8, 1.0);
        let shown = place.size() * scale;
        let left = (right - to * shown.x).max(place.left());
        let top = place.top() + (place.height() - shown.y) * 0.4;
        let shown = Rect::from_min_size(pos2(left, top), shown);
        let seen = shown.with_min_x(shown.lerp_inside(vec2(from, 0.0)).x);
        return (shown, seen.with_max_x(shown.lerp_inside(vec2(to, 0.0)).x));
    }
    let air = if size == Size::Usual { 40.0 } else { 14.0 };
    let left = place.left() + 0.20 * place.width();
    let least = edge - 0.6 * place.width();
    let space = Rect::from_min_max(
        pos2(left.max(text).min(least), place.top() + air),
        pos2(edge, place.bottom()),
    );
    let texture = hero.texture.resolution_vec2();
    let fit = (space.width() / texture.x).min(space.height() / texture.y);
    let shown = texture * fit;
    let shown = Rect::from_min_size(pos2(space.right() - shown.x, space.top()), shown);
    (shown, shown)
}

/// The picture gets dark to the left of `text`, so that words can be read there.
fn dimmed(painter: &egui::Painter, texture: egui::TextureId, shown: Rect, text: f32) {
    const SOFT: f32 = 40.0;
    const DARK: Color32 = Color32::from_rgba_premultiplied(0x30, 0x30, 0x30, 0x30);
    let mut mesh = egui::Mesh::with_texture(texture);
    let ends = [
        (shown.left(), DARK),
        (text.clamp(shown.left(), shown.right()), DARK),
        (
            (text + SOFT).clamp(shown.left(), shown.right()),
            Color32::WHITE,
        ),
        (shown.right(), Color32::WHITE),
    ];
    for (i, (x, color)) in ends.into_iter().enumerate() {
        let u = (x - shown.left()) / shown.width();
        for (y, v) in [(shown.top(), 0.0), (shown.bottom(), 1.0)] {
            let (pos, uv) = (pos2(x, y), pos2(u, v));
            mesh.vertices.push(egui::epaint::Vertex { pos, uv, color });
        }
        if i > 0 {
            let n = 2 * i as u32;
            mesh.add_triangle(n - 2, n - 1, n);
            mesh.add_triangle(n - 1, n, n + 1);
        }
    }
    painter.add(egui::Shape::mesh(mesh));
}

struct Lines {
    size: f32,
    rows: Vec<Arc<Galley>>,
}

/// Room for a letter beside the picture.
const SIDE_LETTER: f32 = 40.0;
/// Room for the buttons.
const LEAST_TEXT: f32 = 372.0;

/// The name, as large as there is room, in two lines. It becomes smaller, and at last gets more
/// lines, but nothing of it is cut.
fn name_lines(ui: &Ui, who: &Name, width: f32, most: f32) -> Lines {
    let lay = |words: &str, size: f32| {
        let format = TextFormat {
            font_id: look::text(size, Weight::Semi),
            // Letters this large stand closer.
            extra_letter_spacing: -0.03 * size,
            color: INK,
            ..Default::default()
        };
        let mut job = LayoutJob::single_section(words.to_owned(), format);
        job.break_on_newline = false;
        ui.painter().layout_job(job)
    };
    let mut parts: Vec<String> = who
        .parts
        .iter()
        .filter(|p| !p.is_empty())
        .cloned()
        .collect();
    if parts.is_empty() {
        parts.push(who.line());
    }
    let widest = |parts: &[String]| {
        let wide = parts.iter().map(|p| lay(p, 50.0).size().x / 50.0);
        wide.fold(0.01, f32::max)
    };
    let mut size = (width / widest(&parts)).min(most);
    if size < LEAST_NAME {
        // Word by word.
        let words: Vec<String> = who.line().split(' ').map(str::to_owned).collect();
        size = (width / widest(&words)).clamp(14.0, LEAST_NAME);
        parts = vec![String::new()];
        for word in words {
            let last = parts.last_mut().map(std::mem::take).unwrap_or_default();
            let longer = if last.is_empty() {
                word.clone()
            } else {
                format!("{last} {word}")
            };
            parts.pop();
            if last.is_empty() || lay(&longer, size).size().x <= width {
                parts.push(longer);
            } else {
                parts.extend([last, word]);
            }
        }
    }
    // Half points would make a font of its own for every width of the window.
    let size = size.floor().max(14.0);
    let rows = parts.iter().map(|p| lay(p, size)).collect();
    Lines { size, rows }
}

/// `1,148`.
fn grouped(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, digit) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn large_numbers() {
        assert_eq!(grouped(7), "7");
        assert_eq!(grouped(1148), "1,148");
        assert_eq!(grouped(1_000_000), "1,000,000");
    }

    #[test]
    fn long_names_become_smaller_and_are_not_cut() {
        let ctx = egui::Context::default();
        ctx.set_fonts(look::fonts());
        let mut seen = Vec::new();
        for _ in 0..2 {
            seen.clear();
            let mut done = ctx.run_ui(Default::default(), |ui| {
                for value in [
                    "Example^Maria",
                    "Example-Hyphenated^Maria Magdalena",
                    "Wolfeschlegelsteinhausenbergerdorff^Hubert Blaine Maximilian Alexander",
                    "",
                ] {
                    let who = name(value);
                    let lines = name_lines(ui, &who, 300.0, 92.0);
                    let widest = lines.rows.iter().map(|r| r.size().x).fold(0.0, f32::max);
                    let text: Vec<String> = lines.rows.iter().map(|r| r.text().into()).collect();
                    seen.push((lines.size, widest, text.join(" "), who.line()));
                }
            });
            done.textures_delta.clear();
        }
        assert!(seen[0].0 > 60.0 && seen[1].0 < seen[0].0, "{seen:?}");
        for (_, widest, text, whole) in &seen {
            assert!(*widest <= 301.0, "{seen:?}");
            assert_eq!(text, whole);
        }
    }
}
