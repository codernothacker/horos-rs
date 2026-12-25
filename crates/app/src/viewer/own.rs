//! What the user makes: the 8-bit CLUT editor, the opacity table editor, own windows, and the
//! places of the texts. Each is a card at the right, like the other panels.

use super::menu::entry;
use super::settings::{Annotations, Settings};
use super::tools::{head, word};
use super::{Content, StudyView, ViewContext, ViewRequest};
use crate::look::widgets::segment;
use crate::look::{DIM, search};
use crate::theme;
use eframe::egui::{
    self, Color32, ComboBox, DragValue, Pos2, Rect, Role, Sense, Stroke, TextEdit, Ui, WidgetInfo,
    pos2, vec2,
};
use std::io::Read;
use std::path::Path;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use viewer_engine::{
    AnnotationField, AnnotationLayout, Clut, ColorStop, Command, LONGEST_NAME, MOST_OWN, Own,
    OwnColorTable, OwnOpacityTable, OwnWindow, PixelUnit, clean_name, color_table,
    find_opacity_table, opacity_table, opacity_tables, own_color_tables, usual_presets,
};
use viewer_migrate::{LARGEST_TABLES, Tables};
use viewer_types::Window;

const WIDTH: f32 = 330.0;
const HEIGHT: f32 = 30.0;
/// More stops than this cannot be told apart in the editor.
const MANY_STOPS: usize = 24;
/// Where the texts can be. The middle of the edges has the letters for the sides.
const CORNERS: [&str; 4] = ["Top left", "Top right", "Bottom left", "Bottom right"];
const HIDDEN: &str = "Not shown";

/// The card that is open.
pub(super) enum Editing {
    Colors(Colors),
    Opacity(Opacity),
    Windows(NewWindow),
    Texts {
        /// For one modality, or for all without own places.
        only: bool,
    },
    /// What became of a file.
    Read(Result<String, String>),
}

pub(super) struct Colors {
    table: OwnColorTable,
    /// The name that it has among the own ones.
    was: Option<String>,
    chosen: usize,
    trouble: Option<String>,
}

pub(super) struct Opacity {
    table: OwnOpacityTable,
    was: Option<String>,
    chosen: usize,
    trouble: Option<String>,
}

pub(super) struct NewWindow {
    name: String,
    /// In the unit that is shown.
    level: f64,
    width: f64,
    trouble: Option<String>,
}

type Answer = Result<Option<(String, Tables)>, String>;

/// Says nothing when all is well.
pub(super) fn write_table(path: &Path, text: &str) -> Answer {
    let written = std::fs::write(path, text);
    written.map_err(|e| format!("The colour table was not saved: {e}."))?;
    Ok(None)
}

/// A file on its way.
pub(super) struct Reading(Receiver<Answer>);

/// The own tables have changed: they are kept, and used in all windows.
fn keep(settings: &mut Settings, change: impl FnOnce(&mut Own)) {
    let own = &mut settings.own;
    change(own);
    *own = own.checked();
    own.install();
}

/// Writes the settings if something was changed with [`keep`].
fn save_changed(cx: &mut ViewContext, act: impl FnOnce(&mut ViewContext)) {
    let before = viewer_engine::own();
    act(cx);
    if !Arc::ptr_eq(&before, &viewer_engine::own()) {
        cx.requests.push(ViewRequest::SaveSettings);
    }
}

fn free_name(name: &str, taken: impl Fn(&str) -> bool) -> String {
    let name = match clean_name(name) {
        none if none.is_empty() => "Table".to_owned(),
        name => name,
    };
    if !taken(&name) {
        return name;
    }
    let short: String = name.chars().take(LONGEST_NAME - 5).collect();
    let mut all = (2..10_000).map(|n| format!("{} {n}", short.trim_end()));
    all.find(|n| !taken(n)).unwrap_or(name)
}

/// Takes over what is not there yet, and says how much that was. Nothing is replaced: a table
/// whose name is taken gets another one.
pub(super) fn take_over(own: &mut Own, name: &str, found: Tables) -> String {
    let (mut colors, mut opacities, mut windows) = (0, 0, 0);
    let mut left = found.refused;
    let Tables {
        colors: tables,
        opacities: tables_of_opacity,
        windows: all_windows,
        ..
    } = found;
    for (name, table) in tables {
        let same = |t: &OwnColorTable| t.name == clean_name(&name) && t.colors() == table;
        if own.colors.iter().any(same) {
            continue;
        }
        let mut made = OwnColorTable::of("", &table, 0);
        made.name = free_name(&name, |n| {
            let named = OwnColorTable {
                name: n.into(),
                ..OwnColorTable::new()
            };
            named.check().is_err() || own.colors.iter().any(|t| t.name == n)
        });
        if own.colors.len() < MOST_OWN && made.check().is_ok() {
            own.colors.push(made);
            colors += 1;
        } else {
            left += 1;
        }
    }
    for (name, points) in tables_of_opacity {
        let mut made = OwnOpacityTable {
            name: clean_name(&name),
            points,
        };
        let near = |a: &[u8; 256], b: &[u8; 256]| a.iter().zip(b).all(|(a, b)| a.abs_diff(*b) < 2);
        let there = find_opacity_table(&made.name).and_then(opacity_table);
        let own_one = own.opacities.contains(&made);
        // Every copy of the settings has those that the program has, too.
        if own_one || there.is_some_and(|t| near(t.1, &made.table())) {
            continue;
        }
        made.name = free_name(&name, |n| {
            find_opacity_table(n).is_some() || own.opacities.iter().any(|t| t.name == n)
        });
        if own.opacities.len() < MOST_OWN && made.check().is_ok() {
            own.opacities.push(made);
            opacities += 1;
        } else {
            left += 1;
        }
    }
    for (name, [center, width]) in all_windows {
        // Horos does not say what they are for. Its own ones, and nearly all of others, are for
        // Hounsfield units.
        let window = Window { center, width };
        let made = OwnWindow::new(
            &clean_name(&name),
            "CT",
            &PixelUnit::Hounsfield,
            None,
            window,
        );
        let usual = usual_presets("CT", None);
        if own.windows.contains(&made) || usual.iter().any(|p| p.window() == window) {
            continue;
        }
        if own.windows.len() < MOST_OWN && made.check().is_ok() {
            own.windows.push(made);
            windows += 1;
        } else {
            left += 1;
        }
    }
    let mut parts = Vec::new();
    for (n, one, many) in [
        (colors, "colour table", "colour tables"),
        (opacities, "opacity table", "opacity tables"),
        (windows, "window for CT", "windows for CT"),
    ] {
        match n {
            0 => {}
            1 => parts.push(format!("1 {one}")),
            n => parts.push(format!("{n} {many}")),
        }
    }
    let mut text = match parts.is_empty() {
        true => format!("Nothing new is in \u{201c}{name}\u{201d}."),
        false => format!("From \u{201c}{name}\u{201d}: {}.", parts.join(", ")),
    };
    if left > 0 {
        text += &format!(" {left} could not be used.");
    }
    text
}

