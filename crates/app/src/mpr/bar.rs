//! The toolbar of the MPR window, in the order and with the words of Horos, and the parts
//! of it that the 3D and the curved window have too.

use super::draw::{Drag, Said, mode_name};
use super::film::Route;
use super::icons::Icon;
use super::look::{CLUTS, Look, Unit, first_opacity, full_range, presets, unit_of};
use super::measure::{TOOLS, unsure};
use super::save::Range;
use super::scene::{Layer, PhaseState, Scene, Show};
use super::ui::{Frame, Wish};
use super::window::{Adding, Window};
use crate::look::Glyph;
use crate::made::{self, Made, To};
use crate::tasks::Services;
use crate::theme;
use crate::toolbar::floating::{self, About, Row, Stage, Way};
use crate::toolbar::{self, Entry, Item, Place};
use crate::viewer::icons::Icon::Movie;
use eframe::egui::containers::menu::is_in_menu;
use eframe::egui::{
    self, Align, Button, Checkbox, Color32, DragValue, Layout, Rect, RichText, Slider, Ui, pos2,
    vec2,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use viewer_mpr::{SeriesVolume, SlabMode, Start, View};

/// Thicker slabs need the number field.
const SLIDER_MM: f64 = 60.0;
/// Of the menus in the groups.
const MENU: f32 = 108.0;
pub const NAME: &str = "mpr";

/// How the three views are arranged, with the names that Horos has for it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Arrangement {
    /// One is large, and the user says which.
    #[default]
    Main,
    Normal,
    Horizontal,
    Vertical,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Tool {
    Tools,
    Levels,
    Slab,
    Measure,
    Views,
    Reset,
    Axis,
    MousePosition,
    SyncZoom,
    Fusion,
    Undo,
    File,
    Movie,
    Planes,
    Text,
    Single,
    Fit,
    OnePlane,
    Film,
}

pub fn item<T>(what: T, name: &'static str, place: Place, rank: u8, active: bool) -> Entry<T> {
    Entry::Item(Item {
        what,
        key: name,
        name,
        place,
        rank,
        active,
    })
}

/// The one that is lowest goes into the menu first.
fn entries(w: &Window) -> Vec<Entry<Tool>> {
    use Place::{Always, Offered, Usual};
    use Tool as T;
    let mut entries = Vec::new();
    if let Some(scene) = w.scene() {
        entries.extend([
            item(T::Tools, "Tools", Usual, 15, true),
            item(T::Levels, "WL & WW", Usual, 14, false),
            item(T::Slab, "Thick Slab", Usual, 13, false),
        ]);
        if scene.measures.is_possible() {
            let on = scene.measures.tool().is_some();
            entries.push(item(T::Measure, "Measure", Usual, 12, on));
        }
        entries.extend([
            Entry::Space,
            item(T::Views, "Views", Usual, 12, false),
            item(T::Reset, "Reset", Usual, 11, false),
            item(T::Axis, "Axis", Usual, 10, false),
            item(T::MousePosition, "Mouse Position", Usual, 5, false),
            item(T::SyncZoom, "Sync Zoom", Usual, 6, false),
        ]);
        if scene.time.is_none() {
            let fused = scene.over.is_some();
            entries.push(item(T::Fusion, "Fusion", Usual, 9, fused));
        }
        entries.extend([
            item(T::Undo, "Undo", Usual, 8, false),
            item(T::File, "DICOM File", Usual, 7, false),
            item(T::Movie, "Movie Export", Usual, 6, false),
            item(T::Planes, "Starting Planes", Usual, 4, false),
            item(T::Text, "Annotations", Usual, 3, false),
            item(T::Single, "Single View", Offered, 2, false),
            item(T::Fit, "Fit", Offered, 1, false),
            item(T::OnePlane, "Turn One Plane", Offered, 7, scene.turn_one),
        ]);
        if scene.time.is_some() {
            entries.push(item(T::Film, "4D Player", Always, 0, false));
        }
    }
    entries
}

fn row_of(tool: Tool) -> Row {
    match tool {
        Tool::Tools => Row::Hand(5),
        Tool::Views => Row::Tools(4),
        Tool::Undo => Row::Tools(2),
        Tool::Levels => Row::Menu,
        Tool::Slab => Row::Opens(Glyph::Slab),
        Tool::Planes => Row::Opens(Glyph::Turn),
        Tool::Fusion => Row::Opens(Glyph::Layers),
        Tool::Single => Row::Opens(Glyph::Full),
        Tool::Film => Row::Opens(Glyph::Film),
        _ => Row::Tools(1),
    }
}

pub fn in_time(w: &Window) -> bool {
    w.scene().is_some_and(|s| s.time.is_some())
}

/// A series in time has its player there at the start.
fn first(w: &Window) -> Option<Tool> {
    in_time(w).then_some(Tool::Film)
}

pub fn escape(ui: &Ui, id: egui::Id) -> bool {
    floating::escape::<Tool>(ui, id)
}

fn asked_id() -> egui::Id {
    egui::Id::unique("text clicked on a view")
}

/// A text on a view was clicked: its choice opens above the dock.
pub fn ask(ctx: &egui::Context, said: Said) {
    ctx.data_mut(|d| d.insert_temp(asked_id(), Some(said)));
}

/// Everything that floats above the planes.
pub fn controls(ui: &mut Ui, w: &mut Window, f: &mut Frame, stage: &Stage) {
    let asked = ui
        .data_mut(|d| d.remove_temp::<Option<Said>>(asked_id()))
        .flatten();
    if let Some(said) = asked {
        let tool = match said {
            Said::Levels => Tool::Levels,
            Said::Slab => Tool::Slab,
        };
        floating::toggle(ui.ctx(), floating::id(NAME, w.tab), tool, first(w));
    }
    let about = About {
        close: "Close MPR",
        own_window: f.own_window,
        notes: &f.notes,
    };
    let ways = stage.around(ui, &about);
    go(f, ways);
    if let Some(scene) = w.scene_mut() {
        movie_file(ui, scene, f);
    }
    if super::ui::has_notices(w) {
        stage.told(ui, |ui| super::ui::notices(ui, w));
    }
    if stage.hidden || w.scene().is_none() {
        return;
    }
    let entries = entries(w);
    let mut look = std::mem::take(&mut f.settings.toolbar);
    let how = (row_of, first(w));
    let changed = stage.dock(ui, NAME, &mut look, &entries, how, |ui, what| {
        tool(ui, w, f, what);
    });
    f.settings.toolbar = look;
    if changed {
        f.wishes.push(Wish::SaveSettings);
    }
}

fn tool(ui: &mut Ui, w: &mut Window, f: &mut Frame, what: Tool) {
    if what == Tool::Fusion {
        return fusion(ui, w, f);
    }
    let (tab, first) = (w.tab, first(w));
    let Some(scene) = w.scene_mut() else {
        return;
    };
    match what {
        Tool::Tools => {
            if let Some(tool) = mouse_tools(ui, scene) {
                // What belongs to the tool is above the dock, until it is clicked again.
                let id = floating::id(NAME, tab);
                match tool {
                    Drag::Levels => floating::toggle(ui.ctx(), id, Tool::Levels, first),
                    _ => floating::show::<Tool>(ui.ctx(), id, first),
                }
            }
        }
        Tool::Levels => {
            toolbar::group(ui, "WL & WW", |ui| levels(ui, &mut scene.base));
        }
        Tool::Slab => slab(ui, scene),
        Tool::Measure => measures(ui, scene),
        Tool::Views => {
            let now = f.settings.arrangement;
            let choices = [
                (Arrangement::Main, "One large view and two small ones"),
                (Arrangement::Normal, "Two views, and a high one beside them"),
                (Arrangement::Horizontal, "Views one below the other"),
                (Arrangement::Vertical, "Views side by side"),
            ];
            let choices = choices.map(|(a, hint)| (a, Icon::Views(a), a == now, hint));
            let clicked = toolbar::group(ui, "Views", |ui| toolbar::segments(ui, choices));
            if let Some(clicked) = clicked {
                f.settings.arrangement = clicked;
                scene.enlarged = None;
                f.wishes.push(Wish::SaveSettings);
            }
        }
        Tool::Reset => {
            let hint = "Planes as at the start (R)";
            if toolbar::button(ui, "Reset", Icon::Reset, false, hint).clicked() {
                scene.reset();
            }
        }
        Tool::Axis => axis(ui, scene),
        Tool::MousePosition => mouse_position(ui, scene, f),
        Tool::SyncZoom => sync_zoom(ui, scene, f),
        Tool::Undo => undo(ui, scene),
        Tool::File => files(ui, scene, f),
        Tool::Movie => movie(ui, scene, f),
        Tool::Planes => starting_planes(ui, scene, f),
        Tool::Text => annotations(ui, f),
        Tool::Single => single(ui, scene),
        Tool::Fit => {
            let hint = "Whole volume in the active view (F)";
            if toolbar::button(ui, "Fit", Icon::Fit, false, hint).clicked() {
                scene.fit(scene.active);
            }
        }
        Tool::OnePlane => {
            let hint = "Turn one plane only: a line that is dragged leaves the third plane as \
                        it is (or hold Alt)";
            let on = scene.turn_one;
            if toolbar::button(ui, "Turn One Plane", Icon::TurnOne, on, hint).clicked() {
                scene.turn_one = !on;
            }
        }
        Tool::Film => film(ui, scene, f.env.needs_gpu),
        Tool::Fusion => {}
    }
}

// Parts that other windows have too

/// The wishes of an MPR window or one for curved planes.
pub fn go(f: &mut Frame, ways: Vec<Way>) {
    for way in ways {
        f.wishes.push(match way {
            Way::Studies => Wish::Studies,
            Way::Controls => Wish::Controls,
            Way::Close => Wish::Close,
            Way::Window if f.own_window => Wish::Dock,
            Way::Window => Wish::TearOff,
        });
    }
}

pub fn annotations(ui: &mut Ui, f: &mut Frame) {
    let on = f.settings.text;
    if toolbar::button(ui, "Annotations", Icon::Text, on, "Text on images").clicked() {
        f.settings.text = !on;
        f.wishes.push(Wish::SaveSettings);
    }
}

pub fn mouse_position(ui: &mut Ui, scene: &mut Scene, f: &mut Frame) {
    let on = f.settings.mouse_position;
    let hint = "Mouse position: the place under the pointer as a dot in the other views";
    if toolbar::button(ui, "Mouse Position", Icon::MousePosition, on, hint).clicked() {
        f.settings.mouse_position = !on;
        if !on {
            scene.axis[scene.active as usize] = true;
        }
        f.wishes.push(Wish::SaveSettings);
    }
}

pub fn sync_zoom(ui: &mut Ui, scene: &mut Scene, f: &mut Frame) {
    let on = f.settings.sync_zoom;
    let hint = "Sync zoom: all planes with the same magnification";
    if toolbar::button(ui, "Sync Zoom", Icon::SyncZoom, on, hint).clicked() {
        f.settings.sync_zoom = !on;
        scene.set_sync_zoom(!on);
        f.wishes.push(Wish::SaveSettings);
    }
}

/// The lines of the other planes, in the active view, or with Shift in the others.
pub fn axis(ui: &mut Ui, scene: &mut Scene) {
    let active = scene.active as usize;
    let on = scene.axis[active];
    let hint = "Axis: lines of the other planes in the active view (space, in all views). With Shift: in the \
                others";
    if toolbar::button(ui, "Axis", Icon::Axis, on, hint).clicked() {
        let others = ui.input(|i| i.modifiers.shift);
        for (i, shown) in scene.axis.iter_mut().enumerate() {
            if (i == active) != others {
                *shown = !*shown;
            }
        }
    }
}

/// In the order of [`Drag`].
pub const DRAGS: [(Drag, Icon, &str); 5] = [
    (Drag::Levels, Icon::Levels, "Window Level (or hold Alt)"),
    (Drag::Move, Icon::Move, "Move (Ctrl, or the middle button)"),
    (Drag::Zoom, Icon::Zoom, "Zoom (Shift, or the right button)"),
    (Drag::Next, Icon::Next, "Next image (or the wheel)"),
    (Drag::Turn, Icon::Turn, "Rotate the image in its plane"),
];

fn mouse_tools(ui: &mut Ui, scene: &mut Scene) -> Option<Drag> {
    let on = |d| scene.tool == d && scene.measures.tool().is_none();
    let choices = DRAGS.map(|(d, icon, hint)| (d, icon, on(d), hint));
    let clicked = toolbar::group(ui, "Tools", |ui| floating::hand(ui, choices));
    if let Some(tool) = clicked {
        scene.tool = tool;
        scene.measures.set_tool(None);
    }
    clicked
}

/// The hint and the icon of the menu that adds images to the study.
pub fn file_menu(ui: &mut Ui, content: impl FnOnce(&mut Ui)) {
    let hint = "Adds planes to the study as images with their values and their place";
    toolbar::menu(ui, "DICOM File", Icon::File, hint, true, content);
}

/// Below what can be added.
pub fn file_note(ui: &mut Ui, text: &str) {
    ui.separator();
    let text = RichText::new(text).size(theme::SMALL).color(theme::DIM);
    // Menus stretch their lines, which is for buttons and not for sentences.
    ui.vertical(|ui| ui.add(egui::Label::new(text).wrap()));
}

/// Starts it, or says why not.
pub fn add_images(scene: &mut Scene, order: Result<super::save::Order, String>, f: &Frame) {
    match order {
        Ok(order) => scene.saving.start(order, f.env.services),
        Err(e) => scene.saving.said = Some(Err(format!("Nothing was added to the study: {e}."))),
    }
}

/// Shows the page for the paper or the e-mail, or says why not.
pub fn hand_on(scene: &mut Scene, made: Result<Made, String>, to: To, services: Services) {
    scene.saving.said = match made {
        Ok(made) => {
            made::hand_on(made, to, services);
            None
        }
        Err(e) => Some(Err(format!("There is no picture: {e}."))),
    };
}

/// The plane of the active view, or many parallel to it, as derived images.
fn files(ui: &mut Ui, scene: &mut Scene, f: &Frame) {
    file_menu(ui, |ui| {
        ui.set_width(300.0);
        let view = scene.active;
        let named = format!("{view:?}").to_lowercase();
        let ready = scene.saving.study.is_some()
            && scene.base.volume.is_some()
            && !scene.saving.is_busy()
            && scene.time.as_ref().is_none_or(|t| !t.playing);
        ui.add_enabled_ui(ready, |ui| {
            let one = format!("Add the {named} plane to the study");
            if ui.button(one).clicked() {
                add_images(scene, scene.one_plane(view), f);
                ui.close();
            }
            ui.separator();
            ui.label(format!("Several planes parallel to the {named} view"));
            let range = range_row(ui, scene, view);
            let count = range.count();
            let possible = (2..=super::save::MOST).contains(&count);
            let add = Button::new(format!("Add {count} planes to the study"));
            let add = ui.add_enabled(possible, add);
            let hint = format!("From 2 to {} images", super::save::MOST);
            if add.on_disabled_hover_text(hint).clicked() {
                add_images(scene, scene.several_planes(view, &range), f);
                ui.close();
            }
        });
        ui.separator();
        let pictures = [
            (format!("The {named} plane"), vec![view]),
            ("The three planes".to_owned(), View::ALL.to_vec()),
        ];
        for (what, views) in pictures {
            if let Some(to) = made::buttons(ui, &what, ready, &made::ALL) {
                let made = scene.picture_of(&views);
                hand_on(scene, made, to, f.env.services);
                ui.close();
            }
        }
        let text = "Distances from the crosshair. The images have the part of the plane that is \
                    in sight, the slab and the window of the view, without lines and text. They \
                    are marked as derived and not for diagnostic use.";
        file_note(ui, text);
    });
}

/// From where to where the planes parallel to a view go, from the crosshair.
fn range_row(ui: &mut Ui, scene: &mut Scene, view: View) -> Range {
    let mut range = scene.range(view);
    let here = scene.depth(&range);
    let mut changed = false;
    ui.horizontal(|ui| {
        let mut from = range.from - here;
        let mut to = range.to - here;
        for (text, value) in [("From", &mut from), ("to", &mut to)] {
            ui.label(text);
            let field = DragValue::new(value).speed(0.5).max_decimals(1);
            changed |= ui.add(field.suffix(" mm")).changed();
        }
        (range.from, range.to) = (from + here, to + here);
        ui.label("every");
        let field = DragValue::new(&mut range.every)
            .range(0.05..=1000.0)
            .speed(0.05)
            .max_decimals(2);
        changed |= ui.add(field.suffix(" mm")).changed();
    });
    if changed {
        scene.saving.range = Some(range);
    }
    range
}

/// Movie Export: the active view with planes, turning, or through the phases.
fn movie(ui: &mut Ui, scene: &mut Scene, f: &Frame) {
    let hint = "Movie Export: planes one after the other, a plane that turns, or the phases";
    toolbar::menu(ui, "Movie Export", Movie, hint, true, |ui| {
        ui.set_width(320.0);
        let view = scene.active;
        let named = format!("{view:?}").to_lowercase();
        ui.label(format!("Of the {named} view"));
        let in_time = scene.time.is_some();
        ui.horizontal(|ui| {
            let routes = [
                (Route::Planes, "Planes"),
                (Route::Turn, "Rotation"),
                (Route::Phases, "Phases"),
            ];
            for (route, text) in routes {
                if route != Route::Phases || in_time {
                    ui.selectable_value(&mut scene.filming.route, route, text);
                }
            }
        });
        if !in_time && scene.filming.route == Route::Phases {
            scene.filming.route = Route::Planes;
        }
        let count = match scene.filming.route {
            Route::Planes => range_row(ui, scene, view).count(),
            Route::Turn => {
                let filming = &mut scene.filming;
                ui.horizontal(|ui| {
                    for degrees in [180.0, 360.0] {
                        let text = format!("{degrees:.0}°");
                        ui.selectable_value(&mut filming.degrees, degrees, text);
                    }
                    ui.label("in");
                    let most = super::save::MOST;
                    ui.add(DragValue::new(&mut filming.count).range(2..=most));
                    ui.label("images");
                });
                ui.horizontal(|ui| {
                    ui.label("About the line of the view");
                    for (i, other) in view.others().into_iter().enumerate() {
                        ui.selectable_value(&mut filming.about, i, format!("{other:?}"));
                    }
                });
                filming.count
            }
            Route::Phases => scene.time.as_ref().map_or(0, |t| t.len()),
        };
        ui.horizontal(|ui| {
            ui.label("Rate:");
            let field = DragValue::new(&mut scene.filming.per_second).range(0.5..=60.0);
            ui.add(field.max_decimals(1).suffix(" im/s"));
        });
        let names = Checkbox::new(&mut scene.filming.names, "With names on them");
        ui.add_enabled(!f.hide_identity, names)
            .on_hover_text("Those of the patient and of the study, in the movie");
        let ready = scene.base.volume.is_some()
            && !scene.saving.is_busy()
            && scene.time.as_ref().is_none_or(|t| !t.playing);
        let possible = (2..=super::save::MOST).contains(&count);
        let why = match (ready, possible) {
            (true, _) => format!("From 2 to {} images", super::save::MOST),
            _ => "When the images are there and nothing is playing or being saved".into(),
        };
        let film = Button::new(format!("Save {count} images as movie…"));
        let film = ui.add_enabled(ready && possible, film);
        if film.on_disabled_hover_text(&why).clicked() {
            if let Err(e) = scene.ask_for_movie(f.env.room, &f.env.services) {
                scene.saving.said = Some(Err(format!("The movie is not saved: {e}.")));
            }
            ui.close();
        }
        let study = Button::new(format!("Add {count} images to the study"));
        let on = ready && possible && scene.saving.study.is_some();
        let study = ui.add_enabled(on, study);
        if study.on_disabled_hover_text(&why).clicked() {
            let order = scene.sequence(f.env.room);
            add_images(scene, order, f);
            ui.close();
        }
        let text = "The movie looks like the view, without lines and measurements. The images \
                    for the study have values and their place. Both are marked as derived and \
                    not for diagnostic use.";
        file_note(ui, text);
    });
}

/// Begins when the user has chosen a file. The menu is closed by then.
fn movie_file(ui: &Ui, scene: &mut Scene, f: &Frame) {
    let Some((order, format, to)) = scene.movie_file() else {
        return;
    };
    let fonts = ui.ctx().fonts(|f| f.definitions().clone());
    let mut movie = scene.movie_to(to, format, fonts, ui.pixels_per_point());
    movie.names &= !f.hide_identity;
    scene.saving.start_movie(order, movie, f.env.services);
}

/// The tools for lengths, angles and points, and what was made with them.
fn measures(ui: &mut Ui, scene: &mut Scene) {
    let hint = "Lengths, angles and points in the patient, saved with the study";
    toolbar::menu(ui, "Measure", Icon::Measure, hint, true, |ui| {
        ui.set_min_width(260.0);
        for (kind, _, text) in TOOLS {
            let on = scene.measures.tool() == Some(kind);
            if ui.add(Button::selectable(on, text)).clicked() {
                scene.measures.set_tool((!on).then_some(kind));
                ui.close();
            }
        }
        ui.separator();
        let all = scene.measured();
        if all.is_empty() {
            ui.colored_label(theme::DIM, "No measurements yet");
            return;
        }
        let mut shown = !scene.measures.hidden;
        if ui.checkbox(&mut shown, "Show in the views").changed() {
            scene.measures.hidden = !shown;
        }
        let (mut go, mut gone, mut name) = (None, None, None);
        egui::ScrollArea::vertical()
            .id_salt("measurements")
            .max_height(320.0)
            .show(ui, |ui| {
                for (i, m) in all.iter().enumerate() {
                    let (title, about) = scene.about(m);
                    ui.horizontal(|ui| {
                        let on = scene.measures.chosen.as_ref() == Some(&m.uid);
                        let row = Button::selectable(on, title).min_size(vec2(250.0, theme::ROW));
                        let row = ui.add(row).on_hover_text("Go there");
                        if row.clicked() {
                            go = Some(m);
                        }
                        let hint = format!("Name of measurement {}", i + 1);
                        if theme::tool(ui, Icon::Text, false, &hint).clicked() {
                            name = Some((m.clone(), m.name.clone()));
                            ui.close();
                        }
                        let hint = format!("Remove measurement {}", i + 1);
                        if theme::tool(ui, theme::Close, false, &hint).clicked() {
                            gone = Some(m.uid.clone());
                        }
                    });
                    let color = if m.slab > 0.0 || unsure(m).is_some() {
                        theme::WARN
                    } else {
                        theme::DIM
                    };
                    let about = RichText::new(about).size(theme::SMALL).color(color);
                    ui.add(egui::Label::new(about).wrap());
                }
            });
        ui.separator();
        if ui.button("Remove all of them").clicked() {
            scene.remove_measures(|_| true);
        }
        if name.is_some() {
            scene.measures.naming = name;
        }
        if let Some(m) = go {
            scene.show_measure(m);
        }
        if let Some(uid) = gone {
            scene.remove_measures(|m| m.uid == uid);
        }
    });
}

/// A row with its name at the left, like in the group for window and colours of Horos.
pub fn row<R>(ui: &mut Ui, name: &str, width: f32, content: impl FnOnce(&mut Ui) -> R) -> R {
    toolbar::across(ui, |ui| {
        toolbar::row_name(ui, name, width);
        content(ui)
    })
}

/// Window and colours of a volume.
pub fn levels(ui: &mut Ui, layer: &mut Layer) {
    levels_of(ui, layer.volume.as_ref(), &mut layer.look);
}

/// The same for a volume and a look that are not of a plane. Without a volume only the
/// colours can be chosen.
pub fn levels_of(ui: &mut Ui, volume: Option<&Arc<SeriesVolume>>, look: &mut Look) {
    const NAMES: f32 = 42.0;
    toolbar::rows(ui, |ui| {
        ui.add_enabled_ui(volume.is_some(), |ui| {
            row(ui, "WL/WW:", NAMES, |ui| {
                let Some(volume) = volume else {
                    ui.colored_label(theme::DIM, "Loading");
                    return;
                };
                let usual = Look::of(volume);
                let lists = presets(volume);
                let same = |p: &&viewer_engine::WindowPreset| p.window() == look.window;
                let shown = match lists.iter().flatten().find(same) {
                    _ if look.window == usual.window => "Default WL & WW",
                    Some(p) => &p.name,
                    None => "Other",
                };
                toolbar::popup(ui, "WL/WW", shown, MENU, false, |ui| {
                    if ui.button("Default WL & WW").clicked() {
                        (look.window, look.voi) = (usual.window, usual.voi);
                    }
                    if ui.button("Full dynamic").clicked() {
                        look.window = full_range(volume);
                    }
                    let unit = unit_of(volume);
                    for list in lists.iter().filter(|l| !l.is_empty()) {
                        ui.separator();
                        for p in list {
                            if ui.button(unit.preset(p)).clicked() {
                                look.window = p.window();
                            }
                        }
                    }
                });
            });
        });
        row(ui, "CLUT:", NAMES, |ui| {
            toolbar::popup(ui, "CLUT", CLUTS[look.clut].name, MENU, false, |ui| {
                if ui
                    .checkbox(&mut look.invert, crate::keys::told("Invert (I)"))
                    .clicked()
                {
                    ui.close();
                }
                ui.separator();
                if let Some(clut) = cluts(ui, |clut| clut == look.clut) {
                    look.clut = clut;
                }
            });
        });
        if let Some(volume) = volume {
            numbers(ui, look, &unit_of(volume), NAMES);
        }
    });
}

/// Level and width to type or to drag.
pub fn numbers(ui: &mut Ui, look: &mut Look, unit: &Unit, names: f32) {
    let width = look.window.width.abs().max(1e-9) * unit.factor;
    let [center, wide] = [&mut look.window.center, &mut look.window.width];
    toolbar::across(ui, |ui| {
        toolbar::row_name(ui, &unit.name, names);
        if is_in_menu(ui) && !unit.name.is_empty() {
            ui.colored_label(theme::DIM, &unit.name);
        }
        for (name, value) in [("WL", center), ("WW", wide)] {
            let mut shown = *value * unit.factor;
            let mut field = DragValue::new(&mut shown)
                .speed(width / 200.0)
                .max_decimals(if width >= 200.0 { 0 } else { 3 });
            if name == "WW" {
                field = field.range(1e-6..=f64::MAX);
            }
            let hint = if name == "WL" { "Level" } else { "Width" };
            let field = ui.add_sized(vec2(MENU / 2.0 - 2.0, toolbar::line(ui)), field);
            if field.on_hover_text(hint).changed() && shown.is_finite() {
                *value = shown / unit.factor;
            }
        }
    });
}

/// How the opacity of a series over another one depends on its values.
pub fn opacity_kind(ui: &mut Ui, look: &mut Look, opacity: &mut f32) {
    ui.label("Opacity");
    for (by_value, text, hint) in [
        (
            true,
            "Grows with the value",
            "None at the lower end of the window, the percentage at the upper end",
        ),
        (
            false,
            "Same everywhere",
            "The percentage for every value but the very lowest",
        ),
    ] {
        let radio = ui
            .radio(look.by_value == by_value, text)
            .on_hover_text(hint);
        if radio.clicked() && look.by_value != by_value {
            // All of the top one everywhere would hide the images below.
            if *opacity == first_opacity(look.by_value) {
                *opacity = first_opacity(by_value);
            }
            look.by_value = by_value;
        }
    }
    // How it grows, for example as in Horos with a logarithm.
    let now = look.opacity_name();
    let mut chosen = None;
    ui.add_enabled_ui(look.by_value, |ui| {
        ui.menu_button(now.unwrap_or("Linear Table"), |ui| {
            if ui.radio(now.is_none(), "Linear Table").clicked() {
                chosen = Some(None);
            }
            for (_, name) in viewer_engine::opacity_tables() {
                if ui.radio(now == Some(name), name).clicked() {
                    chosen = Some(Some(name));
                }
            }
        })
        .response
        .on_hover_text("Opacity table: how it grows from the lowest to the highest colour");
    });
    if let Some(name) = chosen {
        look.set_opacity_table(name);
    }
}

/// All colour tables. Returns the clicked one.
pub fn cluts(ui: &mut Ui, on: impl Fn(usize) -> bool) -> Option<usize> {
    let mut clicked = None;
    egui::ScrollArea::vertical()
        .max_height(420.0)
        .show(ui, |ui| {
            for (i, colours) in CLUTS.offered() {
                ui.horizontal(|ui| {
                    sample(ui, i);
                    if ui.add(Button::selectable(on(i), colours.name)).clicked() {
                        clicked = Some(i);
                        ui.close();
                    }
                });
            }
        });
    clicked
}

/// The colours from low to high.
pub fn sample(ui: &mut Ui, clut: usize) {
    const STEPS: usize = 16;
    let (rect, _) = ui.allocate_exact_size(vec2(48.0, 10.0), egui::Sense::hover());
    let width = rect.width() / STEPS as f32;
    for i in 0..STEPS {
        let [r, g, b] = CLUTS[clut].colour(i * 255 / (STEPS - 1));
        let left = pos2(rect.left() + width * i as f32, rect.top());
        let part = Rect::from_min_size(left, vec2(width + 0.5, rect.height()));
        ui.painter()
            .rect_filled(part, 0.0, Color32::from_rgb(r, g, b));
    }
}

pub const MODES: [(SlabMode, &str); 3] = [
    (SlabMode::Max, "MIP - Max Intensity Projection"),
    (SlabMode::Min, "minIP - Min Intensity Projection"),
    (SlabMode::Mean, "Mean"),
];

/// Kind and thickness of a slab, with a third row for the window.
pub fn thick_slab(
    ui: &mut Ui,
    thickness: &mut f64,
    mode: &mut SlabMode,
    more: impl FnOnce(&mut Ui),
) -> Option<egui::Response> {
    let mut slider = None;
    toolbar::group(ui, "Thick Slab", |ui| {
        toolbar::rows(ui, |ui| {
            row(ui, "Mode:", 36.0, |ui| {
                let name = "Mode of the slab";
                toolbar::popup(ui, name, mode_name(*mode), 140.0, false, |ui| {
                    for (m, text) in MODES {
                        if ui.add(Button::selectable(*mode == m, text)).clicked() {
                            *mode = m;
                        }
                    }
                });
            });
            ui.horizontal(|ui| {
                let hint = "Thickness in mm, 0 for a thin plane";
                let field = DragValue::new(thickness)
                    .range(0.0..=f64::MAX)
                    .speed(0.1)
                    .fixed_decimals(1)
                    .suffix(" mm");
                let field = ui.add_sized(vec2(56.0, toolbar::line(ui)), field);
                ui.spacing_mut().slider_width = 118.0;
                let bar = Slider::new(thickness, 0.0..=SLIDER_MM)
                    .clamping(egui::SliderClamping::Never)
                    .show_value(false);
                let bar = ui.add(bar).on_hover_text(hint);
                slider = Some(field.on_hover_text(hint) | bar);
            });
            more(ui);
        });
    });
    slider
}

fn slab(ui: &mut Ui, scene: &mut Scene) {
    let view = scene.active;
    let (before, mode_before) = scene.planes.get().slab(view);
    let (mut thickness, mut mode) = (before, mode_before);
    let mut one = scene.slab_one;
    let slider = thick_slab(ui, &mut thickness, &mut mode, |ui| {
        let view = format!("{view:?}").to_lowercase();
        ui.checkbox(&mut one, format!("Only in the {view} view"));
    });
    scene.slab_one = one;
    let is = |f: fn(&egui::Response) -> bool| slider.as_ref().is_some_and(f);
    if is(egui::Response::drag_started) {
        scene.planes.begin_drag();
    }
    if (thickness, mode) != (before, mode_before) {
        scene.set_slab(thickness, mode);
    }
    if is(egui::Response::drag_stopped) {
        scene.planes.end_drag();
    }
}

fn undo(ui: &mut Ui, scene: &mut Scene) {
    toolbar::group(ui, "Undo", |ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        ui.add_enabled_ui(scene.can_undo(), |ui| {
            if toolbar::cell(ui, Icon::Undo, false, "Undo (Ctrl+Z)").clicked() {
                scene.undo();
            }
        });
        ui.add_enabled_ui(scene.can_redo(), |ui| {
            if toolbar::cell(ui, Icon::Redo, false, "Redo (Ctrl+Y)").clicked() {
                scene.redo();
            }
        });
    });
}

