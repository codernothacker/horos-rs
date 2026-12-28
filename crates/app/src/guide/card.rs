//! The card of the tour. It has a place of its own below the windows' content, so that it never
//! lies over an image, a text on it, or the control that it is about.

use super::chapters::Step;
use super::marks::Marks;
use super::words::{self, Buttons};
use super::{CHAPTERS, Guide, Stage, Wish};
use crate::keys;
use crate::look::{self, DIM, Glyph, INK, Size, WARN, Weight, widgets};
use crate::overflow::MORE;
use crate::theme;
use eframe::egui::{
    self, Align, Color32, FontId, Frame, Label, Layout, Margin, Panel, Rect, RichText, Ui,
    accesskit, pos2, vec2,
};
use std::cell::Cell;

/// Text in longer lines is hard to read.
const WIDEST: f32 = 1060.0;
/// Below this the buttons are under the text.
const BESIDE: f32 = 760.0;
const BUTTONS: f32 = 340.0;
const PRACTICE: &str = "Practice window, made-up images";

fn bold(size: f32) -> FontId {
    look::text(size, Weight::Semi)
}

/// A text of the card with its place in it.
struct Line {
    text: String,
    font: FontId,
    color: Color32,
}

impl Line {
    fn title(text: impl Into<String>) -> Self {
        Self::new(text, bold(look::LARGE), INK)
    }

    fn body(text: impl Into<String>) -> Self {
        Self::new(text, look::text(look::BODY, Weight::Medium), INK)
    }

    fn note(text: impl Into<String>, color: Color32) -> Self {
        Self::new(text, look::text(look::NOTE, Weight::Medium), color)
    }

    fn new(text: impl Into<String>, font: FontId, color: Color32) -> Self {
        Self {
            text: text.into(),
            font,
            color,
        }
    }

    fn height(&self, ui: &Ui, width: f32) -> f32 {
        let (text, font) = (self.text.clone(), self.font.clone());
        ui.painter().layout(text, font, self.color, width).size().y
    }
}

const SPACE: f32 = 4.0;

fn height(ui: &Ui, lines: &[Line], width: f32) -> f32 {
    let all = lines.iter().map(|l| l.height(ui, width) + SPACE);
    all.sum::<f32>() - SPACE
}

/// What a step says, apart from what depends on where its control is.
fn lines_of(step: &Step, buttons: Buttons) -> Vec<Line> {
    let mut lines = vec![
        Line::title(step.title),
        Line::body(words::fill(step.text, buttons)),
    ];
    let hints: Vec<String> = step.hints.iter().filter_map(words::Hint::told).collect();
    if !hints.is_empty() {
        lines.push(Line::note(hints.join(" "), DIM));
    }
    lines
}

/// Where the control is when the ring cannot be around it.
fn detour(step: &Step, found: &Marks) -> Option<String> {
    if found.is_in_menu() {
        return Some(format!(
            "In this small window it is in \"{MORE}\", at the ring."
        ));
    }
    if found.it.is_some() {
        return None;
    }
    let find = step.find?;
    let open = match &*keys::of("search") {
        "" => "open the command search".to_owned(),
        search => format!("press {search}"),
    };
    Some(format!(
        "You do not see it? Then {open}, type \"{find}\" and press Enter."
    ))
}

thread_local! {
    static PLACE: Cell<Option<Rect>> = const { Cell::new(None) };
}

/// For the flow: where the card was drawn last.
pub fn card_place() -> Option<Rect> {
    PLACE.get()
}

