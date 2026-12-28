//! What floats above the images of the windows for MPR, 3D and curved planes: the way back at the
//! top left, the ways out at the top right, one dock with the tools at the bottom, and above it,
//! only when it is asked for, what can be set. The images fill the window below it, and their
//! texts go out of its way, see [`settle`].

use super::{Entry, Item, Look, chosen, customize, floating_info, open_sheet};
use crate::keys;
use crate::look::{self, DIM, Glyph, SMALL, Size, WARN, Weight, text, widgets};
use crate::overflow;
use crate::viewer::{floating_style, outlined, take_place};
use eframe::egui::{
    self, Align2, Area, Context, Galley, Id, Key, Modifiers, Order, Popup, PopupCloseBehavior,
    Pos2, Rect, Role, ScrollArea, Sense, Ui, WidgetInfo, pos2, vec2,
};
use std::fmt::Debug;
use std::hash::Hash;
use std::sync::Arc;

/// Controls with this tag stand in the dock, where there is room for icons only.
const IN_DOCK: &str = "in the dock";
/// The same in a dock with the names below the icons.
const NAMED: &str = "with names";
/// Of these names.
const LETTERS: f32 = 11.0;
/// Between a name and the edge of its button.
const BESIDE_NAME: f32 = 6.0;
/// Of the line between two groups, with what is around it.
const LINE: f32 = 9.0;
/// What the names of the mouse tools need beyond the width of their buttons.
const LONGER: f32 = 64.0;
/// The least width for the notes beside a dock.
const BESIDE: f32 = 100.0;
/// Below the images while the controls are hidden, for what always has to be there.
const STRIP: f32 = 26.0;
/// Above images that nothing covers: the ways out and what the window has to say.
const ABOVE: f32 = 38.0;
/// Of a button there.
const BUTTON: f32 = 32.0;
/// Between such images, the dock, and the edge.
const APART: f32 = 6.0;
/// What is open above the dock at the start takes so much, with the way to the dock.
const OPENED: f32 = 62.0;

pub fn is_in_dock(ui: &Ui) -> bool {
    use egui::containers::menu::is_in_menu;
    !is_in_menu(ui) && ui.stack().iter().any(|s| s.info.tags.contains(IN_DOCK))
}

/// In a dock with the names below the icons.
pub(super) fn is_named(ui: &Ui) -> bool {
    is_in_dock(ui) && ui.stack().iter().any(|s| s.info.tags.contains(NAMED))
}

/// What belongs together: the name of the group, and the keys of its items. There is a line
/// between the groups in the dock, and their names are in the menu.
pub type Groups = &'static [(&'static str, &'static [&'static str])];

fn group_of(groups: Groups, key: &str) -> Option<usize> {
    groups.iter().position(|g| g.1.contains(&key))
}

pub(super) fn dock_info() -> egui::UiStackInfo {
    floating_info().with_tag(IN_DOCK)
}

/// How a thing stands in the dock.
#[derive(Clone, Copy, Debug)]
pub enum Row {
    /// So many icons. The one in the hand says its name.
    Hand(u8),
    /// So many icons.
    Tools(u8),
    /// A button that opens it above the dock.
    Opens(Glyph),
    /// Only in the menu, and above the dock when a tool opens it.
    Menu,
}

/// One window.
#[derive(Clone, Copy, Debug)]
pub struct Stage {
    pub all: Rect,
    pub size: Size,
    pub hidden: bool,
    /// Nothing lies over the images. With what they leave free above the dock.
    apart: Option<f32>,
    /// The names are below the icons of the dock.
    named: Option<Groups>,
    id: Id,
}

/// The window with this number of this kind.
pub fn id(name: &'static str, tab: u32) -> Id {
    Id::unique((name, "floats", tab))
}

/// Out of a window.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Way {
    Studies,
    Window,
    Close,
    /// Hides the controls, or shows them again.
    Controls,
}

/// The name of a kind of window as it is said, and what is always visible in it.
pub struct About<'a> {
    pub close: &'a str,
    pub own_window: bool,
    pub notes: &'a [(String, String)],
}

impl Stage {
    pub fn of(ui: &Ui, id: Id, hidden: bool) -> Self {
        let all = ui.max_rect();
        Self {
            all,
            size: Size::of(all.size()),
            hidden,
            apart: None,
            named: None,
            id,
        }
    }

    /// The dock has names below its icons, and is as high as without them.
    pub fn named(mut self, groups: Groups) -> Self {
        self.named = Some(groups);
        self
    }

    /// The images lie between a row above and the dock, and not below them. `opened` when
    /// something is open above the dock from the start, which has its own room then.
    pub fn apart(mut self, opened: bool) -> Self {
        self.apart = Some(if opened { OPENED } else { 0.0 });
        self
    }

