//! Fields, lists and questions that all tabs of PACS use.

use crate::browser;
use crate::look::{self, Weight};
use crate::theme;
use eframe::egui::{
    self, Align2, Button, Color32, Frame, Label, Margin, Rect, Response, RichText, Role, Sense,
    Stroke, TextEdit, Ui, WidgetInfo, pos2, vec2,
};
use viewer_library::UnixTime;

const PADDING: f32 = 8.0;

/// Local time of something that happened lately, or will.
pub fn time(seconds: UnixTime) -> String {
    use chrono::TimeZone;
    let Some(t) = chrono::Local.timestamp_opt(seconds, 0).single() else {
        return String::new();
    };
    let today = t.date_naive() == chrono::Local::now().date_naive();
    if today {
        t.format("%H:%M:%S").to_string()
    } else {
        crate::browser::time(seconds)
    }
}

/// "1 study", "2 studies".
pub fn count(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// The page of a tab with its margins. Own windows start without any colour.
pub fn page(ui: &mut Ui, own_window: bool, content: impl FnOnce(&mut Ui)) {
    let fill = if own_window {
        theme::PANEL
    } else {
        Color32::TRANSPARENT
    };
    egui::CentralPanel::no_frame()
        .frame(Frame::new().fill(fill))
        .show(ui, content);
}

/// Type, spacing and buttons as in the windows with images, for all of a page.
pub fn page_look(ui: &mut Ui) {
    crate::viewer::floating_style(ui);
    let style = ui.style_mut();
    style.visuals.selection.bg_fill = look::chosen();
    let heading = look::text(24.0, Weight::Semi);
    style.text_styles.insert(egui::TextStyle::Heading, heading);
    style.spacing.button_padding = vec2(12.0, 4.0);
    style.spacing.item_spacing = vec2(8.0, 6.0);
}

/// The ground of a part of a page.
pub fn part() -> Frame {
    Frame::new()
        .fill(look::glass())
        .stroke(Stroke::new(1.0, Color32::from_white_alpha(0x1f)))
        .corner_radius(look::radius(16.0))
        .inner_margin(Margin::symmetric(16, 12))
}

/// The name of a part of a page.
pub fn title(ui: &mut Ui, text: &str) {
    let font = look::text(look::BODY, Weight::Semi);
    ui.label(RichText::new(text).font(font).color(look::INK));
}

/// Explanation in small letters.
pub fn hint(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).size(theme::SMALL).color(theme::DIM));
}

/// The AE title of a node in small letters beside its name, with its address under the pointer.
pub fn address(ui: &mut Ui, node: &viewer_pacs::NodeConfig) {
    let text = RichText::new(&node.ae_title);
    ui.label(text.size(theme::SMALL).color(theme::DIM))
        .on_hover_text(address_text(node));
}

pub fn address_text(node: &viewer_pacs::NodeConfig) -> String {
    format!("{} at {}, port {}", node.ae_title, node.host, node.port)
}

pub fn warn(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).color(theme::WARN));
}

/// Begins a new row in a layout with rows, when the rest of this one is too narrow for something
/// that has a layout of its own. That would not move there by itself.
fn new_row(ui: &mut Ui, width: f32) {
    let first = ui.cursor().left() <= ui.max_rect().left() + 1.0;
    let left = ui.available_size_before_wrap().x;
    if ui.layout().main_wrap() && !first && left < width {
        ui.end_row();
    }
}

/// A field for a date, with what was understood of it beside its name.
pub fn date_field(ui: &mut Ui, name: &str, text: &mut String, example: &str) -> Response {
    let said = browser::date_label(name, text);
    titled(ui, (name, &said), text, 144.0, example)
}

/// A text field with its name above it.
pub fn field(ui: &mut Ui, name: &str, text: &mut String, width: f32, example: &str) -> Response {
    titled(ui, (name, name), text, width, example)
}

/// The first name stays the same while somebody types.
fn titled(
    ui: &mut Ui,
    (name, title): (&str, &str),
    text: &mut String,
    width: f32,
    example: &str,
) -> Response {
    // With its margins.
    new_row(ui, width + 10.0);
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 2.0;
        let label = RichText::new(title).size(theme::SMALL).color(theme::DIM);
        // Not in a second line, or the fields would move.
        let label = ui.add(Label::new(label).extend());
        ui.add(
            TextEdit::singleline(text)
                .id_salt(name)
                .hint_text(RichText::new(example).color(theme::DIM.gamma_multiply(0.6)))
                .desired_width(width)
                .align(Align2::LEFT_CENTER)
                .min_size(vec2(0.0, theme::CONTROL)),
        )
        .labelled_by(label.id)
    })
    .inner
}