fn starting_planes(ui: &mut Ui, scene: &mut Scene, f: &mut Frame) {
    toolbar::group(ui, "Starting Planes", |ui| {
        toolbar::rows(ui, |ui| {
            toolbar::choices(ui);
            for (start, text) in [(Start::Acquisition, "images"), (Start::Patient, "patient")] {
                let on = scene.start == start;
                let hint = "Begins again: turned planes and slabs are lost";
                if toolbar::choice(ui, on, text).on_hover_text(hint).clicked() && !on {
                    scene.set_start(start);
                    f.settings.patient_axes = start == Start::Patient;
                    f.wishes.push(Wish::SaveSettings);
                }
            }
        });
    });
}

fn single(ui: &mut Ui, scene: &mut Scene) {
    toolbar::group(ui, "Single View", |ui| {
        toolbar::rows(ui, |ui| {
            toolbar::choices(ui);
            for view in View::ALL {
                let on = scene.enlarged == Some(view);
                let hint = "Alone, or with the others again (or double-click it)";
                let button = toolbar::choice(ui, on, &format!("{view:?}"));
                let button = button.on_hover_text(hint);
                if button.clicked() {
                    scene.enlarged = (!on).then_some(view);
                    scene.active = view;
                }
            }
        });
    });
}

/// The phases of a series in time.
pub fn film(ui: &mut Ui, scene: &mut Scene, needs_gpu: bool) {
    let Some(time) = &mut scene.time else {
        return;
    };
    toolbar::group(ui, "4D Player", |ui| {
        toolbar::rows(ui, |ui| {
            row(ui, "Rate:", 28.0, |ui| {
                let slider = Slider::new(&mut time.per_second, 0.5..=30.0)
                    .fixed_decimals(1)
                    .suffix(" im/s");
                ui.spacing_mut().slider_width = 92.0;
                ui.add(slider).on_hover_text("Phases per second");
            });
            row(ui, "Pos:", 28.0, |ui| {
                let mut phase = time.store.current() + 1;
                ui.spacing_mut().slider_width = 92.0;
                let slider = Slider::new(&mut phase, 1..=time.len()).show_value(false);
                if ui.add(slider).on_hover_text("Phase").changed() {
                    time.playing = false;
                    time.go(phase - 1);
                }
                let (text, hint) = if time.playing {
                    ("Stop", "Stop (space)")
                } else {
                    ("Play", "Play (space)")
                };
                let button = ui.add_sized(vec2(44.0, toolbar::line(ui)), Button::new(text));
                let enabled = ui.is_enabled();
                button.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, hint));
                if button.on_hover_text(hint).clicked() {
                    time.playing = !time.playing;
                }
            });
            let shown = time.state(needs_gpu) == PhaseState::Shown;
            let color = if shown { theme::TEXT } else { theme::WARN };
            let what = &time.store.plan().dimension().attribute;
            let hint = format!("In the order of {what}");
            let label = RichText::new(time.label(time.store.current())).color(color);
            ui.allocate_ui_with_layout(
                vec2(200.0, toolbar::line(ui)),
                Layout::left_to_right(Align::Center),
                |ui| {
                    ui.add(egui::Label::new(label).truncate())
                        .on_hover_text(hint)
                },
            );
            let (fit, all) = (time.store.capacity(), time.len());
            if fit < all {
                let text = RichText::new(format!("{fit} of {all} in memory")).color(theme::DIM);
                ui.label(text).on_hover_text(
                    "The other phases are read again each time they are shown, so playing can be \
                     slower than the rate. More memory for volumes helps.",
                );
            }
        });
    });
}

