//! The toolbar of the 3D window, with the words of Horos and in groups of what belongs together,
//! and the line at the top for what the tool in the hand needs and says.

use super::crop::{self, Crop, Side};
use super::curve::OwnPreset;
use super::cuts::{Action, Cut, amount};
use super::endo::Spot;
use super::eye::SIDES;
use super::fusion::Adding;
use super::gpu::Detail;
use super::presets;
use super::scene::{Marked, Mode, Panel, Scene, Tool};
use super::stereo::How;
use super::turning::{Goal, Route};
use super::ui::{Frame, Wish, fraction, heading, memory};
use super::window::Window;
use crate::look::Glyph;
use crate::made;
use crate::mpr::bar::{self, item, row};
use crate::mpr::icons::Icon;
use crate::mpr::look::{CLUTS, Unit, full_range, presets};
use crate::theme;
use crate::toolbar::floating::{self, About, Row, Stage, Way};
use crate::toolbar::{self, Entry, Place};
use crate::viewer::icons::Icon::Movie;
use eframe::egui::{
    self, Button, Checkbox, Color32, DragValue, Key, Label, RichText, Slider, Ui, vec2,
};
use std::sync::Arc;
use viewer_engine::person_name;
use viewer_flight::Fill;
use viewer_types::Window as Levels;

/// Of the menus in the groups.
const MENU: f32 = 118.0;
const NAMES: f32 = 46.0;
pub const NAME: &str = "volume3d";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum What {
    Tools,
    Mode,
    Levels,
    Editor,
    Presets,
    File,
    Movie,
    Crop,
    Shading,
    Perspective,
    Sides,
    Reset,
    /// Without anything kept for the series.
    Afresh,
    Cuts,
    Surface,
    Measure,
    Bodies,
    Appearance,
    Text,
    Fit,
    /// Of the endoscope.
    Look,
    Organ,
    Fly,
    Stereo,
    /// Another series on top.
    Fusion,
    Phases,
}

fn row_of(what: What) -> Row {
    use What as W;
    match what {
        W::Tools => Row::Hand(7),
        W::Look => Row::Hand(5),
        W::Organ => Row::Opens(Glyph::Oval),
        W::Stereo => Row::Opens(Glyph::Glasses),
        W::Fusion => Row::Opens(Glyph::Fusion),
        W::Phases => Row::Tools(1),
        W::Levels => Row::Menu,
        W::Mode => Row::Opens(Glyph::Layers),
        W::File => Row::Opens(Glyph::Plus),
        W::Sides => Row::Opens(Glyph::Cube),
        W::Cuts => Row::Tools(2),
        _ => Row::Tools(1),
    }
}

/// Opens what belongs to the series on top, or closes it.
pub fn show_fusion(ctx: &egui::Context, tab: u32, on: bool) {
    floating::show(ctx, floating::id(NAME, tab), on.then_some(What::Fusion));
}

/// How much of the height is covered from below: by the dock, and by the settings of the
/// series on top, which are open while one looks at the picture.
pub fn covered(ui: &Ui, stage: &Stage) -> f32 {
    stage.covered_with(ui.ctx(), stage.images(), What::Fusion)
}

pub fn escape(ui: &Ui, id: egui::Id) -> bool {
    floating::escape::<What>(ui, id)
}

/// What belongs together, by the keys of [`entries`] and in their order.
pub const GROUPS: floating::Groups = &[
    ("Mouse", &["Mouse button function"]),
    (
        "Look",
        &[
            "Mode",
            "Organ",
            "WL/WW & CLUT",
            "3D Presets",
            "CLUT Editor",
            "Shading",
            "Appearance",
        ],
    ),
    ("Crop and cut", &["Crop", "Scissor State"]),
    ("Measure and combine", &["Measure", "ROI Volumes", "Fusion"]),
    ("Move", &["Fly Thru", "4D Player"]),
    (
        "View",
        &[
            "Orientations",
            "Perspective",
            "Stereo",
            "Annotations",
            "Fit",
            "Reset",
            "Begin Afresh",
        ],
    ),
    ("Save", &["DICOM File", "Movie Export", "Surface"]),
];

/// The one that is lowest goes into the menu first.
fn entries(w: &Window) -> Vec<Entry<What>> {
    use Place::{Offered, Usual};
    use What as W;
    let mut entries = Vec::new();
    if let Some(scene) = w.scene() {
        let volume = scene.mode == Mode::Volume;
        let inside = scene.endo.is_some();
        let is = |panel| scene.panel == Some(panel);
        let levels = if volume {
            "WL/WW & CLUT & Opacity"
        } else {
            "WL/WW & CLUT"
        };
        // The mouse.
        let hand = if inside { W::Look } else { W::Tools };
        entries.push(item(hand, "Mouse button function", Usual, 20, true));
        // How it looks.
        if inside {
            entries.push(item(W::Organ, "Organ", Usual, 19, false));
        } else {
            entries.push(item(W::Mode, "Mode", Usual, 19, false));
        }
        // The key stays the same, so that the settings are those of both.
        entries.push(match item(W::Levels, levels, Usual, 18, false) {
            Entry::Item(i) => Entry::Item(toolbar::Item {
                key: "WL/WW & CLUT",
                ..i
            }),
            space => space,
        });
        if volume {
            if !inside {
                let on = is(Panel::Presets);
                entries.push(item(W::Presets, "3D Presets", Usual, 16, on));
            }
            let on = is(Panel::Editor);
            entries.push(item(W::Editor, "CLUT Editor", Usual, 15, on));
            entries.push(item(W::Shading, "Shading", Usual, 9, false));
        }
        let on = is(Panel::Appearance);
        entries.push(item(W::Appearance, "Appearance", Usual, 8, on));
        // What is hidden.
        entries.push(item(W::Crop, "Crop", Usual, 13, scene.crop.on));
        if !inside {
            entries.push(item(W::Cuts, "Scissor State", Usual, 12, false));
        }
        // What is measured and laid over it.
        let measure = is(Panel::Measure);
        entries.push(item(W::Measure, "Measure", Usual, 13, measure));
        entries.push(item(W::Bodies, "ROI Volumes", Usual, 7, is(Panel::Bodies)));
        entries.push(item(W::Fusion, "Fusion", Usual, 11, scene.over.is_some()));
        // What moves.
        let rank = if inside { 17 } else { 10 };
        entries.push(item(W::Fly, "Fly Thru", Usual, rank, is(Panel::Fly)));
        if w.is_in_time() {
            entries.push(item(W::Phases, "4D Player", Usual, 18, is(Panel::Phases)));
        }
        entries.push(Entry::Space);
        // From where it is seen.
        entries.push(item(W::Sides, "Orientations", Usual, 14, false));
        if !inside {
            entries.push(item(W::Perspective, "Perspective", Usual, 4, false));
        }
        let stereo = scene.stereo.is_on();
        entries.push(item(W::Stereo, "Stereo", Usual, 1, stereo));
        entries.push(item(W::Text, "Annotations", Usual, 2, false));
        entries.push(item(W::Fit, "Fit", Offered, 6, false));
        entries.push(item(W::Reset, "Reset", Usual, 17, false));
        entries.push(item(W::Afresh, "Begin Afresh", Offered, 5, false));
        // What is kept of it.
        entries.push(item(W::File, "DICOM File", Usual, 6, false));
        entries.push(item(W::Movie, "Movie Export", Usual, 5, false));
        if !inside {
            let surface = is(Panel::Surface);
            entries.push(item(W::Surface, "Surface", Usual, 3, surface));
        }
    }
    entries
}

