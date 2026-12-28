//! Settings as a file, for another computer or to keep, and the usual settings again.
//!
//! Each single setting is named here, with the group that the user can take or leave. What is
//! not named is neither written nor read nor reset, so a new setting stays out until somebody
//! has decided about it. Other computers, printers, passwords, keys, and folders of this
//! computer are not named, and [`tests`] looks for them.

use super::Settings;
use crate::preferences::table::ENTRIES;
use crate::{keys, print};
use serde::Deserialize;
use serde_json::{Value, json};
use viewer_types::Window;

/// In each file, with the number of its form.
const MARK: &str = "viewer_settings";
const FORM: u64 = 1;
/// Of a file, in bytes.
pub const MOST: u64 = 4 << 20;
/// Of own filters and presets.
const MOST_OWN: usize = 200;
/// Letters of the own name for new ROIs.
const LONGEST_NAME: usize = 200;

/// What the user can take from a file, or reset, by itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Group {
    /// Each has a line in the window.
    Listed,
    /// These too, but they depend on the memory of this computer, so no file has them.
    Computer,
    /// Toolbars, columns and sizes.
    Look,
    Keys,
    /// Made by the user.
    Own,
}

use Group::*;

#[rustfmt::skip]
const FIELDS: &[(&str, Group, &str)] = &[
    ("program.graphics_memory_mb", Computer, ""),
    ("program.menu_bar", Listed, ""),
    ("program.length", Listed, ""),
    ("viewer.annotations", Listed, ""),
    ("viewer.hide_identity", Listed, ""),
    ("viewer.simple", Listed, ""),
    ("viewer.graphic_only", Listed, ""),
    ("viewer.sync_position", Listed, ""),
    ("viewer.sync_by", Listed, ""),
    ("viewer.scrolling.reversed", Listed, ""),
    ("viewer.scrolling.faster", Listed, ""),
    ("viewer.scrolling.round", Listed, ""),
    ("viewer.scrolling.next_series", Listed, ""),
    ("viewer.scrolling.next_projection", Listed, ""),
    ("viewer.scrolling.at_pointer", Listed, ""),
    ("viewer.sync_window", Listed, ""),
    ("viewer.sync_zoom", Listed, ""),
    ("viewer.pair_scroll", Listed, ""),
    ("viewer.pair_window", Listed, ""),
    ("viewer.pair_zoom", Listed, ""),
    ("viewer.reference_lines", Listed, ""),
    ("viewer.reference_ends", Listed, ""),
    ("viewer.overlays", Listed, ""),
    ("viewer.shutter", Listed, ""),
    ("viewer.smooth", Listed, ""),
    ("viewer.rois.shown", Listed, ""),
    ("viewer.rois.values", Listed, ""),
    ("viewer.rois.only_selected", Listed, ""),
    ("viewer.rois.letters", Listed, ""),
    ("viewer.rois.contours", Listed, ""),
    ("viewer.rois.names", Listed, ""),
    ("viewer.rois.name", Own, ""),
    ("viewer.rois.brush", Listed, ""),
    ("viewer.rois.color", Listed, ""),
    ("viewer.rois.color_in_turn", Listed, ""),
    ("viewer.rois.opacity", Listed, ""),
    ("viewer.rois.thickness", Listed, ""),
    ("viewer.rois.smooth", Listed, ""),
    ("viewer.rois.list", Listed, ""),
    ("viewer.rois.radius", Listed, ""),
    ("viewer.rois.radius_in_mm", Listed, ""),
    ("viewer.cine_rate", Listed, ""),
    ("viewer.mouse.left", Listed, ""),
    ("viewer.mouse.right", Listed, ""),
    ("viewer.pet.in_suv", Listed, ""),
    ("viewer.pet.from", Listed, ""),
    ("viewer.pet.to", Listed, ""),
    ("viewer.pet.alone", Listed, ""),
    ("viewer.pet.on_top", Listed, ""),
    ("viewer.pet.opacity", Listed, ""),
    ("viewer.pet.fixed_minimum", Listed, ""),
    ("viewer.pet.fuse", Listed, ""),
    ("viewer.scout", Listed, ""),
    ("viewer.use_voi_lut", Listed, ""),
    ("viewer.magnifier.factor", Listed, ""),
    ("viewer.magnifier.size", Listed, ""),
    ("viewer.dock", Look, "Tools below the images"),
    ("viewer.filters", Own, ""),
    ("viewer.own", Own, ""),
    ("viewer.protocols", Own, ""),
    ("browser.view", Listed, ""),
    ("browser.albums", Listed, ""),
    ("browser.panes.show_history", Listed, ""),
    ("browser.clean.older_than_days", Listed, ""),
    ("browser.clean.unopened_for_days", Listed, ""),
    ("browser.clean.free_gigabytes", Listed, ""),
    ("browser.clean.keep_commented", Listed, ""),
    ("browser.sounds_alike", Listed, ""),
    ("browser.comments.fields", Listed, ""),
    ("browser.comments.studies", Listed, ""),
    ("browser.comments.series", Listed, ""),
    ("browser.list_columns", Look, "Columns of the list of studies"),
    ("browser.sort", Look, "Order of the list of studies"),
    ("browser.descending", Look, "Order of the list of studies"),
    ("browser.rows", Listed, ""),
    ("browser.hide_names", Listed, ""),
    ("browser.panes.side", Look, "Sizes of the parts of the list window"),
    ("browser.panes.sources", Look, "Sizes of the parts of the list window"),
    ("browser.panes.activity", Look, "Sizes of the parts of the list window"),
    ("browser.panes.history", Look, "Sizes of the parts of the list window"),
    ("browser.panes.lower", Look, "Sizes of the parts of the list window"),
    ("browser.panes.matrix", Look, "Sizes of the parts of the list window"),
    ("browser.toolbar", Look, "Toolbar of the list of studies"),
    ("mpr.patient_axes", Listed, ""),
    ("mpr.arrangement", Listed, ""),
    ("mpr.mouse_position", Listed, ""),
    ("mpr.sync_zoom", Listed, ""),
    ("mpr.memory_mb", Computer, ""),
    ("mpr.toolbar", Look, "Toolbar of MPR windows"),
    ("mpr.curved_toolbar", Look, "Toolbar of curved MPR windows"),
    ("mpr.volume_toolbar", Look, "Toolbar of 3D windows"),
    ("mpr.editor_at_side", Look, "CLUT editor of 3D windows"),
    ("mpr.editor_height", Look, "CLUT editor of 3D windows"),
    ("volume3d.presets", Own, ""),
    ("volume3d.wheel", Listed, ""),
    ("volume3d.planes.three", Look, "Width of the planes in endoscopy windows"),
    ("volume3d.planes.large", Look, "Width of the planes in endoscopy windows"),
    ("print.rows", Listed, ""),
    ("print.columns", Listed, ""),
    ("print.landscape", Listed, ""),
    ("print.true_size", Listed, ""),
    ("print.text", Listed, ""),
    ("print.overlays", Listed, ""),
    ("print.paper", Listed, ""),
    ("report.measurements", Listed, ""),
    ("report.key_images", Listed, ""),
    ("report.names", Listed, ""),
    ("report.direct", Listed, ""),
    ("meta_data.toolbar", Look, "Toolbar of meta-data windows"),
    ("movie.format", Listed, ""),
    ("movie.height", Listed, ""),
    ("movie.text", Listed, ""),
    ("movie.overlays", Listed, ""),
    ("images.format", Listed, ""),
    ("images.height", Listed, ""),
    ("images.text", Listed, ""),
    ("images.overlays", Listed, ""),
    ("captures.height", Listed, ""),
    ("captures.text", Listed, ""),
    ("captures.overlays", Listed, ""),
    ("keys", Keys, ""),
];

