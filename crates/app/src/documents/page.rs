//! A document to read: its lines below each other, as wide as a page, and what it is above
//! them.

use super::work::{Papers, Read, Row, Way, What};
use super::{Answer, How, Step, work};
use crate::feature::{FeatureContext, Request};
use crate::look::{self, DIM, Glyph, INK, Size, Weight, widgets as shapes};
use crate::pacs::widgets;
use crate::report::pages::{self, Drawn};
use crate::shell::Opener;
use crate::tasks::Post;
use crate::theme;
use eframe::egui::text::{LayoutJob, TextFormat};
use eframe::egui::{
    self, Align, CursorIcon, Id, Label, Layout, Margin, Rect, ScrollArea, Sense, TextureHandle, Ui,
    UiBuilder, WidgetInfo, pos2, vec2,
};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use viewer_dicom_core::{HIDDEN, LineKind, NOBODY, Whose};
use viewer_library::{Library, SeriesId, StudyId};

/// Lines are not longer than what is good to read.
const WIDE: f32 = 780.0;
/// For each heading that a line is below.
const INDENT: f32 = 20.0;
/// Headings that are deeper are not moved further to the right.
const MOST_INDENTS: usize = 8;
/// Between two lines.
const SPACE: f32 = 6.0;
/// Below the last line.
const BELOW: f32 = 60.0;
/// Above a heading.
const ABOVE: f32 = 14.0;
/// Lines that are measured in one frame. All of a long document would hold up the window.
const MEASURED: usize = 1500;

/// Where the lines are, for one width.
#[derive(Default)]
struct Tops {
    width: f32,
    /// The upper edge of each line that was measured, and the lower one of the last.
    at: Vec<f32>,
}

/// The pages of a PDF, one at a time.
#[derive(Default)]
struct Sheet {
    at: usize,
    /// 0 as long as they were not counted.
    count: usize,
    picture: Option<Result<TextureHandle, String>>,
    drawing: bool,
}

/// What is said about a copy, or asked before another program gets one.
#[derive(Default)]
pub struct Copying {
    pub asks: bool,
    runs: bool,
    said: Option<Result<String, String>>,
}

pub struct DocumentPage {
    tab: u32,
    pub study: StudyId,
    /// The one to begin with.
    pub series: Option<SeriesId>,
    post: Post<Answer>,
    papers: Option<Result<Papers, String>>,
    asked: bool,
    /// The one that is shown.
    pub at: usize,
    pub read: Option<Result<Arc<Read>, String>>,
    reading: Option<(usize, Arc<AtomicBool>)>,
    tops: Tops,
    sheet: Sheet,
    pub copying: Copying,
    /// Where the next frame begins.
    scroll: Option<f32>,
}

impl Drop for DocumentPage {
    fn drop(&mut self) {
        self.stop();
    }
}

impl DocumentPage {
    pub fn new(tab: u32, study: StudyId, series: Option<SeriesId>, post: Post<Answer>) -> Self {
        Self {
            tab,
            study,
            series,
            post,
            papers: None,
            asked: false,
            at: 0,
            read: None,
            reading: None,
            tops: Tops::default(),
            sheet: Sheet::default(),
            copying: Copying::default(),
            scroll: Some(0.0),
        }
    }

    pub fn stop(&self) {
        if let Some((_, stop)) = &self.reading {
            stop.store(true, Ordering::Relaxed);
        }
    }

    pub fn settled(&self) -> bool {
        let measured = match &self.read {
            Some(Ok(read)) => match &read.what {
                What::Text { rows, .. } => self.tops.at.len() > rows.len(),
                What::Pdf { .. } => self.sheet.picture.is_some(),
            },
            _ => true,
        };
        self.papers.is_some() && self.reading.is_none() && measured && !self.copying.runs
    }

    pub fn state(&self) -> String {
        let count = self.count();
        let state = match (&self.papers, &self.read) {
            (None, _) => "finding",
            (Some(Err(_)), _) | (_, Some(Err(_))) => "failed",
            (_, None) => "reading",
            _ => "shown",
        };
        format!("document {} of {count}: {state}", self.at + 1)
    }

    fn list(&self) -> Option<&Papers> {
        self.papers.as_ref()?.as_ref().ok()
    }

