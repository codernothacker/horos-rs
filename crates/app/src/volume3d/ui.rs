//! The widgets of a 3D window: tools, the panel at the side, and what is shown while there is
//! no picture.

use super::crop::{self, Crop, Side};
use super::curve::{Curve, OwnPreset, preset_name, presets as ready_made};
use super::cuts::{Action, Cut, amount};
use super::draw;
use super::editor::{self, editor};
use super::eye::SIDES;
use super::gpu::Detail;
use super::scene::{Marked, Mode, Scene, Tool};
use super::surface::Parts;
use super::window::{Env, Stage, Window};
use crate::mpr::icons::Icon;
use crate::mpr::look::{CLUTS, Look, full_range, presets};
use crate::mpr::ui::RIGHT;
use crate::overflow::{self, Part};
use crate::theme;
use eframe::egui::{
    self, Align, Color32, ComboBox, DragValue, Key, Layout, Modifiers, Rect, RichText, Slider, Ui,
    pos2, vec2,
};
use viewer_library::display_name;
use viewer_render::RenderError;
use viewer_surface::Format;
use viewer_types::Window as Levels;

const PANEL: f32 = 236.0;
/// Of an arrow key.
const DEGREES: f64 = 15.0;

/// What only the application or the other windows can do.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Wish {
    TearOff,
    Dock,
    Close,
    LeaveFullScreen,
    SaveSettings,
    CloseOtherWindows,
}

pub struct Frame<'a> {
    pub env: Env<'a>,
    /// Presets of the user.
    pub own: &'a mut Vec<OwnPreset>,
    /// Text on images and memory for volumes are the same for all windows with volumes.
    pub settings: &'a mut crate::mpr::Settings,
    pub hide_identity: bool,
    pub own_window: bool,
    pub full_screen: bool,
    pub keys: bool,
    /// Other 3D windows whose memory could be freed.
    pub others: usize,
    pub wishes: Vec<Wish>,
}

pub fn window(ui: &mut Ui, w: &mut Window, f: &mut Frame) {
    w.drawn = true;
    let salt = ("volume3d", w.tab);
    if f.keys && !ui.ctx().egui_wants_keyboard_input() {
        keys(ui, w, f);
    }
    egui::Panel::top(ui.scope_id().with((salt, "tools")))
        .frame(theme::bar(f.own_window))
        .show_separator_line(true)
        .show(ui, |ui| tools(ui, w, f));
    let patient = w.study.as_ref().map(|s| display_name(&s.row.patient_name));
    if let Some(scene) = w.scene_mut() {
        egui::Panel::left(ui.scope_id().with((salt, "side")))
            .frame(theme::well().inner_margin(8))
            .exact_size(PANEL)
            .resizable(false)
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| side(ui, scene, patient.as_deref(), f));
            });
    }
    let texts = w.scene().map(Scene::notices).unwrap_or_default();
    if !texts.is_empty() {
        egui::Panel::top(ui.scope_id().with((salt, "notices")))
            .frame(theme::bar(f.own_window))
            .show_separator_line(true)
            .show(ui, |ui| {
                for text in &texts {
                    let text = RichText::new(text).color(theme::WARN).size(12.0);
                    ui.add(egui::Label::new(text).wrap());
                }
            });
    }
    egui::CentralPanel::no_frame().show(ui, |ui| stage(ui, w, f));
}

// Tools

fn tools(ui: &mut Ui, w: &mut Window, f: &mut Frame) {
    let patient = w.study.as_ref().map(|s| display_name(&s.row.patient_name));
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        if let Some(scene) = w.scene_mut() {
            scene_tools(ui, scene, f);
        } else {
            ui.label("3D");
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            if theme::tool(ui, theme::Close, false, "Close 3D").clicked() {
                f.wishes.push(Wish::Close);
            }
            let (icon, hint, wish) = if f.own_window {
                (Icon::Dock, "Back to the main window", Wish::Dock)
            } else {
                (Icon::OwnWindow, "Own window", Wish::TearOff)
            };
            if theme::tool(ui, icon, false, hint).clicked() {
                f.wishes.push(wish);
            }
            // The title of a native window names nobody.
            if let Some(name) = patient.filter(|_| f.own_window && !f.hide_identity) {
                theme::gap(ui);
                ui.add(egui::Label::new(name).truncate());
            }
        });
    });
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Item {
    /// The place in [`Mode::ALL`].
    Mode(usize),
    /// The place in [`TOOLS`].
    Tool(usize),
    Fit,
    Reset,
    Text,
}

