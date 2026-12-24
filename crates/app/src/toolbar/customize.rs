//! The sheet in which the user chooses what is in a toolbar.

use super::{Entry, Look, Place, SPACE, chosen, key_of};
use crate::theme;
use eframe::egui::{
    Align, Context, Id, Key, Layout, Modal, RichText, Role, ScrollArea, Ui, WidgetInfo, vec2,
};

pub const TITLE: &str = "Customize Toolbar\u{2026}";
pub const ICONS_AND_TEXT: &str = "Icon and Text";
pub const ICONS_ONLY: &str = "Icon Only";
const SPACE_NAME: &str = "Flexible Space";

pub fn id(name: &'static str) -> Id {
    Id::unique(("toolbar sheet", name))
}

/// The keys of what is there now, with the space.
pub(super) fn keys<T>(look: &Look, entries: &[Entry<T>]) -> Vec<String> {
    if let Some(items) = &look.items {
        let known = |k: &&String| entries.iter().any(|e| key_of(e) == *k);
        return items.iter().filter(known).cloned().collect();
    }
    let (shown, space) = chosen(look, entries);
    let shown = shown.iter().filter(|i| i.place != Place::Always);
    let mut keys: Vec<String> = shown.map(|i| i.key.to_owned()).collect();
    if entries.iter().any(|e| matches!(e, Entry::Space)) {
        keys.insert(space, SPACE.to_owned());
    }
    keys
}

fn name_of<T>(entry: &Entry<T>) -> &'static str {
    match entry {
        Entry::Item(item) => item.name,
        Entry::Space => SPACE_NAME,
    }
}

/// `names` when there can be words below the icons.
pub(super) fn sheet<T>(
    ctx: &Context,
    name: &'static str,
    look: &mut Look,
    entries: &[Entry<T>],
    names: bool,
) {
    if !ctx.data(|d| d.get_temp(id(name)).unwrap_or(false)) {
        return;
    }
    let shown = Modal::new(id(name)).show(ctx, |ui| {
        ui.set_width(380.0);
        ui.label(RichText::new("Customize Toolbar").size(15.0).strong());
        ui.label(
            RichText::new("Checked items are in the toolbar of all windows of this kind.")
                .color(theme::DIM),
        );
        ui.separator();
        let room = (ui.ctx().content_rect().height() - 220.0).clamp(120.0, 460.0);
        ScrollArea::vertical()
            .max_height(room)
            .show(ui, |ui| items(ui, look, entries));
        ui.separator();
        if names {
            ui.horizontal(|ui| {
                ui.label("Show");
                ui.radio_value(&mut look.icons_only, false, ICONS_AND_TEXT);
                ui.radio_value(&mut look.icons_only, true, ICONS_ONLY);
            });
        }
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if ui.button("Default Set").clicked() {
                *look = Look::default();
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.button("Done").clicked()
            })
            .inner
        })
        .inner
    });
    // Not `should_close`: the keys of the window behind must not get this one.
    let escape = ctx.input_mut(|i| i.consume_key(Default::default(), Key::Escape));
    if shown.inner || escape || shown.backdrop_response.clicked() {
        ctx.data_mut(|d| d.remove::<bool>(id(name)));
    }
}

fn items<T>(ui: &mut Ui, look: &mut Look, entries: &[Entry<T>]) {
    let mut keys = keys(look, entries);
    let before = keys.clone();
    let offered = |e: &&Entry<T>| match e {
        Entry::Item(item) => item.place != Place::Always,
        Entry::Space => true,
    };
    let find = |key: &String| entries.iter().find(|e| key_of(e) == key);
    let mut change = None;
    for (i, entry) in before.iter().filter_map(find).enumerate() {
        ui.horizontal(|ui| {
            let mut on = true;
            if ui.checkbox(&mut on, name_of(entry)).changed() {
                change = Some((i, None));
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let name = name_of(entry);
                let mut step = |ui: &mut Ui, text: &str, to: Option<usize>| {
                    ui.add_enabled_ui(to.is_some(), |ui| {
                        let button = eframe::egui::Button::new(text).min_size(vec2(56.0, 20.0));
                        let button = ui.add(button);
                        let enabled = ui.is_enabled();
                        button.widget_info(|| {
                            let name = format!("{name}: {text}");
                            WidgetInfo::labeled(Role::Button, enabled, name)
                        });
                        if button.clicked() {
                            change = to.map(|to| (i, Some(to)));
                        }
                    });
                };
                step(ui, "Right", Some(i + 1).filter(|n| *n < before.len()));
                step(ui, "Left", i.checked_sub(1));
            });
        });
    }
    match change {
        Some((i, None)) => drop(keys.remove(i)),
        Some((i, Some(to))) => keys.swap(i, to),
        None => {}
    }
    for entry in entries.iter().filter(offered) {
        let key = key_of(entry);
        if before.iter().any(|k| k == key) {
            continue;
        }
        let mut on = false;
        if ui.checkbox(&mut on, name_of(entry)).changed() {
            keys.push(key.to_owned());
        }
    }
    if keys != before {
        look.items = Some(keys);
    }
}