impl Guide {
    /// The card in the present window. Its height stays the same during a chapter, so that the
    /// images do not change their size at each step.
    pub fn card(&mut self, ui: &mut Ui, buttons: Buttons) -> Option<Wish> {
        if self.stage == Stage::Hidden {
            PLACE.set(None);
            return None;
        }
        let whole = ui.available_width();
        let width = (whole - 32.0).min(WIDEST);
        let beside = width >= BESIDE;
        let text = if beside {
            width - BUTTONS - 24.0
        } else {
            width
        };
        let size = Size::Small;
        let high = match self.stage {
            Stage::Step(chapter, _) | Stage::Paused(chapter, _) => {
                let steps = CHAPTERS[chapter].steps.iter();
                // The line about a control that is not to be seen comes and goes.
                let line = Line::note("X", DIM).height(ui, text) + SPACE;
                let all = steps.map(|s| height(ui, &lines_of(s, buttons), text));
                all.fold(0.0, f32::max) + line
            }
            Stage::Chapters => self.chapters_height(width),
            _ => height(ui, &self.lines(buttons), text),
        };
        let head = 20.0 + SPACE + 2.0 * ui.spacing().item_spacing.y;
        let under = if beside { 0.0 } else { size.control() + 10.0 };
        let most = ui.available_height() * 0.45;
        let height = (head + high + under).max(size.control() + head).min(most);
        let mut wish = None;
        let shown = Panel::bottom("guide")
            .frame(
                Frame::new()
                    .fill(theme::PANEL)
                    .inner_margin(Margin::symmetric(16, 10)),
            )
            .exact_size(height + 20.0)
            .show_separator_line(true)
            .show(ui, |ui| {
                let side = ((ui.available_width() - width) / 2.0).max(0.0);
                let mut rect = ui.available_rect_before_wrap();
                rect.min.x += side;
                rect.max.x = rect.min.x + width;
                ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
                    wish = self.inside(ui, buttons, beside, text);
                });
            });
        PLACE.set(Some(shown.response.rect));
        // What the buttons have changed is to be seen at once.
        if wish.is_some() {
            ui.ctx().request_repaint();
        }
        wish
    }

    fn inside(&mut self, ui: &mut Ui, buttons: Buttons, beside: bool, width: f32) -> Option<Wish> {
        self.head(ui);
        ui.add_space(SPACE);
        if self.stage == Stage::Chapters {
            return self.chapter_list(ui);
        }
        let rect = ui.available_rect_before_wrap();
        let place = |min, max| egui::UiBuilder::new().max_rect(Rect::from_min_max(min, max));
        let control = Size::Small.control();
        let (texts, row) = if beside {
            let end = pos2(rect.left() + width, rect.bottom());
            let start = pos2(rect.right() - BUTTONS, rect.top());
            (place(rect.min, end), place(start, rect.max))
        } else {
            let end = pos2(rect.right(), rect.bottom() - control - 10.0);
            let start = pos2(rect.left(), rect.bottom() - control);
            (place(rect.min, end), place(start, rect.max))
        };
        ui.scope_builder(texts, |ui| {
            egui::ScrollArea::vertical()
                .auto_shrink(false)
                .show(ui, |ui| self.words(ui, buttons));
        });
        let row = row.layout(Layout::top_down(Align::Min));
        ui.scope_builder(row, |ui| self.buttons(ui)).inner
    }

    /// Which chapter and step this is, and that nothing here is about a real patient.
    fn head(&self, ui: &mut Ui) {
        let at = match self.stage {
            Stage::Step(c, s) | Stage::Paused(c, s) => {
                let chapter = &CHAPTERS[c];
                let count = chapter.steps.len();
                format!("{}: step {} of {count}", chapter.name, s + 1)
            }
            Stage::End(c) => CHAPTERS[c].name.to_owned(),
            _ => "Interactive tour".to_owned(),
        };
        ui.horizontal(|ui| {
            ui.set_height(20.0);
            let font = look::text(look::SMALL, Weight::Medium);
            ui.label(RichText::new(at).font(font.clone()).color(DIM));
            if self.is_practice() {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let text = RichText::new(PRACTICE).font(font).color(WARN);
                    ui.add(Label::new(text).truncate());
                });
            }
        });
    }

    /// What it says now, apart from what depends on where a control is.
    fn lines(&self, buttons: Buttons) -> Vec<Line> {
        match self.stage {
            Stage::Hidden | Stage::Chapters => Vec::new(),
            Stage::Offer => vec![
                Line::title("New here?"),
                Line::body(
                    "A short tour shows the program step by step, with made-up images and in a \
                     window of its own. You find it later in the menu Help, too.",
                ),
            ],
            Stage::Paused(..) => vec![
                Line::title("The tour is paused"),
                Line::body("Try what you like in this window. The tour goes on where you stopped."),
            ],
            Stage::End(chapter) => {
                vec![Line::title("Well done"), Line::body(CHAPTERS[chapter].end)]
            }
            Stage::Step(chapter, step) => lines_of(&CHAPTERS[chapter].steps[step], buttons),
        }
    }

    fn words(&self, ui: &mut Ui, buttons: Buttons) {
        ui.spacing_mut().item_spacing.y = SPACE;
        let mut lines = self.lines(buttons);
        if let Stage::Step(chapter, step) = self.stage {
            let more = if self.done.is_some() {
                Some(Line::note("Done.", theme::ACCENT))
            } else if self.before.is_none() {
                Some(Line::note(
                    "One moment, the images are being prepared.",
                    DIM,
                ))
            } else {
                let found = self.found.as_ref();
                let text = found.and_then(|f| detour(&CHAPTERS[chapter].steps[step], f));
                text.map(|text| Line::note(text, WARN))
            };
            lines.extend(more);
        }
        let whole: Vec<&str> = lines.iter().map(|l| l.text.as_str()).collect();
        let whole = whole.join(" ");
        let id = ui.scope_id().with("said");
        let shown = ui.vertical(|ui| {
            for line in &lines {
                let text = RichText::new(&line.text).font(line.font.clone());
                ui.add(Label::new(text.color(line.color)).wrap());
            }
        });
        // A screen reader says the new step by itself, and the focus stays where it is.
        let said = ui.interact(shown.response.rect, id, egui::Sense::hover());
        said.widget_info(|| {
            egui::WidgetInfo::labeled(egui::Role::Label, true, format!("Tour: {whole}"))
        });
        ui.ctx().accesskit_node_builder(id, |node| {
            node.set_live(accesskit::Live::Polite);
        });
    }

    fn buttons(&mut self, ui: &mut Ui) -> Option<Wish> {
        let size = Size::Small;
        let mut wish = None;
        ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
        ui.horizontal(|ui| match self.stage {
            Stage::Hidden | Stage::Chapters => {}
            Stage::Offer => {
                if widgets::main_button(ui, size, "Take the tour").clicked() {
                    self.stage = Stage::Hidden;
                    wish = Some(Wish::Begin(None));
                }
                if widgets::pill(ui, size, None, "Not now").clicked() {
                    self.stage = Stage::Hidden;
                }
            }
            Stage::Step(chapter, step) => {
                ui.add_enabled_ui(step > 0, |ui| {
                    if widgets::pill(ui, size, Some(Glyph::Back), "Back").clicked() {
                        self.back();
                    }
                });
                if self.is_away() {
                    if widgets::main_button(ui, size, "Take me there").clicked() {
                        wish = Some(Wish::Go(CHAPTERS[chapter].steps[step].at));
                    }
                } else if widgets::pill(ui, size, None, "Skip").clicked() {
                    self.next();
                }
                if widgets::pill(ui, size, None, "Stop").clicked() {
                    self.pause();
                }
            }
            Stage::Paused(chapter, step) => {
                if widgets::main_button(ui, size, "Go on").clicked() {
                    self.go(Stage::Step(chapter, step));
                }
                self.all_or_close(ui, &mut wish);
            }
            Stage::End(chapter) => {
                if chapter + 1 < CHAPTERS.len()
                    && widgets::main_button(ui, size, "Next chapter").clicked()
                {
                    self.show(Some(chapter + 1));
                }
                self.all_or_close(ui, &mut wish);
            }
        });
        wish
    }

    fn all_or_close(&mut self, ui: &mut Ui, wish: &mut Option<Wish>) {
        if widgets::pill(ui, Size::Small, None, "Chapters").clicked() {
            self.show(None);
        }
        if widgets::pill(ui, Size::Small, None, "Close").clicked() {
            *wish = Some(Wish::Close);
        }
    }

    fn columns(width: f32) -> usize {
        if width >= 900.0 {
            4
        } else if width >= 520.0 {
            2
        } else {
            1
        }
    }

    fn chapters_height(&self, width: f32) -> f32 {
        let rows = CHAPTERS.len().div_ceil(Self::columns(width));
        let control = Size::Small.control();
        rows as f32 * (48.0 + 8.0) + control + 4.0
    }

    /// Each chapter with its length and whether it is done.
    fn chapter_list(&mut self, ui: &mut Ui) -> Option<Wish> {
        let mut wish = None;
        egui::ScrollArea::vertical()
            .auto_shrink(false)
            .show(ui, |ui| {
                let columns = Self::columns(ui.available_width());
                ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
                let width = (ui.available_width() - 8.0 * (columns - 1) as f32) / columns as f32;
                let mut chosen = None;
                for from in (0..CHAPTERS.len()).step_by(columns) {
                    ui.horizontal(|ui| {
                        for i in from..(from + columns).min(CHAPTERS.len()) {
                            if self.chapter_button(ui, i, width.floor()).clicked() {
                                chosen = Some(i);
                            }
                        }
                    });
                }
                if let Some(chapter) = chosen {
                    self.show(Some(chapter));
                }
                if widgets::pill(ui, Size::Small, None, "Close").clicked() {
                    wish = Some(Wish::Close);
                }
            });
        wish
    }

    fn chapter_button(&self, ui: &mut Ui, index: usize, width: f32) -> egui::Response {
        let chapter = &CHAPTERS[index];
        let reached = self.reached(index);
        let state = match reached {
            r if r.step > 0 => format!("go on at step {}", r.step + 1),
            r if r.done => "done".into(),
            _ => format!("about {} minutes", chapter.minutes),
        };
        let (rect, response) = ui.allocate_exact_size(vec2(width, 48.0), egui::Sense::click());
        let name = format!("{}, {state}", chapter.name);
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &name));
        look::float(ui.painter(), rect, 12.0);
        if response.hovered() || response.has_focus() {
            let light = if response.has_focus() {
                theme::ACCENT
            } else {
                DIM
            };
            let inside = egui::StrokeKind::Inside;
            ui.painter().rect_stroke(rect, 12.0, (1.5, light), inside);
        }
        let end = if reached.done { 34.0 } else { 12.0 };
        let room = rect.width() - 12.0 - end;
        let lines = [
            (chapter.name.to_owned(), look::NOTE, Weight::Semi, INK, 7.0),
            (state, look::SMALL, Weight::Medium, DIM, 25.0),
        ];
        for (words, font, weight, color, top) in lines {
            let galley = widgets::line(ui, &words, font, weight, color, room);
            let at = rect.min + vec2(12.0, top);
            ui.painter().galley(at, galley, color);
        }
        if reached.done {
            let at = pos2(rect.right() - 20.0, rect.center().y);
            Glyph::Check.paint(ui.painter(), at, 16.0, theme::ACCENT);
        }
        response
    }
}