/// Everything that floats above the volume.
pub fn controls(ui: &mut Ui, w: &mut Window, f: &mut Frame, stage: &Stage) {
    film_file(ui, w, f);
    let about = About {
        close: "Close 3D",
        own_window: f.own_window,
        notes: &f.notes,
    };
    for way in stage.around(ui, &about) {
        f.wishes.push(match way {
            Way::Studies => Wish::Studies,
            Way::Controls => Wish::Controls,
            Way::Close => Wish::Close,
            Way::Window if f.own_window => Wish::Dock,
            Way::Window => Wish::TearOff,
        });
    }
    let asks = !matches!(w.adding, Adding::Nothing);
    let Some(scene) = w.scene_mut() else {
        return;
    };
    let notices = scene.notices();
    let news = news(ui.ctx(), scene);
    let says = has_to_say(scene, stage.hidden) || !news.is_empty();
    if says || asks || !notices.is_empty() {
        let mut answer = None;
        stage.told(ui, |ui| {
            if let Some(scene) = w.scene_mut().filter(|_| says) {
                ui.horizontal_wrapped(|ui| self::says(ui, scene, &news));
            }
            for text in &notices {
                let text = RichText::new(text).color(theme::WARN).size(12.0);
                ui.add(egui::Label::new(text).wrap());
            }
            if asks {
                answer = adding(ui, w, f);
            }
        });
        match answer {
            Some(Answer::Anyway) => w.fuse_anyway(),
            Some(Answer::Stop) => w.stop_adding(),
            Some(Answer::Again(series)) => w.fuse(series, &f.env),
            Some(Answer::Send(detail)) => w.try_on_top_again(detail),
            None => {}
        }
    }
    if stage.hidden {
        return;
    }
    let entries = entries(w);
    let mut look = std::mem::take(&mut f.settings.volume_toolbar);
    let how = (row_of, None);
    let changed = stage.dock(ui, NAME, &mut look, &entries, how, |ui, what| {
        tool(ui, w, f, what);
    });
    f.settings.volume_toolbar = look;
    if changed {
        f.wishes.push(Wish::SaveSettings);
    }
}