// Fusion

fn fusion(ui: &mut Ui, w: &mut Window, f: &mut Frame) {
    let candidates = w.candidates();
    let idle = matches!(w.adding, Adding::Nothing | Adding::Failed(_));
    let mut chosen = None;
    let Some(scene) = w.scene_mut() else {
        return;
    };
    let possible = idle && scene.time.is_none();
    toolbar::group(ui, "Fusion", |ui| {
        toolbar::rows(ui, |ui| {
            let fused = scene.over.is_some();
            row(ui, "Series:", 42.0, |ui| {
                let shown = scene.over.as_ref().map(|o| o.layer.name.clone());
                let shown = shown.unwrap_or_else(|| "None".into());
                let any = possible && (fused || !candidates.is_empty());
                let menu = ui.add_enabled_ui(any, |ui| {
                    toolbar::popup(ui, "Lay a series over", &shown, MENU, false, |ui| {
                        for (id, name) in &candidates {
                            if ui.button(name).clicked() {
                                chosen = Some(*id);
                            }
                        }
                        if fused {
                            ui.separator();
                            if ui.button("Remove series on top").clicked() {
                                scene.remove_over();
                            }
                        }
                    });
                });
                menu.response
                    .on_disabled_hover_text("The study has no other series with several images");
            });
            ui.add_enabled_ui(scene.over.is_some(), |ui| {
                let mut percent = scene.over.as_ref().map_or(50.0, |o| o.opacity * 100.0);
                ui.spacing_mut().slider_width = 116.0;
                let slider = Slider::new(&mut percent, 0.0..=100.0)
                    .fixed_decimals(0)
                    .suffix(" %");
                if ui.add(slider).on_hover_text("Opacity").changed()
                    && let Some(over) = &mut scene.over
                {
                    over.opacity = percent / 100.0;
                }
                row(ui, "On top:", 42.0, |ui| {
                    let shown = match scene.show {
                        Show::Both => "Both",
                        Show::Base => "Base only",
                        Show::Over => "Top only",
                    };
                    toolbar::popup(ui, "Series on top", shown, MENU, true, |ui| {
                        ui.set_width(270.0);
                        on_top(ui, scene);
                    });
                });
            });
        });
    });
    if let Some(series) = chosen {
        w.fuse(series, &f.env);
    }
}

