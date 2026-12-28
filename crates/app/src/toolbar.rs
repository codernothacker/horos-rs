//! The toolbar at the top of every window: large icons with their names below, groups of
//! controls, a space that takes what is left, and a sheet to choose what is there. What does
//! not fit is in the menu of [`crate::overflow`].

mod customize;
pub mod floating;

use crate::guide;
use crate::keys;
use crate::look::{self, Size, Weight, widgets};
use crate::overflow::{self, Part, Spacing};
use crate::theme::{self, SMALL, Symbol};
use eframe::egui::containers::menu::{MenuButton, MenuConfig, SubMenuButton, is_in_menu};
use eframe::egui::{
    self, Align, Button, Color32, Context, CornerRadius, Id, Layout, Margin, PopupCloseBehavior,
    Rect, Response, Role, Sense, Stroke, StrokeKind, Ui, UiBuilder, WidgetInfo, pos2, vec2,
};
use serde::{Deserialize, Serialize};
use std::fmt::Debug;
use std::hash::Hash;

/// Of the icons and controls, without the names below them.
pub const CONTROLS: f32 = 48.0;
const NAME: f32 = 15.0;
/// Of a line in a group of controls: a menu, a field or a word.
pub const LINE: f32 = 16.0;
/// Of an icon alone, for controls in the group.
pub const CELL: f32 = 28.0;
/// The space that takes what is left, in the settings.
const SPACE: &str = "space";

/// What the user changed. Part of the settings of the window.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Look {
    /// Without the names below the icons.
    pub icons_only: bool,
    /// The keys of what is there, in its order. Without it that is the usual set.
    pub items: Option<Vec<String>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    /// There until the user takes it away.
    Usual,
    /// Can be added.
    Offered,
    /// Cannot be taken away, and is at the right end.
    Always,
}

/// One or a few controls that stay together.
#[derive(Clone, Copy, Debug)]
pub struct Item<T> {
    pub what: T,
    /// In the settings, so it never changes.
    pub key: &'static str,
    pub name: &'static str,
    pub place: Place,
    /// The lowest go into the menu first.
    pub rank: u8,
    /// In use, so that it has to be seen.
    pub active: bool,
}

/// Everything that a window can offer, in the usual order.
#[derive(Clone, Copy, Debug)]
pub enum Entry<T> {
    Item(Item<T>),
    Space,
}

/// What is shown, and before which of it the space is.
fn chosen<'a, T>(look: &Look, entries: &'a [Entry<T>]) -> (Vec<&'a Item<T>>, usize) {
    let mut shown = Vec::new();
    let mut space = None;
    let mut add = |entry: &'a Entry<T>, place: fn(Place) -> bool| match entry {
        Entry::Item(item) if place(item.place) => shown.push(item),
        Entry::Item(_) => {}
        Entry::Space => space = space.or(Some(shown.len())),
    };
    match &look.items {
        None => entries.iter().for_each(|e| add(e, |p| p == Place::Usual)),
        Some(keys) => {
            for (i, key) in keys.iter().enumerate() {
                let entry = entries.iter().find(|e| key_of(e) == key);
                // A file that was changed by hand could name a thing twice.
                if let Some(entry) = entry.filter(|_| !keys[..i].contains(key)) {
                    add(entry, |p| p != Place::Always);
                }
            }
        }
    }
    let space = space.unwrap_or(shown.len());
    let always = entries.iter().filter_map(|e| match e {
        Entry::Item(item) if item.place == Place::Always => Some(item),
        _ => None,
    });
    shown.extend(always);
    (shown, space)
}

fn key_of<T>(entry: &Entry<T>) -> &'static str {
    match entry {
        Entry::Item(item) => item.key,
        Entry::Space => SPACE,
    }
}

fn icons_only(ui: &Ui) -> bool {
    ui.data(|d| d.get_temp(Id::unique("toolbar without names")))
        .unwrap_or(false)
}

fn height(icons_only: bool) -> f32 {
    CONTROLS + if icons_only { 0.0 } else { NAME }
}

/// For what floats above the images: larger, and beside each other instead of below.
const FLOATS: &str = "floats";

pub fn floating_info() -> egui::UiStackInfo {
    egui::UiStackInfo::default().with_tag(FLOATS)
}