fn tool(ui: &mut Ui, w: &mut Window, f: &mut Frame, what: What) {
    let patient = w.study.as_ref().map(|s| person_name(&s.row.patient_name));
    let tab = w.tab;
    if what == What::Phases {
        let on = w.scene().is_some_and(|s| s.panel == Some(Panel::Phases));
        let all = w.phases().is_some();
        let hint = match all {
            true => "4D Player: the phases one after the other (space)",
            false => "4D Player: load all phases of this series, to play them",
        };
        if toolbar::button(ui, "4D Player", Movie, on, hint).clicked() {
            if !all {
                w.all_phases(&f.env);
            } else if let Some(scene) = w.scene_mut() {
                scene.panel = (!on).then_some(Panel::Phases);
            }
        }
        return;
    }
    if what == What::Fusion {
        fusion(ui, w, f);
        return;
    }
    let Some(scene) = w.scene_mut() else {
        return;
    };
    match what {
        What::Fusion | What::Phases => {}
        What::Tools | What::Look => {
            let tools = if what == What::Look {
                &INSIDE[..]
            } else {
                &TOOLS
            };
            let choices = tools.iter();
            let choices = choices.map(|&(t, name, hint)| (t, t, scene.tool == t, hint, name));
            let group = "Mouse button function";
            let clicked = toolbar::group(ui, group, |ui| floating::hand_with_names(ui, choices));
            if let Some(tool) = clicked {
                scene.tool = tool;
                let id = floating::id(NAME, tab);
                match tool {
                    Tool::Window => floating::toggle(ui.ctx(), id, What::Levels, None),
                    _ => floating::show::<What>(ui.ctx(), id, None),
                }
            }
        }
        What::Mode => modes(ui, scene),
        What::Organ => organ(ui, scene),
        What::Stereo => stereo(ui, scene),
        What::Fly => {
            let hint = "Fly Thru: key positions, and the flight between them";
            panel(ui, scene, "Fly Thru", Panel::Fly, hint);
        }
        What::Levels if scene.mode == Mode::Volume => rendering(ui, scene),
        What::Levels => {
            let volume = scene.volume.clone();
            toolbar::group(ui, "WL/WW & CLUT", |ui| {
                bar::levels_of(ui, Some(&volume), &mut scene.look);
            });
        }
        What::Editor => {
            let hint = "CLUT editor: opacity and colours over the values";
            panel(ui, scene, "CLUT Editor", Panel::Editor, hint);
        }
        What::Presets => {
            let hint = "3D Presets: opacity and colours for tissues, with small pictures";
            panel(ui, scene, "3D Presets", Panel::Presets, hint);
        }
        What::File => files(ui, scene, patient.as_deref(), f),
        What::Movie => film(ui, scene, patient.as_deref(), f),
        What::Crop => cropping(ui, scene),
        What::Shading => {
            let on = scene.curve.shading;
            let hint = "Shading: light from the viewer on surfaces";
            if toolbar::button(ui, "Shading", Panel::Shading, on, hint).clicked() {
                scene.curve.shading = !on;
            }
        }
        What::Perspective => {
            let on = scene.eye.perspective;
            let hint = "Perspective: near parts are larger";
            if toolbar::button(ui, "Perspective", Glyph::Eye, on, hint).clicked() {
                scene.set_perspective(!on);
            }
        }
        What::Sides => sides(ui, scene),
        What::Reset => {
            let hint = match scene.endo {
                Some(_) => "Back to where the camera began (R)",
                None => "View as at the start (R)",
            };
            if toolbar::button(ui, "Reset", Icon::Reset, false, hint).clicked() {
                scene.reset();
            }
        }
        What::Afresh => {
            let hint = "Begin afresh: view, curve, crop, cuts and path as at the first opening (Ctrl+Shift+R)";
            if toolbar::button(ui, "Begin Afresh", Icon::Reset, false, hint).clicked() {
                scene.begin_afresh();
            }
        }
        What::Cuts => cuts(ui, scene, f),
        What::Surface => {
            let hint = "Surface: triangles for other programs, as STL or OBJ";
            panel(ui, scene, "Surface", Panel::Surface, hint);
        }
        What::Measure => {
            let on = scene.panel == Some(Panel::Measure);
            let hint = "Measure: lengths and named points in the volume, saved with the study (L)";
            if toolbar::button(ui, "Measure", Panel::Measure, on, hint).clicked() {
                match on {
                    true => (scene.panel, scene.tool) = (None, Tool::Turn),
                    false => scene.measure_with(Tool::Length),
                }
            }
        }
        What::Bodies => {
            let on = scene.panel == Some(Panel::Bodies);
            let hint = "ROI Volumes: ROIs over several images as bodies, with their volumes (V)";
            if toolbar::button(ui, "ROI Volumes", Panel::Bodies, on, hint).clicked() {
                match on {
                    true => scene.panel = None,
                    false => scene.show_bodies(None),
                }
            }
        }
        What::Appearance => {
            let on = scene.panel == Some(Panel::Appearance);
            let hint = "Appearance: slab, surfaces, shading values, background and cube (A)";
            if toolbar::button(ui, "Appearance", Panel::Appearance, on, hint).clicked() {
                super::appearance::show_panel(scene);
            }
        }
        What::Text => {
            let on = f.settings.text;
            let hint = "Text on images";
            if toolbar::button(ui, "Annotations", Icon::Text, on, hint).clicked() {
                f.settings.text = !on;
                f.wishes.push(Wish::SaveSettings);
            }
        }
        What::Fit => {
            let hint = match scene.endo {
                Some(_) => "Look along the longest free way (F)",
                None => "Whole volume in the picture (F)",
            };
            if toolbar::button(ui, "Fit", Icon::Fit, false, hint).clicked() {
                scene.fit();
            }
        }
    }
}

/// In the order of Horos, with the names below them.
const TOOLS: [(Tool, &str, &str); 7] = [
    (Tool::Window, "WL/WW", "Window Level (W, or hold Alt)"),
    (Tool::Pan, "Move", "Move (M, Ctrl, or the middle button)"),
    (
        Tool::Zoom,
        "Zoom",
        "Zoom (Z, Shift, the right button, or Ctrl and the wheel)",
    ),
    (
        Tool::Roll,
        "Rotate",
        "Rotate the picture (hold Ctrl and Shift)",
    ),
    (
        Tool::Turn,
        "3D Rotate",
        "3D Rotate (T, or hold Ctrl and Alt)",
    ),
    (
        Tool::Scissor,
        "Scissor",
        "Scissor: draw around what is to be hidden (S)",
    ),
    (
        Tool::Connected,
        "Bone removal",
        "Bone removal: click it to hide all that is connected (B)",
    ),
];

/// Of the endoscope. What it holds is flown and not turned.
const INSIDE: [(Tool, &str, &str); 5] = [
    (
        Tool::Turn,
        "Look round",
        "Look round (T, or Left and Right)",
    ),
    (
        Tool::Zoom,
        "Fly ahead",
        "Fly ahead and back (Z, the right button, the wheel, or Up and Down)",
    ),
    (
        Tool::Pan,
        "Sideways",
        "Move sideways (M, Ctrl, or the middle button)",
    ),
    (
        Tool::Roll,
        "Rotate",
        "Rotate the picture (hold Ctrl and Shift)",
    ),
    (
        Tool::Window,
        "Wall",
        "Where the wall begins (W, or hold Alt)",
    ),
];

/// What fills the organ decides what is wall.
fn organ(ui: &mut Ui, scene: &mut Scene) {
    let now = scene.endo.map(|e| e.fill);
    toolbar::group(ui, "Organ", |ui| {
        toolbar::rows(ui, |ui| {
            toolbar::choices(ui);
            for (fill, name, hint) in [
                (
                    Fill::Air,
                    "Air",
                    "Colon, airways: air inside, and the wall is brighter",
                ),
                (
                    Fill::Contrast,
                    "Contrast",
                    "Vessels with contrast: bright inside, and the wall is darker",
                ),
            ] {
                let choice = toolbar::choice(ui, now == Some(fill), name);
                if choice.on_hover_text(hint).clicked() {
                    scene.go_inside(fill);
                }
            }
        });
    });
}

fn stereo(ui: &mut Ui, scene: &mut Scene) {
    toolbar::group(ui, "Stereo", |ui| {
        toolbar::rows(ui, |ui| {
            row(ui, "Picture:", NAMES, |ui| {
                toolbar::choices(ui);
                for (how, name, hint) in How::ALL {
                    let choice = toolbar::choice(ui, scene.stereo.how == how, name);
                    if choice.on_hover_text(hint).clicked() {
                        scene.set_stereo(how);
                    }
                }
            });
            if !scene.stereo.is_on() {
                return;
            }
            row(ui, "Eyes:", NAMES, |ui| {
                if let Some(mut mm) = scene.eye_distance() {
                    let speed = mm / 100.0;
                    let field = DragValue::new(&mut mm).speed(speed).max_decimals(1);
                    let field = ui.add(field.suffix(" mm"));
                    let hint = "Distance of the eyes, in the size of the patient. More is deeper";
                    if field.on_hover_text(hint).changed() {
                        scene.set_eye_distance(mm);
                    }
                    dim(ui, &format!("{:.1}°", scene.stereo.degrees));
                }
            });
        });
    });
}