/// The volume on top: its colours, and how it is aligned.
fn on_top(ui: &mut Ui, scene: &mut Scene) {
    let crosshair = scene.planes.get().crosshair();
    let (show, of_over) = (&mut scene.show, &mut scene.window_of_over);
    let Some(over) = &mut scene.over else {
        return;
    };
    ui.label(RichText::new(&over.layer.name).color(theme::DIM));
    levels(ui, &mut over.layer);
    ui.separator();
    for (value, text) in [
        (Show::Both, "Both"),
        (Show::Base, "Base only"),
        (Show::Over, "Top only"),
    ] {
        ui.radio_value(show, value, text);
    }
    ui.add_enabled_ui(*show == Show::Both, |ui| {
        ui.checkbox(of_over, "Dragging changes the window on top");
    });
    ui.separator();
    ui.add_enabled_ui(*show == Show::Both, |ui| {
        opacity_kind(ui, &mut over.layer.look, &mut over.opacity);
    });
    ui.separator();
    ui.label("Alignment by points");
    let text = "Put the crosshair on the same landmark in each series, at least three times.";
    let text = RichText::new(text).size(theme::SMALL).color(theme::DIM);
    ui.add(egui::Label::new(text).wrap());
    ui.horizontal(|ui| {
        for (in_base, text, marked) in [
            (true, "Point in base", over.mark_base.is_some()),
            (false, "Point on top", over.mark_over.is_some()),
        ] {
            if ui.selectable_label(marked, text).clicked() {
                over.mark(crosshair, in_base);
            }
        }
    });
    let each = over.fusion.residuals().map(|r| r.each_mm.clone());
    let mut gone = None;
    for i in 0..over.pairs.len() {
        ui.horizontal(|ui| {
            // Only as long as the pairs are those that were used.
            let error = each.as_ref().filter(|e| e.len() == over.pairs.len());
            let error = error.map(|e| format!(", off by {}", crate::length::short(e[i])));
            ui.label(format!("Pair {}{}", i + 1, error.unwrap_or_default()));
            let hint = format!("Remove pair {}", i + 1);
            if theme::tool(ui, theme::Close, false, &hint).clicked() {
                gone = Some(i);
            }
        });
    }
    if let Some(i) = gone {
        over.pairs.remove(i);
    }
    ui.horizontal(|ui| {
        let any = !over.pairs.is_empty();
        if ui.add_enabled(any, Button::new("Align")).clicked() {
            over.align();
        }
        let aligned = over.fusion.residuals().is_some();
        let undo = ui.add_enabled(aligned, Button::new("Undo alignment"));
        if undo.clicked() {
            over.fusion.clear_registration();
        }
    });
    if let Some(e) = &over.align_error {
        ui.colored_label(theme::ERROR, e);
    }
}