pub fn floats(ui: &Ui) -> bool {
    !is_in_menu(ui) && ui.stack().iter().any(|s| s.info.tags.contains(FLOATS))
}

/// Of a field in a line of values.
pub fn line(ui: &Ui) -> f32 {
    if floats(ui) { 26.0 } else { LINE }
}

/// The bar around it.
pub fn frame(own_window: bool) -> egui::Frame {
    theme::bar(own_window).inner_margin(Margin::symmetric(8, 3))
}

/// Draws the toolbar with all the width there is. `name` is that of the kind of window, and
/// `draw` calls [`button`] or [`group`] for each item. Says whether `look` was changed.
pub fn show<T: Copy + Eq + Hash + Debug + Send + Sync + 'static>(
    ui: &mut Ui,
    name: &'static str,
    look: &mut Look,
    entries: &[Entry<T>],
    mut draw: impl FnMut(&mut Ui, T),
) -> bool {
    let before = look.clone();
    let size = vec2(ui.available_width(), height(look.icons_only));
    let area = Rect::from_min_size(ui.cursor().min, size);
    choose_look(ui, area, name, look);
    let only = before.icons_only;
    ui.data_mut(|d| d.insert_temp(Id::unique("toolbar without names"), only));
    let (shown, space) = chosen(&before, entries);
    let parts = parts(&shown);
    let key = |what| shown.iter().find(|i| i.what == what).map_or("", |i| i.key);
    let mut draw = |ui: &mut Ui, what: T| guide::around(ui, name, key(what), |ui| draw(ui, what));
    let spacing = Spacing {
        between: 10.0,
        line: false,
        spring: Some(space),
        height: size.y,
    };
    ui.allocate_ui_with_layout(size, Layout::left_to_right(Align::Center), |ui| {
        ui.set_min_height(size.y);
        // The other look has other widths.
        ui.push_id(only, |ui| {
            guide::within(name, || {
                overflow::line_with(ui, &parts, size.x, spacing, &mut draw)
            });
        });
    });
    customize::sheet(ui.ctx(), name, look, entries, true);
    *look != before
}

/// As [`show`], in one line on a ground that floats. The names are beside the icons, but only
/// where all of them have room.
pub fn bar<T: Copy + Eq + Hash + Debug + Send + Sync + 'static>(
    ui: &mut Ui,
    size: Size,
    name: &'static str,
    look: &mut Look,
    entries: &[Entry<T>],
    mut draw: impl FnMut(&mut Ui, T),
) -> bool {
    let before = look.clone();
    let high = size.segments();
    let room = vec2(ui.available_width(), high);
    let (area, _) = ui.allocate_exact_size(room, Sense::hover());
    choose_look(ui, area, name, look);
    look::float(ui.painter(), area, high / 2.0);
    let (shown, space) = chosen(&before, entries);
    let inner = area.shrink2(vec2(high * 0.3, 4.0));
    let words = |item: &&Item<T>| {
        let words = widgets::line(ui, item.name, look::SMALL, Weight::Medium, look::INK, 200.0);
        words.size().x + high + 6.0
    };
    // The fields at the end are wider than their names.
    let whole = shown.iter().map(words).sum::<f32>() + 330.0;
    let named = !before.icons_only && whole <= inner.width();
    ui.data_mut(|d| d.insert_temp(names_id(), named));
    let parts = parts(&shown);
    let key = |what| shown.iter().find(|i| i.what == what).map_or("", |i| i.key);
    let mut draw = |ui: &mut Ui, what: T| guide::around(ui, name, key(what), |ui| draw(ui, what));
    let spacing = Spacing {
        between: 4.0,
        line: false,
        spring: Some(space),
        height: inner.height(),
    };
    let builder = UiBuilder::new()
        .id_salt(("bar", named))
        .max_rect(inner)
        .layout(Layout::left_to_right(Align::Center))
        .ui_stack_info(floating::dock_info());
    ui.scope_builder(builder, |ui| {
        crate::viewer::floating_style(ui);
        ui.spacing_mut().interact_size.y = inner.height();
        guide::within(name, || {
            overflow::line_with(ui, &parts, inner.width(), spacing, &mut draw);
        });
    });
    customize::sheet(ui.ctx(), name, look, entries, true);
    *look != before
}