/// Another series on top, with the words of MPR.
fn fusion(ui: &mut Ui, w: &mut Window, f: &mut Frame) {
    let candidates = w.candidates();
    let in_time = w.phases().is_some();
    let idle = matches!(w.adding, Adding::Nothing | Adding::Failed(..)) && !in_time;
    let mut chosen = None;
    let Some(scene) = w.scene_mut() else {
        return;
    };
    let volume_rendering = scene.mode == Mode::Volume;
    let mut remove = false;
    toolbar::group(ui, "Fusion", |ui| {
        toolbar::rows(ui, |ui| {
            row(ui, "Series:", NAMES, |ui| {
                let shown = scene.over.as_ref().map(|o| o.name.clone());
                let fused = shown.is_some();
                let shown = shown.unwrap_or_else(|| "None".into());
                let any = idle && (fused || !candidates.is_empty());
                let menu = ui.add_enabled_ui(any, |ui| {
                    toolbar::popup(ui, "Lay a series over", &shown, MENU, false, |ui| {
                        for (id, name) in &candidates {
                            if ui.button(name).clicked() {
                                chosen = Some(*id);
                            }
                        }
                        if fused {
                            ui.separator();
                            remove = ui.button("Remove series on top").clicked();
                        }
                    });
                });
                menu.response.on_disabled_hover_text(match in_time {
                    true => "Another series lies over one phase only: open that by itself",
                    false => "The study has no other series with several images",
                });
            });
            let Some(over) = &mut scene.over else {
                return;
            };
            row(ui, "Opacity:", NAMES, |ui| {
                let mut percent = over.opacity * 100.0;
                let slider = Slider::new(&mut percent, 0.0..=100.0);
                let slider = ui.add(slider.fixed_decimals(0).suffix(" %"));
                if slider
                    .on_hover_text("Opacity of the series on top")
                    .changed()
                {
                    over.opacity = percent / 100.0;
                }
            });
            row(ui, "On top:", NAMES, |ui| {
                let shown = CLUTS[over.look.clut].name;
                toolbar::popup(ui, "Series on top", shown, MENU, true, |ui| {
                    ui.set_width(270.0);
                    ui.label(RichText::new(&over.name).color(theme::DIM));
                    let volume = Arc::clone(over.volume());
                    bar::levels_of(ui, Some(&volume), &mut over.look);
                    ui.separator();
                    ui.checkbox(&mut over.own_window, "Dragging changes the window on top");
                    // In a volume rendering it always grows with the value.
                    if !volume_rendering {
                        ui.separator();
                        bar::opacity_kind(ui, &mut over.look, &mut over.opacity);
                    }
                });
            });
        });
    });
    if remove {
        scene.remove_over();
    }
    if let Some(series) = chosen {
        w.fuse(series, &f.env);
    }
}

/// What the user says to a series that is to come on top.
enum Answer {
    Anyway,
    Stop,
    Again(viewer_library::SeriesId),
    Send(Detail),
}

fn adding(ui: &mut Ui, w: &Window, f: &mut Frame) -> Option<Answer> {
    let mut answer = None;
    ui.horizontal_wrapped(|ui| {
        let mut button = |ui: &mut Ui, text: &str, hint: &str, is: Answer| {
            let button = ui.button(text);
            let button = if hint.is_empty() {
                button
            } else {
                button.on_hover_text(hint)
            };
            if button.clicked() {
                answer = Some(is);
            }
        };
        match &w.adding {
            Adding::Nothing => {}
            Adding::Finding(..) | Adding::Loading(..) => {
                ui.label("Loading the other series");
                if let Adding::Loading(_, job) = &w.adding {
                    let p = job.progress();
                    theme::progress(ui, 200.0, fraction(p.done, p.total));
                }
                button(ui, "Cancel the other series", "", Answer::Stop);
            }
            Adding::Failed(reason, again) => {
                let text = "The other series cannot be laid over this one.";
                ui.colored_label(theme::ERROR, format!("{text} {reason}"));
                if let Some(series) = again {
                    memory(ui, f);
                    button(ui, "Try again", "", Answer::Again(*series));
                }
                button(ui, "Close message", "", Answer::Stop);
            }
            Adding::Refused(layer, refusal) => {
                let text = format!(
                    "\"{}\" was not laid over the volume: {refusal}. Their positions may not fit \
                     together.",
                    layer.name
                );
                ui.colored_label(theme::WARN, text);
                button(ui, "Leave it out", "", Answer::Stop);
                let hint = "The picture then stays marked as fused by your choice";
                button(ui, "Fuse anyway", hint, Answer::Anyway);
            }
            Adding::NoRoom(over, error) => {
                let text = format!(
                    "\"{}\" cannot be sent to the graphics device: {error}.",
                    over.name
                );
                ui.colored_label(theme::ERROR, text);
                let detail = w.scene().map_or(Detail::Full, |s| s.detail);
                if detail == Detail::Full {
                    let hint = "Both volumes then take an eighth of the memory. Small structures \
                                can be missing.";
                    let half = Answer::Send(Detail::Coarser);
                    button(ui, "Use half the resolution", hint, half);
                }
                button(ui, "Try again", "", Answer::Send(detail));
                button(ui, "Leave it out", "", Answer::Stop);
            }
        }
    });
    answer
}

fn panel(ui: &mut Ui, scene: &mut Scene, name: &str, panel: Panel, hint: &str) {
    let on = scene.panel == Some(panel);
    if toolbar::button(ui, name, panel, on, hint).clicked() {
        scene.panel = (!on).then_some(panel);
    }
}

