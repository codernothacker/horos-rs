//! The widgets of a 3D window: tools, the panel at the side, and what is shown while there is
//! no picture.

use super::Wheel;
use super::appearance;
use super::bar;
use super::bodies;
use super::curve::OwnPreset;
use super::cuts::{Action, Cut};
use super::draw;
use super::editor;
use super::eye::SIDES;
use super::fly_ui;
use super::gpu::Detail;
use super::measure;
use super::phases;
use super::planes;
use super::scene::{Mode, Panel, Scene, Tool};
use super::stereo::How;
use super::surface::Parts;
use super::window::{Env, Stage, Window};
use crate::guide;
use crate::keys;
use crate::theme;
use crate::toolbar::floating;
use crate::viewer::places_taken;
use eframe::egui::{
    self, Align, Color32, ComboBox, DragValue, Key, Layout, Modifiers, Rect, RichText, Ui, pos2,
    vec2,
};
use viewer_render::RenderError;
use viewer_surface::Format;

const PANEL: f32 = 236.0;
/// With two pictures of the presets beside each other, and the bar for scrolling.
const PRESETS: f32 = 302.0;
/// The CLUT editor below the picture has at least so much, and leaves so much of the height.
const EDITOR: f32 = 165.0;
const ABOVE_EDITOR: f32 = 330.0;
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
    Studies,
    /// Hides the controls, or shows them again.
    Controls,
    CloseOtherWindows,
}

pub struct Frame<'a> {
    pub env: Env<'a>,
    /// Presets of the user.
    pub own: &'a mut Vec<OwnPreset>,
    pub wheel: &'a mut Wheel,
    /// Widths of the planes beside the endoscope.
    pub planes: &'a mut planes::Shares,
    /// Text on images and memory for volumes are the same for all windows with volumes.
    pub settings: &'a mut crate::mpr::Settings,
    pub hide_identity: bool,
    pub own_window: bool,
    pub full_screen: bool,
    pub controls_hidden: bool,
    /// What has to be visible in every window.
    pub notes: Vec<(String, String)>,
    pub keys: bool,
    /// Other 3D windows whose memory could be freed.
    pub others: usize,
    pub wishes: Vec<Wish>,
}