/// Something other than a text field with its name above it.
pub fn named<R>(ui: &mut Ui, name: &str, content: impl FnOnce(&mut Ui) -> R) -> R {
    // As wide as it was the last time.
    let id = ui.scope_id().with(("named", name));
    let width: f32 = ui.data(|d| d.get_temp(id)).unwrap_or(0.0);
    new_row(ui, width);
    let drawn = ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 2.0;
        let text = RichText::new(name).size(theme::SMALL).color(theme::DIM);
        ui.add(Label::new(text).extend());
        content(ui)
    });
    let now = drawn.response.rect.width();
    if (now - width).abs() > 0.5 {
        ui.data_mut(|d| d.insert_temp(id, now));
        ui.ctx().request_repaint();
    }
    drawn.inner
}

/// The button that does what the page is for.
pub fn main_button(ui: &mut Ui, text: &str, ready: bool) -> Response {
    let words = RichText::new(text).font(look::text(look::NOTE, Weight::Semi));
    let button = Button::new(words.color(look::ON_LIGHT))
        .fill(Color32::WHITE)
        .stroke(Stroke::NONE)
        .corner_radius(look::radius(13.0))
        .min_size(vec2(84.0, theme::CONTROL));
    ui.add_enabled(ready, button)
}

pub fn button(ui: &mut Ui, text: &str, ready: bool) -> Response {
    ui.add_enabled(ready, Button::new(text).min_size(vec2(0.0, theme::CONTROL)))
}

/// What the user answered. Nothing happens before that.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Answered {
    NotYet,
    No,
    Yes,
}

/// A question within the page, where the thing is that it is about.
pub fn question(ui: &mut Ui, text: &str, yes: &str) -> Answered {
    Frame::new()
        .stroke(Stroke::new(1.0, theme::WARN))
        .corner_radius(theme::RADIUS)
        .inner_margin(Margin::same(10))
        .show(ui, |ui| {
            warn(ui, text);
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let no = button(ui, "Cancel", true).clicked();
                let yes = button(ui, yes, true).clicked();
                match (no, yes) {
                    (true, _) => Answered::No,
                    (_, true) => Answered::Yes,
                    _ => Answered::NotYet,
                }
            })
            .inner
        })
        .inner
}

pub struct Column {
    pub title: &'static str,
    /// Points, before spare room is divided.
    pub width: f32,
    /// Share of the spare room.
    pub grow: f32,
    pub right: bool,
}

impl Column {
    pub const fn new(title: &'static str, width: f32, grow: f32) -> Self {
        Self {
            title,
            width,
            grow,
            right: false,
        }
    }

    pub const fn number(title: &'static str, width: f32) -> Self {
        Self {
            title,
            width,
            grow: 0.0,
            right: true,
        }
    }
}

/// Left edge and width of each column. In a narrow window all of them shrink.
pub fn places(columns: &[Column], left: f32, width: f32) -> Vec<(f32, f32)> {
    let fixed: f32 = columns.iter().map(|c| c.width).sum();
    let grow: f32 = columns.iter().map(|c| c.grow).sum();
    let spare = (width - fixed).max(0.0);
    let shrink = (width / fixed).clamp(0.0, 1.0);
    let mut x = left;
    let place = |c: &Column| {
        let w = c.width * shrink + spare * c.grow / grow.max(0.01);
        x += w;
        (x - w, w)
    };
    columns.iter().map(place).collect()
}

/// Which column the rows are sorted by, and whether the largest comes first.
pub type Sort = (usize, bool);

