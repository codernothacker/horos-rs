//! The toolbar of the 3D window, in the order and with the words of Horos, and the line below
//! it for what the tool in the hand needs and says.

use super::crop::{self, Crop, Side};
use super::curve::{Curve, OwnPreset, preset_name, presets as ready_made};
use super::cuts::{Action, Cut, amount};
use super::eye::SIDES;
use super::scene::{Marked, Mode, Panel, Scene, Tool};
use super::ui::{Frame, Wish};
use super::window::Window;
use crate::mpr::bar::{self, item, row};
use crate::mpr::icons::Icon;
use crate::mpr::look::{Unit, full_range, presets};
use crate::theme;
use crate::toolbar::{self, Entry, Place};
use eframe::egui::{
    self, Button, Checkbox, Color32, DragValue, Key, Label, RichText, Slider, Ui, vec2,
};
use viewer_library::display_name;
use viewer_types::Window as Levels;

/// Of the menus in the groups.
const MENU: f32 = 118.0;
const NAMES: f32 = 46.0;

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
    Cuts,
    Surface,
    Text,
    Fit,
    Patient,
    OwnWindow,
    Close,
}

/// The one that is lowest goes into the menu first.
fn entries(w: &Window, f: &Frame) -> Vec<Entry<What>> {
    use Place::{Always, Offered, Usual};
    use What as W;
    let mut entries = Vec::new();
    if let Some(scene) = w.scene() {
        let volume = scene.mode == Mode::Volume;
        let is = |panel| scene.panel == Some(panel);
        let levels = if volume {
            "WL/WW & CLUT & Opacity"
        } else {
            "WL/WW & CLUT"
        };
        entries.push(item(W::Tools, "Mouse button function", Usual, 20, true));
        entries.push(item(W::Mode, "Mode", Usual, 19, false));
        // The key stays the same, so that the settings are those of both.
        entries.push(match item(W::Levels, levels, Usual, 18, false) {
            Entry::Item(i) => Entry::Item(toolbar::Item {
                key: "WL/WW & CLUT",
                ..i
            }),
            space => space,
        });
        if volume {
            let on = is(Panel::Editor);
            entries.push(item(W::Editor, "CLUT Editor", Usual, 15, on));
            entries.push(item(W::Presets, "3D Presets", Usual, 16, false));
        }
        entries.push(item(W::File, "DICOM File", Usual, 9, false));
        entries.push(item(W::Movie, "Movie Export", Usual, 5, false));
        entries.push(item(W::Crop, "Crop", Usual, 13, scene.crop.on));
        if volume {
            entries.push(item(W::Shading, "Shading", Usual, 11, false));
        }
        entries.extend([
            item(W::Perspective, "Perspective", Usual, 10, false),
            Entry::Space,
            item(W::Sides, "Orientations", Usual, 14, false),
            item(W::Reset, "Reset", Usual, 17, false),
            item(W::Cuts, "Scissor State", Usual, 12, false),
            item(W::Surface, "Surface", Usual, 8, is(Panel::Surface)),
            item(W::Text, "Annotations", Usual, 7, false),
            item(W::Fit, "Fit", Offered, 6, false),
        ]);
    }
    if f.own_window && !f.hide_identity && w.study.is_some() {
        entries.push(item(W::Patient, "Patient", Always, 0, false));
    }
    entries.push(item(W::OwnWindow, "Window", Always, 0, false));
    entries.push(item(W::Close, "Close", Always, 0, false));
    entries
}

pub fn tools(ui: &mut Ui, w: &mut Window, f: &mut Frame) {
    let entries = entries(w, f);
    let mut look = std::mem::take(&mut f.settings.volume_toolbar);
    let changed = toolbar::show(ui, "volume3d", &mut look, &entries, |ui, what| {
        tool(ui, w, f, what);
    });
    f.settings.volume_toolbar = look;
    write_film(ui, w, f);
    if changed {
        f.wishes.push(Wish::SaveSettings);
    }
}