pub fn window(ui: &mut Ui, w: &mut Window, f: &mut Frame) {
    w.drawn = true;
    let salt = ("volume3d", w.tab);
    let id = floating::id(bar::NAME, w.tab);
    tab_is_for_the_scissor(ui, w, f);
    if f.keys && !ui.ctx().egui_wants_keyboard_input() && !bar::escape(ui, id) {
        keys(ui, w, f);
    }
    // Its size is known when the picture has its place.
    let (all, ground) = (ui.max_rect(), ui.painter().add(egui::Shape::Noop));
    if let Some(scene) = w.scene_mut().filter(|_| !f.controls_hidden) {
        // There is nothing to edit in a projection.
        let panel = match scene.panel {
            Some(Panel::Editor | Panel::Presets) if scene.mode != Mode::Volume => None,
            // The wall of an organ has its own look.
            Some(Panel::Presets) if scene.endo.is_some() => None,
            panel => panel,
        };
        let room = all.height() - ABOVE_EDITOR;
        let below = panel == Some(Panel::Editor) && !f.settings.editor_at_side && room >= EDITOR;
        if below {
            let high = f.settings.editor_height.clamp(EDITOR, room);
            // The whole handle takes hold, not only the edge above it.
            let usual = ui.style().interaction.resize_grab_radius_side;
            ui.style_mut().interaction.resize_grab_radius_side = HANDLE + 3.0;
            let mut frame = floating::side();
            frame.outer_margin.top = 4;
            let shown = egui::Panel::bottom(ui.scope_id().with((salt, "editor")))
                .show_separator_line(false)
                .frame(frame)
                .default_size(high)
                .size_range(EDITOR..=room)
                .resizable(true)
                .show(ui, |ui| {
                    side_colors(ui);
                    edit_below(ui, scene, f);
                });
            ui.style_mut().interaction.resize_grab_radius_side = usual;
            handle(ui, shown.response.rect);
            let now = shown.response.rect.height();
            let held = ui.input(|i| i.pointer.any_down());
            if !held && (now - f.settings.editor_height).abs() > 1.0 && now < room - 1.0 {
                f.settings.editor_height = now;
                f.wishes.push(Wish::SaveSettings);
            }
        }
        let panel = panel.filter(|_| !below);
        if let Some(panel) = panel {
            egui::Panel::left(ui.scope_id().with((salt, "side")))
                .show_separator_line(false)
                .frame(floating::side())
                .exact_size(match panel {
                    Panel::Presets => PRESETS,
                    _ => PANEL,
                })
                .resizable(false)
                .show(ui, |ui| {
                    side_colors(ui);
                    if title(ui, panel.name()) {
                        scene.panel = None;
                    }
                    egui::ScrollArea::vertical()
                        .id_salt(panel.name())
                        .auto_shrink([false, false])
                        .show(ui, |ui| match panel {
                            Panel::Editor => edit_curve(ui, scene, f, room >= EDITOR),
                            Panel::Presets => bar::preset_panel(ui, scene, f),
                            Panel::Fly => fly_ui::panel(ui, scene, f),
                            Panel::Measure => measure::panel(ui, scene, f),
                            Panel::Bodies => bodies::panel(ui, scene),
                            Panel::Appearance => appearance::panel(ui, scene),
                            Panel::Phases => phases::panel(ui, scene, f),
                            _ => surface(ui, scene),
                        });
                });
        }
    }
    let mut border = None;
    if let Some(scene) = w.scene_mut().filter(|s| s.endo.is_some()) {
        let room = ui.available_rect_before_wrap();
        let wide = scene.planes.width(f.planes, all.width(), room.width());
        border = Some(room.with_min_x(room.right() - wide));
        egui::Panel::right(ui.scope_id().with((salt, "planes")))
            .show_separator_line(false)
            .frame(egui::Frame::new())
            .exact_size(wide)
            .resizable(false)
            .show(ui, |ui| planes::show(ui, scene, f.settings.text));
    }
    egui::CentralPanel::no_frame().show(ui, |ui| {
        let stage = floating::Stage::of(ui, id, f.controls_hidden).named(bar::GROUPS);
        let builder = egui::UiBuilder::new().max_rect(stage.images());
        if let Some(scene) = w.scene_mut() {
            let bare = scene.bare;
            let covered = bar::covered(ui, &stage);
            scene
                .eye
                .leave_free(if bare { 0.0 } else { covered.into() });
        }
        ui.scope_builder(builder, |ui| self::stage(ui, w, f));
        let shown = |s: &Scene| s.gpu_error().is_none() && s.cuts.mask_error().is_none();
        let picture = w.scene().is_some_and(shown).then(|| stage.images());
        let around = theme::around(all, picture.as_slice());
        let around = around.into_iter();
        let around = around.map(|r| egui::Shape::rect_filled(r, 0.0, theme::IMAGE));
        ui.painter().set(ground, egui::Shape::Vec(around.collect()));
        if !w.scene().is_some_and(|s| s.bare) {
            bar::controls(ui, w, f, &stage);
        }
    });
    if let Some((scene, planes)) = w.scene_mut().zip(border)
        && planes::border(ui, scene, planes, all.width(), f.planes)
    {
        f.wishes.push(Wish::SaveSettings);
    }
}

