//! A line of tools for windows of any width. What does not fit is in a menu at its end.

use crate::theme;
use eframe::egui::{
    self, Align, Color32, Id, Layout, Painter, Popup, PopupCloseBehavior, Pos2, TextWrapMode, Ui,
    UiBuilder, vec2,
};
use std::cmp::Reverse;
use std::collections::HashMap;
use std::fmt::Debug;
use std::hash::Hash;

pub const MORE: &str = "More tools";

/// Between tools.
const SPACE: f32 = 2.0;
/// Of the button for the menu, with the space before it.
const BUTTON: f32 = 32.0;
/// Of a divider, with the space before it.
const GAP: f32 = 11.0;

/// One or a few tools that stay together.
#[derive(Clone, Copy, Debug)]
pub struct Part<T> {
    pub what: T,
    /// There is a divider between groups.
    pub group: u8,
    /// The lowest go into the menu first.
    pub rank: u8,
    /// In use, so that it has to be seen.
    pub active: bool,
}

struct More;

impl theme::Symbol for More {
    fn draw(&self, painter: &Painter, center: Pos2, color: Color32) {
        for x in [-5.0, 0.0, 5.0] {
            painter.circle_filled(center + vec2(x, 0.0), 1.5, color);
        }
    }
}

/// How the parts stand beside each other.
#[derive(Clone, Copy, Debug)]
pub struct Spacing {
    pub between: f32,
    /// A thin line between groups.
    pub line: bool,
    /// The room that is left is before this part.
    pub spring: Option<usize>,
    pub height: f32,
}

impl Spacing {
    const TOOLS: Self = Self {
        between: SPACE,
        line: true,
        spring: None,
        height: theme::CONTROL,
    };
}

/// The width of what is not hidden.
fn whole<T>(parts: &[Part<T>], widths: &[f32], spacing: Spacing, hidden: &[bool]) -> f32 {
    let (mut sum, mut last) = (0.0, None);
    for (i, part) in parts.iter().enumerate().filter(|(i, _)| !hidden[*i]) {
        sum += widths[i] + spacing.between;
        let other = last.replace(part.group).is_some_and(|l| l != part.group);
        if other && spacing.line {
            sum += GAP;
        }
    }
    sum
}

/// Which parts are in the menu. `widths` are those of the parts.
fn hidden<T>(parts: &[Part<T>], widths: &[f32], spacing: Spacing, room: f32) -> Vec<bool> {
    let mut hidden = vec![false; parts.len()];
    let whole = |hidden: &[bool]| whole(parts, widths, spacing, hidden);
    if whole(&hidden) <= room {
        return hidden;
    }
    let mut order: Vec<usize> = (0..parts.len()).filter(|i| !parts[*i].active).collect();
    order.sort_by_key(|i| parts[*i].rank);
    for i in order {
        hidden[i] = true;
        if whole(&hidden) + BUTTON <= room {
            break;
        }
    }
    // A wide one may have made room for others.
    let mut back: Vec<usize> = (0..parts.len()).filter(|i| hidden[*i]).collect();
    back.sort_by_key(|i| Reverse(parts[*i].rank));
    for i in back {
        hidden[i] = false;
        hidden[i] = whole(&hidden) + BUTTON > room;
    }
    hidden
}

/// Draws the parts in a line that is no longer than `room`. `draw` is called once for each.
pub fn line<T: Copy + Eq + Hash + Debug + Send + Sync + 'static>(
    ui: &mut Ui,
    parts: &[Part<T>],
    room: f32,
    draw: impl FnMut(&mut Ui, T),
) {
    line_with(ui, parts, room, Spacing::TOOLS, draw);
}

pub fn line_with<T: Copy + Eq + Hash + Debug + Send + Sync + 'static>(
    ui: &mut Ui,
    parts: &[Part<T>],
    room: f32,
    spacing: Spacing,
    mut draw: impl FnMut(&mut Ui, T),
) {
    ui.spacing_mut().item_spacing.x = spacing.between;
    // At the end of a line a word would be broken into letters.
    ui.style_mut().wrap_mode = Some(TextWrapMode::Extend);
    let id: Id = ui.scope_id().with("overflow");
    let known = ui.data(|d| d.get_temp::<HashMap<T, f32>>(id));
    let mut known = known.unwrap_or_default();
    for part in parts {
        // Nobody sees or uses it, and later the parts tell themselves.
        known.entry(part.what).or_insert_with(|| {
            let builder = UiBuilder::new()
                .id_salt(("measure", part.what))
                .sizing_pass()
                .invisible();
            let mut ui = ui.new_child(builder);
            draw(&mut ui, part.what);
            ui.min_rect().width()
        });
    }
    let widths: Vec<f32> = parts.iter().map(|p| known[&p.what]).collect();
    let hidden = hidden(parts, &widths, spacing, room);
    let used = whole(parts, &widths, spacing, &hidden);
    let button = if hidden.contains(&true) { BUTTON } else { 0.0 };
    let mut left = spacing
        .spring
        .map(|at| (at, room - used - button + spacing.between));
    let mut last = None;
    let mut changed = false;
    for (i, part) in parts.iter().enumerate().filter(|p| !hidden[p.0]) {
        let other = last.replace(part.group).is_some_and(|l| l != part.group);
        if other && spacing.line {
            theme::gap(ui);
        }
        if let Some((_, left)) = left.take_if(|(at, _)| i >= *at) {
            ui.add_space(left.max(0.0));
        }
        // The same name whatever is hidden before it, so that its menu stays open.
        let shown = ui.push_id(part.what, |ui| {
            let size = vec2(ui.available_width(), spacing.height);
            let layout = Layout::left_to_right(Align::Center);
            let part = ui.allocate_ui_with_layout(size, layout, |ui| draw(ui, part.what));
            part.response.rect
        });
        let width = shown.inner.width();
        changed |= (known.insert(part.what, width).unwrap_or(0.0) - width).abs() > 0.5;
    }
    if hidden.contains(&true) {
        let button = theme::tool(ui, More, false, MORE);
        Popup::menu(&button)
            // Several things can be set, and a number typed.
            .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| {
                ui.style_mut().wrap_mode = Some(TextWrapMode::Extend);
                let below = ui.ctx().content_rect().bottom() - button.rect.bottom();
                ui.set_max_height((below - 24.0).max(120.0));
                egui::ScrollArea::vertical().show(ui, |ui| {
                    show_focused(ui, id.with("focused"));
                    let mut last = None;
                    for (part, _) in parts.iter().zip(&hidden).filter(|p| *p.1) {
                        if last.replace(part.group).is_some_and(|l| l != part.group) {
                            ui.separator();
                        }
                        ui.push_id(part.what, |ui| draw(ui, part.what));
                    }
                });
            });
    }
    ui.data_mut(|d| d.insert_temp(id, known));
    if changed {
        // The line may be too long now, and nobody should see or click it like that.
        ui.ctx().request_discard("tools have another width");
        ui.ctx().request_repaint();
    }
}

/// Scrolls to what was reached with the keyboard.
fn show_focused(ui: &Ui, id: Id) {
    let now = ui.memory(|m| m.focused());
    let before = ui.data_mut(|d| {
        let before = d.get_temp::<Option<Id>>(id);
        d.insert_temp(id, now);
        before
    });
    if before != Some(now)
        && let Some(reached) = now.and_then(|now| ui.ctx().read_response(now))
        && reached.layer_id == ui.layer_id()
    {
        ui.scroll_to_rect(reached.rect, None);
    }
}

#[cfg(test)]
mod tests;