fn names_id() -> Id {
    Id::unique("names beside the icons")
}

fn parts<T: Copy>(shown: &[&Item<T>]) -> Vec<Part<T>> {
    let part = |(i, item): (usize, &&Item<T>)| Part {
        what: item.what,
        group: i as u8,
        rank: item.rank,
        active: item.active || item.place == Place::Always,
    };
    shown.iter().enumerate().map(part).collect()
}

/// The menu of the bar itself.
fn choose_look(ui: &Ui, area: Rect, name: &'static str, look: &mut Look) {
    // Below the controls, so that these get the mouse first.
    let behind = ui.interact(area, ui.scope_id().with("toolbar"), Sense::click());
    behind.context_menu(|ui| {
        if ui
            .radio(!look.icons_only, customize::ICONS_AND_TEXT)
            .clicked()
        {
            look.icons_only = false;
            ui.close();
        }
        if ui.radio(look.icons_only, customize::ICONS_ONLY).clicked() {
            look.icons_only = true;
            ui.close();
        }
        ui.separator();
        if ui.button(customize::TITLE).clicked() {
            open_sheet(ui.ctx(), name);
            ui.close();
        }
    });
}

/// What is shown, for a kind of toolbar that draws itself, and the sheet to choose it. Says
/// whether `look` was changed.
pub fn items<T: Copy + Eq + Hash + Debug + Send + Sync + 'static>(
    ctx: &Context,
    name: &'static str,
    look: &mut Look,
    entries: &[Entry<T>],
) -> (Vec<Item<T>>, bool) {
    let before = look.clone();
    let shown = chosen(look, entries).0.into_iter().copied().collect();
    customize::sheet(ctx, name, look, entries, false);
    (shown, *look != before)
}

/// The `most` of them that matter most, in the same order.
pub fn most_wanted<T: Copy>(mut items: Vec<Item<T>>, most: usize) -> Vec<Item<T>> {
    while items.len() > most {
        let wanted = |i: &usize| (items[*i].active, items[*i].rank);
        let Some(least) = (0..items.len()).min_by_key(wanted) else {
            break;
        };
        items.remove(least);
    }
    items
}

/// Opens the sheet of the toolbar with that name, for a menu.
pub fn open_sheet(ctx: &Context, name: &'static str) {
    ctx.data_mut(|d| d.insert_temp(customize::id(name), true));
}

/// Draws an icon larger or smaller than its usual 15 points.
pub fn draw_icon(ui: &Ui, icon: &impl Symbol, rect: Rect, color: Color32) {
    let painter = ui.painter();
    let layer = painter.layer_id();
    let next = |ui: &Ui| ui.ctx().graphics_mut(|g| g.entry(layer).next_idx());
    let from = next(ui);
    icon.draw(painter, pos2(0.0, 0.0), color);
    let to = next(ui);
    let scale = rect.width().min(rect.height()) / icon.extent();
    let place = egui::emath::TSTransform::new(rect.center().to_vec2(), scale);
    ui.ctx().graphics_mut(|g| {
        let list = g.entry(layer);
        list.transform_range(from, to, place);
        // What was outside of the window before it was moved must not be cut off.
        let mut at = from;
        while at != to {
            list.mutate_shape(at, |s| s.clip_rect = painter.clip_rect());
            at.0 += 1;
        }
    });
}

/// A large icon with its name. `hint` is what it says to screen readers, and its tooltip.
pub fn button(ui: &mut Ui, name: &str, icon: impl Symbol, on: bool, hint: &str) -> Response {
    if is_in_menu(ui) {
        return theme::tool(ui, icon, on, hint);
    }
    let hint = &*keys::told(hint);
    if floating::is_named(ui) {
        return floating::named_button(ui, icon, name, on, hint);
    }
    if floats(ui) {
        let named = floating::is_in_dock(ui) && ui.data(|d| d.get_temp(names_id())) == Some(true);
        let words = if named { name } else { "" };
        return told(round_with(ui, icon, words, on, hint), hint);
    }
    large(ui, name, icon, on, hint).on_hover_text(hint)
}