    /// Where the images are.
    pub fn images(&self) -> Rect {
        if self.hidden {
            return self.all.with_max_y(self.all.bottom() - STRIP);
        }
        let Some(opened) = self.apart else {
            return self.all;
        };
        let top = self.all.top() + ABOVE;
        let bottom = self.dock_top() - APART - opened;
        // In a window as low as a hand they lie below the dock again.
        if bottom - top < 120.0 {
            return self.all.with_min_y(top);
        }
        Rect::from_min_max(pos2(self.all.left(), top), pos2(self.all.right(), bottom))
    }

    fn edge(&self) -> f32 {
        match self.apart {
            Some(_) => APART,
            None => self.size.edge().min(16.0),
        }
    }

    /// The row above the images, if it has one now.
    fn above(&self) -> Option<Rect> {
        let there = self.apart.is_some() && !self.hidden;
        there.then(|| self.all.with_max_y(self.all.top() + ABOVE))
    }

    /// How much of the height of `rect` the bar at the bottom covers, from 0 to 1.
    pub fn covered(&self, rect: Rect) -> f32 {
        self.covered_from(rect, self.dock_top())
    }

    fn covered_from(&self, rect: Rect, top: f32) -> f32 {
        let low = rect.bottom() - top.max(rect.top());
        match self.hidden || low <= 0.0 {
            true => 0.0,
            false => low / rect.height().max(1.0),
        }
    }