/// What [`viewer_migrate::read_tables`] finds in a file.
fn read(path: &Path) -> Answer {
    let name = path.file_stem().unwrap_or_default().to_string_lossy();
    let name = clean_name(&name);
    let mut bytes = Vec::new();
    let file = std::fs::File::open(path).map_err(|e| format!("It cannot be read: {}", e.kind()))?;
    let read = file.take(LARGEST_TABLES + 1).read_to_end(&mut bytes);
    read.map_err(|e| format!("It cannot be read: {}", e.kind()))?;
    let found = viewer_migrate::read_tables(&bytes, &name);
    let found = found.ok_or("This is no file with tables of Horos.")?;
    Ok(Some((name, found)))
}

impl StudyView {
    /// Room for one card only where the window is narrow.
    pub(super) fn edit(&mut self, what: Editing) {
        self.tools.make_room();
        self.tools.own = Some(what);
    }

    /// The 8-bit CLUT editor with the table of the active image.
    pub fn edit_colors(&mut self) {
        let now = self.active().map(|c| c.viewport.state().clut.clone());
        let name = match &now {
            Some(Clut::Named(name)) => Some(name.as_str()),
            _ => None,
        };
        let own = viewer_engine::own();
        let own = own.colors.iter().find(|t| Some(t.name.as_str()) == name);
        let editor = match (own, name.and_then(color_table)) {
            (Some(own), _) => Colors {
                table: own.clone(),
                was: Some(own.name.clone()),
                chosen: 0,
                trouble: None,
            },
            // One of the program is the start of an own one.
            (None, Some(table)) => {
                let colors = table.map(|[r, g, b, _]| [r, g, b]);
                Colors {
                    table: fewer(&colors),
                    was: None,
                    chosen: 0,
                    trouble: None,
                }
            }
            _ => Colors {
                table: OwnColorTable::new(),
                was: None,
                chosen: 0,
                trouble: None,
            },
        };
        self.edit(Editing::Colors(editor));
    }

    pub fn edit_opacity(&mut self) {
        let look = self.active().and_then(Content::over);
        let name = look.and_then(|o| o.look.as_ref()?.opacity_name());
        let own = viewer_engine::own();
        let own = own.opacities.iter().find(|t| Some(t.name.as_str()) == name);
        let was = own.map(|t| t.name.clone());
        let table = own.cloned().unwrap_or_else(|| {
            let known = name.and_then(find_opacity_table).and_then(opacity_table);
            let at = |i: u8| match known {
                Some((_, table)) => f32::from(table[usize::from(i)]) / 255.0,
                None => f32::from(i) / 255.0,
            };
            // Enough of a curve to change it.
            let steps: &[u8] = match known {
                Some(_) => &[0, 16, 32, 64, 96, 128, 160, 192, 224, 255],
                None => &[0, 255],
            };
            OwnOpacityTable {
                name: String::new(),
                points: steps.iter().map(|i| [f32::from(*i), at(*i)]).collect(),
            }
        });
        self.edit(Editing::Opacity(Opacity {
            table,
            was,
            chosen: 0,
            trouble: None,
        }));
    }

    /// The window of the active image, to give it a name.
    pub fn add_window(&mut self) {
        let unit = self.window_unit();
        let now = self.active().and_then(|c| c.viewport.windowing());
        let now = now.map(|w| w.window);
        let [level, width] = now.map_or([0.0, 1.0], |w| [w.center, w.width]);
        self.edit(Editing::Windows(NewWindow {
            name: String::new(),
            level: level * unit.factor,
            width: width * unit.factor,
            trouble: None,
        }));
    }

    pub fn edit_texts(&mut self) {
        let modality = self.active().map(|c| c.row.modality.clone());
        let own = viewer_engine::own();
        let only = modality.is_some_and(|m| own.texts.by_modality.contains_key(&m));
        self.edit(Editing::Texts { only });
    }

    pub fn close_editors(&mut self) {
        self.tools.own = None;
    }

    // Entries of menus

    /// Below the colour tables of the program.
    pub(super) fn own_colour_entries(&mut self, ui: &mut Ui) {
        ui.separator();
        if entry(ui, "8-bit CLUT Editor\u{2026}", "") {
            self.edit_colors();
            ui.close();
        }
        if entry(ui, "Import Tables of Horos\u{2026}", "") {
            self.tools.wants_file = true;
            ui.close();
        }
    }