const TOOLS: [(Tool, &str); 6] = [
    (Tool::Turn, "Turn (T). With Shift: turn the picture"),
    (Tool::Window, "Level and width (W, or hold Ctrl)"),
    (Tool::Pan, "Move (M, or the right mouse button)"),
    (Tool::Zoom, "Zoom (Z, or the wheel)"),
    (
        Tool::Scissor,
        "Scissor: draw around what is to be hidden (S)",
    ),
    (
        Tool::Connected,
        "Remove bone: click it to hide all that is connected (B)",
    ),
];

/// What goes into the menu first has the lowest rank.
fn scene_tools(ui: &mut Ui, scene: &mut Scene, f: &mut Frame) {
    use Item as I;
    let part = |(group, rank, what)| Part {
        what,
        group,
        rank,
        active: match what {
            I::Mode(i) => scene.mode == Mode::ALL[i],
            I::Tool(i) => scene.tool == TOOLS[i].0,
            _ => false,
        },
    };
    let parts = [
        (0, 6, I::Mode(0)),
        (0, 2, I::Mode(1)),
        (0, 1, I::Mode(2)),
        (0, 7, I::Mode(3)),
        (1, 12, I::Tool(0)),
        (1, 11, I::Tool(1)),
        (1, 5, I::Tool(2)),
        (1, 4, I::Tool(3)),
        (1, 10, I::Tool(4)),
        (1, 9, I::Tool(5)),
        (2, 3, I::Fit),
        (2, 8, I::Reset),
        (2, 0, I::Text),
    ];
    let parts = parts.map(part);
    let room = ui.available_width() - RIGHT;
    overflow::line(ui, &parts, room, |ui, item| scene_tool(ui, scene, f, item));
}

fn scene_tool(ui: &mut Ui, scene: &mut Scene, f: &mut Frame, item: Item) {
    match item {
        Item::Mode(i) => {
            let mode = Mode::ALL[i];
            let button = ui.selectable_label(scene.mode == mode, mode.name());
            if button.on_hover_text(mode.hint()).clicked() {
                scene.mode = mode;
            }
        }
        Item::Tool(i) => {
            let (tool, hint) = TOOLS[i];
            if theme::tool(ui, tool, scene.tool == tool, hint).clicked() {
                scene.tool = tool;
            }
        }
        Item::Fit => {
            let hint = "Whole volume in the picture (F)";
            if theme::tool(ui, Icon::Fit, false, hint).clicked() {
                scene.fit();
            }
        }
        Item::Reset => {
            if theme::tool(ui, Icon::Reset, false, "View as at the start (R)").clicked() {
                scene.reset();
            }
        }
        Item::Text => {
            if theme::tool(ui, Icon::Text, f.settings.text, "Text on images").clicked() {
                f.settings.text = !f.settings.text;
                f.wishes.push(Wish::SaveSettings);
            }
        }
    }
}

fn keys(ui: &Ui, w: &mut Window, f: &mut Frame) {
    let pressed = |key| ui.input_mut(|i| i.count_and_consume_key(Modifiers::NONE, key));
    let failed = matches!(w.stage, Stage::Failed(..));
    let Some(scene) = w.scene_mut() else {
        if pressed(Key::Escape) > 0 && failed {
            f.wishes.push(Wish::Close);
        }
        return;
    };
    let [width, height] = scene.size();
    let step = DEGREES / 180.0 * f64::from(width.min(height));
    for (key, by) in [
        (Key::ArrowLeft, [-step, 0.0]),
        (Key::ArrowRight, [step, 0.0]),
        (Key::ArrowUp, [0.0, -step]),
        (Key::ArrowDown, [0.0, step]),
    ] {
        for _ in 0..pressed(key) {
            scene.turn(by);
        }
    }
    let numbers = [
        Key::Num1,
        Key::Num2,
        Key::Num3,
        Key::Num4,
        Key::Num5,
        Key::Num6,
    ];
    for (key, (from, _)) in numbers.into_iter().zip(SIDES) {
        if pressed(key) > 0 {
            scene.look_from(from);
        }
    }
    for (key, tool) in [
        (Key::T, Tool::Turn),
        (Key::W, Tool::Window),
        (Key::M, Tool::Pan),
        (Key::Z, Tool::Zoom),
        (Key::S, Tool::Scissor),
        (Key::B, Tool::Connected),
    ] {
        if pressed(key) > 0 {
            scene.tool = tool;
        }
    }
    if scene.mode != Mode::Volume && pressed(Key::I) % 2 == 1 {
        scene.look.invert = !scene.look.invert;
    }
    if pressed(Key::F) > 0 {
        scene.fit();
    }
    if pressed(Key::R) > 0 {
        scene.reset();
    }
    let with = |key| ui.input_mut(|i| i.count_and_consume_key(Modifiers::COMMAND, key));
    if with(Key::Z) > 0 && scene.cuts.state.undo > 0 {
        scene.cut(Action::Undo);
    }
    if with(Key::Y) > 0 && scene.cuts.state.redo > 0 {
        scene.cut(Action::Redo);
    }
    if scene.outline.is_some() {
        if pressed(Key::Enter) > 0 {
            scene.cut_outline(Cut::RemoveInside);
        }
        if pressed(Key::Escape) > 0 {
            scene.outline = None;
        }
    }
    if f.full_screen && pressed(Key::Escape) > 0 {
        f.wishes.push(Wish::LeaveFullScreen);
    }
}