/// The same for something that is on or off. In the menu a box says which.
pub fn switch(ui: &mut Ui, name: &str, icon: impl Symbol, on: bool, hint: &str) -> Response {
    if is_in_menu(ui) {
        let mut checked = on;
        return ui.checkbox(&mut checked, keys::told(hint));
    }
    button(ui, name, icon, on, hint)
}

/// Its tip, which it has too when there is nothing to do.
fn told(response: Response, hint: &str) -> Response {
    response.on_hover_text(hint).on_disabled_hover_text(hint)
}

/// Alone in a round place that floats.
fn round(ui: &mut Ui, icon: impl Symbol, on: bool, spoken: &str) -> Response {
    round_with(ui, icon, "", on, spoken)
}

/// The same with `words` beside the icon.
fn round_with(ui: &mut Ui, icon: impl Symbol, words: &str, on: bool, spoken: &str) -> Response {
    let side = ui.spacing().interact_size.y;
    let words = widgets::line(ui, words, look::SMALL, Weight::Medium, look::INK, 200.0);
    let beside = match words.size().x {
        0.0 => 0.0,
        width => width + 8.0,
    };
    let (rect, response) = ui.allocate_exact_size(vec2(side + beside, side), Sense::click());
    let enabled = ui.is_enabled();
    response.widget_info(|| WidgetInfo::selected(Role::Button, enabled, on, spoken));
    let light = match () {
        _ if on || response.is_pointer_button_down_on() => look::chosen(),
        _ if response.hovered() => look::hovered(),
        _ => Color32::TRANSPARENT,
    };
    if !floating::is_in_dock(ui) {
        look::float(ui.painter(), rect, side / 2.0);
    }
    let round = look::radius(side / 2.0);
    ui.painter().rect_filled(rect, round, light);
    let color = if enabled { look::INK } else { look::DIM };
    let center = rect.left_center() + vec2(side / 2.0, 0.0);
    // Those of the lists are drawn finer.
    let share = if icon.extent() > 20.0 { 0.56 } else { 0.4 };
    let place = Rect::from_center_size(center, vec2(side, side) * share);
    draw_icon(ui, &icon, place, color);
    if beside > 0.0 {
        let at = pos2(rect.left() + side - 2.0, center.y - words.size().y / 2.0);
        ui.painter()
            .galley_with_override_text_color(at, words, color);
    }
    if response.has_focus() {
        let line = Stroke::new(2.0, look::INK);
        ui.painter()
            .rect_stroke(rect, round, line, StrokeKind::Inside);
    }
    response
}

/// `spoken` is its name for screen readers.
fn large(ui: &mut Ui, name: &str, icon: impl Symbol, on: bool, spoken: &str) -> Response {
    let only = icons_only(ui);
    let words = (!only).then(|| theme::line(ui, name, SMALL, theme::TEXT, 160.0));
    let width = words.as_ref().map_or(0.0, |w| w.size().x).max(40.0);
    let size = vec2(width, height(only));
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let enabled = ui.is_enabled();
    response.widget_info(|| WidgetInfo::selected(Role::Button, enabled, on, spoken));
    let place = Rect::from_center_size(
        pos2(rect.center().x, rect.top() + CONTROLS / 2.0),
        vec2(40.0, 40.0),
    );
    let color = face(ui, place, &response, on);
    draw_icon(ui, &icon, place.shrink(6.0), color);
    if let Some(words) = words {
        name_below(ui, rect, words);
    }
    response
}

/// A large icon with its name that opens a menu, which stays open while several things are set
/// if `stay`. Says whether it is open.
pub fn menu(
    ui: &mut Ui,
    name: &str,
    icon: impl Symbol,
    hint: &str,
    stay: bool,
    content: impl FnOnce(&mut Ui),
) -> bool {
    let config = config(stay);
    if is_in_menu(ui) {
        let button = SubMenuButton::new(name).config(config);
        return button.ui(ui, content).1.is_some();
    }
    if floats(ui) {
        let response = if floating::is_named(ui) {
            floating::named_button(ui, icon, name, false, name)
        } else {
            round(ui, icon, false, name)
        };
        let popup = egui::Popup::menu(&response).close_behavior(config.close_behavior);
        let open = popup.show(content).is_some();
        response.on_hover_text(hint);
        return open;
    }
    let response = large(ui, name, icon, false, name);
    let at = pos2(
        response.rect.center().x + 20.0,
        response.rect.top() + CONTROLS / 2.0 + 14.0,
    );
    let color = if ui.is_enabled() {
        theme::TEXT
    } else {
        theme::DIM
    };
    let points = vec![
        at + vec2(-3.0, -2.0),
        at + vec2(3.0, -2.0),
        at + vec2(0.0, 2.0),
    ];
    ui.painter()
        .add(egui::Shape::convex_polygon(points, color, Stroke::NONE));
    let popup = egui::Popup::menu(&response).close_behavior(config.close_behavior);
    let open = popup.show(content).is_some();
    response.on_hover_text(hint);
    open
}