fn modes(ui: &mut Ui, scene: &mut Scene) {
    toolbar::group(ui, "Mode", |ui| {
        toolbar::rows(ui, |ui| {
            toolbar::choices(ui);
            for mode in [Mode::Volume, Mode::MinIp, Mode::Mip, Mode::Mean] {
                let choice = toolbar::choice(ui, scene.mode == mode, mode.name());
                if choice.on_hover_text(mode.hint()).clicked() {
                    scene.mode = mode;
                }
            }
        });
    });
}

/// Window and colours of volume rendering: the ends of the curve, which a drag over the
/// picture moves too, and its colours.
fn rendering(ui: &mut Ui, scene: &mut Scene) {
    let unit = scene.unit();
    let volume = scene.volume.clone();
    toolbar::group(ui, "WL/WW & CLUT & Opacity", |ui| {
        toolbar::rows(ui, |ui| {
            row(ui, "WL/WW:", NAMES, |ui| {
                let now = scene.curve.window();
                let near = |w: Levels| {
                    let far = (w.center - now.center).abs() + (w.width - now.width).abs();
                    far <= 1e-6 * now.width.abs()
                };
                let lists = presets(&volume);
                let shown = lists.iter().flatten().find(|p| near(p.window()));
                let shown = shown.map_or("Other", |p| &p.name);
                toolbar::popup(ui, "WL/WW", shown, MENU, false, |ui| {
                    if ui.button("Full dynamic").clicked() {
                        scene.curve.set_window(full_range(&volume));
                    }
                    for list in lists.iter().filter(|l| !l.is_empty()) {
                        ui.separator();
                        for p in list {
                            if ui.button(unit.preset(p)).clicked() {
                                scene.curve.set_window(p.window());
                            }
                        }
                    }
                });
            });
            row(ui, "CLUT:", NAMES, |ui| {
                toolbar::popup(ui, "CLUT", "Colours", MENU, false, |ui| {
                    if let Some(i) = bar::cluts(ui, |_| false) {
                        scene.curve.use_table(i);
                        scene.chosen = None;
                    }
                });
            });
            row(ui, "Opacity:", NAMES, |ui| ends(ui, scene, &unit));
            if let Some(images) = scene.of_images {
                row(ui, "Images:", NAMES, |ui| {
                    let other = scene.curve.window() != images;
                    let button = Button::new("Use the window of the images");
                    let button = ui.add_enabled(other, button);
                    let button = button.on_disabled_hover_text("It is used");
                    if button.on_hover_text(unit.window(images)).clicked() {
                        scene.curve.set_window(images);
                    }
                });
            }
        });
    });
}

/// Where the opacity begins and ends.
fn ends(ui: &mut Ui, scene: &mut Scene, unit: &Unit) {
    let w = scene.curve.window();
    let mut ends = [w.center - w.width / 2.0, w.center + w.width / 2.0].map(|v| v * unit.factor);
    let speed = (w.width * unit.factor).abs() / 200.0;
    let digits = if speed > 0.5 { 0 } else { 3 };
    let mut changed = false;
    for (hint, end) in ["From", "To"].into_iter().zip(&mut ends) {
        let field = DragValue::new(end).speed(speed).max_decimals(digits);
        // The menu shows no names of rows, and two bare numbers say nothing there.
        let field = if egui::containers::menu::is_in_menu(ui) {
            let name = if hint == "From" {
                "Opacity from "
            } else {
                "to "
            };
            ui.add(field.prefix(name))
        } else {
            ui.add_sized(vec2(MENU / 2.0 - 2.0, toolbar::line(ui)), field)
        };
        let hint = format!("{hint}, {}", unit.name);
        let field = field.on_hover_text(hint.trim_end_matches(", "));
        changed |= field.changed();
    }
    if changed && ends[1] > ends[0] {
        let [low, high] = ends.map(|v| v / unit.factor);
        scene.curve.set_window(Levels {
            center: (low + high) / 2.0,
            width: high - low,
        });
    }
}

/// Beside the picture, which shows at once what is chosen here: those of the user, and those of
/// the program in the groups of Horos, with small pictures of this volume.
pub fn preset_panel(ui: &mut Ui, scene: &mut Scene, f: &mut Frame) {
    own_presets(ui, scene, f);
    let (hounsfield, images) = (scene.is_hounsfield(), scene.look.window);
    let wake = Arc::clone(&scene.wake);
    let small = scene
        .small
        .get(ui.ctx(), &scene.volume, images, &wake)
        .to_vec();
    let all = presets::offered(hounsfield, images);
    let now = scene.curve.name.clone();
    let mut taken = None;
    let apart = 8.0;
    ui.spacing_mut().item_spacing = vec2(apart, 6.0);
    let across = ((ui.available_width() + apart) / (presets::TILE + apart)).floor();
    let across = (across as usize).max(1);
    // The one in use is seen when the panel is opened.
    let id = ui.scope_id().with("seen");
    let frame = ui.ctx().cumulative_frame_nr();
    let before = ui.data_mut(|d| d.get_temp_mut_or(id, 0u64).to_owned());
    let opened = before + 1 < frame;
    ui.data_mut(|d| d.insert_temp(id, frame));
    let mut from = 0;
    for group in all.chunk_by(|a, b| a.group == b.group) {
        let name = match group[0].group {
            "" => "Usual",
            name => name,
        };
        heading(ui, name);
        for (row, line) in group.chunks(across).enumerate() {
            ui.horizontal_top(|ui| {
                for (i, preset) in line.iter().enumerate() {
                    let at = from + row * across + i;
                    let picture = small.get(at).and_then(Option::as_ref);
                    let on = now == preset.name;
                    let tile = presets::tile(ui, preset, picture, on);
                    if tile.clicked() {
                        taken = Some(at);
                    }
                    if on && opened {
                        tile.scroll_to_me(Some(egui::Align::Center));
                    }
                }
            });
        }
        from += group.len();
    }
    if let Some(preset) = taken.and_then(|i| all.into_iter().nth(i)) {
        scene.curve = preset.curve;
        scene.chosen = None;
        scene.appearance.background = preset.background;
        scene.appearance.smooth = preset.smooth;
    }
}