/// The parts, for the user.
const PARTS: [(&str, &str); 12] = [
    ("program", "Program"),
    ("viewer", "Images and ROIs"),
    ("browser", "List of studies"),
    ("mpr", "MPR"),
    ("volume3d", "3D"),
    ("print", "Printing"),
    ("report", "Reports"),
    ("meta_data", "Meta-data"),
    ("movie", "Films"),
    ("images", "Pictures"),
    ("captures", "Pictures as DICOM"),
    ("keys", "Keyboard shortcuts"),
];

fn get<'a>(all: &'a Value, path: &str) -> Option<&'a Value> {
    path.split('.').try_fold(all, |at, name| at.get(name))
}

/// Makes the objects on the way.
fn set(all: &mut Value, path: &str, value: Value) {
    let mut at = all;
    for name in path.split('.') {
        if !at.is_object() {
            *at = json!({});
        }
        at = &mut at[name];
    }
    *at = value;
}

/// All or nothing.
fn strict(all: &Value) -> Option<Settings> {
    Settings::deserialize(all).ok()
}

/// What of all settings goes into a file.
fn for_others(all: &Value) -> Value {
    let mut some = json!({});
    for (path, group, _) in FIELDS {
        if let Some(value) = get(all, path).filter(|_| *group != Computer) {
            set(&mut some, path, value.clone());
        }
    }
    some
}

