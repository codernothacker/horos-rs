//! The widgets of an MPR window: tools, the panel at the side, the views, and the time line.

use super::Settings;
use super::draw::{self, colour, mode_name};
use super::gpu::Detail;
use super::icons::Icon;
use super::look::{CLUTS, Look, Unit, full_range, presets};
use super::scene::{Layer, PhaseState, Scene, Show};
use super::window::{Adding, Env, Stage, Window, waiting_phase};
use crate::overflow::{self, Part};
use crate::theme;
use eframe::egui::{
    self, Align, Button, Color32, ComboBox, Key, Layout, Modifiers, Rect, RichText, Slider, Ui,
    pos2, vec2,
};
use viewer_library::display_name;
use viewer_mpr::{Command, SlabMode, Start, View};
use viewer_render::RenderError;

const PANEL: f32 = 236.0;
/// The buttons at the right end of the tools.
pub const RIGHT: f32 = 2.0 * 32.0;
/// Lines between the views, in screen pixels.
const GAP: f32 = 2.0;
/// Thicker slabs need the number field.
const SLIDER_MM: f64 = 60.0;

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
    pub settings: &'a mut Settings,
    pub hide_identity: bool,
    pub own_window: bool,
    pub full_screen: bool,
    pub keys: bool,
    /// Other MPR windows whose memory could be freed.
    pub others: usize,
    pub wishes: Vec<Wish>,
}