/// Those of the user, and the way to a new one.
fn own_presets(ui: &mut Ui, scene: &mut Scene, f: &mut Frame) {
    let (hounsfield, images) = (scene.is_hounsfield(), scene.look.window);
    if f.own.iter().any(|p| p.is_for(hounsfield)) {
        heading(ui, "Your own");
    }
    let mut gone = None;
    for (i, preset) in f.own.iter().enumerate() {
        if !preset.is_for(hounsfield) {
            continue;
        }
        ui.horizontal(|ui| {
            let on = scene.curve.name == preset.name;
            let room = ui.available_width() - 38.0;
            let button = Button::new(&preset.name).selected(on).truncate();
            if ui.add(button.min_size(vec2(room, 0.0))).clicked()
                && let Some(curve) = preset.curve(images)
            {
                scene.curve = curve;
                scene.chosen = None;
            }
            let hint = format!("Remove the preset {}", preset.name);
            if theme::tool(ui, theme::Close, false, &hint).clicked() {
                gone = Some(i);
            }
        });
    }
    if let Some(i) = gone {
        f.own.remove(i);
        f.wishes.push(Wish::SaveSettings);
    }
    if scene.naming.is_some() {
        name_preset(ui, scene, f);
    } else if ui.button("Save as preset…").clicked() {
        scene.naming = Some(String::new());
    }
}

fn name_preset(ui: &mut Ui, scene: &mut Scene, f: &mut Frame) {
    let (hounsfield, images) = (scene.is_hounsfield(), scene.look.window);
    let Some(text) = &mut scene.naming else {
        return;
    };
    let field = egui::TextEdit::singleline(text)
        .hint_text("Name of the preset")
        .desired_width(180.0)
        .char_limit(OwnPreset::LONGEST);
    let field = ui.add(field);
    if text.is_empty() && !field.has_focus() && !field.lost_focus() {
        field.request_focus();
    }
    let enter = field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
    let mut close = field.lost_focus() && ui.input(|i| i.key_pressed(Key::Escape));
    let new = OwnPreset::new(text, &scene.curve, hounsfield, images);
    let there = |p: &OwnPreset| new.as_ref().is_some_and(|n| n.replaces(p));
    let there = f.own.iter().position(there);
    ui.horizontal(|ui| {
        let save = if there.is_some() { "Replace" } else { "Save" };
        let save = ui.add_enabled(new.is_some(), Button::new(save));
        if (save.clicked() || enter)
            && let Some(new) = new
        {
            match there {
                Some(i) => f.own[i] = new,
                None => f.own.push(new),
            }
            f.wishes.push(Wish::SaveSettings);
            close = true;
        }
        close |= ui.button("Cancel").clicked();
    });
    let text = "For all patients, so without a name of one.";
    ui.label(RichText::new(text).size(theme::SMALL).color(theme::DIM));
    if close {
        scene.naming = None;
    }
}

/// The picture for the study and for other programs.
fn files(ui: &mut Ui, scene: &mut Scene, patient: Option<&str>, f: &Frame) {
    let patient = patient.filter(|_| !f.hide_identity);
    let full = scene.is_full();
    let (mut file, mut study, mut hand) = (false, false, None);
    toolbar::group(ui, "DICOM File", |ui| {
        toolbar::rows(ui, |ui| {
            let mut button = |text, on| {
                let size = vec2(108.0, toolbar::line(ui));
                let button = Button::new(text).min_size(size);
                let button = ui.add_enabled(full && on, button);
                let button = button.on_disabled_hover_text("As soon as the full picture is there");
                button.clicked()
            };
            study = button("Add to the study", scene.ids.is_some());
            file = button("Save as PNG…", true);
            let name = Checkbox::new(&mut scene.saving.with_name, "With names on it");
            ui.add_enabled(patient.is_some(), name)
                .on_hover_text("Those of the patient and of the series");
            hand = made::buttons(ui, "The picture", full, &made::ALL[..2]);
        });
    });
    if let Some(to) = hand {
        scene.hand_on(to, ui.pixels_per_point(), f.env.gfx, f.env.services);
    }
    let patient = patient.filter(|_| scene.saving.with_name);
    if let (true, Some(gfx)) = (file || study, f.env.gfx) {
        let scale = ui.pixels_per_point();
        let done = match (scene.drawing(gfx, scale, patient), scene.ids) {
            (None, _) => Err("The picture is not finished yet.".into()),
            (Some(drawing), Some(ids)) if study => {
                scene.save_in_study(drawing, gfx, &f.env.services, ids)
            }
            (Some(drawing), _) => scene.save_png(drawing, gfx, &f.env.services),
        };
        if let Err(e) = done {
            scene.saving.said = Some(Err(e));
        }
    }
}

/// The volume turning once around, as a film.
fn film(ui: &mut Ui, scene: &mut Scene, patient: Option<&str>, f: &Frame) {
    let hint = "Movie Export: the volume turning once around, or a flight, as MP4 or PNG images";
    toolbar::menu(ui, "Movie Export", Movie, hint, true, |ui| {
        if scene.endo.is_some() {
            super::fly_ui::export(ui, scene, f);
            return;
        }
        if scene.phases.is_some() {
            super::phases::export(ui, scene, f);
            ui.separator();
        }
        let turning = &mut scene.turning;
        let way = &mut turning.way;
        for (on, texts, hint) in [
            (
                &mut way.half,
                ["360°", "180°"],
                "Once around, or to the other side",
            ),
            (
                &mut way.vertical,
                ["Horizontal", "Vertical"],
                "Around the upright line of the picture, or over head and feet",
            ),
        ] {
            ui.horizontal(|ui| {
                for (value, text) in [false, true].into_iter().zip(texts) {
                    ui.radio_value(on, value, text).on_hover_text(hint);
                }
            });
        }
        ui.horizontal(|ui| {
            ui.label("Turning in");
            let field = DragValue::new(&mut turning.seconds).range(1.0..=60.0);
            ui.add(field.max_decimals(1).suffix(" s"));
            ui.label("with");
            ui.add(DragValue::new(&mut turning.count).range(12..=360));
            ui.label("images");
        });
        let name = Checkbox::new(&mut scene.saving.with_name, "With names on it");
        ui.add_enabled(patient.is_some() && !f.hide_identity, name)
            .on_hover_text("Those of the patient and of the series");
        let ready = scene.is_full() && !scene.turning.is_busy();
        let save = ui.add_enabled(ready, Button::new("Save as movie…"));
        let save = save.on_disabled_hover_text("As soon as the full picture is there");
        if save.clicked() {
            if let Err(e) = scene.ask_for_film(Route::Turn, &f.env.services) {
                scene.turning.said = Some(Err(e));
            }
            ui.close();
        }
        let [w, h] = scene.seen_size().map(u64::from);
        let count = scene.turning.count;
        let mb = (w * h * 3 * u64::from(count)).div_ceil(1 << 20);
        let study = ui.add_enabled(
            ready && scene.ids.is_some(),
            Button::new("Add turning to the study"),
        );
        let study = study.on_disabled_hover_text("As soon as the full picture is there");
        let study = study.on_hover_text(format!("A new series of {count} images, about {mb} MB"));
        if let (true, Some((study, series))) = (study.clicked(), scene.ids) {
            scene
                .turning
                .give((Goal::Study(study, series), Route::Turn));
            ui.close();
        }
        if scene.fly.flight.count() > 0 {
            ui.separator();
            super::fly_ui::export(ui, scene, f);
        }
    });
}