// Side

fn heading(ui: &mut Ui, text: &str) {
    ui.add_space(4.0);
    ui.label(RichText::new(text).size(theme::SMALL).color(theme::DIM));
}

fn side(ui: &mut Ui, scene: &mut Scene, patient: Option<&str>, f: &mut Frame) {
    ui.spacing_mut().slider_width = 118.0;
    heading(ui, "Seen from");
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        for (i, (from, text)) in SIDES.into_iter().enumerate() {
            let hint = format!("Key {}", i + 1);
            if ui.button(text).on_hover_text(hint).clicked() {
                scene.look_from(from);
            }
        }
    });
    ui.horizontal(|ui| {
        for (on, text, hint) in [
            (false, "Parallel", "Lengths are the same at every depth"),
            (
                true,
                "Perspective",
                "Near parts are larger, so there is no scale",
            ),
        ] {
            let button = ui.selectable_label(scene.eye.perspective == on, text);
            if button.on_hover_text(hint).clicked() {
                scene.set_perspective(on);
            }
        }
    });
    ui.separator();
    heading(ui, &scene.name);
    if scene.mode == Mode::Volume {
        rendering(ui, scene, f);
    } else {
        look(ui, scene);
    }
    ui.separator();
    cropping(ui, scene);
    ui.separator();
    hiding(ui, scene, f);
    ui.separator();
    marked(ui, scene);
    ui.separator();
    save_picture(ui, scene, patient, f);
    ui.separator();
    surface(ui, scene);
}

/// The picture for other programs and for the study.
fn save_picture(ui: &mut Ui, scene: &mut Scene, patient: Option<&str>, f: &Frame) {
    heading(ui, "Save the picture");
    let patient = patient.filter(|_| !f.hide_identity);
    let name = egui::Checkbox::new(&mut scene.saving.with_name, "With names on it");
    ui.add_enabled(patient.is_some(), name)
        .on_hover_text("Those of the patient and of the series");
    let patient = patient.filter(|_| scene.saving.with_name);
    let full = scene.is_full();
    let (mut file, mut study) = (false, false);
    ui.horizontal(|ui| {
        let mut button = |text, on| {
            let button = ui.add_enabled(full && on, egui::Button::new(text));
            let button = button.on_disabled_hover_text("As soon as the full picture is there");
            button.clicked()
        };
        file = button("Save as PNG…", true);
        study = button("Add to the study", scene.ids.is_some());
    });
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
    if let Some(Ok(text)) = &scene.saving.said {
        ui.label(RichText::new(text).size(theme::SMALL));
    }
    save_film(ui, scene, patient, full, f);
}

/// The volume turning once around, as a film.
fn save_film(ui: &mut Ui, scene: &mut Scene, patient: Option<&str>, full: bool, f: &Frame) {
    if let Some([done, all]) = scene.turning.progress() {
        ui.label(format!("Movie, {done} of {all} images"));
        ui.horizontal(|ui| {
            theme::progress(ui, 130.0, Some(done as f32 / all as f32));
            if ui.button("Stop the movie").clicked() {
                scene.stop_film();
            }
        });
        return;
    }
    let turning = &mut scene.turning;
    ui.horizontal(|ui| {
        ui.label("Once around in");
        ui.add(
            egui::DragValue::new(&mut turning.seconds)
                .range(1.0..=60.0)
                .max_decimals(1)
                .suffix(" s"),
        );
        ui.label("with");
        ui.add(egui::DragValue::new(&mut turning.count).range(12..=360));
        ui.label("images");
    });
    let ready = full && !turning.is_busy();
    let button = ui.add_enabled(ready, egui::Button::new("Save as movie\u{2026}"));
    let mut done = Ok(());
    if button.clicked() {
        done = scene.ask_for_film(&f.env.services);
    }
    if let (Some((to, format)), Some(gfx)) = (scene.film_file(), f.env.gfx) {
        let scale = ui.pixels_per_point();
        done = scene.film(to, format, scale, patient, gfx, &f.env.services);
    }
    if let Err(e) = done {
        scene.turning.said = Some(Err(e));
    }
    if let Some(Ok(text)) = &scene.turning.said {
        ui.label(RichText::new(text).size(theme::SMALL));
    }
}