    pub fn count(&self) -> usize {
        self.list().map_or(0, |p| p.all.len())
    }

    /// Of all lines that were measured, in points.
    pub fn height(&self) -> f32 {
        self.tops.at.last().copied().unwrap_or_default()
    }

    pub fn scroll_to(&mut self, y: f32) {
        self.scroll = Some(y);
    }

    /// The lines of the document as they are drawn.
    pub fn rows(&self) -> &[Row] {
        match self.shown() {
            Some(What::Text { rows, .. }) => rows,
            _ => &[],
        }
    }

    fn shown(&self) -> Option<&What> {
        self.read.as_ref()?.as_ref().ok().map(|r| &r.what)
    }

    pub fn title(&self) -> &str {
        match self.shown() {
            Some(What::Text { report, .. }) => &report.title,
            Some(What::Pdf { title, .. }) => title,
            None => "Document",
        }
    }

    /// The PDF that is shown.
    pub fn pdf(&self) -> Option<Arc<Vec<u8>>> {
        match self.shown()? {
            What::Pdf { pdf, .. } => Some(Arc::clone(pdf)),
            What::Text { .. } => None,
        }
    }

    /// Of a PDF, 0 as long as they were not counted.
    pub fn pages(&self) -> usize {
        self.sheet.count
    }

    /// Why the page of a PDF cannot be shown here.
    pub fn no_picture(&self) -> Option<&str> {
        let picture = self.sheet.picture.as_ref()?;
        picture.as_ref().err().map(String::as_str)
    }

    pub fn receive(&mut self, step: Step, ctx: &egui::Context) {
        match step {
            Step::Papers(found) => {
                if let Ok(papers) = &found {
                    let first = papers
                        .all
                        .iter()
                        .position(|p| Some(p.series) == self.series);
                    self.at = first.unwrap_or(0);
                }
                self.papers = Some(found);
            }
            Step::Read(at, read) => {
                if self.reading.as_ref().is_some_and(|r| r.0 == at) {
                    self.reading = None;
                    self.read = Some(read);
                    (self.tops, self.sheet) = (Tops::default(), Sheet::default());
                    self.copying = Copying::default();
                    self.scroll = Some(0.0);
                }
            }
            Step::Drawn(pdf, drawn) => {
                // Not one that was shown before.
                if self.pdf().is_some_and(|now| Arc::ptr_eq(&now, &pdf)) {
                    self.sheet.drawing = false;
                    self.sheet.picture = Some(drawn.map(
                        |Drawn {
                             page,
                             pages,
                             picture,
                         }| {
                            (self.sheet.at, self.sheet.count) = (page, pages);
                            let options = egui::TextureOptions::LINEAR;
                            ctx.load_texture("document-page", picture, options)
                        },
                    ));
                }
            }
            Step::Copied(done) => {
                self.copying.runs = false;
                self.copying.said = done.transpose();
            }
        }
    }

    pub fn logic(&mut self, cx: &FeatureContext) {
        let library = cx.services.library.clone();
        let (tab, post, study) = (self.tab, self.post.clone(), self.study);
        if !std::mem::replace(&mut self.asked, true) {
            let work = move |_: &_| {
                let found = work::papers(&library, study);
                post.send(Answer(tab, Step::Papers(found)));
            };
            if let Err(e) = cx.services.tasks.detached("documents", work) {
                self.papers = Some(Err(e));
            }
            return;
        }
        if let Some(pdf) = self.pdf()
            && self.sheet.picture.is_none()
            && !std::mem::replace(&mut self.sheet.drawing, true)
        {
            let at = self.sheet.at;
            let work = move |_: &_| {
                let drawn = pages::draw(&pdf, at, crate::report::WIDTH);
                post.send(Answer(tab, Step::Drawn(pdf, drawn)));
            };
            if let Err(e) = cx.services.tasks.detached("document-page", work) {
                self.sheet.picture = Some(Err(e));
            }
            return;
        }
        if self.read.is_some() || self.reading.is_some() {
            return;
        }
        let at = self.at;
        let Some((own, path)) = self.list().and_then(|p| {
            let paper = p.all.get(at)?;
            Some((paper.study, paper.path.clone()))
        }) else {
            return;
        };
        let stop = Arc::new(AtomicBool::new(false));
        self.reading = Some((at, Arc::clone(&stop)));
        let work = move |_: &_| {
            let stopped = || stop.load(Ordering::Relaxed);
            let read = work::read(&library, study, own, &path, &stopped);
            if !stopped() {
                post.send(Answer(tab, Step::Read(at, read.map(Arc::new))));
            }
        };
        if let Err(e) = cx.services.tasks.detached("document", work) {
            (self.reading, self.read) = (None, Some(Err(e)));
        }
    }

