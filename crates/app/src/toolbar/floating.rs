//! The frame of the windows for MPR, 3D and curved planes: who and what it is at the top left,
//! the ways out at the top right, and two pills at the bottom, one with values and one with
//! tools. They have places of their own, so that nothing lies on the images.

use super::{Entry, FLOATS, Item, Look, chosen, customize, open_sheet};
use crate::look::{self, DIM, Glyph, INK, Size, Weight, widgets};
use crate::overflow::{self, Part, Spacing};
use crate::viewer::floating_style;
use eframe::egui::{
    self, Align, Id, Layout, Margin, Popup, Rect, Role, Sense, Ui, UiBuilder, WidgetInfo, pos2,
    vec2,
};
use std::fmt::Debug;
use std::hash::Hash;

/// Controls with this tag have the ground of a pill already.
pub(super) const IN_PILL: &str = "in a pill";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Row {
    /// Tools and switches.
    Tools,
    /// Numbers, menus and words, above the tools.
    Values,
}

/// Whose images they are, and which.
pub struct Head<'a> {
    pub name: &'a str,
    pub about: &'a str,
}

pub fn size_of(ui: &Ui) -> Size {
    Size::of(ui.ctx().content_rect().size())
}

/// Around the parts at the top and at the bottom.
pub fn frame(ui: &Ui, top: bool) -> egui::Frame {
    let edge = size_of(ui).edge().min(16.0) as i8;
    let margin = Margin {
        left: edge,
        right: edge,
        top: if top { edge - 4 } else { 8 },
        bottom: if top { 8 } else { edge - 4 },
    };
    egui::Frame::new().fill(look::GROUND).inner_margin(margin)
}

/// Around warnings and questions below the top.
pub fn note(ui: &Ui) -> egui::Frame {
    let edge = size_of(ui).edge().min(16.0) as i8;
    egui::Frame::new()
        .fill(look::hovered())
        .corner_radius(look::radius(14.0))
        .inner_margin(Margin::symmetric(14, 8))
        .outer_margin(Margin {
            left: edge,
            right: edge,
            top: 0,
            bottom: 8,
        })
}

/// Around a panel beside the picture.
pub fn side(ui: &Ui) -> egui::Frame {
    note(ui).inner_margin(12)
}

/// The top. `middle` is what the window has to say now, `ways` are round buttons from the right
/// to the left. Says whether the user wants to go back to the list.
pub fn head(
    ui: &mut Ui,
    head: &Head,
    middle: impl FnOnce(&mut Ui),
    ways: impl FnOnce(&mut Ui, Size),
) -> bool {
    let size = size_of(ui);
    let height = size.control();
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let back = who(ui, row, head, size);
    let right = UiBuilder::new()
        .id_salt("ways")
        .max_rect(row.with_min_x(back.rect.right() + look::GAP))
        .layout(Layout::right_to_left(Align::Center));
    let ways = ui.scope_builder(right, |ui| {
        ui.spacing_mut().item_spacing.x = look::GAP;
        ways(ui, size);
    });
    let place = Rect::from_x_y_ranges(
        back.rect.right() + 20.0..=ways.response.rect.left() - 20.0,
        row.y_range(),
    );
    if place.width() > 40.0 {
        let builder = UiBuilder::new()
            .id_salt("middle")
            .max_rect(place)
            .layout(Layout::left_to_right(Align::Center));
        ui.scope_builder(builder, |ui| {
            floating_style(ui);
            middle(ui);
        });
    }
    back.clicked()
}

/// The pill with the name, which leads back to the list.
fn who(ui: &mut Ui, row: Rect, head: &Head, size: Size) -> egui::Response {
    let height = size.control();
    let (large, small) = match size {
        Size::Usual => (look::LARGE, look::SMALL),
        Size::Small => (look::NOTE, 12.0),
    };
    let room = (row.width() * 0.36).max(180.0) - 1.3 * height;
    let name = widgets::line(ui, head.name, large, Weight::Semi, INK, room);
    let about = widgets::line(ui, head.about, small, Weight::Medium, DIM, room);
    let width = name.size().x.max(about.size().x) + 1.3 * height;
    let rect = Rect::from_min_size(row.min, vec2(width, height));
    let response = ui.interact(rect, ui.scope_id().with("who"), Sense::click());
    let spoken = format!("{}, {}", head.name, head.about);
    response.widget_info(|| {
        let mut info = WidgetInfo::labeled(Role::Button, true, "Back to the list of studies");
        info.current_text_value = Some(spoken.clone());
        info
    });
    look::float(ui.painter(), rect, height / 2.0);
    if response.hovered() || response.has_focus() {
        let round = look::radius(height / 2.0);
        ui.painter().rect_filled(rect, round, look::hovered());
    }
    let back = pos2(rect.left() + height * 0.5, rect.center().y);
    Glyph::Back.paint(ui.painter(), back, 20.0, INK);
    let left = rect.left() + height * 0.9;
    let mut y = rect.center().y - (name.size().y + about.size().y) / 2.0;
    for line in [name, about] {
        let step = line.size().y;
        ui.painter().galley(pos2(left, y), line, INK);
        y += step;
    }
    widgets::tip(response, "Back to the list of studies", "")
}