    pub(super) fn opacity_entries(&mut self, ui: &mut Ui) {
        let look = self.active().and_then(Content::over);
        let on = look.is_some_and(|o| o.look.is_some());
        ui.add_enabled_ui(on, |ui| {
            search::sub(ui, "Opacity", |ui| {
                let look = self.active_mut().and_then(Content::over_mut);
                if let Some(look) = look.and_then(|o| o.look.as_mut()) {
                    let now = look.opacity_name();
                    let linear = look.by_value && now.is_none();
                    if ui.radio(linear, "Linear Table").clicked() {
                        look.by_value = true;
                        look.set_opacity_table(None);
                    }
                    for (_, name) in opacity_tables() {
                        if ui.radio(now == Some(name), name).clicked() {
                            look.set_opacity_table(Some(name));
                        }
                    }
                }
                ui.separator();
                if entry(ui, "Opacity Table Editor\u{2026}", "") {
                    self.edit_opacity();
                    ui.close();
                }
            });
        });
    }

    // Files

    fn pick_file(&mut self, cx: &ViewContext) {
        // Made on this thread, as macOS demands, and awaited on another one.
        let dialog = rfd::AsyncFileDialog::new()
            .set_title("A CLUT file, or a copy of the settings of Horos")
            .add_filter("Property list", &["plist"])
            .pick_file();
        let (send, found) = channel();
        let started = cx.services.tasks.detached("own-tables", move |bus| {
            let picked = pollster::block_on(dialog);
            let answer = picked.map_or(Ok(None), |f| read(f.path()));
            // Nobody waits for it when the study is closed.
            let _ = send.send(answer);
            bus.ctx().request_repaint();
        });
        match started {
            Ok(()) => self.tools.reading = Some(Reading(found)),
            Err(why) => self.edit(Editing::Read(Err(why))),
        }
    }

    /// For the dialog, the tests and `--flow`.
    pub fn read_tables(&mut self, path: &Path, settings: &mut Settings) {
        self.take_tables(read(path), settings);
    }

    fn take_tables(&mut self, answer: Answer, settings: &mut Settings) {
        let said = match answer {
            Ok(None) => return,
            Err(why) => Err(why),
            Ok(Some((name, found))) => {
                let mut text = String::new();
                keep(settings, |own| text = take_over(own, &name, found));
                Ok(text)
            }
        };
        self.edit(Editing::Read(said));
    }

    fn save_colors(table: &OwnColorTable, cx: &ViewContext) -> Result<Reading, String> {
        let dialog = rfd::AsyncFileDialog::new()
            .set_title("Save the colour table for Horos")
            .add_filter("Property list", &["plist"])
            .set_file_name(format!("{}.plist", file_name(&table.name)))
            .save_file();
        let text = viewer_migrate::write_color_table(&table.colors());
        let (send, found) = channel();
        let started = cx.services.tasks.detached("own-tables", move |bus| {
            // The system asks before a file is replaced.
            let answer = match pollster::block_on(dialog) {
                Some(file) => write_table(file.path(), &text),
                None => Ok(None),
            };
            // Nobody waits for it when the study is closed.
            let _ = send.send(answer);
            bus.ctx().request_repaint();
        });
        started.map(|()| Reading(found))
    }

    /// Once in each frame.
    pub(super) fn own_logic(&mut self, cx: &mut ViewContext) {
        if std::mem::take(&mut self.tools.wants_file) && self.tools.reading.is_none() {
            self.pick_file(cx);
        }
        let answer = match &self.tools.reading {
            Some(Reading(found)) => match found.try_recv() {
                Err(TryRecvError::Empty) => return,
                Ok(answer) => answer,
                Err(TryRecvError::Disconnected) => Ok(None),
            },
            None => return,
        };
        self.tools.reading = None;
        save_changed(cx, |cx| self.take_tables(answer, cx.settings));
    }

    // Cards

    pub(super) fn own_card(&mut self, ui: &mut Ui, cx: &mut ViewContext) {
        save_changed(cx, |cx| self.own_editor(ui, cx));
    }

    fn own_editor(&mut self, ui: &mut Ui, cx: &mut ViewContext) {
        let Some(mut editing) = self.tools.own.take() else {
            return;
        };
        ui.set_width(WIDTH);
        let mut open = true;
        match &mut editing {
            Editing::Colors(editor) => {
                head(ui, "8-bit CLUT Editor", &mut open);
                self.colors_card(ui, editor, cx);
            }
            Editing::Opacity(editor) => {
                head(ui, "Opacity Table", &mut open);
                self.opacity_card(ui, editor, cx);
            }
            Editing::Windows(new) => {
                head(ui, "Own WL/WW", &mut open);
                self.windows_card(ui, new, cx);
            }
            Editing::Texts { only } => {
                head(ui, "Texts on the Images", &mut open);
                self.texts_card(ui, only, cx);
            }
            Editing::Read(said) => {
                head(ui, "Tables of Horos", &mut open);
                match said {
                    Ok(text) => ui.label(text.as_str()),
                    Err(why) => ui.colored_label(theme::ERROR, why.as_str()),
                };
            }
        }
        if open && self.tools.own.is_none() {
            self.tools.own = Some(editing);
        }
    }

    /// Tables of the same name in fusions are the new ones.
    fn renew_looks(&mut self) {
        for tile in &mut self.tiles {
            let over = tile.content_mut().and_then(Content::over_mut);
            if let Some(look) = over.and_then(|o| o.look.as_mut()) {
                look.renew();
            }
        }
    }