/// Triangles for other programs.
fn surface(ui: &mut Ui, scene: &mut Scene) {
    heading(ui, "Surface");
    if let Some((name, part)) = scene.surface.progress() {
        ui.label(name);
        ui.horizontal(|ui| {
            theme::progress(ui, 130.0, Some(part));
            if ui.button("Stop").clicked() {
                scene.surface.cancel();
            }
        });
        return;
    }
    let unit = scene.unit();
    let [min, max] = scene.volume.range().map(f64::from);
    let how = &mut scene.how;
    ui.horizontal(|ui| {
        ui.label("Around all from");
        let mut value = how.value * unit.factor;
        let field = DragValue::new(&mut value)
            .speed((max - min) * unit.factor / 1000.0)
            .range(min * unit.factor..=max * unit.factor)
            .max_decimals(2);
        if ui.add(field).changed() {
            how.value = value / unit.factor;
        }
        ui.label(RichText::new(&unit.name).color(theme::DIM));
    });
    let text = Parts::ALL.iter().find(|p| p.0 == how.parts);
    ComboBox::from_id_salt("parts")
        .selected_text(text.map_or("", |p| p.1))
        .width(150.0)
        .show_ui(ui, |ui| {
            for (parts, text) in Parts::ALL {
                ui.selectable_value(&mut how.parts, parts, text);
            }
        });
    ui.checkbox(&mut how.smooth, "Smooth");
    ui.horizontal(|ui| {
        let mut on = how.reduce.is_some();
        if ui.checkbox(&mut on, "Fewer triangles").changed() {
            how.reduce = on.then_some(0.2);
        }
        if let Some(mm) = &mut how.reduce {
            let field = DragValue::new(mm).speed(0.01).range(0.01..=5.0);
            ui.add(field.max_decimals(2).suffix(" mm"))
                .on_hover_text("How far the surface may move");
        }
    });
    if how.smooth || how.reduce.is_some() {
        small(ui, "A smoothed or reduced surface is not true to measure.");
    }
    if ui.button("Make the surface").clicked() {
        scene.make_surface();
    }
    let mut save = None;
    if let Some(made) = &scene.surface.made {
        for line in made.lines(&unit) {
            ui.label(line);
        }
        let color = if made.is_exact() {
            theme::DIM
        } else {
            theme::WARN
        };
        ui.label(
            RichText::new(made.warning())
                .size(theme::SMALL)
                .color(color),
        );
        ui.horizontal(|ui| {
            for (text, format) in [
                ("Save as STL…", Format::StlBinary),
                ("Save as OBJ…", Format::Obj),
            ] {
                let mb = made.bytes(format).div_ceil(1 << 20);
                let hint = format!("At most about {mb} MB. Unit mm, patient coordinates (LPS)");
                if ui.button(text).on_hover_text(hint).clicked() {
                    save = Some(format);
                }
            }
        });
    }
    if let Some(format) = save {
        let wake = std::sync::Arc::clone(&scene.wake);
        scene.surface.save(format, wake);
    }
    if let Some(Ok(text)) = &scene.surface.said {
        ui.label(RichText::new(text).size(theme::SMALL));
    }
}

fn small(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).size(theme::SMALL).color(theme::DIM));
}

/// Scissor and bone removal, and the way back.
fn hiding(ui: &mut Ui, scene: &mut Scene, f: &mut Frame) {
    heading(ui, "Hide parts");
    if let Some((name, part)) = scene.cuts.progress() {
        ui.label(name);
        ui.horizontal(|ui| {
            theme::progress(ui, 130.0, part);
            if ui.button("Stop").clicked() {
                scene.cuts.cancel();
            }
        });
        return;
    }
    let state = scene.cuts.state;
    if state.voxels > 0 {
        ui.label(format!("Hidden: {}", amount(state.ml)));
    }
    let mut action = None;
    if state.undo + state.redo > 0 || state.voxels > 0 {
        ui.horizontal(|ui| {
            for (icon, hint, some, what) in [
                (
                    Icon::Undo,
                    "Undo the last cut",
                    state.undo > 0,
                    Action::Undo,
                ),
                (Icon::Redo, "Redo the cut", state.redo > 0, Action::Redo),
            ] {
                let button = ui.add_enabled_ui(some, |ui| theme::tool(ui, icon, false, hint));
                if button.inner.clicked() {
                    action = Some(what);
                }
            }
            let all = egui::Button::new("Show everything");
            if ui.add_enabled(state.voxels > 0, all).clicked() {
                action = Some(Action::ShowAll);
            }
        });
    }
    if scene.cuts.asks() {
        ui.label("This cut needs too much memory to be undone later.");
        ui.horizontal(|ui| {
            for (text, yes) in [("Cut anyway", true), ("Leave it", false)] {
                if ui.button(text).clicked() {
                    action = scene.cuts.answer(yes);
                }
            }
        });
    } else if let Some(Ok(text)) = &scene.cuts.said {
        ui.label(RichText::new(text).size(theme::SMALL));
    }
    match scene.tool {
        Tool::Scissor => scissor(ui, scene),
        Tool::Connected => connected(ui, scene),
        _ if state.voxels == 0 => small(ui, "With the scissor or by a click on bone."),
        _ => {}
    }
    ui.horizontal(|ui| {
        let save = ui.add_enabled(state.voxels > 0, egui::Button::new("Save cuts…"));
        let save = save.clicked();
        if (save || ui.button("Open cuts…").clicked())
            && let Err(e) = scene.ask_file(save, f.env.services.tasks)
        {
            scene.cuts.said = Some(Err(e));
        }
    });
    if let Some(action) = action {
        scene.cut(action);
    }
}

