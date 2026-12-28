//! The command search (Ctrl+K): finds every entry of the menu bar by its name and does it.
//!
//! The menus are the only list of functions. To list them, all are drawn open into a context
//! that nobody sees, which tells what it would tell a screen reader. To do one, all are drawn
//! open once more beside the window, and the entry is pressed there. For that, a menu inside of
//! a menu has to be made with [`sub`], and the text of a key with [`key`].

use super::{BODY, CARD, DIM, GAP, Glyph, INK, NOTE, SMALL, Size, Weight, float, radius, text};
use eframe::egui::accesskit::{Action, ActionRequest, Node, NodeId, Role, Toggled, TreeId};
use eframe::egui::{
    self, Align2, Area, Context, Event, Id, Key, LayerId, Modifiers, Order, Pos2, RawInput, Rect,
    ScrollArea, Sense, Ui, UiBuilder, WidgetInfo, pos2, vec2,
};
use std::cell::Cell;
use std::collections::HashMap;

thread_local! {
    /// While all menus are drawn open.
    static OPEN: Cell<bool> = const { Cell::new(false) };
    /// While they are listed.
    static LISTED: Cell<bool> = const { Cell::new(false) };
}

/// Before the name of a menu and the text of a key, where nobody sees it.
const MENU: char = '\u{e000}';
const KEY: char = '\u{e001}';

/// A menu inside of the menu bar or of another menu.
pub fn sub(ui: &mut Ui, name: &str, content: impl FnOnce(&mut Ui)) {
    if !OPEN.get() {
        ui.menu_button(name, |ui| in_reach(ui, content));
        return;
    }
    ui.vertical(|ui| {
        let id = ui.unique_id();
        ui.ctx()
            .accesskit_node_builder(id, |node| node.set_label(format!("{MENU}{name}")));
        content(ui);
    });
}

/// A menu that is higher than the window can be scrolled: its last entries are out of reach
/// otherwise. All others stay as they are, as a scroll area makes a new menu too small at first.
pub fn in_reach(ui: &mut Ui, content: impl FnOnce(&mut Ui)) {
    /// For the bar that it hangs on, and the frame of the menu.
    const REST: f32 = 64.0;
    let most = (ui.ctx().content_rect().height() - REST).max(120.0);
    let id = ui.scope_id().with("height of all entries");
    let known: Option<f32> = ui.data(|d| d.get_temp(id));
    let height = if known.is_some_and(|height| height > most) {
        let area = egui::ScrollArea::vertical();
        let area = area.max_height(most).min_scrolled_height(most);
        area.show(ui, content).content_size.y
    } else {
        ui.scope(content).response.rect.height()
    };
    if known != Some(height) {
        ui.data_mut(|d| d.insert_temp(id, height));
        ui.ctx().request_repaint();
    }
}

/// For `Button::shortcut_text`: the usual key, or the one that the user has instead.
pub fn key(usual: impl Into<String>) -> String {
    own_key(&crate::keys::instead_of(&usual.into()))
}