    /// The same, with what is open above the bar when it is `with`.
    pub fn covered_with<T: Copy + PartialEq + Send + Sync + 'static>(
        &self,
        ctx: &Context,
        rect: Rect,
        with: T,
    ) -> f32 {
        let above = self.options_place(ctx);
        let above = above.filter(|_| open(ctx, self.id, None) == Some(with));
        let top = above.map_or(self.dock_top(), |a| a.top().min(self.dock_top()));
        self.covered_from(rect, top)
    }

    pub fn dock_top(&self) -> f32 {
        self.all.bottom() - self.edge() - self.size.dock()
    }

    fn float<R>(
        &self,
        ui: &Ui,
        name: &'static str,
        at: Pos2,
        pivot: Align2,
        content: impl FnOnce(&mut Ui) -> R,
    ) -> R {
        let ctx = ui.ctx();
        let area = Area::new(self.id.with(name))
            .order(Order::Middle)
            .pivot(pivot)
            .fixed_pos(at)
            .constrain_to(ctx.content_rect())
            .info(floating_info())
            .fade_in(false)
            .enabled(ui.is_enabled())
            .show(ctx, |ui| {
                floating_style(ui);
                content(ui)
            });
        take_place(ctx, area.response.rect);
        area.inner
    }

    /// The ways out, and what has to be visible in every window.
    pub fn around(&self, ui: &mut Ui, about: &About) -> Vec<Way> {
        let (edge, size) = (self.edge(), self.size);
        let mut ways = Vec::new();
        self.notes(ui, about.notes);
        if self.hidden {
            let place = Rect::from_min_max(
                self.all.right_bottom() - vec2(170.0, STRIP - 2.0),
                self.all.right_bottom() - vec2(8.0, 2.0),
            );
            let words = egui::RichText::new(keys::told("Show controls (J)"))
                .font(text(SMALL, Weight::Medium));
            let button = egui::Button::new(words.color(DIM)).frame(false);
            if ui.put(place, button).clicked() {
                ways.push(Way::Controls);
            }
            return ways;
        }
        let above = self.above();
        let round = |ui: &mut Ui, glyph, hint: &str| {
            let button = match above {
                Some(_) => widgets::plain(ui, BUTTON, glyph, false, hint, ""),
                None => widgets::round(ui, size, glyph, false, hint, ""),
            };
            button.clicked()
        };
        let edge = above.map_or(edge, |_| (ABOVE - BUTTON) / 2.0);
        let at = self.all.left_top() + vec2(edge, edge);
        self.float(ui, "back", at, Align2::LEFT_TOP, |ui| {
            if round(ui, Glyph::Back, "Back to the list of studies") {
                ways.push(Way::Studies);
            }
        });
        let at = self.all.right_top() + vec2(-edge, edge);
        self.float(ui, "ways", at, Align2::RIGHT_TOP, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = look::GAP;
                ui.spacing_mut().interact_size.y = above.map_or(size.control(), |_| BUTTON);
                let (glyph, hint) = if about.own_window {
                    (Glyph::Down, "Back to the main window")
                } else {
                    (Glyph::Window, "Own window")
                };
                if round(ui, glyph, hint) {
                    ways.push(Way::Window);
                }
                if round(ui, Glyph::Close, about.close) {
                    ways.push(Way::Close);
                }
            });
        });
        ways
    }

    /// In the row above the images, from where to where there is room for words.
    fn words_above(&self) -> (f32, f32) {
        let left = self.all.left() + ABOVE + 4.0;
        let right = self.all.right() - 2.0 * BUTTON - look::GAP - 14.0;
        (left, right)
    }

    /// Where the notes end in the row above the images, if they are there.
    fn noted(&self) -> Id {
        self.id.with("noted")
    }

    fn notes(&self, ui: &Ui, notes: &[(String, String)]) {
        ui.data_mut(|d| d.remove::<f32>(self.noted()));
        let low = if self.hidden { 4.0 } else { self.edge() - 4.0 };
        // In one line with the texts in the corners.
        let mut at = pos2(self.all.left() + 8.0, self.all.bottom() - low);
        let mut wide = self.all.width() - 16.0;
        let options = self.options_place(ui.ctx());
        let meets = |at: Pos2, wide: f32| {
            let height = notes_height(ui, notes, wide, false);
            let there = Rect::from_min_max(at - vec2(0.0, height), at + vec2(wide, 0.0));
            options.filter(|o| there.intersects(o.expand(4.0)))
        };
        let dock = dock_place(ui.ctx(), self.id);
        let beside = dock.map_or(0.0, |d| d.left() - at.x - 10.0);
        if let Some(above) = self.above() {
            // Not over the images, as long as there is room beside the dock or above them.
            let band = self.size.dock() + APART;
            let fits = beside >= BESIDE && notes_height(ui, notes, beside, false) <= band;
            if fits && meets(at, beside).is_none() {
                show_notes(ui, self.id, notes, (at, beside), false);
                return;
            }
            let (left, right) = self.words_above();
            for (share, row) in [(0.45, false), (0.6, true), (0.8, true)] {
                let wide = (right - left) * share;
                let places = note_places(ui, notes, wide, row);
                let height = -places.iter().map(|p| p.0.top()).fold(0.0, f32::min);
                if height > ABOVE - 2.0 || wide < BESIDE {
                    continue;
                }
                let at = pos2(left, above.center().y + height / 2.0);
                show_notes(ui, self.id, notes, (at, wide), row);
                let end = places.iter().map(|p| p.0.right()).fold(0.0, f32::max);
                ui.data_mut(|d| d.insert_temp(self.noted(), left + end));
                return;
            }
        }
        if self.hidden {
            wide -= 170.0;
        } else if beside >= BESIDE && meets(at, beside).is_none() {
            wide = beside;
        } else {
            // Above the dock, and above what is open there.
            at.y = self.dock_top() - 6.0;
            if let Some(options) = meets(at, wide) {
                at.y = options.top() - 6.0;
            }
        }
        show_notes(ui, self.id, notes, (at, wide), self.hidden);
    }

    /// What is open above the dock was here the last time.
    fn options_place(&self, ctx: &Context) -> Option<Rect> {
        let id = self.id.with("options");
        let layer = egui::LayerId::new(Order::Middle, id);
        ctx.memory(|m| {
            let there = m.areas().visible_last_frame(&layer);
            there.then(|| m.area_rect(id)).flatten()
        })
    }

    /// What the window has to say now, at the top in the middle. It never changes the size of
    /// the images.
    pub fn told(&self, ui: &Ui, content: impl FnOnce(&mut Ui)) {
        if let Some(above) = self.above() {
            let (left, right) = self.words_above();
            let noted = ui.data(|d| d.get_temp::<f32>(self.noted()));
            let left = noted.map_or(left, |n| n + 12.0);
            // What needs more than this row goes on below it, over the images.
            let room = (right - left).max(240.0).min(self.all.width() - 12.0);
            let middle = ((left + right) / 2.0).max(self.all.left() + 6.0 + room / 2.0);
            // In a narrow window it is below what stands in the row already.
            let at = match noted {
                Some(_) if right - left < room => pos2(self.all.center().x, above.bottom() + 2.0),
                _ => pos2(middle, above.top() + 2.0),
            };
            self.float(ui, "told", at, Align2::CENTER_TOP, |ui| {
                ui.set_max_width(room);
                let frame = egui::Frame::new()
                    .fill(look::hovered())
                    .corner_radius(look::radius(12.0))
                    .inner_margin(egui::Margin::symmetric(12, 4));
                frame.show(ui, |ui| {
                    ui.set_max_width(room - 24.0);
                    ui.spacing_mut().interact_size.y = 26.0;
                    content(ui);
                });
            });
            return;
        }
        let (edge, control) = (self.edge(), self.size.control());
        let beside = 2.0 * (edge + 2.0 * control + 2.0 * look::GAP);
        // In a small window it is below the buttons.
        let below = !self.hidden && self.all.width() - beside < 520.0;
        let (top, room) = if below {
            (edge + control + 8.0, self.all.width() - 2.0 * edge)
        } else {
            (edge, self.all.width() - beside)
        };
        let at = pos2(self.all.center().x, self.all.top() + top);
        self.float(ui, "told", at, Align2::CENTER_TOP, |ui| {
            ui.set_max_width(room.min(760.0));
            widgets::card(ui, |ui| {
                ui.set_max_width(room.min(760.0) - 36.0);
                content(ui);
            });
        });
    }

    /// The dock and what is open above it. `row` says how a thing stands in the dock, `first`
    /// is open at the start. Says whether `look` was changed.
    pub fn dock<T: Copy + Eq + Hash + Debug + Send + Sync + 'static>(
        &self,
        ui: &Ui,
        name: &'static str,
        look: &mut Look,
        entries: &[Entry<T>],
        (row, first): (impl Fn(T) -> Row, Option<T>),
        mut draw: impl FnMut(&mut Ui, T),
    ) -> bool {
        let before = look.clone();
        let named = self.named.filter(|_| !before.icons_only);
        let shown = chosen(look, entries).0.into_iter().copied().collect();
        customize::sheet(ui.ctx(), name, look, entries, self.named.is_some());
        let changed = *look != before;
        let size = self.size;
        let (shown, tools) = match named {
            Some(groups) => self.fitting_names(ui, shown, &row, groups),
            None => self.fitting(shown, &row),
        };
        let kept: Vec<T> = shown.iter().map(|i| i.what).collect();
        let at = self.all.center_bottom() - vec2(0.0, self.edge());
        self.float(ui, "dock", at, Align2::CENTER_BOTTOM, |ui| {
            widgets::dock(ui, size, |ui| {
                let info = match named {
                    Some(_) => dock_info().with_tag(NAMED),
                    None => dock_info(),
                };
                let more = |ui: &mut Ui| {
                    let side = size.control();
                    widgets::plain(ui, side, Glyph::More, false, overflow::MORE, "")
                };
                let builder = egui::UiBuilder::new().ui_stack_info(info);
                let inner = ui.scope_builder(builder, |ui| {
                    let mut last = None;
                    ui.spacing_mut().interact_size.y = size.control();
                    if named.is_some() {
                        ui.spacing_mut().item_spacing.x = NAMED_GAP;
                    }
                    ui.data_mut(|d| d.insert_temp(Id::unique(IN_DOCK), tools));
                    for item in shown {
                        if let Some(groups) = named {
                            let group = group_of(groups, item.key);
                            if last.replace(group).is_some_and(|l| l != group) {
                                between(ui);
                            }
                        }
                        let shown = |ui: &mut Ui| match row(item.what) {
                            Row::Opens(glyph) => {
                                let on = open(ui.ctx(), self.id, first) == Some(item.what);
                                let button = match named {
                                    Some(_) => named_button(ui, glyph, item.name, on, item.name),
                                    None => {
                                        let side = size.control();
                                        widgets::plain(ui, side, glyph, on, item.name, "")
                                    }
                                };
                                if button.clicked() {
                                    toggle(ui.ctx(), self.id, item.what, first);
                                }
                            }
                            _ => draw(ui, item.what),
                        };
                        ui.push_id(item.what, |ui| {
                            crate::guide::around(ui, name, item.key, shown)
                        });
                    }
                    named.map(|_| {
                        between(ui);
                        named_button(ui, Glyph::More, "More", false, overflow::MORE)
                    })
                });
                let more = inner.inner.unwrap_or_else(|| more(ui));
                Popup::menu(&more)
                    // Several things can be set, and a number typed.
                    .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
                    .show(|ui| {
                        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
                        ui.set_max_height((self.all.height() - 140.0).max(160.0));
                        ScrollArea::vertical().show(ui, |ui| {
                            if let Some(groups) = named {
                                in_groups(ui, name, (entries, groups), &kept, &mut draw);
                            }
                            for entry in entries.iter().filter(|_| named.is_none()) {
                                match entry {
                                    Entry::Item(item) => {
                                        let draw = |ui: &mut Ui| draw(ui, item.what);
                                        ui.push_id(item.what, |ui| {
                                            crate::guide::around(ui, name, item.key, draw);
                                        });
                                    }
                                    Entry::Space => {
                                        ui.separator();
                                    }
                                }
                            }
                            ui.separator();
                            if ui.button(customize::TITLE).clicked() {
                                open_sheet(ui.ctx(), name);
                                ui.close();
                            }
                        });
                    });
                crate::guide::seen(ui, name, overflow::MORE, more.rect);
            });
        });
        let gap = if self.apart.is_some() { APART } else { 10.0 };
        let place = ui.ctx().memory(|m| m.area_rect(self.id.with("dock")));
        if let Some(place) = place {
            // The notes beside it are written already.
            if dock_place(ui.ctx(), self.id) != Some(place) {
                ui.ctx().request_repaint();
            }
            let key = self.id.with("place");
            ui.ctx().data_mut(|d| d.insert_temp(key, place));
        }
        let above = self.options_place(ui.ctx());
        let now = open(ui.ctx(), self.id, first);
        let is = |e: &&Entry<T>| matches!(e, Entry::Item(i) if Some(i.what) == now);
        if let (Some(what), Some(_)) = (now, entries.iter().find(is)) {
            let at = pos2(self.all.center().x, self.dock_top() - gap);
            let room = self.all.width() - 2.0 * self.edge() - 36.0;
            self.float(ui, "options", at, Align2::CENTER_BOTTOM, |ui| {
                widgets::card(ui, |ui| {
                    ui.set_max_width(room);
                    ui.spacing_mut().interact_size.y = 26.0;
                    ui.spacing_mut().item_spacing = vec2(10.0, 6.0);
                    ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
                    ui.horizontal_wrapped(|ui| draw(ui, what));
                });
            });
        }
        let id = self.id.with("options");
        let now = now.and_then(|_| ui.ctx().memory(|m| m.area_rect(id)));
        if now.is_some() && now != above {
            ui.ctx().request_repaint();
        }
        changed
    }

    /// What has room in the dock, and how many of the tools of the mouse. The others are in the
    /// menu, like everything.
    fn fitting<T: Copy>(
        &self,
        mut items: Vec<Item<T>>,
        row: &impl Fn(T) -> Row,
    ) -> (Vec<Item<T>>, usize) {
        items.retain(|i| !matches!(row(i.what), Row::Menu));
        let step = self.size.control() + 4.0;
        // With the button for the menu, and the margins.
        let room = self.all.width() - 2.0 * self.edge() - step - 24.0;
        let hand = |i: &Item<T>| match row(i.what) {
            Row::Hand(n) => usize::from(n),
            _ => 0,
        };
        let mut tools = items.iter().map(hand).max().unwrap_or(0);
        loop {
            let width = |i: &Item<T>| match row(i.what) {
                Row::Hand(_) => tools as f32 * step + 132.0,
                Row::Tools(n) => f32::from(n) * step,
                Row::Opens(_) | Row::Menu => step,
            };
            if items.iter().map(width).sum::<f32>() <= room {
                break;
            }
            let others = (0..items.len()).filter(|i| hand(&items[*i]) == 0);
            let least = others.min_by_key(|i| (items[*i].active, items[*i].rank));
            match least {
                Some(least) if !items[least].active || tools <= 1 => {
                    items.remove(least);
                }
                _ if tools > 1 => tools -= 1,
                _ => break,
            }
        }
        (items, tools)
    }

    /// As [`Self::fitting`], when each has its name below it. All tools of the mouse stay as
    /// long as there is anything else to take away.
    fn fitting_names<T: Copy>(
        &self,
        ui: &Ui,
        mut items: Vec<Item<T>>,
        row: &impl Fn(T) -> Row,
        groups: Groups,
    ) -> (Vec<Item<T>>, usize) {
        items.retain(|i| !matches!(row(i.what), Row::Menu));
        let least = self.size.control();
        let gap = NAMED_GAP;
        let wide = |name: &str| (name_line(ui, name).size().x + BESIDE_NAME).max(least) + gap;
        let hand = |i: &Item<T>| match row(i.what) {
            Row::Hand(n) => usize::from(n),
            _ => 0,
        };
        let room = self.all.width() - 2.0 * self.edge() - 20.0 - LINE - wide("More");
        let mut tools = items.iter().map(hand).max().unwrap_or(0);
        loop {
            let width = |i: &Item<T>| match row(i.what) {
                Row::Hand(_) => tools as f32 * (least + gap) + LONGER,
                Row::Tools(n) if n > 1 => f32::from(n) * (least + gap),
                _ => wide(i.name),
            };
            let of = items.iter().map(|i| group_of(groups, i.key));
            let lines = of.clone().zip(of.skip(1)).filter(|(a, b)| a != b).count();
            let whole = items.iter().map(width).sum::<f32>() + lines as f32 * (LINE + gap);
            if whole <= room {
                break;
            }
            let others = (0..items.len()).filter(|i| hand(&items[*i]) == 0);
            match others.min_by_key(|i| (items[*i].active, items[*i].rank)) {
                Some(least) if !items[least].active || tools <= 1 => {
                    items.remove(least);
                }
                _ if tools > 1 => tools -= 1,
                _ => break,
            }
        }
        (items, tools)
    }
}