fn scissor(ui: &mut Ui, scene: &mut Scene) {
    if scene.outline.is_none() {
        small(ui, "Draw around a part of the picture.");
    } else {
        ui.horizontal_wrapped(|ui| {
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
        });
    }
    let point = matches!(scene.marked, Some(Marked::Point(..)));
    let hint = if point {
        "What lies behind it stays as it is"
    } else {
        "Click a point first"
    };
    let not_behind = &mut scene.cutting.not_behind;
    let only = egui::Checkbox::new(not_behind, "Not behind the clicked point");
    ui.add_enabled(point, only)
        .on_hover_text(hint)
        .on_disabled_hover_text(hint);
}

fn connected(ui: &mut Ui, scene: &mut Scene) {
    let unit = scene.unit();
    let [min, max] = scene.volume.range().map(f64::from);
    ui.horizontal(|ui| {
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
        ui.label(RichText::new(&unit.name).color(theme::DIM));
    });
    ui.checkbox(&mut scene.cutting.keep_only, "Keep only this part");
    let spare = ui.checkbox(
        &mut scene.cutting.spare_others,
        "Leave what only touches it",
    );
    spare.on_hover_text(
        "One voxel around the part goes with it, but not similar values that are not connected",
    );
    small(ui, "Click it in the picture.");
}

/// What was clicked.
fn marked(ui: &mut Ui, scene: &mut Scene) {
    let Some(text) = scene.marked_text() else {
        let text = "Click the picture for the position and value of a point. MPR windows of this \
                    series go there.";
        ui.label(RichText::new(text).size(theme::SMALL).color(theme::DIM));
        return;
    };
    heading(ui, "Clicked point");
    ui.label(text);
    if ui.button("Remove the mark").clicked() {
        scene.marked = None;
    }
}

/// Window and colours of a projection.
fn look(ui: &mut Ui, scene: &mut Scene) {
    let unit = scene.unit();
    let volume = &scene.volume;
    let look = &mut scene.look;
    ui.horizontal(|ui| {
        let width = look.window.width.abs().max(1e-9) * unit.factor;
        for (name, value) in [
            ("L", &mut look.window.center),
            ("W", &mut look.window.width),
        ] {
            let mut shown = *value * unit.factor;
            ui.label(name);
            let mut field = DragValue::new(&mut shown)
                .speed(width / 200.0)
                .max_decimals(if width >= 200.0 { 0 } else { 3 });
            if name == "W" {
                field = field.range(1e-6..=f64::MAX);
            }
            let hint = if name == "L" { "Level" } else { "Width" };
            if ui.add(field).on_hover_text(hint).changed() && shown.is_finite() {
                *value = shown / unit.factor;
            }
        }
        ui.label(RichText::new(&unit.name).color(theme::DIM));
    });
    ui.horizontal(|ui| {
        ui.menu_button("Window", |ui| {
            if ui.button("As at the start").clicked() {
                let new = Look::of(volume);
                (look.window, look.voi) = (new.window, new.voi);
                ui.close();
            }
            if ui.button("Full range").clicked() {
                look.window = full_range(volume);
                ui.close();
            }
            for list in presets(volume).iter().filter(|l| !l.is_empty()) {
                ui.separator();
                for p in list {
                    if ui.button(unit.preset(p)).clicked() {
                        look.window = p.window();
                        ui.close();
                    }
                }
            }
        });
        ComboBox::from_id_salt("colours")
            .selected_text(CLUTS[look.clut].name)
            .width(76.0)
            .show_ui(ui, |ui| {
                for (i, colours) in CLUTS.iter().enumerate() {
                    ui.horizontal(|ui| {
                        editor::sample(ui, i);
                        ui.selectable_value(&mut look.clut, i, colours.name);
                    });
                }
            });
        if theme::tool(ui, Icon::Invert, look.invert, "Invert (I)").clicked() {
            look.invert = !look.invert;
        }
    });
}