/// The titles of the columns. Returns the column that was clicked, if they can be sorted.
pub fn header(
    ui: &mut Ui,
    columns: &[Column],
    places: &[(f32, f32)],
    sort: Option<Sort>,
) -> Option<usize> {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), theme::ROW), Sense::hover());
    let line = Stroke::new(1.0, theme::LINE);
    ui.painter().rect_filled(rect, 0.0, theme::PANEL);
    ui.painter()
        .hline(rect.x_range(), rect.bottom() - 0.5, line);
    let mut clicked = None;
    for (n, (column, (x, width))) in columns.iter().zip(places).enumerate() {
        let cell = Rect::from_min_size(pos2(*x, rect.top()), vec2(*width, rect.height()));
        let mut color = theme::DIM;
        let mut mark = 0.0;
        if let Some((by, _)) = sort {
            let response = ui.interact(cell, ui.scope_id().with(column.title), Sense::click());
            let name = format!("Sort by {}", column.title);
            response.widget_info(|| WidgetInfo::labeled(Role::Button, true, &name));
            if by == n || response.hovered() {
                color = theme::TEXT;
            }
            mark = if by == n { 12.0 } else { 0.0 };
            if response.clicked() {
                clicked = Some(n);
            }
        }
        let room = width - 2.0 * PADDING - mark;
        let galley = theme::line(ui, column.title, theme::SMALL, color, room);
        let size = galley.size();
        let left = match column.right {
            true => cell.right() - PADDING - size.x - mark,
            false => cell.left() + PADDING,
        };
        let at = pos2(left, cell.center().y - size.y / 2.0);
        ui.painter().galley(at, galley, color);
        if let Some((_, down)) = sort.filter(|s| s.0 == n) {
            let c = pos2(left + size.x + 8.0, cell.center().y);
            let d = if down { 1.0 } else { -1.0 };
            let points = [
                vec2(-3.5, -2.0 * d),
                vec2(3.5, -2.0 * d),
                vec2(0.0, 2.5 * d),
            ];
            let points = points.map(|p| c + p).to_vec();
            let mark = egui::Shape::convex_polygon(points, theme::ACCENT, Stroke::NONE);
            ui.painter().add(mark);
        }
    }
    clicked
}

/// One row. The cells are also what a screen reader says.
pub fn row(
    ui: &mut Ui,
    columns: &[Column],
    places: &[(f32, f32)],
    cells: &[(String, Color32)],
    selected: bool,
    sense: Sense,
) -> Response {
    let size = vec2(ui.available_width(), theme::ROW);
    let (rect, response) = ui.allocate_exact_size(size, sense);
    let spoken = || {
        let texts = cells.iter().map(|c| c.0.as_str());
        let texts: Vec<_> = texts.filter(|t| !t.is_empty()).collect();
        let role = match sense.senses_click() {
            true => Role::Button,
            false => Role::Label,
        };
        WidgetInfo::selected(role, true, selected, texts.join(", "))
    };
    response.widget_info(spoken);
    let fill = match () {
        _ if selected => Some(theme::SELECTED),
        _ if sense.senses_click() && response.hovered() => Some(theme::RAISED),
        _ => None,
    };
    if let Some(fill) = fill {
        ui.painter().rect_filled(rect, 0.0, fill);
    }
    let line = Stroke::new(1.0, theme::PANEL);
    ui.painter()
        .hline(rect.x_range(), rect.bottom() - 0.5, line);
    let mut cut = Vec::new();
    for ((column, (x, width)), (text, color)) in columns.iter().zip(places).zip(cells) {
        let galley = theme::line(ui, text, theme::BODY, *color, width - 2.0 * PADDING);
        if galley.elided {
            cut.push(text.as_str());
        }
        let align = match column.right {
            true => Align2::RIGHT_CENTER,
            false => Align2::LEFT_CENTER,
        };
        let cell = Rect::from_min_size(pos2(*x, rect.top()), vec2(*width, theme::ROW));
        let place = align.align_size_within_rect(galley.size(), cell.shrink2(vec2(PADDING, 0.0)));
        ui.painter().galley(place.min, galley, *color);
    }
    if cut.is_empty() {
        response
    } else {
        response.on_hover_text(cut.join("\n"))
    }
}

/// Width for rows beside a scroll bar.
pub fn row_width(ui: &Ui) -> f32 {
    ui.available_width() - ui.spacing().scroll.allocated_width()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn columns_fill_the_width_and_stay_inside_a_narrow_one() {
        let columns = [
            Column::new("A", 100.0, 1.0),
            Column::number("B", 50.0),
            Column::new("C", 50.0, 3.0),
        ];
        for width in [90.0, 200.0, 1000.0] {
            let p = places(&columns, 7.0, width);
            let end = p[2].0 + p[2].1;
            assert!((end - 7.0 - width).abs() < 0.01, "{width}: {end}");
            assert!(
                p.windows(2)
                    .all(|w| (w[0].0 + w[0].1 - w[1].0).abs() < 0.01)
            );
        }
        assert_eq!(count(1, "study", "studies"), "1 study");
        assert_eq!(count(0, "study", "studies"), "0 studies");
    }
}