/// The same for a key as it is now.
pub fn own_key(keys: &str) -> String {
    if LISTED.get() && !keys.is_empty() {
        format!("{KEY}{keys}")
    } else {
        keys.to_owned()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Function {
    /// The menus that it is in, the outer one first.
    pub menus: Vec<String>,
    pub name: String,
    pub keys: String,
    /// For what can be switched on and off.
    pub on: Option<bool>,
    pub enabled: bool,
    id: NodeId,
}

impl Function {
    pub fn place(&self) -> String {
        self.menus.join(", ")
    }

    /// Smaller is better. `None` when a word is not in it.
    fn rank(&self, words: &[String]) -> Option<(bool, usize, usize)> {
        let name = self.name.to_lowercase();
        let also = OTHER_WORDS
            .iter()
            .filter(|(known, _)| self.name.contains(known) || self.place().contains(known));
        let also: Vec<&str> = also.map(|w| w.1).collect();
        let place = format!("{} {}", self.place(), also.join(" ")).to_lowercase();
        let mut sum = 0;
        for word in words {
            sum += if name.starts_with(word.as_str()) {
                0
            } else if name
                .split_whitespace()
                .any(|w| w.starts_with(word.as_str()))
            {
                1
            } else if name.contains(word.as_str()) {
                2
            } else if place.contains(word.as_str()) {
                3
            } else {
                return None;
            };
        }
        Some((!self.enabled, sum, name.len()))
    }
}

/// What people also call these functions.
const OTHER_WORDS: &[(&str, &str)] = &[
    ("Window Width & Level", "contrast brightness preset wl ww"),
    ("Color Look Up Table", "colour palette clut"),
    ("Annotations", "text overlay corners"),
    ("Sync Series", "link together"),
    ("Windows Tiling", "layout split tiles"),
    ("Image Tiling", "layout split grid"),
    ("3D Volume Rendering", "vr"),
    ("3D MIP", "maximum intensity"),
    (
        "3D Endoscopy",
        "virtual colonoscopy bronchoscopy fly through",
    ),
    ("Fusion", "overlay pet blend"),
    ("Thick Slab", "mip mean thickness"),
    ("Play", "cine movie film"),
    ("Key Image", "mark star favourite"),
    ("Burn", "cd dvd disc"),
    ("Convolution Filters", "sharpen smooth blur edge kernel"),
    ("Subtraction", "dsa angiography mask"),
    ("Join a Series", "multiply rgb red green blue channel merge"),
    ("BW / RGB", "colour color grey gray convert"),
    ("Navigator Panel", "thumbnails strip overview"),
    ("SUV", "bq pet unit"),
    ("Query", "pacs search find retrieve"),
    ("Hanging Protocol", "layout default open arrange"),
    ("Workspace State", "session snapshot restore presentation"),
    ("Keyboard Shortcuts", "hot keys hotkeys change"),
    ("Tour", "help tutorial learn guide training introduction"),
    ("Plugins Manager", "extension add-on install sandbox"),
];

/// Where all menus are drawn open: beside the window. The same in both contexts, so that the
/// entries have the same ids there.
fn beside(ctx: &Context, menus: impl FnOnce(&mut Ui)) {
    let far = Rect::from_min_size(pos2(-20_000.0, -20_000.0), vec2(600.0, 10_000.0));
    let id = Id::unique("all-menus");
    let builder = UiBuilder::new()
        .layer_id(LayerId::new(Order::Background, id))
        .max_rect(far);
    let mut ui = Ui::new(ctx.clone(), id, builder);
    OPEN.set(true);
    menus(&mut ui);
    OPEN.set(false);
}

/// All entries of the menus that `menus` draws.
pub fn functions(mut menus: impl FnMut(&mut Ui)) -> Vec<Function> {
    let ctx = Context::default();
    ctx.set_fonts(super::fonts());
    ctx.enable_accesskit();
    LISTED.set(true);
    let mut output = ctx.run_pass(RawInput::default(), |ctx| beside(ctx, &mut menus));
    LISTED.set(false);
    // Nobody sees the letters.
    output.textures_delta.clear();
    let Some(update) = output.platform_output.accesskit_update else {
        return Vec::new();
    };
    let Some(tree) = update.tree else {
        return Vec::new();
    };
    let nodes: HashMap<NodeId, Node> = update.nodes.into_iter().collect();
    let mut all = Vec::new();
    collect(&nodes, tree.root, &mut Vec::new(), &mut all);
    all
}

fn collect(
    nodes: &HashMap<NodeId, Node>,
    id: NodeId,
    menus: &mut Vec<String>,
    all: &mut Vec<Function>,
) {
    let Some(node) = nodes.get(&id) else {
        return;
    };
    let label = node.label().unwrap_or_default();
    let menu = label.strip_prefix(MENU);
    if let Some(menu) = menu {
        menus.push(menu.to_owned());
    } else if matches!(
        node.role(),
        Role::Button | Role::CheckBox | Role::RadioButton
    ) {
        let (name, keys) = label.split_once(KEY).unwrap_or((label, ""));
        all.push(Function {
            menus: menus.clone(),
            name: name.trim().to_owned(),
            keys: keys.to_owned(),
            on: node.toggled().map(|t| t == Toggled::True),
            enabled: !node.is_disabled(),
            id,
        });
    }
    for child in node.children() {
        collect(nodes, *child, menus, all);
    }
    if menu.is_some() {
        menus.pop();
    }
}

/// Presses an entry of the menus that `menus` draws.
pub fn press(ctx: &Context, function: &Function, menus: impl FnOnce(&mut Ui)) {
    let click = Event::AccessKitActionRequest(ActionRequest {
        action: Action::Click,
        target_tree: TreeId::ROOT,
        target_node: function.id,
        data: None,
    });
    ctx.input_mut(|i| i.events.push(click.clone()));
    beside(ctx, menus);
    ctx.input_mut(|i| i.events.retain(|e| *e != click));
    ctx.request_repaint();
}

/// The window of the command search.
pub struct Search {
    all: Vec<Function>,
    words: String,
    /// Which of those that were found.
    at: usize,
    begun: bool,
}

pub enum Answer {
    Open,
    Closed,
    Chosen(Function),
}

impl Search {
    pub fn new(all: Vec<Function>) -> Self {
        Self {
            all,
            words: String::new(),
            at: 0,
            begun: false,
        }
    }

    #[cfg(test)]
    pub fn all(&self) -> &[Function] {
        &self.all
    }

    fn found(&self) -> Vec<&Function> {
        let words = self.words.to_lowercase();
        let words: Vec<String> = words.split_whitespace().map(str::to_owned).collect();
        let ranked = self.all.iter().filter_map(|f| Some((f.rank(&words)?, f)));
        let mut found: Vec<_> = ranked.collect();
        if !words.is_empty() {
            // Stays in the order of the menus where equal.
            found.sort_by_key(|f| f.0);
        }
        found.into_iter().map(|f| f.1).collect()
    }

    pub fn ui(&mut self, ctx: &Context) -> Answer {
        let window = ctx.content_rect();
        let width = (window.width() - 32.0).min(620.0);
        let count = self.found().len();
        let step = ctx.input_mut(|i| {
            let mut key = |k| i.consume_key(Modifiers::NONE, k);
            if key(Key::Escape) {
                return None;
            }
            let at = self.at + usize::from(key(Key::ArrowDown));
            Some(at.saturating_sub(usize::from(key(Key::ArrowUp))))
        });
        let Some(at) = step else {
            return Answer::Closed;
        };
        let moved = at != self.at;
        self.at = at.min(count.saturating_sub(1));
        let enter = ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter));
        let mut chosen = None;
        let place = pos2(
            window.center().x,
            window.top() + Size::of(window.size()).edge(),
        );
        let area = Area::new(Id::unique("command-search"))
            .order(Order::Foreground)
            .pivot(Align2::CENTER_TOP)
            .fixed_pos(place)
            .show(ctx, |ui| {
                ui.set_width(width);
                self.window(ui, moved, &mut chosen);
            });
        if enter {
            let found = self.found();
            chosen = found
                .get(self.at)
                .filter(|f| f.enabled)
                .map(|f| (*f).clone());
        }
        if let Some(chosen) = chosen {
            return Answer::Chosen(chosen);
        }
        let first = !std::mem::replace(&mut self.begun, true);
        if !first && area.response.clicked_elsewhere() {
            return Answer::Closed;
        }
        Answer::Open
    }

    fn window(&mut self, ui: &mut Ui, moved: bool, chosen: &mut Option<Function>) {
        const LINE: f32 = 40.0;
        let rows = 9.0;
        let size = vec2(ui.available_width(), 60.0 + rows * LINE + 12.0);
        let (rect, _) = ui.allocate_exact_size(size, Sense::click());
        float(ui.painter(), rect, CARD);
        // Denser than glass, as there is much to read.
        ui.painter()
            .rect_filled(rect.shrink(1.0), radius(CARD), super::glass());
        let head = Rect::from_min_size(rect.min, vec2(rect.width(), 58.0));
        let glyph = pos2(head.left() + 28.0, head.center().y);
        Glyph::Find.paint(ui.painter(), glyph, 20.0, DIM);
        let edit = egui::TextEdit::singleline(&mut self.words)
            .id(Id::unique("command-search-words"))
            .font(text(BODY + 2.0, Weight::Medium))
            .text_color(INK)
            .frame(egui::Frame::NONE)
            .hint_text("Find a tool, study or setting");
        let place = Rect::from_min_max(
            pos2(head.left() + 52.0, head.center().y - 14.0),
            pos2(head.right() - 20.0, head.center().y + 14.0),
        );
        let edit = ui.put(place, edit);
        if !edit.has_focus() {
            edit.request_focus();
        }
        if edit.changed() {
            self.at = 0;
        }
        let body = Rect::from_min_max(head.left_bottom(), rect.max - vec2(0.0, 12.0));
        let body = body.shrink2(vec2(GAP, 0.0));
        let found = self.found();
        let at = self.at;
        ui.scope_builder(UiBuilder::new().max_rect(body), |ui| {
            if found.is_empty() {
                let middle = body.center();
                let font = text(BODY, Weight::Medium);
                let words = "Nothing has this name";
                ui.painter()
                    .text(middle, Align2::CENTER_CENTER, words, font, DIM);
                return;
            }
            ui.spacing_mut().item_spacing.y = 0.0;
            let all = ScrollArea::vertical().auto_shrink(false);
            let shown = |ui: &mut Ui, range: std::ops::Range<usize>| {
                for i in range {
                    let size = vec2(ui.available_width(), LINE);
                    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
                    let f = found[i];
                    response.widget_info(|| {
                        let name = format!("{}: {}", f.name, f.place());
                        WidgetInfo::selected(egui::Role::Button, f.enabled, i == at, name)
                    });
                    line(ui, rect, f, i == at || response.hovered());
                    if response.clicked() && f.enabled {
                        *chosen = Some(f.clone());
                    }
                }
            };
            let top = LINE * at as f32;
            let all = if moved {
                // Keeps the chosen one in sight.
                let id = ui.scope_id().with("shown-from");
                let from = ui.data(|d| d.get_temp::<f32>(id)).unwrap_or(0.0);
                let from = from.clamp((top + LINE - body.height()).max(0.0), top);
                ui.data_mut(|d| d.insert_temp(id, from));
                all.vertical_scroll_offset(from)
            } else {
                all
            };
            let scroll = all.show_rows(ui, LINE, found.len(), shown);
            let id = ui.scope_id().with("shown-from");
            ui.data_mut(|d| d.insert_temp(id, scroll.state.clamped_offset().y));
        });
    }
}