pub fn window(ui: &mut Ui, w: &mut Window, f: &mut Frame) {
    w.drawn = true;
    let salt = ("mpr", w.tab);
    if f.keys && !ui.ctx().egui_wants_keyboard_input() {
        keys(ui, w, f);
    }
    egui::Panel::top(ui.scope_id().with((salt, "tools")))
        .frame(theme::bar(f.own_window))
        .show_separator_line(true)
        .show(ui, |ui| tools(ui, w, f));
    if matches!(w.stage, Stage::Ready(_)) {
        egui::Panel::left(ui.scope_id().with((salt, "side")))
            .frame(theme::well().inner_margin(8))
            .exact_size(PANEL)
            .resizable(false)
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| side(ui, w, f));
            });
    }
    notices(ui, w, f);
    if w.scene().is_some_and(|s| s.time.is_some()) {
        egui::Panel::bottom(ui.scope_id().with((salt, "time")))
            .frame(theme::bar(f.own_window))
            .show_separator_line(true)
            .show(ui, |ui| {
                if let Some(scene) = w.scene_mut() {
                    time_line(ui, scene, f.env.needs_gpu);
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
            ui.label("MPR");
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            if theme::tool(ui, theme::Close, false, "Close MPR").clicked() {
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
            // The title of a native window names nobody, and small views have no room.
            if let Some(name) = patient.filter(|_| f.own_window && !f.hide_identity) {
                theme::gap(ui);
                ui.add(egui::Label::new(name).truncate());
            }
        });
    });
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Tool {
    /// One view alone, or all three.
    Show(Option<View>),
    Undo,
    Redo,
    Fit,
    Reset,
    TurnOne,
    Text,
}

/// What goes into the menu first has the lowest rank.
fn scene_tools(ui: &mut Ui, scene: &mut Scene, f: &mut Frame) {
    use Tool as T;
    let part = |(group, rank, what)| Part {
        what,
        group,
        rank,
        active: match what {
            T::Show(view) => scene.enlarged == view,
            T::TurnOne => scene.turn_one,
            _ => false,
        },
    };
    let parts = [
        (0, 10, T::Show(None)),
        (0, 9, T::Show(Some(View::Axial))),
        (0, 8, T::Show(Some(View::Coronal))),
        (0, 7, T::Show(Some(View::Sagittal))),
        (1, 6, T::Undo),
        (1, 1, T::Redo),
        (1, 3, T::Fit),
        (1, 4, T::Reset),
        (2, 5, T::TurnOne),
        (2, 0, T::Text),
    ];
    let parts = parts.map(part);
    let room = ui.available_width() - RIGHT;
    overflow::line(ui, &parts, room, |ui, tool| scene_tool(ui, scene, f, tool));
}

fn scene_tool(ui: &mut Ui, scene: &mut Scene, f: &mut Frame, tool: Tool) {
    match tool {
        Tool::Show(view) => {
            let text = match view {
                None => "Three views",
                Some(View::Axial) => "Axial",
                Some(View::Coronal) => "Coronal",
                Some(View::Sagittal) => "Sagittal",
            };
            if ui.selectable_label(scene.enlarged == view, text).clicked() {
                scene.enlarged = view;
                scene.active = view.unwrap_or(scene.active);
            }
        }
        Tool::Undo => {
            ui.add_enabled_ui(scene.planes.get().can_undo(), |ui| {
                if theme::tool(ui, Icon::Undo, false, "Undo").clicked() {
                    scene.planes.undo();
                }
            });
        }
        Tool::Redo => {
            ui.add_enabled_ui(scene.planes.get().can_redo(), |ui| {
                if theme::tool(ui, Icon::Redo, false, "Redo").clicked() {
                    scene.planes.redo();
                }
            });
        }
        Tool::Fit => {
            let hint = "Whole volume in the active view (F)";
            if theme::tool(ui, Icon::Fit, false, hint).clicked() {
                scene.planes.fit(scene.active);
            }
        }
        Tool::Reset => {
            if theme::tool(ui, Icon::Reset, false, "Planes as at the start (R)").clicked() {
                scene.apply(Command::Reset);
            }
        }
        Tool::TurnOne => {
            let hint = "Turn one plane only: a line that is dragged leaves the third plane as \
                        it is (or hold Alt)";
            if theme::tool(ui, Icon::TurnOne, scene.turn_one, hint).clicked() {
                scene.turn_one = !scene.turn_one;
            }
        }
        Tool::Text => {
            if theme::tool(ui, Icon::Text, f.settings.text, "Text on images").clicked() {
                f.settings.text = !f.settings.text;
                f.wishes.push(Wish::SaveSettings);
            }
        }
    }
}

fn keys(ui: &Ui, w: &mut Window, f: &mut Frame) {
    let pressed = |modifiers, key| ui.input_mut(|i| i.count_and_consume_key(modifiers, key));
    let Some(scene) = w.scene_mut() else {
        if pressed(Modifiers::NONE, Key::Escape) > 0 && matches!(w.stage, Stage::Failed(..)) {
            f.wishes.push(Wish::Close);
        }
        return;
    };
    let view = scene.active;
    for (key, steps) in [
        (Key::ArrowUp, -1.0),
        (Key::ArrowLeft, -1.0),
        (Key::ArrowDown, 1.0),
        (Key::ArrowRight, 1.0),
        (Key::PageUp, -10.0),
        (Key::PageDown, 10.0),
    ] {
        for _ in 0..pressed(Modifiers::NONE, key) {
            scene.apply(Command::Scroll { view, steps });
        }
    }
    if pressed(Modifiers::NONE, Key::I) % 2 == 1 {
        let look = &mut scene.windowed().look;
        look.invert = !look.invert;
    }
    if pressed(Modifiers::NONE, Key::F) > 0 {
        scene.planes.fit(view);
    }
    if pressed(Modifiers::NONE, Key::R) > 0 {
        scene.apply(Command::Reset);
    }
    if let Some(time) = &mut scene.time
        && pressed(Modifiers::NONE, Key::Space) % 2 == 1
    {
        time.playing = !time.playing;
    }
    let redo = Modifiers::COMMAND | Modifiers::SHIFT;
    if pressed(redo, Key::Z) + pressed(Modifiers::COMMAND, Key::Y) > 0 {
        scene.planes.redo();
    } else if pressed(Modifiers::COMMAND, Key::Z) > 0 {
        scene.planes.undo();
    }
    if (f.full_screen || scene.enlarged.is_some()) && pressed(Modifiers::NONE, Key::Escape) > 0 {
        if f.full_screen {
            f.wishes.push(Wish::LeaveFullScreen);
        } else {
            scene.enlarged = None;
        }
    }
}

// Side

pub fn heading(ui: &mut Ui, text: &str) {
    ui.add_space(4.0);
    ui.label(RichText::new(text).size(theme::SMALL).color(theme::DIM));
}

fn side(ui: &mut Ui, w: &mut Window, f: &mut Frame) {
    ui.spacing_mut().slider_width = 118.0;
    {
        let Some(scene) = w.scene_mut() else {
            return;
        };
        slab(ui, scene);
        ui.separator();
        starting_planes(ui, scene, f);
        ui.separator();
        let several = scene.over.is_some();
        heading(ui, &scene.base.name);
        look(ui, &mut scene.base, "base");
        if several {
            ui.separator();
        }
    }
    fusion(ui, w, f);
}

fn slab(ui: &mut Ui, scene: &mut Scene) {
    heading(ui, "Slab");
    let view = scene.active;
    let (mut thickness, mode) = scene.planes.get().slab(view);
    ui.horizontal(|ui| {
        for m in [SlabMode::Mean, SlabMode::Max, SlabMode::Min] {
            let hint = match m {
                SlabMode::Mean => "Mean of the values",
                SlabMode::Max => "Maximum intensity projection",
                SlabMode::Min => "Minimum intensity projection",
            };
            let button = ui.selectable_label(mode == m, mode_name(m));
            if button.on_hover_text(hint).clicked() {
                scene.set_slab(thickness, m);
            }
        }
    });
    ui.horizontal(|ui| {
        let slider = Slider::new(&mut thickness, 0.0..=SLIDER_MM)
            .clamping(egui::SliderClamping::Never)
            .fixed_decimals(1)
            .suffix(" mm");
        let slider = ui
            .add(slider)
            .on_hover_text("Thickness, 0 for a thin plane");
        if slider.drag_started() {
            scene.planes.begin_drag();
        }
        if slider.changed() {
            scene.set_slab(thickness, mode);
        }
        if slider.drag_stopped() {
            scene.planes.end_drag();
        }
    });
    let text = format!("Only in the {} view", view_name(view));
    ui.checkbox(&mut scene.slab_one, text);
}

fn view_name(view: View) -> &'static str {
    match view {
        View::Axial => "axial",
        View::Coronal => "coronal",
        View::Sagittal => "sagittal",
    }
}