fn keys(ui: &Ui, w: &mut Window, f: &mut Frame) {
    let of_3d = |modifiers, key| keys::pressed(ui, keys::Scope::Volume3d, modifiers, key);
    let pressed = |key| of_3d(Modifiers::NONE, key);
    if pressed(Key::J) % 2 == 1 {
        f.wishes.push(Wish::Controls);
    }
    let failed = matches!(w.stage, Stage::Failed(..));
    let Some(scene) = w.scene_mut() else {
        if pressed(Key::Escape) > 0 && failed {
            f.wishes.push(Wish::Close);
        }
        return;
    };
    let [width, height] = scene.size();
    let step = DEGREES / 180.0 * f64::from(width.min(height));
    if scene.endo.is_some() {
        // As in Horos: ahead and back with the arrows, and the others look to the sides.
        let steps = pressed(Key::ArrowUp) as f64 - pressed(Key::ArrowDown) as f64;
        let more = pressed(Key::PageUp) as f64 - pressed(Key::PageDown) as f64;
        if steps != 0.0 || more != 0.0 {
            scene.fly_by(steps + 5.0 * more);
        }
    }
    if scene.fly.flight.count() > 0 && pressed(Key::Space) % 2 == 1 {
        match scene.fly.is_playing() {
            true => scene.fly.stop(),
            false => scene.play(),
        }
    } else if let Some(playing) = scene.phases.as_ref().map(|p| p.playing)
        && pressed(Key::Space) % 2 == 1
    {
        scene.play_phases(!playing);
    }
    if scene.fly.placing.is_some() && pressed(Key::Escape) > 0 {
        scene.fly.placing = None;
    }
    for (key, by) in [
        (Key::ArrowLeft, [-step, 0.0]),
        (Key::ArrowRight, [step, 0.0]),
        (Key::ArrowUp, [0.0, -step]),
        (Key::ArrowDown, [0.0, step]),
    ] {
        for _ in 0..pressed(key) {
            // The key says where to look, and a drag where the picture goes.
            let by = by.map(|v| if scene.endo.is_some() { -v } else { v });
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
        let cuts = matches!(tool, Tool::Scissor | Tool::Connected);
        if pressed(key) > 0 && !(cuts && scene.endo.is_some()) {
            scene.tool = tool;
        }
    }
    for (key, tool) in [(Key::L, Tool::Length), (Key::X, Tool::Point)] {
        if pressed(key) % 2 == 1 {
            match scene.tool == tool {
                true => scene.tool = Tool::Turn,
                false => scene.measure_with(tool),
            }
        }
    }
    if pressed(Key::V) % 2 == 1 {
        match scene.panel == Some(Panel::Bodies) {
            true => scene.panel = None,
            false => scene.show_bodies(None),
        }
    }
    if pressed(Key::A) % 2 == 1 {
        appearance::show_panel(scene);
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
    if of_3d(Modifiers::COMMAND | Modifiers::SHIFT, Key::R) > 0 {
        scene.begin_afresh();
    }
    // As in Horos: Enter keeps what is inside, Delete takes it away, and Tab brings it back.
    if scene.outline.is_some() {
        let delete = pressed(Key::Delete) + pressed(Key::Backspace);
        let tab = pressed(Key::Tab);
        for (count, cut) in [
            (pressed(Key::Enter), Cut::RemoveOutside),
            (delete, Cut::RemoveInside),
            (tab, Cut::RestoreInside),
        ] {
            if count > 0 {
                scene.cut_outline(cut);
            }
        }
        if pressed(Key::Escape) > 0 {
            scene.outline = None;
        }
    }
    let with = |key| of_3d(Modifiers::COMMAND, key);
    let (undo, redo) = (with(Key::Z) > 0, with(Key::Y) > 0);
    // What the panel at the side shows is what is undone.
    if scene.panel == Some(Panel::Measure) {
        if undo || redo {
            scene.undo_measure(undo);
        }
        if pressed(Key::Delete) + pressed(Key::Backspace) > 0
            && let Some(m) = scene.chosen_measure()
        {
            scene.remove_measures(|other| other.uid == m.uid);
        }
    } else if undo && scene.cuts.state.undo > 0 {
        scene.cut(Action::Undo);
    } else if redo && scene.cuts.state.redo > 0 {
        scene.cut(Action::Redo);
    }
    if scene.tool.measures() && pressed(Key::Escape) > 0 {
        scene.stop_measuring();
    }
    if f.full_screen && pressed(Key::Escape) > 0 {
        f.wishes.push(Wish::LeaveFullScreen);
    }
}

// Side

/// Boxes, buttons and the rails of sliders would have the colour of the panel.
fn side_colors(ui: &mut Ui) {
    let widgets = &mut ui.visuals_mut().widgets;
    widgets.inactive.bg_fill = theme::PRESSED;
    widgets.inactive.weak_bg_fill = theme::HOVER;
    widgets.hovered.weak_bg_fill = theme::PRESSED;
}

/// What a panel is, and the way to close it without its tool, which may be in the menu. Says
/// whether it was clicked.
fn title(ui: &mut Ui, name: &str) -> bool {
    ui.horizontal(|ui| {
        ui.label(RichText::new(name).strong());
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            theme::tool(ui, theme::Close, false, "Close the panel").clicked()
        })
        .inner
    })
    .inner
}