    /// Another one of the study.
    pub fn go_to(&mut self, at: usize) {
        if at != self.at && at < self.count() {
            self.stop();
            (self.at, self.reading, self.read) = (at, None, None);
            self.series = self.list().and_then(|p| Some(p.all.get(at)?.series));
        }
    }

    /// Another page of a PDF.
    pub fn turn(&mut self, to: usize) {
        if to < self.sheet.count && !self.sheet.drawing {
            (self.sheet.at, self.sheet.picture) = (to, None);
            self.scroll = Some(0.0);
        }
    }

    /// Gives a copy of the PDF to `to`, on another thread.
    fn copy(
        &mut self,
        cx: &FeatureContext,
        to: impl FnOnce(&Library, &[u8]) -> Result<Option<String>, String> + Send + 'static,
    ) {
        let Some(pdf) = self.pdf().filter(|_| !self.copying.runs) else {
            return;
        };
        self.copying = Copying {
            runs: true,
            ..Copying::default()
        };
        let (tab, post) = (self.tab, self.post.clone());
        let library = cx.services.library.clone();
        let work = move |_: &_| post.send(Answer(tab, Step::Copied(to(&library, &pdf))));
        if let Err(e) = cx.services.tasks.detached("document-copy", work) {
            self.copying = Copying {
                said: Some(Err(e)),
                ..Copying::default()
            };
        }
    }

    /// In a file that the user chooses.
    pub fn save(&mut self, pick: super::Pick, cx: &FeatureContext) {
        // The dialog is made on this thread, as macOS demands, and awaited on another one.
        let file = pick();
        self.copy(cx, move |library, pdf| match pollster::block_on(file) {
            Some(path) => work::save(library, pdf, &path).map(|()| Some("Saved.".into())),
            None => Ok(None),
        });
    }

    /// After the question.
    pub fn open_elsewhere(&mut self, open: Opener, cx: &FeatureContext) {
        self.copy(cx, move |library, pdf| {
            let folder = library.root().join(crate::report::WORK);
            let copy = crate::report::work::write_to_look(pdf, &folder)?;
            let mut asks = false;
            open(&copy, &mut || asks = true)?;
            Ok(asks.then(|| crate::shell::ASKS.into()))
        });
    }

    /// The first one of a series, when the page is asked for again.
    pub fn show(&mut self, series: Option<SeriesId>) {
        let find = |p: &Papers| p.all.iter().position(|p| Some(p.series) == series);
        match self.list().map(find) {
            Some(Some(at)) => self.go_to(at),
            Some(None) if series.is_some() => {
                // It has come since.
                self.stop();
                (self.papers, self.asked) = (None, false);
                (self.reading, self.read, self.series) = (None, None, series);
            }
            Some(None) => {}
            None => self.series = series.or(self.series),
        }
    }

    /// Shows the image in its study.
    pub fn request(way: &Way) -> Request {
        Request::OpenImage(way.study, way.series, way.place.clone())
    }

    // Drawing

    pub fn ui(&mut self, ui: &mut Ui, how: How, cx: &mut FeatureContext) {
        widgets::page(ui, cx.own_window, |ui| {
            widgets::page_look(ui);
            let size = Size::of(ui.ctx().content_rect().size());
            let frame = egui::Frame::new().inner_margin(Margin::symmetric(24, 14));
            egui::Panel::top(Id::unique(("document-bar", self.tab)))
                .frame(frame)
                .show_separator_line(false)
                .show(ui, |ui| self.bar(ui, size, how, cx));
            egui::CentralPanel::no_frame().show(ui, |ui| self.body(ui, cx));
        });
    }