    fn colors_card(&mut self, ui: &mut Ui, editor: &mut Colors, cx: &mut ViewContext) {
        name_field(ui, &mut editor.table.name, "Name of the table");
        ui.add_space(2.0);
        stops_strip(ui, editor);
        let stops = &mut editor.table.stops;
        let last = stops.len() - 1;
        editor.chosen = editor.chosen.min(last);
        let chosen = editor.chosen;
        ui.horizontal(|ui| {
            let least = chosen.checked_sub(1).map_or(0, |i| stops[i].at + 1);
            let most = stops.get(chosen + 1).map_or(255, |s| s.at - 1);
            let stop = &mut stops[chosen];
            ui.label(format!("Colour {} of {}", chosen + 1, last + 1));
            let place = DragValue::new(&mut stop.at).range(least..=most).speed(0.5);
            ui.add(place)
                .on_hover_text("Its step in the table, from 0 to 255");
            ui.color_edit_button_srgb(&mut stop.color)
                .on_hover_text("Its colour");
            for (channel, name) in stop.color.iter_mut().zip(["Red", "Green", "Blue"]) {
                ui.add(DragValue::new(channel).speed(1.0))
                    .on_hover_text(name);
            }
        });
        ui.horizontal(|ui| {
            for (words, hint, to) in [
                (
                    "Before",
                    "The colour before this one",
                    chosen.checked_sub(1),
                ),
                (
                    "Next",
                    "The next colour",
                    Some(chosen + 1).filter(|i| *i <= last),
                ),
            ] {
                ui.add_enabled_ui(to.is_some(), |ui| {
                    if word(ui, HEIGHT, words, hint).clicked()
                        && let Some(to) = to
                    {
                        editor.chosen = to;
                    }
                });
            }
            ui.add_enabled_ui(last > 1, |ui| {
                if word(ui, HEIGHT, "Remove colour", "This colour is taken away").clicked() {
                    stops.remove(chosen);
                    editor.chosen = chosen.saturating_sub(1);
                }
            });
        });
        ui.horizontal(|ui| {
            if word(
                ui,
                HEIGHT,
                "Turn around",
                "The first colour becomes the last",
            )
            .clicked()
            {
                let stops = &mut editor.table.stops;
                stops.reverse();
                stops.iter_mut().for_each(|s| s.at = 255 - s.at);
            }
            ui.add_enabled_ui(editor.table.stops.len() > MANY_STOPS, |ui| {
                let hint = "As few colours as show nearly the same table";
                if word(ui, HEIGHT, "Fewer colours", hint).clicked() {
                    let name = std::mem::take(&mut editor.table.name);
                    editor.table = fewer(&editor.table.colors());
                    editor.table.name = name;
                    editor.chosen = 0;
                }
            });
        });
        ui.colored_label(DIM, "Click into the colours for one more");
        ui.add_space(4.0);
        let own = &cx.settings.own.colors;
        let is_own = own.iter().any(|t| Some(&t.name) == editor.was.as_ref());
        let (mut save, mut remove, mut import) = (false, false, false);
        ui.horizontal(|ui| {
            save = word(ui, HEIGHT, "Save", "Among the own tables, and on the image").clicked();
            ui.add_enabled_ui(is_own, |ui| {
                remove = word(ui, HEIGHT, "Remove", "This own table is deleted").clicked();
            });
            import = word(ui, HEIGHT, "Import\u{2026}", "Tables of Horos from a file").clicked();
            let hint = "Export to a file that Horos can read";
            if word(ui, HEIGHT, "Export\u{2026}", hint).clicked() {
                match Self::save_colors(&editor.table, cx) {
                    Ok(saving) => self.tools.reading = Some(saving),
                    Err(why) => editor.trouble = Some(why),
                }
            }
        });
        if save {
            editor.table.name = clean_name(&editor.table.name);
            editor.trouble = self.keep_colors(&editor.table, cx.settings).err();
            if editor.trouble.is_none() {
                editor.was = Some(editor.table.name.clone());
            }
        }
        if remove && let Some(name) = editor.was.take() {
            keep(cx.settings, |own| own.colors.retain(|t| t.name != name));
            for content in self.tiles.iter_mut().filter_map(super::Tile::content_mut) {
                if content.viewport.state().clut == Clut::Named(name.clone()) {
                    content.apply(Command::SetClut(Clut::Gray));
                }
            }
        }
        self.tools.wants_file |= import;
        said(ui, editor.trouble.as_deref());
    }

    /// Among the own ones, in place of one with this name, and on the active image.
    pub fn keep_colors(
        &mut self,
        table: &OwnColorTable,
        settings: &mut Settings,
    ) -> Result<(), String> {
        table.check()?;
        let all = &settings.own.colors;
        if all.len() >= MOST_OWN && !all.iter().any(|t| t.name == table.name) {
            return Err(format!("There are {MOST_OWN} tables already."));
        }
        keep(settings, |own| {
            match own.colors.iter_mut().find(|t| t.name == table.name) {
                Some(old) => *old = table.clone(),
                None => own.colors.push(table.clone()),
            }
        });
        self.renew_looks();
        self.apply(Command::SetClut(Clut::Named(table.name.clone())));
        Ok(())
    }