/// Opacity, colours and light of volume rendering.
fn rendering(ui: &mut Ui, scene: &mut Scene, f: &mut Frame) {
    let (hounsfield, images) = (scene.is_hounsfield(), scene.look.window);
    let unit = scene.unit();
    ui.horizontal(|ui| {
        ui.menu_button("Preset", |ui| {
            for preset in ready_made(hounsfield) {
                if ui.button(preset_name(*preset)).clicked() {
                    if let Ok(curve) = Curve::of(*preset, images) {
                        scene.curve = curve;
                        scene.chosen = None;
                    }
                    ui.close();
                }
            }
            own_presets(ui, scene, f);
        });
        ui.menu_button("Colours", |ui| {
            for (i, colours) in CLUTS.iter().enumerate() {
                ui.horizontal(|ui| {
                    editor::sample(ui, i);
                    if ui.button(colours.name).clicked() {
                        scene.curve.use_table(i);
                        scene.chosen = None;
                        ui.close();
                    }
                });
            }
        });
        let light = ui.checkbox(&mut scene.curve.shading, "Shading");
        light.on_hover_text("Light from the viewer on surfaces");
    });
    name_preset(ui, scene, f);
    ui.add_space(4.0);
    let sent = scene.on_gpu.as_ref().and_then(|g| g.sent());
    let values = editor::Values {
        histogram: sent.map(|s| &*s.histogram),
        range: scene.volume.range(),
        unit: &unit,
    };
    editor(ui, &mut scene.curve, &mut scene.chosen, &values);
    // The ends of the curve, which a drag over the picture moves too.
    let w = scene.curve.window();
    let mut ends = [w.center - w.width / 2.0, w.center + w.width / 2.0].map(|v| v * unit.factor);
    let speed = (w.width * unit.factor).abs() / 200.0;
    let digits = if speed > 0.5 { 0 } else { 3 };
    ui.horizontal(|ui| {
        let mut changed = false;
        for (text, end) in ["From", "to"].into_iter().zip(&mut ends) {
            ui.label(text);
            let field = DragValue::new(end).speed(speed).max_decimals(digits);
            changed |= ui.add(field).changed();
        }
        ui.label(RichText::new(&unit.name).color(theme::DIM));
        if changed && ends[1] > ends[0] {
            let [low, high] = ends.map(|v| v / unit.factor);
            scene.curve.set_window(Levels {
                center: (low + high) / 2.0,
                width: high - low,
            });
        }
    });
    let text = "Opacity is that of one millimetre. What is seen depends on these settings and is \
                no measurement.";
    ui.label(RichText::new(text).size(theme::SMALL).color(theme::DIM));
}