fn config(stay: bool) -> MenuConfig {
    MenuConfig::new().close_behavior(if stay {
        PopupCloseBehavior::CloseOnClickOutside
    } else {
        PopupCloseBehavior::CloseOnClick
    })
}

/// The ground of an icon, and the colour for it.
fn face(ui: &Ui, rect: Rect, response: &Response, on: bool) -> Color32 {
    let (fill, color) = match () {
        _ if !ui.is_enabled() => (Color32::TRANSPARENT, theme::DIM.gamma_multiply(0.5)),
        _ if on || response.is_pointer_button_down_on() => (theme::PRESSED, Color32::WHITE),
        _ if response.hovered() => (theme::HOVER, Color32::WHITE),
        _ => (Color32::TRANSPARENT, theme::TEXT),
    };
    ui.painter().rect_filled(rect, theme::RADIUS, fill);
    if response.has_focus() {
        let line = Stroke::new(2.0, theme::ACCENT);
        ui.painter()
            .rect_stroke(rect, theme::RADIUS, line, StrokeKind::Inside);
    }
    color
}

fn name_below(ui: &Ui, rect: Rect, words: std::sync::Arc<egui::Galley>) {
    let at = pos2(
        rect.center().x - words.size().x / 2.0,
        rect.top() + CONTROLS + (NAME - words.size().y) / 2.0,
    );
    ui.painter().galley(at, words, theme::TEXT);
}

/// Several controls with one name below them. In the menu the name is above.
pub fn group<R>(ui: &mut Ui, name: &str, content: impl FnOnce(&mut Ui) -> R) -> R {
    if is_in_menu(ui) {
        if !name.is_empty() {
            ui.label(egui::RichText::new(name).size(SMALL).color(theme::DIM));
        }
        return ui.horizontal(content).inner;
    }
    if floats(ui) {
        let layout = Layout::left_to_right(Align::Center);
        return ui.with_layout(layout, content).inner;
    }
    let only = icons_only(ui);
    let id = ui.scope_id().with("group");
    let known = ui.data(|d| d.get_temp::<egui::Vec2>(id));
    let size = known.unwrap_or_default();
    let words =
        (!only && !name.is_empty()).then(|| theme::line(ui, name, SMALL, theme::TEXT, 200.0));
    let least = words.as_ref().map_or(0.0, |w| w.size().x);
    let corner = ui.available_rect_before_wrap().min;
    let at = corner
        + vec2(
            ((least - size.x) / 2.0).max(0.0),
            ((CONTROLS - size.y) / 2.0).max(0.0),
        );
    let builder = UiBuilder::new()
        .id_salt("controls")
        .max_rect(Rect::from_min_size(at, vec2(f32::INFINITY, CONTROLS)))
        .layout(Layout::left_to_right(Align::Min));
    let mut child = ui.new_child(builder);
    let result = content(&mut child);
    let now = child.min_rect().size();
    let rect = Rect::from_min_size(corner, vec2(now.x.max(least), height(only)));
    ui.allocate_rect(rect, Sense::hover());
    if let Some(words) = words {
        name_below(ui, rect, words);
    }
    if (now - size).abs().max_elem() > 0.5 {
        ui.data_mut(|d| d.insert_temp(id, now));
        ui.ctx().request_discard("controls have another size");
        ui.ctx().request_repaint();
    }
    result
}