/// Between two buttons with names.
const NAMED_GAP: f32 = 2.0;

/// The menu of a dock with names: first what is not in the dock, and then everything else, both
/// with the names of the groups.
fn in_groups<T: Copy + PartialEq + Hash + Debug>(
    ui: &mut Ui,
    bar: &'static str,
    (entries, groups): (&[Entry<T>], Groups),
    kept: &[T],
    draw: &mut impl FnMut(&mut Ui, T),
) {
    let mut any = false;
    for in_dock in [false, true] {
        for at in (0..groups.len()).map(Some).chain([None]) {
            let of_group = entries.iter().filter_map(|e| match e {
                Entry::Item(i) if group_of(groups, i.key) == at => Some((i.what, i.key)),
                _ => None,
            });
            let some: Vec<_> = of_group
                .filter(|w| kept.contains(&w.0) == in_dock)
                .collect();
            if some.is_empty() {
                continue;
            }
            if std::mem::replace(&mut any, true) {
                ui.separator();
            }
            if let Some(at) = at {
                let name = egui::RichText::new(groups[at].0).font(text(SMALL, Weight::Semi));
                ui.label(name.color(look::INK));
            }
            for (what, key) in some {
                ui.push_id(what, |ui| {
                    crate::guide::around(ui, bar, key, |ui| draw(ui, what));
                });
            }
        }
    }
}