fn tool(ui: &mut Ui, w: &mut Window, f: &mut Frame, what: What) {
    let patient = w.study.as_ref().map(|s| display_name(&s.row.patient_name));
    match what {
        What::Patient => {
            bar::patient(ui, patient.as_deref().unwrap_or_default());
            return;
        }
        What::OwnWindow => {
            let (icon, hint, wish) = if f.own_window {
                (Icon::Dock, "Back to the main window", Wish::Dock)
            } else {
                (Icon::OwnWindow, "Own window", Wish::TearOff)
            };
            if toolbar::button(ui, "Window", icon, false, hint).clicked() {
                f.wishes.push(wish);
            }
            return;
        }
        What::Close => {
            if toolbar::button(ui, "Close", theme::Close, false, "Close 3D").clicked() {
                f.wishes.push(Wish::Close);
            }
            return;
        }
        _ => {}
    }
    let Some(scene) = w.scene_mut() else {
        return;
    };
    match what {
        What::Tools => {
            let choices = TOOLS.map(|(t, hint)| (t, t, scene.tool == t, hint));
            let group = "Mouse button function";
            let clicked = toolbar::group(ui, group, |ui| toolbar::segments(ui, choices));
            scene.tool = clicked.unwrap_or(scene.tool);
        }
        What::Mode => modes(ui, scene),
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
        What::Presets => own_presets(ui, scene, f),
        What::File => files(ui, scene, patient.as_deref(), f),
        What::Movie => film(ui, scene, f),
        What::Crop => cropping(ui, scene),
        What::Shading => {
            let on = scene.curve.shading;
            let hint = "Shading: light from the viewer on surfaces";
            if toolbar::button(ui, "Shading", Panel::Shading, on, hint).clicked() {
                scene.curve.shading = !on;
            }
        }
        What::Perspective => perspective(ui, scene),
        What::Sides => sides(ui, scene),
        What::Reset => {
            let hint = "View as at the start (R)";
            if toolbar::button(ui, "Reset", Icon::Reset, false, hint).clicked() {
                scene.reset();
            }
        }
        What::Cuts => cuts(ui, scene, f),
        What::Surface => {
            let hint = "Surface: triangles for other programs, as STL or OBJ";
            panel(ui, scene, "Surface", Panel::Surface, hint);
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
            let hint = "Whole volume in the picture (F)";
            if toolbar::button(ui, "Fit", Icon::Fit, false, hint).clicked() {
                scene.fit();
            }
        }
        What::Patient | What::OwnWindow | What::Close => {}
    }
}

/// In the order of Horos.
const TOOLS: [(Tool, &str); 7] = [
    (Tool::Window, "Window Level (W, or hold Alt)"),
    (Tool::Pan, "Move (M, Ctrl, or the middle button)"),
    (
        Tool::Zoom,
        "Zoom (Z, Shift, the right button, or the wheel)",
    ),
    (Tool::Roll, "Rotate the picture (hold Ctrl and Shift)"),
    (Tool::Turn, "3D Rotate (T, or hold Ctrl and Alt)"),
    (
        Tool::Scissor,
        "Scissor: draw around what is to be hidden (S)",
    ),
    (
        Tool::Connected,
        "Bone removal: click it to hide all that is connected (B)",
    ),
];

fn panel(ui: &mut Ui, scene: &mut Scene, name: &str, panel: Panel, hint: &str) {
    let on = scene.panel == Some(panel);
    if toolbar::button(ui, name, panel, on, hint).clicked() {
        scene.panel = (!on).then_some(panel);
    }
}