fn line(ui: &Ui, rect: Rect, function: &Function, light: bool) {
    if light {
        ui.painter()
            .rect_filled(rect, radius(12.0), super::hovered());
    }
    let color = if function.enabled {
        INK
    } else {
        DIM.gamma_multiply(0.6)
    };
    let y = rect.center().y;
    let mut left = rect.left() + 12.0;
    if function.on == Some(true) {
        Glyph::Check.paint(ui.painter(), pos2(left + 7.0, y), 16.0, color);
    }
    left += 24.0;
    let mut right = rect.right() - 14.0;
    let words = |right: f32, words: &str, size: f32, weight: Weight, color| {
        let room = (right - left).max(0.0);
        let galley = super::widgets::line(ui, words, size, weight, color, room);
        (galley.size(), galley)
    };
    let paint = |at: Pos2, galley| ui.painter().galley(at, galley, color);
    if !function.keys.is_empty() {
        let (size, galley) = words(right, &function.keys, SMALL, Weight::Semi, DIM);
        right -= size.x;
        paint(pos2(right, y - size.y / 2.0), galley);
        right -= 14.0;
    }
    let (size, name) = words(right, &function.name, BODY, Weight::Medium, color);
    let end = left + size.x + 16.0;
    paint(pos2(left, y - size.y / 2.0), name);
    let place = function.place();
    let room = (right - end).max(0.0);
    let galley = super::widgets::line(ui, &place, NOTE, Weight::Medium, DIM, room);
    let size = galley.size();
    paint(pos2(right - size.x, y - size.y / 2.0), galley);
}