    fn opacity_card(&mut self, ui: &mut Ui, editor: &mut Opacity, cx: &mut ViewContext) {
        name_field(ui, &mut editor.table.name, "Name of the table");
        let on_top = self.active().and_then(Content::over);
        let look = on_top.and_then(|o| o.look.as_ref());
        points_field(ui, editor, look.map(|l| l.clut));
        let points = &mut editor.table.points;
        editor.chosen = editor.chosen.min(points.len() - 1);
        let chosen = editor.chosen;
        ui.horizontal(|ui| {
            let least = chosen.checked_sub(1).map_or(0.0, |i| points[i][0] + 1.0);
            let most = points.get(chosen + 1).map_or(255.0, |p| p[0] - 1.0);
            ui.label(format!("Point {} of {}", chosen + 1, points.len()));
            let [step, opacity] = &mut points[chosen];
            let step = DragValue::new(step).range(least..=most).max_decimals(0);
            ui.add(step)
                .on_hover_text("Its step of the colour table, from 0 to 255");
            let mut percent = f64::from(*opacity) * 100.0;
            let field = DragValue::new(&mut percent)
                .range(0.0..=100.0)
                .max_decimals(1)
                .suffix(" %");
            if ui.add(field).on_hover_text("Its opacity").changed() {
                *opacity = (percent / 100.0) as f32;
            }
            ui.add_enabled_ui(points.len() > 1, |ui| {
                if word(ui, HEIGHT, "Remove point", "This point is taken away").clicked() {
                    points.remove(chosen);
                    editor.chosen = chosen.saturating_sub(1);
                }
            });
        });
        ui.colored_label(
            DIM,
            "Click for one more point. The lowest step stays transparent.",
        );
        ui.add_space(4.0);
        let own = &cx.settings.own.opacities;
        let is_own = own.iter().any(|t| Some(&t.name) == editor.was.as_ref());
        let (mut save, mut remove) = (false, false);
        ui.horizontal(|ui| {
            let hint = "Among the own tables, and for the series on top";
            save = word(ui, HEIGHT, "Save", hint).clicked();
            ui.add_enabled_ui(is_own, |ui| {
                remove = word(ui, HEIGHT, "Remove", "This own table is deleted").clicked();
            });
            let hint = "Tables of Horos from a file";
            self.tools.wants_file |= word(ui, HEIGHT, "Import\u{2026}", hint).clicked();
        });
        if save {
            editor.table.name = clean_name(&editor.table.name);
            editor.trouble = self.keep_opacity(&editor.table, cx.settings).err();
            if editor.trouble.is_none() {
                editor.was = Some(editor.table.name.clone());
            }
        }
        if remove && let Some(name) = editor.was.take() {
            keep(cx.settings, |own| own.opacities.retain(|t| t.name != name));
            for tile in &mut self.tiles {
                let over = tile.content_mut().and_then(Content::over_mut);
                if let Some(look) = over.and_then(|o| o.look.as_mut())
                    && look.opacity_name() == Some(name.as_str())
                {
                    look.set_opacity_table(None);
                }
            }
        }
        said(ui, editor.trouble.as_deref());
    }

    /// Among the own ones, and for the series on top of the active image.
    pub fn keep_opacity(
        &mut self,
        table: &OwnOpacityTable,
        settings: &mut Settings,
    ) -> Result<(), String> {
        table.check()?;
        let all = &settings.own.opacities;
        if all.len() >= MOST_OWN && !all.iter().any(|t| t.name == table.name) {
            return Err(format!("There are {MOST_OWN} tables already."));
        }
        keep(settings, |own| {
            match own.opacities.iter_mut().find(|t| t.name == table.name) {
                Some(old) => *old = table.clone(),
                None => own.opacities.push(table.clone()),
            }
        });
        self.renew_looks();
        let over = self.active_mut().and_then(Content::over_mut);
        if let Some(look) = over.and_then(|o| o.look.as_mut()) {
            look.set_opacity_table(Some(&table.name));
        }
        Ok(())
    }

    fn windows_card(&mut self, ui: &mut Ui, new: &mut NewWindow, cx: &mut ViewContext) {
        let unit = self.window_unit();
        let header = self.active().and_then(Content::shown);
        let header = header.map(|(_, f)| Arc::clone(&f.header));
        let header = header.filter(|h| !h.color);
        let modality = self.active().map(|c| c.row.modality.clone());
        if let (Some(header), Some(modality)) = (&header, &modality) {
            let words = match unit.name.as_str() {
                "" => header.unit.label(),
                name => name,
            };
            let words = match words {
                "" => format!("For {modality}, values without a unit"),
                words => format!("For {modality} in {words}"),
            };
            ui.colored_label(DIM, words);
            name_field(ui, &mut new.name, "Name of the window");
            let mut add = false;
            ui.horizontal(|ui| {
                let speed = (new.width / 200.0).max(0.001);
                for (value, name) in [(&mut new.level, "WL"), (&mut new.width, "WW")] {
                    let field = DragValue::new(value).speed(speed).max_decimals(3);
                    ui.add(field.prefix(format!("{name} ")));
                }
            });
            ui.horizontal(|ui| {
                let hint = "Add this window to the menu for these images";
                add = word(ui, HEIGHT, "Add", hint).clicked();
                let hint = "Take the numbers of the image";
                if word(ui, HEIGHT, "Current WL/WW", hint).clicked()
                    && let Some(now) = self.active().and_then(|c| c.viewport.windowing())
                {
                    new.level = now.window.center * unit.factor;
                    new.width = now.window.width * unit.factor;
                }
            });
            if add {
                let window = Window {
                    center: new.level / unit.factor,
                    width: new.width / unit.factor,
                };
                let made = OwnWindow::new(
                    &clean_name(&new.name),
                    modality,
                    &header.unit,
                    header.suv_factor,
                    window,
                );
                new.trouble = self.keep_window(made, window, cx.settings).err();
                if new.trouble.is_none() {
                    new.name.clear();
                }
            }
        } else {
            ui.colored_label(DIM, "Only for grey images");
        }
        said(ui, new.trouble.as_deref());
        ui.separator();
        if cx.settings.own.windows.is_empty() {
            ui.colored_label(DIM, "There are no own windows yet");
        }
        let mut remove = None;
        for (i, w) in cx.settings.own.windows.iter().enumerate() {
            ui.horizontal(|ui| {
                left_label(ui, 110.0, &w.name);
                let numbers = format!("{} / {} {}", short(w.center), short(w.width), w.unit);
                ui.colored_label(DIM, format!("{}  {}", w.modality, numbers.trim_end()));
                let right = egui::Layout::right_to_left(egui::Align::Center);
                ui.with_layout(right, |ui| {
                    let hint = format!("The window {} is deleted", w.name);
                    if word(ui, HEIGHT, "Remove", &hint).clicked() {
                        remove = Some(i);
                    }
                });
            });
        }
        if let Some(i) = remove {
            keep(cx.settings, |own| drop(own.windows.remove(i)));
        }
    }