/// The pills at the bottom, with what the user chose for them. `row` says where a thing is.
/// Says whether `look` was changed.
pub fn show<T: Copy + Eq + Hash + Debug + Send + Sync + 'static>(
    ui: &mut Ui,
    name: &'static str,
    look: &mut Look,
    entries: &[Entry<T>],
    row: impl Fn(T) -> Row,
    mut draw: impl FnMut(&mut Ui, T),
) -> bool {
    let before = look.clone();
    let size = size_of(ui);
    let shown: Vec<Item<T>> = chosen(&before, entries).0.into_iter().copied().collect();
    ui.spacing_mut().item_spacing.y = 10.0;
    for (which, salt) in [(Row::Values, "values"), (Row::Tools, "tools")] {
        let parts: Vec<Part<T>> = shown
            .iter()
            .filter(|i| row(i.what) == which)
            .map(|item| Part {
                what: item.what,
                group: 0,
                rank: item.rank,
                active: item.active,
            })
            .collect();
        if parts.is_empty() {
            continue;
        }
        let area = pill(ui, salt, size, which, &parts, &mut draw);
        area.context_menu(|ui| {
            if ui.button(customize::TITLE).clicked() {
                open_sheet(ui.ctx(), name);
                ui.close();
            }
        });
    }
    customize::sheet(ui.ctx(), name, look, entries, false);
    *look != before
}

fn pill<T: Copy + Eq + Hash + Debug + Send + Sync + 'static>(
    ui: &mut Ui,
    salt: &'static str,
    size: Size,
    row: Row,
    parts: &[Part<T>],
    draw: &mut impl FnMut(&mut Ui, T),
) -> egui::Response {
    let (height, margin, between) = match row {
        Row::Tools => (size.dock(), 10.0, 4.0),
        Row::Values => (size.segments(), 14.0, 18.0),
    };
    let inner = match row {
        Row::Tools => size.control(),
        Row::Values => height,
    };
    let (line, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let id: Id = ui.scope_id().with(("pill", salt));
    let known = ui.data(|d| d.get_temp::<f32>(id));
    let most = line.width();
    let width = known.unwrap_or(most).min(most);
    let place = Rect::from_center_size(line.center(), vec2(width, height));
    // Below the controls, so that these get the mouse first.
    let behind = ui.interact(place, id.with("ground"), Sense::click());
    if known.is_some() {
        look::float(ui.painter(), place, height / 2.0);
    }
    let start = pos2(place.left() + margin, line.center().y - inner / 2.0);
    let room = most - 2.0 * margin;
    let builder = UiBuilder::new()
        .id_salt(salt)
        .max_rect(Rect::from_min_size(start, vec2(room, inner)))
        .layout(Layout::left_to_right(Align::Center))
        .ui_stack_info(
            egui::UiStackInfo::default()
                .with_tag(FLOATS)
                .with_tag(IN_PILL),
        );
    let content = ui.scope_builder(builder, |ui| {
        floating_style(ui);
        ui.spacing_mut().interact_size.y = match row {
            Row::Tools => inner,
            Row::Values => 26.0,
        };
        let spacing = Spacing {
            between,
            line: false,
            spring: None,
            height: inner,
        };
        overflow::line_with(ui, parts, room, spacing, draw);
        ui.min_rect().right()
    });
    let now = (content.inner - start.x + 2.0 * margin).min(most);
    if known.is_none_or(|k| (k - now).abs() > 0.5) {
        ui.data_mut(|d| d.insert_temp(id, now));
        // The pill is not in the middle, and nobody should see or click it like that.
        ui.ctx().request_discard("the pill has another width");
        ui.ctx().request_repaint();
    }
    behind
}

/// The tools for the mouse: the one in the hand is white and says its name.
pub fn hand<T: Copy, I: crate::theme::Symbol>(
    ui: &mut Ui,
    choices: impl IntoIterator<Item = (T, I, bool, &'static str)>,
) -> Option<T> {
    let mut clicked = None;
    ui.spacing_mut().item_spacing = vec2(4.0, 0.0);
    for (what, icon, on, hint) in choices {
        if in_hand(ui, icon, on, hint).clicked() {
            clicked = Some(what);
        }
    }
    clicked
}

fn in_hand(ui: &mut Ui, icon: impl crate::theme::Symbol, on: bool, hint: &str) -> egui::Response {
    if !on {
        return super::round(ui, icon, false, hint).on_hover_text(hint);
    }
    // The hint begins with the name.
    let name = hint.split([':', '(']).next().unwrap_or(hint).trim();
    let height = ui.spacing().interact_size.y;
    let words = widgets::line(ui, name, look::BODY, Weight::Semi, look::ON_LIGHT, 200.0);
    let wide = vec2(words.size().x + 30.0 + height * 0.8, height);
    let (rect, response) = ui.allocate_exact_size(wide, Sense::click());
    let enabled = ui.is_enabled();
    response.widget_info(|| WidgetInfo::selected(Role::Button, enabled, true, hint));
    let fill = if enabled {
        egui::Color32::WHITE
    } else {
        egui::Color32::from_gray(120)
    };
    ui.painter()
        .rect_filled(rect, look::radius(height / 2.0), fill);
    let center = pos2(rect.left() + height * 0.4 + 9.0, rect.center().y);
    let place = Rect::from_center_size(center, vec2(19.0, 19.0));
    super::draw_icon(ui, &icon, place, look::ON_LIGHT);
    let at = pos2(center.x + 21.0, rect.center().y - words.size().y / 2.0);
    ui.painter().galley(at, words, look::ON_LIGHT);
    response.on_hover_text(hint)
}

/// More about the buttons at the top right.
pub fn way(ui: &mut Ui, size: Size, glyph: Glyph, hint: &str) -> bool {
    widgets::round(ui, size, glyph, false, hint, "").clicked()
}

/// A menu at the top right, for a pill that is too short.
pub fn more(ui: &mut Ui, size: Size, name: &'static str) {
    let button = widgets::round(ui, size, Glyph::More, false, "Tools of this window", "");
    Popup::menu(&button).show(|ui| {
        if ui.button(customize::TITLE).clicked() {
            open_sheet(ui.ctx(), name);
            ui.close();
        }
    });
}