fn starting_planes(ui: &mut Ui, scene: &mut Scene, f: &mut Frame) {
    heading(ui, "Start with the planes of the");
    ui.horizontal(|ui| {
        for (start, text) in [(Start::Acquisition, "images"), (Start::Patient, "patient")] {
            if ui
                .selectable_label(scene.start == start, text)
                .on_hover_text("Begins again: turned planes and slabs are lost")
                .clicked()
                && scene.start != start
            {
                scene.set_start(start);
                f.settings.patient_axes = start == Start::Patient;
                f.wishes.push(Wish::SaveSettings);
            }
        }
    });
}

/// As numbers, in the unit on screen.
pub fn level_and_width(ui: &mut Ui, look: &mut Look, unit: &Unit) {
    ui.horizontal(|ui| {
        let width = look.window.width.abs().max(1e-9) * unit.factor;
        for (name, value) in [
            ("L", &mut look.window.center),
            ("W", &mut look.window.width),
        ] {
            let mut shown = *value * unit.factor;
            ui.label(name);
            let mut field = egui::DragValue::new(&mut shown)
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
}

/// Window and colours of a volume.
pub fn look(ui: &mut Ui, layer: &mut Layer, salt: &str) {
    let Some(volume) = layer.volume.clone() else {
        ui.colored_label(theme::DIM, "Loading");
        return;
    };
    let unit = Unit::of(&volume);
    let look = &mut layer.look;
    level_and_width(ui, look, &unit);
    ui.horizontal(|ui| {
        ui.menu_button("Window", |ui| {
            if ui.button("As at the start").clicked() {
                let new = Look::of(&volume);
                (look.window, look.voi) = (new.window, new.voi);
                ui.close();
            }
            if ui.button("Full range").clicked() {
                look.window = full_range(&volume);
                ui.close();
            }
            for list in presets(&volume) {
                if list.is_empty() {
                    continue;
                }
                ui.separator();
                for p in list {
                    if ui.button(unit.preset(&p)).clicked() {
                        look.window = p.window();
                        ui.close();
                    }
                }
            }
        });
        let chosen = CLUTS[look.clut].name;
        ComboBox::from_id_salt((salt, "colours"))
            .selected_text(chosen)
            .width(76.0)
            .show_ui(ui, |ui| {
                for (i, colours) in CLUTS.iter().enumerate() {
                    ui.horizontal(|ui| {
                        sample(ui, i);
                        ui.selectable_value(&mut look.clut, i, colours.name);
                    });
                }
            });
        if theme::tool(ui, Icon::Invert, look.invert, "Invert (I)").clicked() {
            look.invert = !look.invert;
        }
    });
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

fn fusion(ui: &mut Ui, w: &mut Window, f: &mut Frame) {
    let candidates = w.candidates();
    let mut chosen = None;
    let mut stop = false;
    match &w.adding {
        Adding::Nothing => {}
        Adding::Finding(..) => {
            ui.label("Loading the other series");
            stop = ui.button("Cancel the other series").clicked();
        }
        Adding::Loading(_, job) => {
            ui.label("Loading the other series");
            let p = job.progress();
            theme::progress(ui, 200.0, fraction(p.done, p.total));
            stop = ui.button("Cancel the other series").clicked();
        }
        // Asked over the images.
        Adding::Refused(..) => {}
        Adding::Failed(reason) => {
            let text = format!("The other series cannot be laid over this one. {reason}");
            ui.colored_label(theme::ERROR, text);
            stop = ui.button("Close message").clicked();
        }
    }
    if stop {
        w.stop_adding();
    }
    let idle = matches!(w.adding, Adding::Nothing | Adding::Failed(_));
    let Some(scene) = w.scene_mut() else {
        return;
    };
    if scene.over.is_some() {
        over(ui, scene);
        ui.separator();
    } else if scene.time.is_none() {
        ui.separator();
    }
    if scene.time.is_none() && idle {
        let text = if scene.over.is_some() {
            "Other series"
        } else {
            "Lay a series over"
        };
        ui.add_enabled_ui(!candidates.is_empty(), |ui| {
            ui.menu_button(text, |ui| {
                for (id, name) in &candidates {
                    if ui.button(name).clicked() {
                        chosen = Some(*id);
                        ui.close();
                    }
                }
            })
            .response
            .on_disabled_hover_text("The study has no other series with several images");
        });
    }
    if let Some(series) = chosen {
        w.fuse(series, &f.env);
    }
}

/// The volume on top: how much of it, its colours, and how it is aligned.
fn over(ui: &mut Ui, scene: &mut Scene) {
    let mut remove = false;
    let crosshair = scene.planes.get().crosshair();
    let (show, of_over) = (&mut scene.show, &mut scene.window_of_over);
    let Some(over) = &mut scene.over else {
        return;
    };
    heading(ui, &over.layer.name);
    look(ui, &mut over.layer, "over");
    ui.horizontal(|ui| {
        let mut percent = over.opacity * 100.0;
        let slider = Slider::new(&mut percent, 0.0..=100.0)
            .fixed_decimals(0)
            .suffix(" %");
        if ui.add(slider).on_hover_text("Opacity").changed() {
            over.opacity = percent / 100.0;
        }
    });
    heading(ui, "Shown");
    ui.horizontal(|ui| {
        for (value, text) in [
            (Show::Both, "Both"),
            (Show::Base, "Base only"),
            (Show::Over, "Top only"),
        ] {
            ui.selectable_value(show, value, text);
        }
    });
    if *show == Show::Both {
        ui.checkbox(of_over, "Dragging changes the window on top");
    }
    egui::CollapsingHeader::new("Alignment by points")
        .id_salt("alignment")
        .default_open(!over.pairs.is_empty())
        .show(ui, |ui| {
            ui.label(
                RichText::new(
                    "Put the crosshair on the same landmark in each series, at least three times.",
                )
                .size(theme::SMALL)
                .color(theme::DIM),
            );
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
                    let error = error.map(|e| format!(", off by {:.1} mm", e[i]));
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
                if ui
                    .add_enabled(!over.pairs.is_empty(), Button::new("Align"))
                    .clicked()
                {
                    over.align();
                }
                let aligned = over.fusion.residuals().is_some();
                if ui
                    .add_enabled(aligned, Button::new("Undo alignment"))
                    .clicked()
                {
                    over.fusion.clear_registration();
                }
            });
            if let Some(e) = &over.align_error {
                ui.colored_label(theme::ERROR, e);
            }
        });
    if ui.button("Remove series on top").clicked() {
        remove = true;
    }
    if remove {
        scene.remove_over();
    }
}

// Notices

pub fn notices(ui: &mut Ui, w: &mut Window, f: &Frame) {
    let refusal = match &w.adding {
        Adding::Refused(layer, refusal) => Some((layer.name.clone(), *refusal)),
        _ => None,
    };
    let texts = w.scene().map(Scene::notices).unwrap_or_default();
    if refusal.is_none() && texts.is_empty() {
        return;
    }
    let (mut anyway, mut stop) = (false, false);
    egui::Panel::top(ui.scope_id().with(("mpr", w.tab, "notices")))
        .frame(theme::bar(f.own_window))
        .show_separator_line(true)
        .show(ui, |ui| {
            for text in &texts {
                ui.add(egui::Label::new(RichText::new(text).color(theme::WARN).size(12.0)).wrap());
            }
            if let Some((name, refusal)) = &refusal {
                ui.horizontal_wrapped(|ui| {
                    let text = format!(
                        "\"{name}\" was not laid over the images: {refusal}. Their positions may \
                         not fit together."
                    );
                    ui.colored_label(theme::WARN, text);
                    stop = ui.button("Leave it out").clicked();
                    let hint = "The images then stay marked as fused by your choice";
                    anyway = ui.button("Fuse anyway").on_hover_text(hint).clicked();
                });
            }
        });
    if anyway {
        w.fuse_anyway();
    } else if stop {
        w.stop_adding();
    }
}

// Time

pub fn time_line(ui: &mut Ui, scene: &mut Scene, needs_gpu: bool) {
    let Some(time) = &mut scene.time else {
        return;
    };
    ui.horizontal(|ui| {
        let (icon, hint) = if time.playing {
            (Icon::Pause, "Stop (space)")
        } else {
            (Icon::Play, "Play (space)")
        };
        if theme::tool(ui, icon, time.playing, hint).clicked() {
            time.playing = !time.playing;
        }
        ui.add(
            egui::DragValue::new(&mut time.per_second)
                .range(0.5..=30.0)
                .speed(0.1)
                .fixed_decimals(1)
                .suffix(" / s"),
        )
        .on_hover_text("Phases per second");
        let label = time.label(time.store.current());
        let rest = ui.available_width() - 330.0;
        ui.spacing_mut().slider_width = rest.clamp(80.0, 700.0);
        let mut phase = time.store.current() + 1;
        let slider = Slider::new(&mut phase, 1..=time.len()).show_value(false);
        let slider = ui.add(slider).on_hover_text("Phase");
        if slider.changed() {
            time.playing = false;
            time.go(phase - 1);
        }
        let shown = time.state(needs_gpu) == PhaseState::Shown;
        let color = if shown { theme::TEXT } else { theme::WARN };
        let what = &time.store.plan().dimension().attribute;
        ui.colored_label(color, label)
            .on_hover_text(format!("In the order of {what}"));
    });
}

// Views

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

pub fn stage(ui: &mut Ui, w: &mut Window, f: &mut Frame) {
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
            let title = "This series cannot be reformatted";
            centred(ui, title, reason, theme::ERROR, |ui| {
                if *can_help {
                    memory(ui, f);
                    again = ui.button("Try again").clicked();
                }
            });
        }
        Stage::Stacks(split, _) => {
            let title = "This series holds several stacks";
            let detail = format!(
                "They differ in {} and are no series in time. Which one?",
                split.dimension.attribute
            );
            centred(ui, title, &detail, theme::TEXT, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    for (i, stack) in split.stacks.iter().enumerate() {
                        let label = split.dimension.label(i);
                        if ui
                            .button(format!("{label}   ({} images)", stack.len()))
                            .clicked()
                        {
                            picked = Some(i);
                        }
                    }
                });
            });
        }
        Stage::Ready(scene) => {
            let patient = w.study.as_ref().map(|s| display_name(&s.row.patient_name));
            views(ui, scene, patient.as_deref(), f);
        }
    }
    if again {
        w.reload(&f.env);
    }
    if let Some(stack) = picked {
        w.pick(stack, &f.env);
    }
}