    /// In place of one with the same name for the same images.
    pub fn keep_window(
        &mut self,
        made: OwnWindow,
        window: Window,
        settings: &mut Settings,
    ) -> Result<(), String> {
        made.check()?;
        let same = |w: &OwnWindow| {
            (&w.name, &w.modality, &w.unit) == (&made.name, &made.modality, &made.unit)
        };
        let all = &settings.own.windows;
        if all.len() >= MOST_OWN && !all.iter().any(same) {
            return Err(format!("There are {MOST_OWN} windows already."));
        }
        let place = all.iter().position(same);
        keep(settings, |own| match place {
            Some(i) => own.windows[i] = made,
            None => own.windows.push(made),
        });
        self.apply(Command::SetWindowValues(window));
        Ok(())
    }

    fn texts_card(&mut self, ui: &mut Ui, only: &mut bool, cx: &mut ViewContext) {
        let modality = self.active().map(|c| c.row.modality.clone());
        let modality = modality.filter(|m| !m.is_empty());
        let level = cx.settings.level();
        if !matches!(level, Annotations::Full | Annotations::Basic) {
            ui.colored_label(theme::WARN, "The images do not show all texts now.");
            let hint = "Full (Patient Name)";
            if word(ui, HEIGHT, "Show all texts", hint).clicked() {
                cx.settings.set_level(Annotations::Full);
                cx.requests.push(ViewRequest::SaveSettings);
            }
        }
        *only &= modality.is_some();
        let before = *only;
        ui.horizontal(|ui| {
            if segment(ui, HEIGHT, "All modalities", !*only).clicked() {
                *only = false;
            }
            if let Some(m) = &modality
                && segment(ui, HEIGHT, &format!("Only {m}"), *only).clicked()
            {
                *only = true;
            }
        });
        let of = modality.as_deref().filter(|_| *only);
        let texts = &cx.settings.own.texts;
        let old = match of {
            Some(_) => texts.layout(of),
            None => texts.all.clone().unwrap_or_default(),
        };
        let mut layout = old.clone();
        if of.is_none()
            && modality
                .as_ref()
                .is_some_and(|m| texts.by_modality.contains_key(m))
        {
            ui.colored_label(DIM, "These images have places of their own.");
        }
        fields(ui, &mut layout);
        let mut usual = false;
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            let (words, hint) = match of {
                Some(_) => ("As for all modalities", "Without places of their own"),
                None => ("As in Horos", "The usual places"),
            };
            usual = word(ui, HEIGHT, words, hint).clicked();
        });
        ui.colored_label(
            DIM,
            "The name of the patient, the numbers of the image, the window and what is said about \
             the values can be moved, but not taken away. Printed images and movies follow. Warnings, the letters of the sides and the scale \
             are always there.",
        );
        if usual {
            let of = of.map(str::to_owned);
            keep(cx.settings, |own| match &of {
                Some(m) => drop(own.texts.by_modality.remove(m)),
                None => own.texts.all = None,
            });
            *only = false;
        } else if layout != old || (*only && !before) {
            let of = of.map(str::to_owned);
            Self::keep_texts(of.as_deref(), layout, cx.settings);
        }
    }

    /// For one modality, or for all that have no places of their own.
    pub fn keep_texts(modality: Option<&str>, layout: AnnotationLayout, settings: &mut Settings) {
        keep(settings, |own| match modality {
            Some(m) => drop(own.texts.by_modality.insert(m.to_owned(), layout)),
            None => own.texts.all = Some(layout),
        });
    }
}

/// Without characters that Windows does not take in a file.
fn file_name(name: &str) -> String {
    let clean = |c: char| match c {
        '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '-',
        c => c,
    };
    let name: String = clean_name(name).chars().map(clean).collect();
    match name.trim_matches(['.', ' ']) {
        "" => "Colour table".into(),
        name => name.into(),
    }
}

/// With so few stops that they can be moved by hand.
fn fewer(colors: &[[u8; 3]; 256]) -> OwnColorTable {
    let tables = [2, 4, 8, 16, 32, 64, 255].map(|t| OwnColorTable::of("", colors, t));
    let mut tables = tables.into_iter();
    let few = tables.find(|t| t.stops.len() <= MANY_STOPS);
    few.unwrap_or_default()
}

fn short(v: f64) -> f64 {
    (v * 1000.0).round() / 1000.0
}

fn said(ui: &mut Ui, trouble: Option<&str>) {
    if let Some(why) = trouble {
        ui.colored_label(theme::WARN, why);
    }
}

/// As wide as those above and below it.
fn left_label(ui: &mut Ui, width: f32, text: &str) {
    let left = egui::Layout::left_to_right(egui::Align::Center);
    ui.allocate_ui_with_layout(vec2(width, 22.0), left, |ui| {
        ui.set_min_width(width);
        ui.add(egui::Label::new(text).truncate());
    });
}

fn name_field(ui: &mut Ui, name: &mut String, hint: &str) {
    let field = TextEdit::singleline(name)
        .hint_text(hint)
        .char_limit(LONGEST_NAME)
        .desired_width(WIDTH - 24.0);
    ui.add(field);
}