fn name_line(ui: &Ui, name: &str) -> Arc<Galley> {
    widgets::line(ui, name, LETTERS, Weight::Medium, look::INK, 110.0)
}

/// The line between two groups.
fn between(ui: &mut Ui) {
    let size = vec2(LINE, ui.spacing().interact_size.y);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let line = egui::Stroke::new(1.0, egui::Color32::from_white_alpha(0x2c));
    let y = rect.shrink2(vec2(0.0, size.y * 0.16)).y_range();
    ui.painter().vline(rect.center().x, y, line);
}

/// A button of a dock with names. `spoken` is what it says to screen readers, and its tip.
pub(super) fn named_button(
    ui: &mut Ui,
    icon: impl crate::theme::Symbol,
    name: &str,
    on: bool,
    spoken: &str,
) -> egui::Response {
    super::told(with_name(ui, icon, name, (on, false), spoken), spoken)
}

/// The icon with its name below. What is `in_hand` is white.
fn with_name(
    ui: &mut Ui,
    icon: impl crate::theme::Symbol,
    name: &str,
    (on, in_hand): (bool, bool),
    spoken: &str,
) -> egui::Response {
    let high = ui.spacing().interact_size.y;
    let words = name_line(ui, name);
    let size = vec2((words.size().x + BESIDE_NAME).max(high), high);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let enabled = ui.is_enabled();
    response.widget_info(|| WidgetInfo::selected(Role::Button, enabled, on, spoken));
    let fill = match () {
        _ if in_hand && enabled => egui::Color32::WHITE,
        _ if on || response.is_pointer_button_down_on() => look::chosen(),
        _ if response.hovered() => look::hovered(),
        _ => egui::Color32::TRANSPARENT,
    };
    let round = look::radius(12.0);
    ui.painter().rect_filled(rect, round, fill);
    let color = match () {
        _ if !enabled => DIM.gamma_multiply(0.45),
        _ if in_hand => look::ON_LIGHT,
        _ => look::INK,
    };
    // Together in the middle of the height.
    let side = high * 0.4;
    let above = (high - side - words.size().y - 3.0) / 2.0;
    let center = pos2(rect.center().x, rect.top() + above + side / 2.0);
    let share = if icon.extent() > 20.0 { 1.3 } else { 1.0 };
    let place = Rect::from_center_size(center, vec2(side, side) * share);
    super::draw_icon(ui, &icon, place, color);
    let at = pos2(
        rect.center().x - words.size().x / 2.0,
        rect.top() + above + side + 3.0,
    );
    ui.painter()
        .galley_with_override_text_color(at, words, color);
    if response.has_focus() {
        let color = if in_hand { look::ON_LIGHT } else { look::INK };
        let line = egui::Stroke::new(2.0, color);
        let inside = rect.shrink(if in_hand { 2.0 } else { 0.0 });
        ui.painter()
            .rect_stroke(inside, round, line, egui::StrokeKind::Inside);
    }
    response
}