    fn bar(&mut self, ui: &mut Ui, size: Size, how: How, cx: &FeatureContext) {
        let count = self.count();
        let (mut go, mut save, mut ask) = (None, false, false);
        let free = !self.copying.runs;
        let hide_name = cx.settings.viewer.hide_identity;
        let all = self.list().map_or(&[][..], |p| &p.all);
        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                match self.shown() {
                    Some(What::Text { report, .. }) => {
                        let copy = shapes::pill(ui, size, None, "Copy text");
                        if copy.on_hover_text("All of the document").clicked() {
                            ui.ctx().copy_text(report.text(hide_name));
                        }
                    }
                    Some(What::Pdf { .. }) => {
                        ui.add_enabled_ui(free, |ui| {
                            save = shapes::pill(ui, size, None, "Save PDF\u{2026}").clicked();
                            ask = shapes::pill(ui, size, None, "Open elsewhere\u{2026}").clicked();
                        });
                    }
                    None => {}
                }
                if count > 1 {
                    let words = format!("{} of {count}", self.at + 1);
                    let height = size.segments();
                    let name = "Other documents";
                    let button = shapes::plain(ui, height, Glyph::Down, false, name, "");
                    egui::Popup::menu(&button).show(|ui| {
                        ScrollArea::vertical().max_height(420.0).show(ui, |ui| {
                            for (i, paper) in all.iter().enumerate() {
                                let text = format!("{}  {}", i + 1, paper.name);
                                if ui.selectable_label(i == self.at, text).clicked() {
                                    go = Some(i);
                                    ui.close();
                                }
                            }
                        });
                    });
                    ui.label(words);
                }
                ui.with_layout(Layout::top_down(Align::Min), |ui| {
                    ui.add(Label::new(egui::RichText::new(self.title()).heading()).truncate());
                    if let Some(Ok(read)) = &self.read {
                        whose(ui, &read.whose, hide_name);
                    }
                });
            });
        });
        if let Some(at) = go {
            self.go_to(at);
        }
        if save {
            self.save(how.pick, cx);
        }
        if ask {
            self.copying.asks = true;
        }
        self.copying_ui(ui, how, cx);
        if let Some(Ok(read)) = &self.read {
            if let Some(listed) = &read.in_list {
                ui.colored_label(theme::WARN, other(&read.whose, listed, hide_name));
            }
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 14.0;
                if let What::Text { report, .. } = &read.what {
                    for open in &report.open {
                        ui.colored_label(theme::WARN, open);
                    }
                    for state in &report.state {
                        ui.colored_label(DIM, state);
                    }
                }
                if self.list().is_some_and(|p| p.cut) {
                    ui.colored_label(theme::WARN, "More documents of the study are not listed");
                }
            });
        }
    }

    fn copying_ui(&mut self, ui: &mut Ui, how: How, cx: &FeatureContext) {
        match &self.copying.said {
            Some(Ok(text)) => {
                ui.colored_label(DIM, text);
            }
            Some(Err(why)) => {
                ui.colored_label(theme::ERROR, why);
            }
            None => {}
        }
        if !self.copying.asks {
            return;
        }
        let mut open = false;
        widgets::part().show(ui, |ui| {
            widgets::title(ui, "Open the PDF in another program?");
            ui.label(
                "The program that this computer has for PDF files gets a copy. The file came with \
                 the study and nobody has checked it, and that program may keep its name or what \
                 is in it.",
            );
            ui.horizontal(|ui| {
                open = ui.button("Open a copy").clicked();
                if ui.button("Cancel").clicked() {
                    self.copying.asks = false;
                }
            });
        });
        if open {
            self.open_elsewhere(how.open, cx);
        }
    }

    /// One page of a PDF, and the way to the others.
    fn sheet_ui(&mut self, ui: &mut Ui) {
        let Sheet { at, count, .. } = self.sheet;
        let mut to = None;
        if count > 1 {
            ui.horizontal(|ui| {
                ui.add_space(24.0);
                let free = !self.sheet.drawing;
                let mut button = |name: &str, on: bool, page: usize| {
                    if ui
                        .add_enabled(on && free, egui::Button::new(name))
                        .clicked()
                    {
                        to = Some(page);
                    }
                };
                button("Previous page", at > 0, at.saturating_sub(1));
                button("Next page", at + 1 < count, at + 1);
                ui.colored_label(DIM, format!("Page {} of {count}", at + 1));
            });
            ui.add_space(8.0);
        }
        let rect = ui.available_rect_before_wrap();
        match &self.sheet.picture {
            None => theme::notice(ui, rect, "Drawing the page", "", DIM),
            Some(Err(why)) => {
                let title = "The page is not shown here";
                let more = format!(
                    "{why} \u{201c}Save PDF\u{201d} makes a copy, and \u{201c}Open \
                     elsewhere\u{201d} shows it in the program for PDF files."
                );
                theme::notice(ui, rect, title, &more, theme::WARN);
            }
            Some(Ok(texture)) => {
                let mut area = ScrollArea::vertical()
                    .id_salt(("sheet", self.tab))
                    .auto_shrink(false);
                if let Some(to) = self.scroll.take() {
                    area = area.vertical_scroll_offset(to);
                }
                area.show(ui, |ui| {
                    let size = texture.resolution_vec2();
                    let width = (ui.available_width() - 48.0).clamp(120.0, 1000.0);
                    let size = size * (width / size.x.max(1.0));
                    ui.vertical_centered(|ui| {
                        let image = egui::Image::new((texture.id(), size));
                        let text = format!("Page {} of the document", at + 1);
                        ui.add(image).widget_info(|| {
                            WidgetInfo::labeled(egui::Role::Image, true, text.as_str())
                        });
                    });
                });
            }
        }
        if let Some(to) = to {
            self.turn(to);
        }
    }

    fn body(&mut self, ui: &mut Ui, cx: &FeatureContext) {
        let rect = ui.max_rect();
        let read = match (&self.papers, &self.read) {
            (Some(Err(e)), _) | (_, Some(Err(e))) => {
                return theme::notice(ui, rect, "The document cannot be read", e, theme::ERROR);
            }
            (Some(Ok(papers)), _) if papers.all.is_empty() => {
                let more = "There is no structured report and no PDF in it.";
                return theme::notice(ui, rect, "The study has no document", more, DIM);
            }
            (_, Some(Ok(read))) => Arc::clone(read),
            _ => return theme::notice(ui, rect, "Reading the document", "", DIM),
        };
        let What::Text { rows, cut, .. } = &read.what else {
            return self.sheet_ui(ui);
        };
        let mut area = ScrollArea::vertical()
            .id_salt(("document", self.tab, self.at))
            .auto_shrink(false);
        if let Some(to) = self.scroll.take() {
            // Beyond the end it would come back slowly, over empty space.
            let most = (self.height() + BELOW - rect.height()).max(0.0);
            area = area.vertical_scroll_offset(to.min(most));
        }
        area.show_viewport(ui, |ui, seen| self.lines(ui, seen, rows, *cut, cx));
    }

    /// Only the lines in sight are drawn.
    fn lines(
        &mut self,
        ui: &mut Ui,
        seen: Rect,
        rows: &[Row],
        cut: Option<&'static str>,
        cx: &FeatureContext,
    ) {
        let all = ui.max_rect();
        let width = (all.width() - 48.0).clamp(120.0, WIDE);
        let left = all.left() + ((all.width() - width) / 2.0).max(0.0);
        if self.tops.width != width {
            self.tops = Tops {
                width,
                at: vec![0.0],
            };
        }
        let begin = self.tops.at.len() - 1;
        let end = rows.len().min(begin + MEASURED);
        for row in &rows[begin..end] {
            let job = job(row, width - indent(row));
            let height = ui.fonts_mut(|f| f.layout_job(job)).size().y;
            let top = self.tops.at.last().copied().unwrap_or_default();
            self.tops.at.push(top + above(row) + height + SPACE);
        }
        if end < rows.len() {
            ui.ctx().request_repaint();
        }
        let tops = &self.tops.at;
        let lowest = tops.last().copied().unwrap_or_default();
        let cut = cut.filter(|_| end == rows.len());
        ui.set_width(all.width());
        // As high as the lines so far let expect, so that it stays about where it is while they
        // are measured again for another width.
        let share = rows.len() as f32 / end.max(1) as f32;
        let height = lowest * share.max(1.0) + BELOW;
        ui.set_height(height);
        if seen.top() > 0.0 && seen.bottom() > height + 1.0 {
            // It has become shorter. The next frame shows the end.
            ui.ctx().request_repaint();
        }
        let from = tops.partition_point(|t| *t <= seen.top()).saturating_sub(1);
        for (i, row) in rows.iter().enumerate().take(end).skip(from) {
            if tops[i] > seen.bottom() {
                break;
            }
            let min = pos2(left + indent(row), all.top() + tops[i] + above(row));
            let max = pos2(left + width, all.top() + tops[i + 1] - SPACE);
            let place = Rect::from_min_max(min, max);
            let job = job(row, place.width());
            let mut child = ui.new_child(UiBuilder::new().max_rect(place).id_salt(i));
            match &row.way {
                Some(way) => {
                    let label = Label::new(job).selectable(false).sense(Sense::click());
                    let response = child.add(label).on_hover_cursor(CursorIcon::PointingHand);
                    let words = format!("Show {}", row.text);
                    response.widget_info(|| WidgetInfo::labeled(egui::Role::Link, true, &words));
                    if response.on_hover_text("Shows this image").clicked() {
                        cx.services.ask(Self::request(way));
                    }
                }
                None => {
                    child.add(Label::new(job).selectable(true));
                }
            }
        }
        if let Some(why) = cut {
            let at = Rect::from_min_size(pos2(left, all.top() + lowest + 10.0), vec2(width, 40.0));
            let text = format!("The rest of the document is left out: {why}.");
            ui.put(at, Label::new(egui::RichText::new(text).color(theme::WARN)));
        }
    }
}