/// Begins with the film when the user has chosen a file. The menu is closed by then.
fn film_file(ui: &Ui, w: &mut Window, f: &Frame) {
    let patient = w.study.as_ref().map(|s| person_name(&s.row.patient_name));
    let (Some(scene), Some(gfx)) = (w.scene_mut(), f.env.gfx) else {
        return;
    };
    let Some(film) = scene.film_file() else {
        return;
    };
    let named = scene.saving.with_name && !f.hide_identity;
    let patient = patient.as_deref().filter(|_| named);
    let scale = ui.pixels_per_point();
    if let Err(e) = scene.film(film, scale, patient, gfx, &f.env.services) {
        scene.turning.said = Some(Err(e));
    }
}

fn cropping(ui: &mut Ui, scene: &mut Scene) {
    toolbar::group(ui, "Crop", |ui| {
        let hint = "Crop box: drag its handles in the picture";
        let on = scene.crop.on;
        if toolbar::button(ui, "Crop", Panel::Crop, on, hint).clicked() {
            scene.set_crop(!on);
        }
        if floating::is_in_dock(ui) {
            return;
        }
        toolbar::rows(ui, |ui| {
            let hides = scene.crop.hides();
            let shown = if hides { "Cropped" } else { "Whole" };
            toolbar::popup(ui, "Sides of the crop box", shown, 66.0, true, |ui| {
                ui.spacing_mut().slider_width = 118.0;
                for side in Side::ALL {
                    crop_side(ui, scene, side);
                }
            });
            let whole = Button::new("Whole volume");
            if ui.add_enabled(!scene.crop.is_whole(), whole).clicked() {
                scene.crop = Crop::whole(scene.crop.on);
            }
        });
    });
}

fn crop_side(ui: &mut Ui, scene: &mut Scene, side: Side) {
    let mut name = crop::name(side, &scene.whole);
    if scene.volume.sides_unknown() {
        name += "?";
    }
    let at = scene.crop.get(side);
    let mut percent = if side.high { 1.0 - at } else { at } * 100.0;
    ui.horizontal(|ui| {
        ui.add_sized(vec2(26.0, 18.0), Label::new(&name));
        let slider = Slider::new(&mut percent, 0.0..=100.0)
            .fixed_decimals(1)
            .suffix(" %");
        let hint = format!("Part of the volume hidden from the {name} side");
        if ui.add(slider).on_hover_text(hint).changed() {
            let part = percent / 100.0;
            scene.set_crop(true);
            scene.set_side(side, if side.high { 1.0 - part } else { part });
        }
    });
}

fn sides(ui: &mut Ui, scene: &mut Scene) {
    toolbar::group(ui, "Orientations", |ui| {
        toolbar::rows(ui, |ui| {
            toolbar::choices(ui);
            for (i, (from, text)) in SIDES.iter().enumerate() {
                let hint = format!("Seen from there (key {})", i + 1);
                let button = if toolbar::floats(ui) {
                    toolbar::word(ui, text)
                } else {
                    ui.button(*text)
                };
                if button.on_hover_text(hint).clicked() {
                    scene.look_from(*from);
                }
            }
        });
    });
}

/// What is hidden, and the way back.
fn cuts(ui: &mut Ui, scene: &mut Scene, f: &Frame) {
    let state = scene.cuts.state;
    let mut action = None;
    toolbar::group(ui, "Scissor State", |ui| {
        ui.add_enabled_ui(!scene.cuts.is_busy(), |ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            for (name, icon, hint, some, what) in [
                (
                    "Undo",
                    Icon::Undo,
                    "Undo the last cut (Ctrl+Z)",
                    state.undo > 0,
                    Action::Undo,
                ),
                (
                    "Redo",
                    Icon::Redo,
                    "Redo the cut (Ctrl+Y)",
                    state.redo > 0,
                    Action::Redo,
                ),
            ] {
                let button =
                    ui.add_enabled_ui(some, |ui| toolbar::button(ui, name, icon, false, hint));
                if button.inner.clicked() {
                    action = Some(what);
                }
            }
            if floating::is_in_dock(ui) {
                return;
            }
            toolbar::rows(ui, |ui| {
                let all = Button::new("Show everything");
                if ui.add_enabled(state.voxels > 0, all).clicked() {
                    action = Some(Action::ShowAll);
                }
                toolbar::popup(ui, "Files of cuts", "File", 88.0, false, |ui| {
                    let save = ui.add_enabled(state.voxels > 0, Button::new("Save cuts…"));
                    let save = save.clicked();
                    if (save || ui.button("Open cuts…").clicked())
                        && let Err(e) = scene.ask_file(save, f.env.services.tasks)
                    {
                        scene.cuts.said = Some(Err(e));
                    }
                });
            });
        });
    });
    if let Some(action) = action {
        scene.cut(action);
    }
}

// What is said at the top

