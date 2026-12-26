//! What the tabs are called, and how they stay reachable when there are many: first long names
//! are cut, with all of them under the pointer, and then a button at the end lists all tabs.

use super::{App, Tab};
use crate::theme;
use eframe::egui::{FontId, Pos2, Stroke, TextStyle, Ui, pos2, vec2};
use egui_dock::{DockState, NodePath};

/// No name is cut to less than this, in points.
const LEAST: f32 = 96.0;
/// What a tab takes beside its name, and its button that closes it.
const EDGES: f32 = 16.0;
const CLOSE: f32 = 24.0;
/// The button for all tabs.
const ALL: f32 = 24.0;
pub(super) const ALL_TABS: &str = "All tabs";

/// The names of all tabs of the main window, for one frame.
#[derive(Default)]
pub(super) struct Names {
    /// The whole name, and as much of it as there is room for.
    names: Vec<(Tab, String, String)>,
    /// Some are out of sight.
    pub too_many: bool,
}

impl Names {
    fn find(&self, tab: Tab) -> Option<&(Tab, String, String)> {
        self.names.iter().find(|n| n.0 == tab)
    }

    pub fn whole(&self, tab: Tab) -> &str {
        self.find(tab).map_or("", |n| &n.1)
    }

    pub fn shown(&self, tab: Tab) -> &str {
        self.find(tab).map_or("", |n| &n.2)
    }
}

/// With a number for each but the first of those that are called the same.
fn told_apart(names: &[(u64, String)]) -> Vec<String> {
    let same = |(number, name): &(u64, String)| {
        let before = names.iter().filter(|n| n.1 == *name && n.0 < *number);
        match before.count() {
            0 => name.clone(),
            n => format!("{name} ({})", n + 1),
        }
    };
    names.iter().map(same).collect()
}

/// How wide a name can be so that all together have this room. None when they have it anyway.
fn widest(widths: &[f32], room: f32) -> Option<f32> {
    if widths.iter().sum::<f32>() <= room {
        return None;
    }
    let mut sorted = widths.to_vec();
    sorted.sort_by(f32::total_cmp);
    let mut left = room;
    for (i, width) in sorted.iter().enumerate() {
        let share = left / (sorted.len() - i) as f32;
        if *width > share {
            return Some(share.max(LEAST));
        }
        left -= width;
    }
    None
}

/// The beginning of a name, with a sign that it is cut, and the number that tells it apart.
fn cut(name: &str, room: f32, width: &impl Fn(&str) -> f32) -> String {
    if width(name) <= room {
        return name.to_owned();
    }
    let number = name.rfind(" (").filter(|at| {
        let number = name[at + 2..].strip_suffix(')');
        number.is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
    });
    let (mut start, end) = match number {
        Some(at) => (name[..at].to_owned(), &name[at..]),
        None => (name.to_owned(), ""),
    };
    while start.pop().is_some() {
        let text = format!("{}…{end}", start.trim_end());
        if width(&text) <= room {
            return text;
        }
    }
    format!("…{end}")
}

impl App {
    /// Without a number.
    fn tab_title(&self, tab: Tab) -> String {
        match tab {
            Tab::Studies => "Local Database".into(),
            Tab::View(id) => self.view(id).map_or("Study".into(), |v| v.title()),
            Tab::Feature(tab) => self.features.get(tab.0).title(tab.1),
        }
    }

    /// Those of the main window and then those with their own window.
    pub(super) fn all_tabs(&self) -> Vec<(Tab, String)> {
        let docked = self.windows.dock.iter_all_tabs().map(|t| *t.1);
        let tabs: Vec<Tab> = docked
            .chain(self.windows.torn_off.iter().copied())
            .collect();
        let names: Vec<(u64, String)> = tabs
            .iter()
            .map(|tab| {
                let number = match tab {
                    Tab::Studies => 0,
                    Tab::View(id) => id.0.into(),
                    Tab::Feature(tab) => tab.1.into(),
                };
                (number, self.tab_title(*tab))
            })
            .collect();
        tabs.into_iter().zip(told_apart(&names)).collect()
    }

    /// Before the tabs are drawn. A tab that has just come to the front is brought into sight.
    pub(super) fn tab_names(&mut self, ui: &Ui) -> Names {
        let style = ui.style();
        let font = style.text_styles.get(&TextStyle::Button);
        let font = font.cloned().unwrap_or(FontId::proportional(14.0));
        let width = |text: &str| {
            let galley = ui
                .painter()
                .layout_no_wrap(text.to_owned(), font.clone(), theme::TEXT);
            galley.size().x
        };
        let all = self.all_tabs();
        let mut names = Names::default();
        let around = |tab: Tab| match tab {
            Tab::Studies => EDGES,
            _ => EDGES + CLOSE,
        };
        let whole_of = |tab: Tab| {
            let found = all.iter().find(|n| n.0 == tab);
            found.map_or(String::new(), |n| n.1.clone())
        };
        let mut to_show = Vec::new();
        for (path, leaf) in self.windows.dock.iter_leaves() {
            // The first time nothing has a place yet.
            let place = Some(leaf.rect().width()).filter(|w| w.is_finite() && *w > 1.0);
            let place = place.unwrap_or(ui.max_rect().width());
            let whole: Vec<String> = leaf.tabs().iter().map(|t| whole_of(*t)).collect();
            let widths: Vec<f32> = whole.iter().map(|n| width(n)).collect();
            let edges: f32 = leaf.tabs().iter().map(|t| around(*t)).sum();
            let most = widest(&widths, place - edges - 1.0);
            let taken = |most: f32| edges + widths.iter().map(|w| w.min(most)).sum::<f32>();
            let over = most.is_some_and(|m| taken(m) > place);
            names.too_many |= over;
            let mut end = 0.0;
            for (i, (tab, name)) in leaf.tabs().iter().zip(whole).enumerate() {
                let shown = most.map_or(name.clone(), |m| cut(&name, m, &width));
                let start = end;
                end += width(&shown) + around(*tab);
                if over && i == leaf.active.0 {
                    to_show.push((path, *tab, [start, end], place - ALL));
                }
                names.names.push((*tab, name, shown));
            }
        }
        self.bring_into_sight(ui, to_show);
        names
    }