/// The middle of the handle, below the edge of its panel.
const HANDLE: f32 = 8.0;

/// Of a panel whose upper edge can be dragged.
fn handle(ui: &Ui, panel: Rect) {
    let at = panel.center_top() + vec2(0.0, HANDLE);
    let bar = Rect::from_center_size(at, vec2(44.0, 4.0));
    ui.painter().rect_filled(bar, 2.0, theme::DIM);
}

pub fn heading(ui: &mut Ui, text: &str) {
    ui.add_space(4.0);
    ui.label(RichText::new(text).size(theme::SMALL).color(theme::DIM));
}

/// Triangles for other programs.
fn surface(ui: &mut Ui, scene: &mut Scene) {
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

pub fn small(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).size(theme::SMALL).color(theme::DIM));
}

/// Opacity and colours of volume rendering, point by point.
fn edited(scene: &mut Scene, work: impl FnOnce(&mut editor::Edited)) {
    let unit = scene.unit();
    let sent = scene.on_gpu.as_ref().and_then(|g| g.sent());
    let values = editor::Values {
        histogram: sent.map(|s| &*s.histogram),
        range: scene.volume.range(),
        unit: &unit,
    };
    work(&mut editor::Edited {
        curve: &mut scene.curve,
        chosen: &mut scene.chosen,
        values,
    });
}

/// In the panel at the side. `room` says whether there is any below the picture.
fn edit_curve(ui: &mut Ui, scene: &mut Scene, f: &mut Frame, room: bool) {
    edited(scene, |e| e.narrow(ui));
    let hint = "With all of the width, to set points close together";
    let wide = ui.add_enabled(room, egui::Button::new("Wide, below the picture"));
    let wide = wide.on_disabled_hover_text("The window is too low for it");
    if wide.on_hover_text(hint).clicked() {
        f.settings.editor_at_side = false;
        f.wishes.push(Wish::SaveSettings);
    }
}

/// Below the picture. Its upper edge can be dragged.
fn edit_below(ui: &mut Ui, scene: &mut Scene, f: &mut Frame) {
    let mut closes = false;
    edited(scene, |e| {
        e.wide(ui, |ui| {
            closes = title(ui, Panel::Editor.name());
            let hint = "In the panel at the side, so that the picture keeps its height";
            if ui.button("Move to the side").on_hover_text(hint).clicked() {
                f.settings.editor_at_side = true;
                f.wishes.push(Wish::SaveSettings);
            }
        });
    });
    if closes {
        scene.panel = None;
    }
}

// The picture, or why there is none