/// Icons in a frame of which one is chosen. Returns the clicked one.
pub fn segments<T: Copy, I: Symbol>(
    ui: &mut Ui,
    choices: impl IntoIterator<Item = (T, I, bool, &'static str)>,
) -> Option<T> {
    let mut clicked = None;
    ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
    let row = |ui: &mut Ui| {
        for (what, icon, on, hint) in choices {
            if cell(ui, icon, on, hint).clicked() {
                clicked = Some(what);
            }
        }
    };
    if is_in_menu(ui) {
        ui.vertical(row);
    } else {
        row(ui);
    }
    clicked
}

/// An icon without a name, for groups.
pub fn cell(ui: &mut Ui, icon: impl Symbol, on: bool, hint: &str) -> Response {
    if is_in_menu(ui) {
        return theme::tool(ui, icon, on, hint);
    }
    let hint = &*keys::told(hint);
    if floats(ui) {
        return told(round(ui, icon, on, hint), hint);
    }
    let (rect, response) = ui.allocate_exact_size(vec2(CELL, CELL), Sense::click());
    let enabled = ui.is_enabled();
    response.widget_info(|| WidgetInfo::selected(Role::Button, enabled, on, hint));
    ui.painter()
        .rect_filled(rect, CornerRadius::same(2), theme::RAISED);
    let color = face(ui, rect, &response, on);
    draw_icon(ui, &icon, rect.shrink(5.0), color);
    ui.painter().rect_stroke(
        rect,
        CornerRadius::same(2),
        Stroke::new(1.0, theme::LINE),
        StrokeKind::Inside,
    );
    response.on_hover_text(hint)
}

/// A small menu that shows what is chosen, as `name` for screen readers. It stays open while
/// several things are set if `stay`. Says whether it is open.
pub fn popup(
    ui: &mut Ui,
    name: &str,
    shown: &str,
    width: f32,
    stay: bool,
    content: impl FnOnce(&mut Ui),
) -> bool {
    let config = config(stay);
    if is_in_menu(ui) {
        return SubMenuButton::new(name)
            .config(config)
            .ui(ui, content)
            .1
            .is_some();
    }
    let large = floats(ui);
    let (line, letters, width) = if large {
        (26.0, look::NOTE, width * 1.3)
    } else {
        (LINE, SMALL, width)
    };
    let (response, open) = ui
        .allocate_ui_with_layout(
            vec2(width, line),
            Layout::left_to_right(Align::Center),
            |ui| {
                if large {
                    // Else it is higher than its line, and lower than what is beside it.
                    ui.spacing_mut().interact_size.y = line;
                } else {
                    small(ui);
                }
                let button = Button::new(egui::RichText::new(shown).size(letters))
                    .truncate()
                    .min_size(vec2(width, line))
                    .right_text(egui::RichText::new("  ").size(letters));
                MenuButton::from_button(button)
                    .config(config)
                    .ui(ui, content)
            },
        )
        .inner;
    let enabled = ui.is_enabled();
    response.widget_info(|| {
        let mut info = WidgetInfo::labeled(Role::Button, enabled, name);
        info.current_text_value = Some(shown.to_owned());
        info
    });
    let color = if enabled { theme::TEXT } else { theme::DIM };
    let at = pos2(response.rect.right() - 8.0, response.rect.center().y);
    for s in [-1.0, 1.0] {
        let tip = at + vec2(0.0, 5.0 * s);
        let points = vec![tip, at + vec2(-3.0, 1.5 * s), at + vec2(3.0, 1.5 * s)];
        ui.painter()
            .add(egui::Shape::convex_polygon(points, color, Stroke::NONE));
    }
    response.on_hover_text(name);
    open.is_some()
}

/// The small arrow beside a [`cell`] that offers more of the same.
pub fn arrow(ui: &mut Ui, name: &str, content: impl FnOnce(&mut Ui)) -> bool {
    let config = config(true);
    if is_in_menu(ui) {
        let button = SubMenuButton::new(name).config(config);
        return button.ui(ui, content).1.is_some();
    }
    let (rect, response) = ui.allocate_exact_size(vec2(14.0, CELL), Sense::click());
    let enabled = ui.is_enabled();
    response.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, name));
    let color = face(ui, rect, &response, false);
    let at = rect.center();
    let points = vec![
        at + vec2(-3.5, -2.0),
        at + vec2(3.5, -2.0),
        at + vec2(0.0, 2.5),
    ];
    ui.painter()
        .add(egui::Shape::convex_polygon(points, color, Stroke::NONE));
    let popup = egui::Popup::menu(&response).close_behavior(config.close_behavior);
    popup.show(content).is_some()
}