pub fn write(settings: &Settings) -> serde_json::Result<Vec<u8>> {
    let some = for_others(&serde_json::to_value(settings)?);
    serde_json::to_vec_pretty(&json!({
        MARK: FORM,
        "program_version": env!("CARGO_PKG_VERSION"),
        "settings": some,
    }))
}

#[derive(Debug, PartialEq)]
pub struct Read {
    /// As if everything of the file were taken.
    pub settings: Settings,
    /// For the user: parts with something that cannot be read and stays as it is.
    pub damaged: Vec<&'static str>,
}

/// The settings of the file, and those of `current` for what is not in it. May take a moment.
pub fn read(bytes: &[u8], current: &Settings) -> Result<Read, String> {
    if bytes.len() as u64 > MOST {
        return Err("The file is too large for settings.".into());
    }
    let file: Value =
        serde_json::from_slice(bytes).map_err(|_| "This is not a file with settings.")?;
    match file.get(MARK).and_then(Value::as_u64) {
        None => return Err("This is not a file with settings of this program.".into()),
        Some(n) if n > FORM => {
            return Err("This file was made by a newer version of the program.".into());
        }
        Some(_) => {}
    }
    let from = &file["settings"];
    let cannot = "There are no settings in this file that can be read.";
    let base = serde_json::to_value(current).map_err(|e| e.to_string())?;
    let wanted: Vec<_> = FIELDS
        .iter()
        .filter(|f| f.1 != Computer)
        .filter_map(|f| get(from, f.0).map(|v| (f.0, v)))
        .collect();
    let mut all = base.clone();
    for (path, value) in &wanted {
        set(&mut all, path, (*value).clone());
    }
    let (mut damaged, mut good) = (Vec::new(), wanted.len());
    let mut settings = strict(&all);
    if settings.is_none() {
        // One by one, to leave out as little as possible.
        all = base;
        for (path, value) in &wanted {
            let before = get(&all, path).cloned().unwrap_or_default();
            set(&mut all, path, (*value).clone());
            if strict(&all).is_none() {
                set(&mut all, path, before);
                good -= 1;
                let part = PARTS.iter().find(|p| path.split('.').next() == Some(p.0));
                damaged.extend(part.map(|p| p.1).filter(|p| !damaged.contains(p)));
            }
        }
        settings = strict(&all);
    }
    let mut settings = settings.filter(|_| good > 0).ok_or(cannot)?;
    tidy(&mut settings);
    settings.viewer.controls_hidden = current.viewer.controls_hidden;
    Ok(Read { settings, damaged })
}

/// `current` with these groups of `other`.
pub fn combine(current: &Settings, other: &Settings, groups: &[Group]) -> Settings {
    let values = serde_json::to_value(current).and_then(|a| Ok((a, serde_json::to_value(other)?)));
    let Ok((mut all, other)) = values else {
        return current.clone();
    };
    for (path, group, _) in FIELDS {
        if let Some(value) = get(&other, path).filter(|_| groups.contains(group)) {
            set(&mut all, path, value.clone());
        }
    }
    let mut new = strict(&all).unwrap_or_else(|| current.clone());
    // One switch for the user.
    new.mpr.text = new.viewer.annotations;
    // Of the window, and never saved.
    new.viewer.controls_hidden = current.viewer.controls_hidden;
    new
}