/// What has to be visible in every window, from `at` upwards, the first one lowest. No line is
/// longer than `wide`. In a `row` they are beside each other as long as there is room.
pub fn show_notes(
    ui: &Ui,
    id: Id,
    notes: &[(String, String)],
    (at, wide): (Pos2, f32),
    row: bool,
) -> f32 {
    for ((i, (note, why)), (rect, galley)) in notes
        .iter()
        .enumerate()
        .zip(note_places(ui, notes, wide, row))
    {
        let rect = rect.translate(at.to_vec2());
        // It must be readable on a white image too. On black this is not to be seen.
        let dark = egui::Color32::from_black_alpha(150);
        ui.painter()
            .rect_filled(rect.expand(2.0), crate::theme::RADIUS, dark);
        outlined(ui.painter(), rect.min, Align2::LEFT_TOP, galley, WARN);
        let label = ui.interact(rect, id.with(("note", i)), Sense::hover());
        label.widget_info(|| WidgetInfo::labeled(Role::Label, true, note));
        if !why.is_empty() {
            label.on_hover_text(why);
        }
        take_place(ui.ctx(), rect.expand(2.0));
    }
    notes_height(ui, notes, wide, row)
}

/// What they need of the height.
pub fn notes_height(ui: &Ui, notes: &[(String, String)], wide: f32, row: bool) -> f32 {
    let places = note_places(ui, notes, wide, row);
    let top = places.iter().map(|p| p.0.top()).fold(0.0, f32::min);
    -top
}