fn modes(ui: &mut Ui, scene: &mut Scene) {
    toolbar::group(ui, "Mode", |ui| {
        toolbar::rows(ui, |ui| {
            for pair in [[Mode::Volume, Mode::MinIp], [Mode::Mip, Mode::Mean]] {
                ui.horizontal(|ui| {
                    for (mode, width) in pair.into_iter().zip([40.0, 48.0]) {
                        let on = scene.mode == mode;
                        let radio = egui::RadioButton::new(on, mode.name());
                        let size = vec2(width, toolbar::LINE + 4.0);
                        let left = egui::Layout::left_to_right(egui::Align::Center);
                        let radio = ui.allocate_ui_with_layout(size, left, |ui| ui.add(radio));
                        if radio.inner.on_hover_text(mode.hint()).clicked() {
                            scene.mode = mode;
                        }
                    }
                });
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
        let field = ui.add_sized(vec2(MENU / 2.0 - 2.0, toolbar::LINE), field);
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

/// Those of the program, those of the user, and the way to a new one.
fn own_presets(ui: &mut Ui, scene: &mut Scene, f: &mut Frame) {
    let (hounsfield, images) = (scene.is_hounsfield(), scene.look.window);
    {
        let hint = "3D presets: opacity and colours for tissues";
        toolbar::menu(ui, "3D Presets", Panel::Presets, hint, true, |ui| {
            for preset in ready_made(hounsfield) {
                if ui.button(preset_name(*preset)).clicked() {
                    if let Ok(curve) = Curve::of(*preset, images) {
                        scene.curve = curve;
                        scene.chosen = None;
                    }
                    ui.close();
                }
            }
            ui.separator();
            let mut gone = None;
            for (i, preset) in f.own.iter().enumerate() {
                if !preset.is_for(hounsfield) {
                    continue;
                }
                ui.horizontal(|ui| {
                    if ui.button(&preset.name).clicked() {
                        if let Some(curve) = preset.curve(images) {
                            scene.curve = curve;
                            scene.chosen = None;
                        }
                        ui.close();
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
        });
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
        ui.close();
    }
}

/// The picture for the study and for other programs.
fn files(ui: &mut Ui, scene: &mut Scene, patient: Option<&str>, f: &Frame) {
    let patient = patient.filter(|_| !f.hide_identity);
    let full = scene.is_full();
    let (mut file, mut study) = (false, false);
    toolbar::group(ui, "DICOM File", |ui| {
        toolbar::rows(ui, |ui| {
            let mut button = |text, on| {
                let size = vec2(108.0, toolbar::LINE);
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
        });
    });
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
fn film(ui: &mut Ui, scene: &mut Scene, f: &Frame) {
    let progress = scene.turning.progress();
    let shown = match progress {
        Some([done, all]) => format!("{done} of {all}"),
        None => "Once around".into(),
    };
    toolbar::group(ui, "Movie Export", |ui| {
        toolbar::popup(
            ui,
            "Movie of the turning volume",
            &shown,
            92.0,
            true,
            |ui| {
                if let Some([done, all]) = progress {
                    ui.label(format!("Movie, {done} of {all} images"));
                    ui.horizontal(|ui| {
                        theme::progress(ui, 130.0, Some(done as f32 / all as f32));
                        if ui.button("Stop the movie").clicked() {
                            scene.stop_film();
                        }
                    });
                    return;
                }
                let ready = scene.is_full() && !scene.turning.is_busy();
                let turning = &mut scene.turning;
                ui.horizontal(|ui| {
                    ui.label("Once around in");
                    ui.add(
                        DragValue::new(&mut turning.seconds)
                            .range(1.0..=60.0)
                            .max_decimals(1)
                            .suffix(" s"),
                    );
                    ui.label("with");
                    ui.add(DragValue::new(&mut turning.count).range(12..=360));
                    ui.label("images");
                });
                let button = ui.add_enabled(ready, Button::new("Save as movie…"));
                let button = button.on_disabled_hover_text("As soon as the full picture is there");
                if button.clicked()
                    && let Err(e) = scene.ask_for_film(&f.env.services)
                {
                    scene.turning.said = Some(Err(e));
                }
            },
        );
    });
}

/// Begins the film when its file is chosen, wherever the button has its place.
fn write_film(ui: &Ui, w: &mut Window, f: &Frame) {
    let patient = w.study.as_ref().map(|s| display_name(&s.row.patient_name));
    let (Some(scene), Some(gfx)) = (w.scene_mut(), f.env.gfx) else {
        return;
    };
    let Some((to, format)) = scene.film_file() else {
        return;
    };
    let patient = patient.filter(|_| scene.saving.with_name && !f.hide_identity);
    let (scale, patient) = (ui.pixels_per_point(), patient.as_deref());
    if let Err(e) = scene.film(to, format, scale, patient, gfx, &f.env.services) {
        scene.turning.said = Some(Err(e));
    }
}

fn cropping(ui: &mut Ui, scene: &mut Scene) {
    toolbar::group(ui, "Crop", |ui| {
        let hint = "Crop box: drag its handles in the picture";
        let on = scene.crop.on;
        if toolbar::cell(ui, Panel::Crop, on, hint).clicked() {
            scene.crop.on = !on;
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
    let name = crop::name(side, &scene.whole);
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
            scene.crop.on = true;
            scene.set_side(side, if side.high { 1.0 - part } else { part });
        }
    });
}

fn perspective(ui: &mut Ui, scene: &mut Scene) {
    toolbar::group(ui, "Perspective", |ui| {
        toolbar::rows(ui, |ui| {
            for (value, text, hint) in [
                (false, "Parallel", "Lengths are the same at every depth"),
                (
                    true,
                    "Perspective",
                    "Near parts are larger, so there is no scale",
                ),
            ] {
                let on = scene.eye.perspective == value;
                if ui.radio(on, text).on_hover_text(hint).clicked() {
                    scene.set_perspective(value);
                }
            }
        });
    });
}

fn sides(ui: &mut Ui, scene: &mut Scene) {
    toolbar::group(ui, "Orientations", |ui| {
        toolbar::rows(ui, |ui| {
            ui.spacing_mut().item_spacing = vec2(2.0, 1.0);
            ui.spacing_mut().interact_size.y = 15.0;
            for (line, sides) in SIDES.chunks(2).enumerate() {
                ui.horizontal(|ui| {
                    for (i, (from, text)) in sides.iter().enumerate() {
                        let hint = format!("Seen from there (key {})", 2 * line + i + 1);
                        let button = Button::new(*text);
                        let button = ui.add_sized(vec2(42.0, 15.0), button);
                        if button.on_hover_text(hint).clicked() {
                            scene.look_from(*from);
                        }
                    }
                });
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
            for (icon, hint, some, what) in [
                (
                    Icon::Undo,
                    "Undo the last cut",
                    state.undo > 0,
                    Action::Undo,
                ),
                (Icon::Redo, "Redo the cut", state.redo > 0, Action::Redo),
            ] {
                let button = ui.add_enabled_ui(some, |ui| toolbar::cell(ui, icon, false, hint));
                if button.inner.clicked() {
                    action = Some(what);
                }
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

// The line below the toolbar

/// It is always there and as high, so that the picture and an outline on it stay as they are
/// when there is something to say. What is too long for a narrow window scrolls.
pub fn status(ui: &mut Ui, scene: &mut Scene) {
    let size = vec2(ui.available_width(), theme::CONTROL);
    let layout = egui::Layout::left_to_right(egui::Align::Center);
    // The same height whatever is in it and in every font, or the picture would change its size
    // and lose the outline that is being drawn.
    let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(rect).layout(layout));
    egui::ScrollArea::horizontal()
        .auto_shrink([false, true])
        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
        .show(&mut ui, |ui| {
            ui.horizontal(|ui| says(ui, scene));
        });
}

fn says(ui: &mut Ui, scene: &mut Scene) {
    ui.set_min_height(theme::CONTROL);
    ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
    {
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
        match scene.tool {
            Tool::Scissor => scissor(ui, scene),
            Tool::Connected => connected(ui, scene),
            _ => marked(ui, scene),
        }
        let state = scene.cuts.state;
        if state.voxels > 0 {
            ui.label(format!("Hidden: {}", amount(state.ml)));
        }
        for said in [&scene.cuts.said, &scene.saving.said, &scene.turning.said] {
            if let Some(Ok(text)) = said {
                ui.colored_label(theme::DIM, text);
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
        for (text, cut, hint) in [
            (
                "Hide inside",
                Cut::RemoveInside,
                "Through the whole depth (Enter)",
            ),
            (
                "Hide outside",
                Cut::RemoveOutside,
                "Also what is beside the picture",
            ),
            ("Show inside", Cut::RestoreInside, "What was hidden there"),
        ] {
            if ui.button(text).on_hover_text(hint).clicked() {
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
        let text = "Click the picture for the position and value of a point. MPR windows of this \
                    series go there.";
        dim(ui, text);
        return;
    };
    ui.colored_label(Color32::WHITE, text);
    if ui.button("Remove the mark").clicked() {
        scene.marked = None;
    }
}