/// Whose document it is, by its own file and not by the list.
fn whose(ui: &mut Ui, whose: &Whose, hide_name: bool) {
    let (text, color) = match whose.person() {
        Some(_) if hide_name => (HIDDEN.to_owned(), DIM),
        Some(person) => (person, DIM),
        None => (NOBODY.to_owned(), theme::WARN),
    };
    let day = match whose.study_date.as_str() {
        "" => String::new(),
        day => format!("   Study of {day}"),
    };
    ui.add(Label::new(egui::RichText::new(text + &day).color(color)).truncate());
}

/// That the file is of another patient than the study in the list, `listed`.
fn other(whose: &Whose, listed: &str, hide_name: bool) -> String {
    if hide_name {
        return "The file is of another patient than the study in the list".into();
    }
    let own = whose.person().unwrap_or_else(|| "no patient".into());
    let listed = if listed.is_empty() { "nobody" } else { listed };
    format!("The file names: {own}. The study in the list names: {listed}.")
}

fn indent(row: &Row) -> f32 {
    INDENT * row.depth.min(MOST_INDENTS) as f32
}

fn above(row: &Row) -> f32 {
    match row.kind {
        LineKind::Heading => ABOVE,
        _ => 0.0,
    }
}

fn job(row: &Row, width: f32) -> LayoutJob {
    let mut job = LayoutJob::default();
    job.wrap.max_width = width;
    let format = |size, weight, color| TextFormat::simple(look::text(size, weight), color);
    let is_heading = row.kind == LineKind::Heading;
    let name = match is_heading {
        true => format(
            if row.depth == 0 { 19.0 } else { look::LARGE },
            Weight::Semi,
            INK,
        ),
        false => format(look::BODY, Weight::Medium, DIM),
    };
    let value = match (&row.way, row.kind) {
        (Some(_), _) => format(look::BODY, Weight::Medium, theme::ACCENT),
        // An image that is not here.
        (None, LineKind::Link) => format(look::BODY, Weight::Medium, DIM),
        _ => format(look::BODY, Weight::Medium, INK),
    };
    if !row.name.is_empty() {
        let gap = if row.text.is_empty() { "" } else { ":  " };
        job.append(&format!("{}{gap}", row.name), 0.0, name);
    }
    job.append(&row.text, 0.0, value);
    if job.is_empty() {
        // An empty line has the height of one.
        job.append(" ", 0.0, format(look::BODY, Weight::Medium, INK));
    }
    job
}