/// Brings what a file says into the limits of the program.
fn tidy(settings: &mut Settings) {
    let usual = Settings::default();
    for entry in ENTRIES {
        entry.tidy(settings, &usual);
    }
    let name = &mut settings.viewer.rois.name;
    *name = name.chars().take(LONGEST_NAME).collect();
    let panes = &mut settings.browser.panes;
    for size in [
        &mut panes.side,
        &mut panes.sources,
        &mut panes.activity,
        &mut panes.history,
        &mut panes.lower,
        &mut panes.matrix,
    ] {
        *size = size.clamp(0.0, 10_000.0);
    }
    settings.volume3d.planes.limit();
    settings.mpr.editor_height = settings.mpr.editor_height.clamp(0.0, 10_000.0);
    for column in &mut settings.browser.columns {
        column.width = column.width.clamp(0.0, 10_000.0);
    }
    if !print::printer::SIZES
        .iter()
        .any(|s| s.0 == settings.print.paper)
    {
        settings.print.paper = usual.print.paper;
    }
    settings.viewer.own = settings.viewer.own.checked();
    let filters = &mut settings.viewer.filters;
    filters.retain(|f| f.check().is_ok());
    filters.truncate(MOST_OWN);
    let presets = &mut settings.volume3d.presets;
    let any = Window {
        center: 0.0,
        width: 1.0,
    };
    presets.retain(|p| p.curve(any).is_some());
    presets.truncate(MOST_OWN);
    settings.keys.only_known();
}

/// What is different, a line for each, for the user.
pub fn changes(before: &Settings, after: &Settings, group: Group) -> Vec<String> {
    let mut lines = Vec::new();
    match group {
        Listed | Computer => {
            for entry in ENTRIES.iter().filter(|e| e.group() == Some(group)) {
                let (old, new) = (entry.value(before), entry.value(after));
                if old != new {
                    let section = entry.section.name();
                    lines.push(format!("{section}, {}: {new} instead of {old}", entry.name));
                }
            }
        }
        Look => {
            let all = [before, after].map(|s| serde_json::to_value(s).unwrap_or_default());
            for (path, _, name) in FIELDS.iter().filter(|f| f.1 == Look) {
                if get(&all[0], path) != get(&all[1], path) && !lines.iter().any(|l| l == name) {
                    lines.push((*name).to_owned());
                }
            }
        }
        Keys => {
            let text = |s: &Settings, action| {
                let keys = s.keys.keys(action);
                let keys: Vec<String> = keys.iter().map(ToString::to_string).collect();
                match keys.is_empty() {
                    true => "none".to_owned(),
                    false => keys.join(" or "),
                }
            };
            for action in keys::actions() {
                let (old, new) = (text(before, action), text(after, action));
                if old != new {
                    lines.push(format!("{}: {new} instead of {old}", action.name));
                }
            }
        }
        Own => {
            let (a, b) = (&before.viewer, &after.viewer);
            let mut line = |name: &str, differs: bool, old: usize, new: usize| {
                if differs {
                    lines.push(format!("{name}: {new} instead of {old}"));
                }
            };
            let (x, y) = (&a.own, &b.own);
            let (n, m) = (x.colors.len(), y.colors.len());
            line("Own colour tables", x.colors != y.colors, n, m);
            let (n, m) = (x.opacities.len(), y.opacities.len());
            line("Own opacity tables", x.opacities != y.opacities, n, m);
            let (n, m) = (x.windows.len(), y.windows.len());
            line("Own window presets", x.windows != y.windows, n, m);
            let (n, m) = (a.filters.len(), b.filters.len());
            line("Own filters", a.filters != b.filters, n, m);
            let (n, m) = (a.protocols.0.len(), b.protocols.0.len());
            line("Hanging protocols", a.protocols != b.protocols, n, m);
            let (p, q) = (&before.volume3d.presets, &after.volume3d.presets);
            line("Own 3D presets", p != q, p.len(), q.len());
            if a.rois.name != b.rois.name {
                lines.push(format!("Name of new ROIs: \"{}\"", b.rois.name));
            }
            if x.texts != y.texts {
                lines.push("Texts in the corners of the images, and their places".into());
            }
        }
    }
    lines
}

#[cfg(test)]
mod tests;