    fn bring_into_sight(&mut self, ui: &Ui, active: Vec<(NodePath, Tab, [f32; 2], f32)>) {
        let id = ui.scope_id().with("tabs in front");
        let now: Vec<Tab> = active.iter().map(|a| a.1).collect();
        let before: Option<Vec<Tab>> = ui.data(|d| d.get_temp(id));
        for (path, tab, [start, end], room) in active {
            // Afterwards the user can scroll.
            if before.as_ref().is_some_and(|b| b.contains(&tab)) {
                continue;
            }
            if let Ok(leaf) = self.windows.dock.leaf_mut(path) {
                leaf.scroll = scrolled(leaf.scroll, [start, end], room);
            }
        }
        ui.data_mut(|d| d.insert_temp(id, now));
    }

    /// Shows the tab that was chosen in the list of all.
    pub(super) fn all_tabs_menu(&mut self, ui: &mut Ui, dock: &DockState<Tab>, names: &Names) {
        ui.set_min_width(220.0);
        let front: Vec<Tab> = dock
            .iter_leaves()
            .filter_map(|(_, leaf)| leaf.tabs().get(leaf.active.0).copied())
            .collect();
        for (tab, whole, _) in &names.names {
            if ui.radio(front.contains(tab), whole).clicked() {
                self.wanted_tab = Some(*tab);
                ui.close();
            }
        }
    }
}

/// Where the row of tabs has to be for this one to be seen.
fn scrolled(now: f32, [start, end]: [f32; 2], room: f32) -> f32 {
    now.min(room - end).max(-start).min(0.0)
}

/// Over the button at the end of each row: a mark for a list in place of a plus.
pub(super) fn mark_lists(ui: &Ui, dock: &DockState<Tab>) {
    let height = theme::dock_style(ui).tab_bar.height;
    for (_, leaf) in dock.iter_leaves() {
        let corner = leaf.rect().right_top();
        let at = corner + vec2(-ALL / 2.0, height / 2.0 - 1.0);
        let line = Stroke::new(1.6, theme::TEXT);
        let point = |x: f32, y: f32| -> Pos2 { pos2(at.x + x, at.y + y) };
        let middle = point(0.0, 2.5);
        ui.painter().line_segment([point(-5.0, -2.5), middle], line);
        ui.painter().line_segment([middle, point(5.0, -2.5)], line);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tabs_with_the_same_name_are_numbered() {
        let named = |all: &[(u64, &str)]| {
            let all: Vec<_> = all.iter().map(|n| (n.0, n.1.to_owned())).collect();
            told_apart(&all)
        };
        let names = named(&[
            (0, "Local Database"),
            (7, "MPR  A"),
            (3, "MPR  A"),
            (4, "MPR  B"),
        ]);
        // By their age, wherever they stand.
        assert_eq!(names, ["Local Database", "MPR  A (2)", "MPR  A", "MPR  B"]);
    }

    #[test]
    fn long_names_give_way_first() {
        assert_eq!(widest(&[100.0, 200.0], 300.0), None);
        assert_eq!(widest(&[100.0, 300.0, 400.0], 500.0), Some(200.0));
        let shown: f32 = [100.0_f32, 300.0, 400.0].iter().map(|w| w.min(200.0)).sum();
        assert_eq!(shown, 500.0);
        assert_eq!(widest(&[200.0; 10], 500.0), Some(LEAST));
    }

    #[test]
    fn a_cut_name_says_so_and_keeps_its_number() {
        let width = |t: &str| t.chars().count() as f32;
        let name = "Save as DICOM  Example, Shapes  6/1/2026 (2)";
        assert_eq!(cut(name, 99.0, &width), name);
        let short = cut(name, 30.0, &width);
        assert_eq!(short, "Save as DICOM  Example, S… (2)");
        let plain = cut("MPR  Example, Shapes", 12.0, &width);
        assert_eq!(plain, "MPR  Exampl…");
    }

    #[test]
    fn the_tab_in_front_is_brought_into_sight() {
        // It is right of what is seen, left of it, and in it.
        assert_eq!(scrolled(0.0, [900.0, 1000.0], 600.0), -400.0);
        assert_eq!(scrolled(-400.0, [100.0, 200.0], 600.0), -100.0);
        assert_eq!(scrolled(-50.0, [100.0, 200.0], 600.0), -50.0);
    }
}