/// In the menu: those of the user, and the way to a new one.
fn own_presets(ui: &mut Ui, scene: &mut Scene, f: &mut Frame) {
    let hounsfield = scene.is_hounsfield();
    ui.separator();
    for preset in f.own.iter().filter(|p| p.is_for(hounsfield)) {
        if ui.button(&preset.name).clicked() {
            if let Some(curve) = preset.curve(scene.look.window) {
                scene.curve = curve;
                scene.chosen = None;
            }
            ui.close();
        }
    }
    if ui.button("Save as preset…").clicked() {
        scene.naming = Some(String::new());
        ui.close();
    }
    if f.own.iter().any(|p| p.is_for(hounsfield)) {
        ui.menu_button("Remove preset", |ui| {
            let mut gone = None;
            for (i, preset) in f.own.iter().enumerate() {
                if preset.is_for(hounsfield) && ui.button(&preset.name).clicked() {
                    gone = Some(i);
                    ui.close();
                }
            }
            if let Some(i) = gone {
                f.own.remove(i);
                f.wishes.push(Wish::SaveSettings);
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
        let save = ui.add_enabled(new.is_some(), egui::Button::new(save));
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

fn cropping(ui: &mut Ui, scene: &mut Scene) {
    ui.horizontal(|ui| {
        ui.checkbox(&mut scene.crop.on, "Crop box");
        let whole = egui::Button::new("Whole volume");
        if ui.add_enabled(!scene.crop.is_whole(), whole).clicked() {
            scene.crop = Crop::whole(scene.crop.on);
        }
    });
    if !scene.crop.on {
        return;
    }
    heading(ui, "Cut away from");
    for side in Side::ALL {
        let name = crop::name(side, &scene.whole);
        let at = scene.crop.get(side);
        let mut percent = if side.high { 1.0 - at } else { at } * 100.0;
        ui.horizontal(|ui| {
            ui.add_sized(vec2(26.0, 18.0), egui::Label::new(&name));
            let slider = Slider::new(&mut percent, 0.0..=100.0)
                .fixed_decimals(1)
                .suffix(" %");
            let hint = format!("Part of the volume hidden from the {name} side");
            if ui.add(slider).on_hover_text(hint).changed() {
                let part = percent / 100.0;
                scene.set_side(side, if side.high { 1.0 - part } else { part });
            }
        });
    }
}

// The picture, or why there is none

fn fraction(done: usize, total: usize) -> Option<f32> {
    (total > 0).then(|| done as f32 / total as f32)
}

/// Text in the middle, with room for something below it.
fn centred(ui: &mut Ui, title: &str, detail: &str, color: Color32, add: impl FnOnce(&mut Ui)) {
    let rect = ui.max_rect();
    let width = (rect.width() - 24.0).clamp(60.0, 520.0);
    let top = pos2(rect.center().x - width / 2.0, rect.center().y - 60.0);
    let area = Rect::from_min_max(top, pos2(top.x + width, rect.bottom()));
    let builder = egui::UiBuilder::new()
        .max_rect(area)
        .layout(Layout::top_down(Align::Center));
    ui.scope_builder(builder, |ui| {
        ui.label(RichText::new(title).size(14.0).color(color));
        if !detail.is_empty() {
            ui.label(RichText::new(detail).size(12.5).color(theme::DIM));
        }
        ui.add_space(8.0);
        add(ui);
    });
}

fn stage(ui: &mut Ui, w: &mut Window, f: &mut Frame) {
    if f.own_window && !matches!(w.stage, Stage::Ready(_)) {
        ui.painter().rect_filled(ui.max_rect(), 0.0, theme::PANEL);
    }
    let (mut again, mut picked) = (false, None);
    match &mut w.stage {
        Stage::Finding => centred(ui, "Loading the series", "", theme::DIM, |ui| {
            if ui.button("Cancel").clicked() {
                f.wishes.push(Wish::Close);
            }
        }),
        Stage::Loading(job) => {
            let p = job.progress();
            let detail = "Reading the images and building the volume";
            centred(ui, "Loading the series", detail, theme::DIM, |ui| {
                theme::progress(ui, 220.0, fraction(p.done, p.total));
                ui.add_space(6.0);
                if ui.button("Cancel").clicked() {
                    job.cancel();
                    f.wishes.push(Wish::Close);
                }
            });
        }
        Stage::Failed(reason, can_help) => {
            let title = "This series cannot be shown in 3D";
            centred(ui, title, reason, theme::ERROR, |ui| {
                if *can_help {
                    memory(ui, f);
                    again = ui.button("Try again").clicked();
                }
            });
        }
        Stage::Parts(parts) => {
            let title = "This series holds several volumes";
            let detail = format!(
                "They differ in {}. Which one should be shown?",
                parts.attribute()
            );
            centred(ui, title, &detail, theme::TEXT, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    for i in 0..parts.count() {
                        if ui.button(parts.label(i)).clicked() {
                            picked = Some(i);
                        }
                    }
                });
            });
        }
        Stage::Ready(scene) => {
            let patient = w.study.as_ref().map(|s| display_name(&s.row.patient_name));
            picture(ui, scene, patient.as_deref(), f);
        }
    }
    if again {
        w.reload(&f.env);
    }
    if let Some(part) = picked {
        w.pick(part, &f.env);
    }
}

fn memory(ui: &mut Ui, f: &mut Frame) {
    ui.horizontal(|ui| {
        ui.label("Memory for all volumes");
        let field = DragValue::new(&mut f.settings.memory_mb)
            .range(256..=65536)
            .speed(32.0)
            .suffix(" MB");
        if ui.add(field).changed() {
            f.wishes.push(Wish::SaveSettings);
        }
    });
}

fn picture(ui: &mut Ui, scene: &mut Scene, patient: Option<&str>, f: &mut Frame) {
    if let Some(error) = scene.gpu_error().cloned() {
        if f.own_window {
            ui.painter().rect_filled(ui.max_rect(), 0.0, theme::PANEL);
        }
        no_room(ui, scene, &error, f);
        return;
    }
    if let Some(error) = scene.cuts.mask_error().cloned() {
        no_mask(ui, scene, &error, f);
        return;
    }
    // It begins and ends on whole pixels, because the picture has these pixels.
    let scale = ui.pixels_per_point();
    let area = ui.max_rect();
    let min = (area.min.to_vec2() * scale).round().to_pos2();
    let max = (area.max.to_vec2() * scale).round().to_pos2();
    if max.x - min.x < 8.0 || max.y - min.y < 8.0 {
        return;
    }
    scene.place = [min.x, min.y, max.x - min.x, max.y - min.y].map(|n| n as u32);
    let rect = Rect::from_min_max(min / scale, max / scale);
    let response = draw::mouse(ui, scene, rect, f.env.gfx);
    if let Some(gfx) = f.env.gfx {
        scene.draw(gfx, ui.ctx());
    }
    let input = draw::Input {
        gfx: f.env.gfx,
        text: f.settings.text,
        patient: patient.filter(|_| !f.hide_identity),
    };
    draw::view(ui, scene, rect, &response, &input);
    waiting(ui, scene, f);
}

/// What the picture waits for.
fn waiting(ui: &mut Ui, scene: &Scene, f: &Frame) {
    if !f.env.needs_gpu || scene.picture.error().is_some() {
        return;
    }
    let on_gpu = scene.on_gpu.as_ref();
    let (title, part) = if let Some(on_gpu) = on_gpu.filter(|g| g.is_on_its_way()) {
        ("Preparing the volume", Some(on_gpu.progress()))
    } else if scene.picture.shown().is_none() && scene.cuts.is_busy() {
        ("Bringing back what was hidden", None)
    } else if !f.env.gfx.is_some_and(|gfx| scene.is_ready(gfx)) {
        // Once for a graphics device and driver.
        ("Preparing the graphics device", None)
    } else {
        return;
    };
    let back = Rect::from_center_size(ui.max_rect().center(), vec2(320.0, 66.0));
    ui.painter().rect_filled(back, theme::RADIUS, theme::PANEL);
    let builder = egui::UiBuilder::new()
        .max_rect(back.shrink(10.0))
        .layout(Layout::top_down(Align::Center));
    ui.scope_builder(builder, |ui| {
        ui.label(RichText::new(title).color(theme::DIM));
        ui.add_space(4.0);
        theme::progress(ui, 220.0, part);
    });
}

/// The cuts are not on the GPU. A picture without them would show what is hidden.
fn no_mask(ui: &mut Ui, scene: &mut Scene, error: &RenderError, f: &Frame) {
    if f.own_window {
        ui.painter().rect_filled(ui.max_rect(), 0.0, theme::PANEL);
    }
    let title = "The cuts cannot be sent to the graphics device";
    let detail = format!("{error}.");
    centred(ui, title, &detail, theme::ERROR, |ui| {
        if ui.button("Try again").clicked() {
            scene.cuts.try_mask_again();
        }
        if scene.detail == Detail::Full && ui.button("Use half the resolution").clicked() {
            scene.cuts.try_mask_again();
            scene.send_again(Detail::Coarser);
        }
        if ui.button("Show everything").clicked() {
            scene.cut(Action::ShowAll);
        }
    });
}

/// The volume is not on the GPU. Nothing is closed without being asked for.
fn no_room(ui: &mut Ui, scene: &mut Scene, error: &RenderError, f: &mut Frame) {
    let mb = |bytes: u64| bytes.div_ceil(1 << 20);
    let (detail, room) = match error {
        RenderError::OverBudget {
            needed,
            used,
            budget,
            ..
        } => (
            format!(
                "It needs {} MB of graphics memory. {} of {} MB are in use.",
                mb(*needed),
                mb(*used),
                mb(*budget)
            ),
            true,
        ),
        RenderError::OutOfMemory(_) => ("The graphics memory is used up.".into(), true),
        RenderError::TooLarge { .. } => (format!("{error}."), true),
        RenderError::DeviceLost => (
            "The connection to the graphics device was lost. The program starts again.".into(),
            false,
        ),
        e => (format!("{e}."), false),
    };
    let coarser = scene.detail == Detail::Full && room;
    let mut again = None;
    let title = "The volume cannot be sent to the graphics device";
    centred(ui, title, &detail, theme::ERROR, |ui| {
        if coarser {
            let hint = "An eighth of the memory. Small structures can be missing.";
            let button = ui.button("Use half the resolution").on_hover_text(hint);
            if button.clicked() {
                again = Some(Detail::Coarser);
            }
        }
        if room && f.others > 0 {
            let text = format!("Close the {} other 3D windows", f.others);
            if ui.button(text).clicked() {
                f.wishes.push(Wish::CloseOtherWindows);
            }
        }
        if ui.button("Try again").clicked() {
            again = Some(scene.detail);
        }
    });
    if let Some(detail) = again {
        scene.send_again(detail);
    }
}