/// Lines of [`LINE`] points with small letters, as in the groups of the Mac.
pub fn small(ui: &mut Ui) {
    let style = ui.style_mut();
    for font in style.text_styles.values_mut() {
        font.size = SMALL;
    }
    let s = &mut style.spacing;
    s.interact_size = vec2(20.0, LINE);
    s.button_padding = vec2(6.0, 0.0);
    s.item_spacing = vec2(4.0, 0.0);
    s.icon_width = 11.0;
    s.icon_width_inner = 5.0;
    s.icon_spacing = 3.0;
}

/// Rows of small controls below each other, with their names at the left as wide as the
/// widest.
pub fn rows(ui: &mut Ui, content: impl FnOnce(&mut Ui)) {
    if is_in_menu(ui) {
        ui.vertical(content);
    } else if floats(ui) {
        // Nested lines would each begin a little lower than the one before.
        let high = line(ui);
        let spacing = ui.spacing_mut();
        (spacing.item_spacing.x, spacing.interact_size.y) = (10.0, high);
        content(ui);
    } else {
        ui.vertical(|ui| {
            small(ui);
            content(ui);
        });
    }
}

/// Things of one row in [`rows`].
pub fn across<R>(ui: &mut Ui, content: impl FnOnce(&mut Ui) -> R) -> R {
    if floats(ui) {
        return content(ui);
    }
    ui.horizontal(content).inner
}

/// One of a few words of which one is chosen.
pub fn choice(ui: &mut Ui, on: bool, name: &str) -> Response {
    if !floats(ui) {
        return ui.radio(on, name);
    }
    say(ui, on, name, Role::RadioButton)
}

/// A word to click, as small as those of [`choice`].
pub fn word(ui: &mut Ui, name: &str) -> Response {
    say(ui, false, name, Role::Button)
}

fn say(ui: &mut Ui, on: bool, name: &str, role: Role) -> Response {
    let words = widgets::line(ui, name, look::NOTE, Weight::Medium, look::INK, 200.0);
    let height = line(ui) + 2.0;
    let size = vec2(words.size().x + 22.0, height);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let enabled = ui.is_enabled();
    response.widget_info(|| match role {
        Role::Button => WidgetInfo::labeled(role, enabled, name),
        _ => WidgetInfo::selected(role, enabled, on, name),
    });
    let light = match () {
        _ if on || response.is_pointer_button_down_on() => look::chosen(),
        _ if response.hovered() => look::hovered(),
        _ => Color32::TRANSPARENT,
    };
    let round = look::radius(height / 2.0);
    ui.painter().rect_filled(rect, round, light);
    if response.has_focus() {
        let line = Stroke::new(2.0, look::INK);
        ui.painter()
            .rect_stroke(rect, round, line, StrokeKind::Inside);
    }
    let color = if enabled { look::INK } else { look::DIM };
    let at = rect.center() - words.size() / 2.0;
    ui.painter()
        .galley_with_override_text_color(at, words, color);
    response
}

/// Words that stand close together, of which one is chosen.
pub fn choices(ui: &mut Ui) {
    if floats(ui) {
        ui.spacing_mut().item_spacing.x = 2.0;
    }
}

/// A name of a row that ends where the controls begin.
pub fn row_name(ui: &mut Ui, text: &str, width: f32) {
    if is_in_menu(ui) {
        return;
    }
    if floats(ui) {
        let words = egui::RichText::new(text).size(look::NOTE).color(look::DIM);
        ui.label(words);
        return;
    }
    let (rect, response) = ui.allocate_exact_size(vec2(width, LINE), Sense::hover());
    response.widget_info(|| WidgetInfo::labeled(Role::Label, true, text));
    let words = theme::line(ui, text, SMALL, theme::TEXT, width);
    let at = rect.right_center() - vec2(words.size().x, words.size().y / 2.0);
    ui.painter().galley(at, words, theme::TEXT);
}

#[cfg(test)]
mod tests;