fn memory(ui: &mut Ui, f: &mut Frame) {
    ui.horizontal(|ui| {
        ui.label("Memory for all volumes");
        let field = egui::DragValue::new(&mut f.settings.memory_mb)
            .range(256..=65536)
            .speed(32.0)
            .suffix(" MB");
        if ui.add(field).changed() {
            f.wishes.push(Wish::SaveSettings);
        }
    });
}

/// Where each view goes: one large, two beside it.
fn places(area: Rect, enlarged: Option<View>, gap: f32) -> Vec<(View, Rect)> {
    if let Some(view) = enlarged {
        return vec![(view, area)];
    }
    let middle = area.left() + (area.width() * 0.55).round();
    let half = area.top() + (area.height() / 2.0).round();
    let left = Rect::from_min_max(area.min, pos2(middle - gap, area.bottom()));
    let upper = Rect::from_min_max(pos2(middle, area.top()), pos2(area.right(), half - gap));
    let lower = Rect::from_min_max(pos2(middle, half), area.max);
    vec![
        (View::Axial, left),
        (View::Coronal, upper),
        (View::Sagittal, lower),
    ]
}

fn views(ui: &mut Ui, scene: &mut Scene, patient: Option<&str>, f: &mut Frame) {
    let scale = ui.pixels_per_point();
    if let Some(error) = scene.gpu_error() {
        if f.own_window {
            ui.painter().rect_filled(ui.max_rect(), 0.0, theme::PANEL);
        }
        no_room(ui, scene, &error, f);
        return;
    }
    // Views begin and end on whole pixels, because the pictures have these pixels.
    let area = ui.max_rect();
    let area = Rect::from_min_max(
        (area.min.to_vec2() * scale).round().to_pos2(),
        (area.max.to_vec2() * scale).round().to_pos2(),
    );
    let places: Vec<(View, Rect)> = places(area, scene.enlarged, GAP)
        .into_iter()
        .filter(|(_, r)| r.width() >= 8.0 && r.height() >= 8.0)
        .collect();
    if places.len() > 1 {
        let area = ui.max_rect();
        ui.painter().rect_filled(area, 0.0, theme::LINE);
    }
    let points = |r: Rect| Rect::from_min_max(r.min / scale, r.max / scale);
    let responses: Vec<_> = places
        .iter()
        .map(|(view, r)| {
            let size = [r.width() as u32, r.height() as u32];
            scene.planes.resize(*view, size);
            draw::mouse(ui, scene, *view, points(*r))
        })
        .collect();
    let outs: Vec<_> = places.iter().map(|p| scene.planes.output(p.0)).collect();
    if let Some(gfx) = f.env.gfx {
        scene.draw(gfx, &outs, ui.ctx());
    }
    scene.places = places
        .iter()
        .map(|(v, r)| {
            (
                *v,
                [r.left(), r.top(), r.width(), r.height()].map(|n| n as u32),
            )
        })
        .collect();
    let input = draw::Input {
        gfx: f.env.gfx,
        text: f.settings.text,
        patient: patient.filter(|_| !f.hide_identity),
    };
    for ((out, response), (view, r)) in outs.iter().zip(&responses).zip(&places) {
        draw::view(ui, scene, out, points(*r), response, &input);
        if places.len() > 1 && *view == scene.active && !scene.bare {
            let line = egui::Stroke::new(1.0, colour(*view));
            let inside = egui::StrokeKind::Inside;
            ui.painter().rect_stroke(points(*r), 0.0, line, inside);
        }
    }
    waiting(ui, scene, f);
}