/// Above 0 and beside it.
fn note_places(
    ui: &Ui,
    notes: &[(String, String)],
    wide: f32,
    row: bool,
) -> Vec<(Rect, Arc<Galley>)> {
    let mut at = Pos2::ZERO;
    let mut top = 0.0_f32;
    let mut places = Vec::new();
    for (note, _) in notes {
        let font = crate::theme::font(SMALL);
        let galley = ui
            .painter()
            .layout(note.clone(), font, WARN, wide.max(BESIDE));
        let size = galley.size();
        if at.x > 0.0 && (!row || at.x + size.x > wide) {
            at = pos2(0.0, top - 2.0);
        }
        let rect = Rect::from_min_size(at - vec2(0.0, size.y), size);
        top = top.min(rect.top());
        at.x = rect.right() + 16.0;
        places.push((rect, galley));
    }
    places
}

/// Where the dock of this window was the last time.
fn dock_place(ctx: &Context, id: Id) -> Option<Rect> {
    ctx.data(|d| d.get_temp(id.with("place")))
}

#[derive(Clone, Copy)]
struct Open<T>(Option<T>);

fn open<T: Copy + Send + Sync + 'static>(ctx: &Context, id: Id, first: Option<T>) -> Option<T> {
    let set = ctx.data(|d| d.get_temp::<Open<T>>(id));
    set.map_or(first, |o| o.0)
}

/// Opens it above the dock, or closes it when it is open.
pub fn toggle<T: Copy + PartialEq + Send + Sync + 'static>(
    ctx: &Context,
    id: Id,
    what: T,
    first: Option<T>,
) {
    let on = open(ctx, id, first) == Some(what);
    show(ctx, id, (!on).then_some(what));
}

/// Opens only this above the dock, or nothing.
pub fn show<T: Copy + Send + Sync + 'static>(ctx: &Context, id: Id, what: Option<T>) {
    ctx.data_mut(|d| d.insert_temp(id, Open(what)));
}

/// Escape closes what is open above the dock. Says whether something was.
pub fn escape<T: Copy + Send + Sync + 'static>(ui: &Ui, id: Id) -> bool {
    let is_open = open::<T>(ui.ctx(), id, None).is_some();
    let closes = is_open && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
    if closes {
        show::<T>(ui.ctx(), id, None);
    }
    closes
}

/// Around a panel beside the picture.
pub fn side() -> egui::Frame {
    egui::Frame::new()
        .fill(look::hovered())
        .corner_radius(look::radius(14.0))
        .inner_margin(12)
        .outer_margin(8)
}

/// Where a text of an image goes so that it meets nothing in `taken`: up or down from its place,
/// or beside what is there. It is never left out.
pub fn settle(text: Rect, image: Rect, up: bool, taken: &[Rect]) -> Rect {
    // What is partly outside could not be read, wherever it goes.
    let inside = |from: f32, to: f32, a: f32, b: f32| (a - from).max(0.0) + (b - to).min(0.0);
    let text = text.translate(vec2(
        inside(text.left(), text.right(), image.left(), image.right()),
        inside(text.top(), text.bottom(), image.top(), image.bottom()),
    ));
    let clear = |r: Rect| !taken.iter().any(|t| t.shrink(0.5).intersects(r));
    let along = |mut r: Rect| {
        for _ in 0..=taken.len() {
            let Some(t) = taken.iter().find(|t| t.shrink(0.5).intersects(r)) else {
                break;
            };
            let by = if up {
                t.top() - 3.0 - r.bottom()
            } else {
                t.bottom() + 3.0 - r.top()
            };
            r = r.translate(vec2(0.0, by));
        }
        Some(r).filter(|r| image.contains_rect(*r) && clear(*r))
    };
    if let Some(found) = along(text) {
        return found;
    }
    let left = text.center().x < image.center().x;
    for t in taken.iter().filter(|t| t.intersects(text)) {
        let by = if left {
            t.right() + 4.0 - text.left()
        } else {
            t.left() - 4.0 - text.right()
        };
        if let Some(found) = along(text.translate(vec2(by, 0.0))) {
            return found;
        }
    }
    text
}