/// What the tool in the hand needs, what is going on, and what was found. While the controls are
/// hidden only what goes on by itself or needs an answer.
fn has_to_say(scene: &Scene, hidden: bool) -> bool {
    let cuts = &scene.cuts;
    let more = scene.endo.is_none() && matches!(scene.tool, Tool::Scissor | Tool::Connected)
        || scene.marked_text().is_some()
        || scene.as_left
        || cuts.state.voxels > 0;
    more && !hidden
        || scene.spot().is_some_and(|s| s != Spot::Free)
        || scene.turning.progress().is_some()
        || cuts.progress().is_some()
        || cuts.asks()
}

/// What has gone well is said for a while. Errors stay.
const LASTS: f64 = 8.0;

fn said(scene: &mut Scene) -> [&mut Option<Result<String, String>>; 3] {
    [
        &mut scene.cuts.said,
        &mut scene.saving.said,
        &mut scene.turning.said,
    ]
}

/// What was done lately, with its place in [`said`].
fn news(ctx: &egui::Context, scene: &mut Scene) -> Vec<(usize, String)> {
    let now = ctx.input(|i| i.time);
    let texts = said(scene).map(|s| s.as_ref()?.as_ref().ok().cloned());
    let mut news = Vec::new();
    for (i, (text, since)) in texts.into_iter().zip(&mut scene.said_since).enumerate() {
        let Some(text) = text else {
            *since = None;
            continue;
        };
        let since = match since {
            Some((known, since)) if *known == text => *since,
            _ => since.insert((text.clone(), now)).1,
        };
        let left = LASTS - (now - since);
        if left > 0.0 {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(left));
            news.push((i, text));
        }
    }
    news
}

fn says(ui: &mut Ui, scene: &mut Scene, news: &[(usize, String)]) {
    {
        if let Some([done, all]) = scene.turning.progress() {
            ui.label(format!("Movie, {done} of {all} images"));
            theme::progress(ui, 130.0, Some(done as f32 / all as f32));
            if ui.button("Stop the movie").clicked() {
                scene.stop_film();
            }
            return;
        }
        if let Some((name, part)) = scene.cuts.progress() {
            ui.label(name);
            theme::progress(ui, 130.0, part);
            if ui.button("Stop").clicked() {
                scene.cuts.cancel();
            }
            return;
        }
        if scene.cuts.asks() {
            let text = "This cut needs too much memory to be undone later.";
            ui.colored_label(theme::WARN, text);
            let mut action = None;
            for (text, yes) in [("Cut anyway", true), ("Leave it", false)] {
                if ui.button(text).clicked() {
                    action = scene.cuts.answer(yes);
                }
            }
            if let Some(action) = action {
                scene.cut(action);
            }
            return;
        }
        let nowhere = match scene.spot() {
            Some(Spot::Wall) => "The camera is in a wall, so there is nothing to see.",
            Some(Spot::Outside) => "The camera is outside the volume.",
            Some(Spot::Free) | None => "",
        };
        if !nowhere.is_empty() {
            ui.colored_label(theme::WARN, nowhere);
            if ui.button("Go to the nearest hollow part").clicked() {
                scene.go_to_hollow();
            }
            return;
        }
        if scene.as_left {
            dim(ui, "As you left this series.");
            if ui.button("Begin afresh").clicked() {
                scene.begin_afresh();
            }
        }
        match scene.tool {
            Tool::Scissor | Tool::Connected if scene.stereo.is_on() => {
                dim(ui, "Switch stereo off to hide parts.");
            }
            Tool::Scissor => scissor(ui, scene),
            Tool::Connected => connected(ui, scene),
            _ => marked(ui, scene),
        }
        let state = scene.cuts.state;
        if state.voxels > 0 {
            ui.label(format!("Hidden: {}", amount(state.ml)));
        }
        for (i, text) in news {
            ui.colored_label(theme::DIM, text);
            if theme::tool(ui, theme::Close, false, "Close message").clicked() {
                *said(scene)[*i] = None;
            }
        }
    }
}

fn dim(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).color(theme::DIM));
}

fn scissor(ui: &mut Ui, scene: &mut Scene) {
    if scene.outline.is_none() {
        dim(ui, "Draw around a part of the picture.");
    } else {
        for (text, key, cut, hint) in [
            (
                "Hide outside",
                "Enter",
                Cut::RemoveOutside,
                "Also what is beside the picture",
            ),
            (
                "Hide inside",
                "Delete",
                Cut::RemoveInside,
                "Through the whole depth",
            ),
            (
                "Show inside",
                "Tab",
                Cut::RestoreInside,
                "What was hidden there",
            ),
        ] {
            let button = egui::Button::new(text).shortcut_text(key);
            if ui.add(button).on_hover_text(hint).clicked() {
                scene.cut_outline(cut);
            }
        }
    }
    let point = matches!(scene.marked, Some(Marked::Point(..)));
    let hint = if point {
        "What lies behind it stays as it is"
    } else {
        "Click a point first"
    };
    let not_behind = &mut scene.cutting.not_behind;
    let only = Checkbox::new(not_behind, "Not behind the clicked point");
    ui.add_enabled(point, only)
        .on_hover_text(hint)
        .on_disabled_hover_text(hint);
}

fn connected(ui: &mut Ui, scene: &mut Scene) {
    let unit = scene.unit();
    let [min, max] = scene.volume.range().map(f64::from);
    dim(ui, "Click it in the picture.");
    ui.label("From");
    let mut low = scene.cutting.low * unit.factor;
    let field = DragValue::new(&mut low)
        .speed((max - min) * unit.factor / 1000.0)
        .range(min * unit.factor..=max * unit.factor)
        .max_decimals(2);
    let hint = "The smallest value of the part. Too small, and bone and vessels are one";
    if ui.add(field).on_hover_text(hint).changed() {
        scene.cutting.low = low / unit.factor;
    }
    dim(ui, &unit.name);
    ui.checkbox(&mut scene.cutting.keep_only, "Keep only this part");
    let spare = ui.checkbox(
        &mut scene.cutting.spare_others,
        "Leave what only touches it",
    );
    spare.on_hover_text(
        "One voxel around the part goes with it, but not similar values that are not connected",
    );
}

/// What was clicked.
fn marked(ui: &mut Ui, scene: &mut Scene) {
    let Some(text) = scene.marked_text() else {
        return;
    };
    ui.colored_label(Color32::WHITE, text);
    if ui.button("Remove the mark").clicked() {
        scene.marked = None;
    }
}