/// What the views wait for.
pub fn waiting(ui: &mut Ui, scene: &Scene, f: &Frame) {
    let rect = ui.max_rect();
    let phase = waiting_phase(scene, f.env.needs_gpu);
    let (title, detail, color, progress) = match phase {
        Some((label, PhaseState::Failed(reason))) => {
            let title = format!("{label} cannot be shown");
            (title, reason, theme::ERROR, None)
        }
        Some((label, PhaseState::Loading(part))) => (
            format!("Loading {}", label.to_lowercase()),
            String::new(),
            theme::WARN,
            Some(part),
        ),
        _ => match scene.upload_progress() {
            Some(part) => {
                let title = "Preparing the volume".to_owned();
                (title, String::new(), theme::DIM, Some(part))
            }
            None => return,
        },
    };
    let back = Rect::from_center_size(rect.center(), vec2(320.0, 76.0));
    ui.painter().rect_filled(back, theme::RADIUS, theme::PANEL);
    let builder = egui::UiBuilder::new()
        .max_rect(back.shrink(10.0))
        .layout(Layout::top_down(Align::Center));
    ui.scope_builder(builder, |ui| {
        ui.label(RichText::new(title).color(color));
        if !detail.is_empty() {
            ui.label(RichText::new(detail).size(12.0).color(theme::DIM));
        }
        if let Some(part) = progress {
            ui.add_space(4.0);
            theme::progress(ui, 220.0, Some(part));
        }
    });
}

/// The volume does not fit on the GPU. Nothing is closed without being asked for.
pub fn no_room(ui: &mut Ui, scene: &mut Scene, error: &RenderError, f: &mut Frame) {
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
            let text = format!("Close the {} other MPR windows", f.others);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_fill_the_area_without_overlap() {
        let area = Rect::from_min_size(pos2(236.0, 71.0), vec2(1001.0, 613.0));
        let three = places(area, None, GAP);
        for (i, (_, a)) in three.iter().enumerate() {
            assert!(area.contains_rect(*a));
            for n in [a.min.x, a.min.y, a.max.x, a.max.y] {
                assert_eq!(n, n.round());
            }
            for (_, b) in &three[i + 1..] {
                assert!(!a.intersect(*b).is_positive());
            }
        }
        let gaps = 1001.0 * 613.0 - three.iter().map(|p| p.1.area()).sum::<f32>();
        assert!(gaps < 3.0 * 2000.0, "{gaps}");
        assert_eq!(
            places(area, Some(View::Coronal), GAP),
            [(View::Coronal, area)]
        );
    }
}