/// Something to hold a handle of, with its name for those who do not see it.
fn handle(ui: &Ui, at: Pos2, id: egui::Id, name: String) -> egui::Response {
    let place = Rect::from_center_size(at, vec2(12.0, 16.0));
    let response = ui.interact(place, id, Sense::click_and_drag());
    response.widget_info(|| WidgetInfo::labeled(Role::Button, true, name.as_str()));
    response
}

/// The colours from low to high, with a handle below each stop.
fn stops_strip(ui: &mut Ui, editor: &mut Colors) {
    let size = vec2(WIDTH - 10.0, 46.0);
    let (rect, strip) = ui.allocate_exact_size(size, Sense::click());
    strip.widget_info(|| WidgetInfo::labeled(Role::Button, true, "Add a colour"));
    let bar = Rect::from_min_max(
        rect.min + vec2(6.0, 0.0),
        pos2(rect.right() - 6.0, rect.top() + 30.0),
    );
    let colors = editor.table.colors();
    let x = |at: f32| bar.left() + bar.width() * at / 255.0;
    let step = |x: f32| ((x - bar.left()) / bar.width() * 255.0).round() as i32;
    let mut mesh = egui::Mesh::default();
    for (i, [r, g, b]) in colors.iter().enumerate() {
        let part = |i: usize| bar.left() + bar.width() * i as f32 / 256.0;
        let part = Rect::from_x_y_ranges(part(i)..=part(i + 1), bar.y_range());
        mesh.add_colored_rect(part, Color32::from_rgb(*r, *g, *b));
    }
    ui.painter().add(mesh);
    let stops = &mut editor.table.stops;
    for i in 0..stops.len() {
        let at = pos2(x(stops[i].at.into()), bar.bottom() + 8.0);
        let id = strip.id.with(("stop", i));
        let response = handle(ui, at, id, format!("Colour at {}", stops[i].at));
        if response.clicked() || response.drag_started() {
            editor.chosen = i;
        }
        if response.dragged()
            && let Some(pointer) = response.interact_pointer_pos()
        {
            let least = i.checked_sub(1).map_or(0, |i| i32::from(stops[i].at) + 1);
            let most = stops.get(i + 1).map_or(255, |s| i32::from(s.at) - 1);
            stops[i].at = step(pointer.x).clamp(least, most) as u8;
        }
        let color = if editor.chosen == i {
            theme::ACCENT
        } else {
            theme::DIM
        };
        let tip = pos2(at.x, bar.bottom() + 1.0);
        let base = bar.bottom() + 13.0;
        let points = vec![tip, pos2(at.x + 6.0, base), pos2(at.x - 6.0, base)];
        ui.painter()
            .add(egui::Shape::convex_polygon(points, color, Stroke::NONE));
    }
    if strip.clicked()
        && let Some(pointer) = strip.interact_pointer_pos()
    {
        let at = step(pointer.x).clamp(0, 255) as u8;
        match stops.binary_search_by_key(&at, |s| s.at) {
            Ok(i) => editor.chosen = i,
            Err(i) => {
                let color = colors[usize::from(at)];
                stops.insert(i, ColorStop { at, color });
                editor.chosen = i;
            }
        }
    }
}

/// The curve from the lowest step at the left to the highest one.
fn points_field(ui: &mut Ui, editor: &mut Opacity, clut: Option<usize>) {
    let size = vec2(WIDTH - 10.0, 150.0);
    let (rect, ground) = ui.allocate_exact_size(size, Sense::click());
    ground.widget_info(|| WidgetInfo::labeled(Role::Button, true, "Add a point"));
    let field = rect.shrink(7.0);
    let painter = ui.painter();
    painter.rect_filled(rect, theme::RADIUS, theme::WELL);
    let to_screen = |p: [f32; 2]| {
        let x = field.left() + field.width() * p[0] / 255.0;
        pos2(x, field.bottom() - field.height() * p[1])
    };
    let table = editor.table.table();
    let colors = &crate::mpr::look::CLUTS[clut.unwrap_or(0)];
    let mut mesh = egui::Mesh::default();
    for i in 0..255_usize {
        let place = |i: usize| to_screen([i as f32, f32::from(table[i]) / 255.0]);
        let (a, b) = (place(i), place(i + 1));
        let [r, g, b_] = colors.colour(i);
        let color = Color32::from_rgb(r, g, b_).gamma_multiply(0.7);
        let first = mesh.vertices.len() as u32;
        for at in [a, b, pos2(b.x, field.bottom()), pos2(a.x, field.bottom())] {
            mesh.colored_vertex(at, color);
        }
        mesh.add_triangle(first, first + 1, first + 2);
        mesh.add_triangle(first, first + 2, first + 3);
    }
    painter.add(mesh);
    let curve = (0..256_usize).map(|i| to_screen([i as f32, f32::from(table[i]) / 255.0]));
    let line = Stroke::new(1.5, theme::TEXT);
    painter.add(egui::Shape::line(curve.collect(), line));
    let from_screen = |at: Pos2| {
        let step = ((at.x - field.left()) / field.width() * 255.0).round();
        let opacity = (field.bottom() - at.y) / field.height();
        let opacity = (opacity.clamp(0.0, 1.0) * 1000.0).round() / 1000.0;
        [step.clamp(0.0, 255.0), opacity]
    };
    let points = &mut editor.table.points;
    for i in 0..points.len() {
        let at = to_screen(points[i]);
        let id = ground.id.with(("point", i));
        let response = handle(ui, at, id, format!("Point at {}", points[i][0]));
        if response.clicked() || response.drag_started() {
            editor.chosen = i;
        }
        if response.dragged()
            && let Some(pointer) = response.interact_pointer_pos()
        {
            let least = i.checked_sub(1).map_or(0.0, |i| points[i][0] + 1.0);
            let most = points.get(i + 1).map_or(255.0, |p| p[0] - 1.0);
            let [step, opacity] = from_screen(pointer);
            points[i] = [step.clamp(least, most.max(least)), opacity];
        }
        let color = if editor.chosen == i {
            theme::ACCENT
        } else {
            theme::TEXT
        };
        ui.painter().circle_filled(at, 4.5, color);
    }
    if ground.clicked()
        && let Some(pointer) = ground.interact_pointer_pos()
    {
        let new = from_screen(pointer);
        match points.binary_search_by(|p| p[0].total_cmp(&new[0])) {
            Ok(i) => {
                points[i] = new;
                editor.chosen = i;
            }
            Err(i) => {
                points.insert(i, new);
                editor.chosen = i;
            }
        }
    }
}