/// The tools for the mouse: the one in the hand is white and says its name.
pub fn hand<T: Copy, I: crate::theme::Symbol>(
    ui: &mut Ui,
    choices: impl IntoIterator<Item = (T, I, bool, &'static str)>,
) -> Option<T> {
    // The hint begins with the name.
    let named = choices.into_iter().map(|(what, icon, on, hint)| {
        let name = hint.split([':', '(']).next().unwrap_or(hint).trim();
        (what, icon, on, hint, name)
    });
    hand_with_names(ui, named)
}

/// The same with a name for each, which is below it in a dock with names.
pub fn hand_with_names<T: Copy, I: crate::theme::Symbol>(
    ui: &mut Ui,
    choices: impl IntoIterator<Item = (T, I, bool, &'static str, &'static str)>,
) -> Option<T> {
    if !is_in_dock(ui) {
        let choices = choices
            .into_iter()
            .map(|(t, i, on, hint, _)| (t, i, on, hint));
        return super::segments(ui, choices);
    }
    let room = ui.data(|d| d.get_temp(Id::unique(IN_DOCK)));
    let mut others: usize = room.unwrap_or(usize::MAX);
    let choices: Vec<_> = choices.into_iter().collect();
    // The one in the hand is always there.
    others -= usize::from(choices.iter().any(|c| c.2)).min(others);
    let mut clicked = None;
    let gap = if is_named(ui) { NAMED_GAP } else { 4.0 };
    ui.spacing_mut().item_spacing = vec2(gap, 0.0);
    for (what, icon, on, hint, name) in choices {
        if !on {
            if others == 0 {
                continue;
            }
            others -= 1;
        }
        if in_hand(ui, icon, on, hint, name).clicked() {
            clicked = Some(what);
        }
    }
    clicked
}

fn in_hand(
    ui: &mut Ui,
    icon: impl crate::theme::Symbol,
    on: bool,
    hint: &str,
    name: &str,
) -> egui::Response {
    let hint = &*keys::told(hint);
    if is_named(ui) {
        return super::told(with_name(ui, icon, name, (on, on), hint), hint);
    }
    if !on {
        return super::told(super::round(ui, icon, false, hint), hint);
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_lies_over_images_that_are_apart() {
        for size in [
            [832.0, 770.0],
            [1600.0, 920.0],
            [2752.0, 1100.0],
            [420.0, 300.0],
        ] {
            let all = Rect::from_min_size(pos2(0.0, 30.0), size.into());
            for opened in [false, true] {
                let stage = Stage {
                    all,
                    size: Size::of(all.size()),
                    hidden: false,
                    apart: None,
                    named: None,
                    id: Id::unique("test"),
                };
                assert_eq!(stage.images(), all);
                let stage = stage.apart(opened);
                let images = stage.images();
                assert!(all.contains_rect(images) && images.height() >= 120.0);
                assert!(images.top() >= stage.above().unwrap().bottom());
                if size[1] > 400.0 {
                    let room = if opened { 56.0 } else { 0.0 };
                    assert!(images.bottom() + room <= stage.dock_top(), "{images:?}");
                    // Most of the window is still theirs.
                    assert!(images.height() > 0.74 * all.height(), "{images:?}");
                }
                // As before while the controls are hidden.
                let hidden = Stage {
                    hidden: true,
                    ..stage
                };
                assert_eq!(hidden.images().top(), all.top());
            }
        }
    }

    #[test]
    fn texts_go_out_of_the_way_and_stay_on_the_image() {
        let rect = |x: f32, y: f32, w: f32, h: f32| Rect::from_min_size(pos2(x, y), vec2(w, h));
        let image = rect(0.0, 0.0, 800.0, 600.0);
        let dock = rect(200.0, 520.0, 400.0, 70.0);
        let options = rect(250.0, 460.0, 300.0, 50.0);
        let letter = rect(395.0, 575.0, 12.0, 18.0);
        let found = settle(letter, image, true, &[dock, options]);
        assert!(found.bottom() < options.top() && found.left() == letter.left());
        // Beside the dock nothing moves.
        let corner = rect(8.0, 550.0, 150.0, 40.0);
        assert_eq!(settle(corner, image, true, &[dock, options]), corner);
        // Below a button at the top, and beside a panel that leaves no room below it.
        let back = rect(16.0, 16.0, 52.0, 52.0);
        let title = rect(8.0, 8.0, 150.0, 45.0);
        assert!(settle(title, image, false, &[back]).top() > back.bottom());
        let panel = rect(0.0, 0.0, 240.0, 600.0);
        let found = settle(title, image, false, &[panel]);
        assert!(found.left() > panel.right() && image.contains_rect(found));
        // Without any room it stays, and is not lost.
        assert_eq!(settle(title, image, false, &[image]), title);
    }
}