pub fn fraction(done: usize, total: usize) -> Option<f32> {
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
    let (mut again, mut picked, mut phases) = (false, None, false);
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
        Stage::Phases(phases) => {
            let detail = format!("Reading {}", phases.label(phases.shown()));
            centred(ui, "Loading the series", &detail, theme::DIM, |ui| {
                theme::progress(ui, 220.0, Some(phases.progress()));
                ui.add_space(6.0);
                if ui.button("Cancel").clicked() {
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
            let in_time = matches!(parts, super::window::Parts::Time(_));
            let refused = w.no_phases.clone();
            centred(ui, title, &detail, theme::TEXT, |ui| {
                if let Some(why) = &refused {
                    ui.colored_label(theme::WARN, why);
                    memory(ui, f);
                }
                if in_time {
                    let hint = "The phases follow each other, like in the 4D Player of MPR";
                    let all = ui.button("All phases in time").on_hover_text(hint);
                    phases = all.clicked();
                    ui.separator();
                }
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
            let patient = w.study.as_ref().map(|s| crate::mpr::draw::who(&s.row));
            picture(ui, scene, patient.as_ref(), f);
        }
    }
    if again {
        w.reload(&f.env);
    }
    if phases {
        w.all_phases(&f.env);
    }
    if let Some(part) = picked {
        w.pick(part, &f.env);
    }
}

/// Tab has chosen the next button already when this window is drawn. With an outline it means
/// the outline, unless somebody was at a button or in a field before.
fn tab_is_for_the_scissor(ui: &Ui, w: &mut Window, f: &Frame) {
    let Some(scene) = w.scene_mut() else {
        return;
    };
    let tab = ui.input(|i| i.key_pressed(Key::Tab));
    if f.keys && scene.outline.is_some() && !scene.typed && tab {
        ui.memory_mut(|m| {
            m.move_focus(egui::FocusDirection::None);
            if let Some(focused) = m.focused() {
                m.surrender_focus(focused);
            }
        });
    }
    scene.typed = ui.ctx().egui_wants_keyboard_input();
}

pub fn memory(ui: &mut Ui, f: &mut Frame) {
    ui.horizontal(|ui| {
        ui.label("Memory for all volumes");
        let field = DragValue::new(&mut f.settings.memory_mb)
            .range(256..=65536)
            .clamp_existing_to_range(false)
            .speed(32.0)
            .suffix(" MB");
        if ui.add(field).changed() {
            f.wishes.push(Wish::SaveSettings);
        }
    });
}

fn picture(ui: &mut Ui, scene: &mut Scene, patient: Option<&[String; 3]>, f: &mut Frame) {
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
    // Both eyes have the same number of pixels, and what parts them covers none.
    let beside = scene.stereo.how == How::SideBySide;
    let width = match beside {
        true => ((max.x - min.x) / 2.0 - 1.0).floor(),
        false => max.x - min.x,
    };
    scene.place = [min.x, min.y, width, max.y - min.y].map(|n| n as u32);
    let rect = Rect::from_min_size(min / scale, vec2(width, max.y - min.y) / scale);
    guide::seen(ui, guide::chapters::IMAGES, "volume", rect);
    let right = beside.then(|| rect.translate(vec2((max.x - min.x - width) / scale, 0.0)));
    scene.right.left = (max.x - width) as u32;
    scene.fly_on(ui.ctx());
    scene.play_on(ui.ctx());
    let response = draw::mouse(ui, scene, rect, right, f.env.gfx, *f.wheel);
    if let Some(gfx) = f.env.gfx {
        scene.draw(gfx, ui.ctx());
    }
    let mut taken = places_taken(ui.ctx());
    if let Some(right) = right {
        // Texts at different heights could not be seen as one.
        let across = right.min - rect.min;
        let both = |t: Rect| [t, t.translate(across), t.translate(-across)];
        taken = taken.into_iter().flat_map(both).collect();
    }
    let input = draw::Input {
        gfx: f.env.gfx,
        text: f.settings.text,
        patient: patient.filter(|_| !f.hide_identity),
        taken,
    };
    draw::view(ui, scene, rect, &response, &input);
    scene.drawn_at = Some(draw::Place::of(scene, rect, scale));
    if let Some(right) = right {
        scene.swap_eyes();
        draw::view(ui, scene, right, &response, &input);
        scene.swap_eyes();
        let between = Rect::from_min_max(rect.right_top(), right.left_bottom());
        ui.painter().rect_filled(between, 0.0, theme::PANEL);
    }
    waiting(ui, scene, f);
}

/// What the picture waits for.
fn waiting(ui: &mut Ui, scene: &Scene, f: &Frame) {
    if !f.env.needs_gpu || scene.picture_error().is_some() {
        return;
    }
    let on_gpu = scene.on_gpu.as_ref();
    let (title, part) = if let Some(on_gpu) = on_gpu.filter(|g| g.is_on_its_way()) {
        ("Preparing the volume", Some(on_gpu.progress()))
    } else if scene.picture.shown().is_none() && scene.cuts.is_busy() {
        ("Bringing back what was hidden", None)
    } else if !f.env.gfx.is_some_and(|gfx| scene.is_ready(gfx)) || !scene.glasses_are_there() {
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