/// Every text with its corner, those of a corner in their order.
fn fields(ui: &mut Ui, layout: &mut AnnotationLayout) {
    let mut all: Vec<AnnotationField> = Vec::new();
    for corner in layout.corners() {
        all.extend(corner.iter().flatten());
    }
    let shown = all.len();
    let missing = |f: &AnnotationField| !all.contains(f);
    let missing: Vec<_> = AnnotationField::ALL.into_iter().filter(missing).collect();
    all.extend(missing);
    let mut before = None;
    for (i, field) in all.into_iter().enumerate() {
        let place = layout.place(field);
        let corner = place.map(|p| p[0]);
        if i == 0 || corner != before {
            let title = corner.map_or(HIDDEN, |c| CORNERS[c]);
            ui.add_space(3.0);
            ui.strong(title);
            before = corner;
        }
        ui.horizontal(|ui| {
            left_label(ui, 168.0, field.name());
            let mut chosen = corner;
            let id = ui.scope_id().with(("corner of", field));
            let list = ComboBox::from_id_salt(id)
                .width(96.0)
                .selected_text(corner.map_or(HIDDEN, |c| CORNERS[c]));
            let list = list.show_ui(ui, |ui| {
                for (c, name) in CORNERS.into_iter().enumerate() {
                    ui.selectable_value(&mut chosen, Some(c), name);
                }
                if !field.is_fixed() {
                    ui.selectable_value(&mut chosen, None, HIDDEN);
                }
            });
            let hint = match field.is_fixed() {
                true => "It can be moved, but is always on the image where there is something",
                false => "Where it is on the image",
            };
            let name = format!("Place of: {}", field.name());
            let enabled = ui.is_enabled();
            let now = corner.map_or(HIDDEN, |c| CORNERS[c]);
            list.response.widget_info(|| {
                let mut info = WidgetInfo::labeled(Role::ComboBox, enabled, &name);
                info.current_text_value = Some(now.into());
                info
            });
            list.response.on_hover_text(hint);
            if chosen != corner {
                layout.put(field, chosen);
            }
            ui.add_enabled_ui(i < shown, |ui| {
                for (text, down) in [("Up", false), ("Down", true)] {
                    let button = ui.small_button(text);
                    let name = format!("{text}: {}", field.name());
                    button.widget_info(|| WidgetInfo::labeled(Role::Button, i < shown, &name));
                    if button.clicked() {
                        layout.shift(field, down);
                    }
                }
            });
        });
    }
}

/// The own colour tables for the menus, by their names.
pub(super) fn own_names() -> Vec<&'static str> {
    own_color_tables().into_iter().map(|t| t.0).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_does_not_replace_anything() {
        let red: [[u8; 3]; 256] = std::array::from_fn(|i| [i as u8, 0, 0]);
        let found = Tables {
            colors: vec![
                ("Jet".into(), red),
                ("Mine".into(), red),
                ("Mine\u{202e}".into(), [[1; 3]; 256]),
            ],
            opacities: vec![
                ("Smooth Table".into(), vec![[180.0, 0.05]]),
                ("Logarithmic Table".into(), vec![[128.0, 0.1]]),
            ],
            windows: vec![
                ("CT - Bone".into(), [300.0, 1500.0]),
                ("Liver".into(), [60.0, 150.0]),
            ],
            refused: 1,
        };
        let mut own = Own::default();
        let said = take_over(&mut own, "file", found.clone());
        assert_eq!(
            said,
            "From \u{201c}file\u{201d}: 3 colour tables, 1 opacity table, 1 window for CT. \
             1 could not be used."
        );
        let names: Vec<_> = own.colors.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names, ["Jet 2", "Mine", "Mine 2"]);
        assert_eq!(own.colors[0].colors(), red);
        assert_eq!(own.opacities[0].name, "Logarithmic Table 2");
        assert_eq!(
            (own.windows[0].name.as_str(), &*own.windows[0].unit),
            ("Liver", "HU")
        );
        assert_eq!(own.checked(), own);
    }

    #[test]
    fn names_of_files_can_be_used_on_windows() {
        assert_eq!(file_name("PET: a/b?"), "PET- a-b-");
        assert_eq!(file_name(".."), "Colour table");
        let taken = |n: &str| n == "A" || n == "A 2";
        assert_eq!(free_name("A", taken), "A 3");
        assert_eq!(free_name("\u{0}", taken), "Table");
        let long = "x".repeat(LONGEST_NAME);
        let other = free_name(&long, |n| n == long);
        assert!(other.chars().count() <= LONGEST_NAME && other.ends_with(" 2"));
    }

    #[test]
    fn a_table_of_the_program_can_be_moved_by_hand() {
        for name in viewer_engine::color_table_names() {
            let table = color_table(name).unwrap();
            let few = fewer(&table.map(|[r, g, b, _]| [r, g, b]));
            assert!((2..=MANY_STOPS).contains(&few.stops.len()), "{name}");
        }
    }
}
