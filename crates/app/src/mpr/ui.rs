//! The widgets of an MPR window: tools, the panel at the side, the views, and the time line.

use super::Settings;
use super::bar::{self, Arrangement};
use super::draw;
use super::gpu::Detail;
use super::measure;
use super::save;
use super::scene::{PhaseState, Scene};
use super::window::{Adding, Env, Stage, Window, waiting_phase};
use crate::guide;
use crate::keys;
use crate::theme;
use crate::toolbar::floating;
use crate::viewer::places_taken;
use eframe::egui::{self, Align, Color32, Key, Layout, Modifiers, Rect, RichText, Ui, pos2, vec2};
use viewer_mpr::{Command, View};
use viewer_render::RenderError;

/// Characters of the name of a measurement, or of a text.
const NAME: usize = 200;
/// Lines between the views, in screen pixels.
const GAP: f32 = 1.0;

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
    pub settings: &'a mut Settings,
    pub hide_identity: bool,
    pub own_window: bool,
    pub full_screen: bool,
    pub controls_hidden: bool,
    /// What has to be visible in every window.
    pub notes: Vec<(String, String)>,
    pub keys: bool,
    /// Other MPR windows whose memory could be freed.
    pub others: usize,
    pub wishes: Vec<Wish>,
}

pub fn window(ui: &mut Ui, w: &mut Window, f: &mut Frame) {
    w.drawn = true;
    if let Some(scene) = w.scene() {
        scene.measures.new_frame();
    }
    let id = floating::id(bar::NAME, w.tab);
    let writing = w.scene().is_some_and(|s| s.measures.naming.is_some());
    if f.keys && !writing && !ui.ctx().egui_wants_keyboard_input() && !bar::escape(ui, id) {
        keys(ui, w, f);
    }
    let stage = floating::Stage::of(ui, id, f.controls_hidden).apart(bar::in_time(w));
    ground(ui, w, &stage);
    if let Some(scene) = w.scene_mut() {
        scene.dock = (!scene.bare).then_some(stage);
    }
    let builder = egui::UiBuilder::new().max_rect(stage.images());
    ui.scope_builder(builder, |ui| self::stage(ui, w, f));
    if !w.scene().is_some_and(|s| s.bare) {
        bar::controls(ui, w, f, &stage);
    }
    if let Some(scene) = w.scene_mut() {
        naming(ui, scene, stage.images());
    }
}

/// What a text says, or the name of another measurement.
fn naming(ui: &Ui, scene: &mut Scene, images: Rect) {
    let Some((m, name)) = &mut scene.measures.naming else {
        return;
    };
    let is_text = m.shape == Some(viewer_library::SpaceShape::Text);
    let title = if is_text { "Text" } else { "Name" };
    let mut open = true;
    let window = egui::Window::new(title)
        .id(ui.scope_id().with(("name of a measurement", &m.uid)))
        .collapsible(false)
        .resizable(false)
        .open(&mut open)
        .pivot(egui::Align2::CENTER_CENTER)
        .default_pos(images.center());
    let done = window.show(ui.ctx(), |ui| {
        let field = egui::TextEdit::singleline(name).char_limit(NAME);
        let field = ui.add(field.desired_width(240.0));
        field.widget_info(|| {
            let label = "Text of the measurement";
            egui::WidgetInfo::labeled(egui::Role::TextInput, true, label)
        });
        let ended = field.lost_focus();
        if ended && ui.input(|i| i.key_pressed(Key::Escape)) {
            name.clone_from(&m.name);
        }
        if !ended && !field.has_focus() {
            field.request_focus();
        }
        ended || ui.button("OK").clicked()
    });
    let done = done.and_then(|d| d.inner).unwrap_or(false);
    if done || !open {
        scene.end_naming();
    }
}

/// Where the planes will not be: they and the lines between them fill the rest.
pub fn ground(ui: &Ui, w: &Window, stage: &floating::Stage) {
    let planes = w.scene().is_some_and(|s| s.gpu_error().is_none());
    let images = planes.then(|| stage.images());
    let color = if stage.hidden {
        theme::IMAGE
    } else {
        theme::PANEL
    };
    theme::fill_around(ui, ui.max_rect(), images.as_slice(), color);
}

fn keys(ui: &Ui, w: &mut Window, f: &mut Frame) {
    let pressed = |modifiers, key| keys::pressed(ui, keys::Scope::Mpr, modifiers, key);
    if pressed(Modifiers::NONE, Key::J) % 2 == 1 {
        f.wishes.push(Wish::Controls);
    }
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
        scene.fit(view);
    }
    if pressed(Modifiers::NONE, Key::R) > 0 {
        scene.reset();
    }
    if pressed(Modifiers::NONE, Key::Space) % 2 == 1 {
        match &mut scene.time {
            Some(time) => time.playing = !time.playing,
            // As in Horos. Views that differ all get what the active one has not.
            None => scene.axis = [!scene.axis[view as usize]; 3],
        }
    }
    let redo = Modifiers::COMMAND | Modifiers::SHIFT;
    if pressed(redo, Key::Z) + pressed(Modifiers::COMMAND, Key::Y) > 0 {
        scene.redo();
    } else if pressed(Modifiers::COMMAND, Key::Z) > 0 {
        scene.undo();
    }
    if scene.measures.is_possible() {
        // The keys that these tools have in the viewer.
        for (kind, key, _) in measure::TOOLS {
            if pressed(Modifiers::NONE, key) % 2 == 1 {
                let on = scene.measures.tool() == Some(kind);
                scene.measures.set_tool((!on).then_some(kind));
            }
        }
        if scene.measures.begun.is_some() && pressed(Modifiers::NONE, Key::Enter) > 0 {
            scene.end_measure();
        }
        if scene.measures.chosen.is_some()
            && pressed(Modifiers::NONE, Key::Delete) + pressed(Modifiers::NONE, Key::Backspace) > 0
        {
            scene.remove_chosen();
        }
        if (scene.measures.begun.is_some() || scene.measures.tool().is_some())
            && pressed(Modifiers::NONE, Key::Escape) > 0
        {
            scene.measures.stop();
        }
    }
    if (f.full_screen || scene.enlarged.is_some()) && pressed(Modifiers::NONE, Key::Escape) > 0 {
        if f.full_screen {
            f.wishes.push(Wish::LeaveFullScreen);
        } else {
            scene.enlarged = None;
        }
    }
}

// Notices

/// Whether there is something to read or to decide.
pub fn has_notices(w: &Window) -> bool {
    let of_scene = |s: &Scene| {
        !s.notices().is_empty() || s.saving.progress().is_some() || s.saving.said.is_some()
    };
    !matches!(w.adding, Adding::Nothing) || w.scene().is_some_and(of_scene)
}

/// How long a message stays that nobody has to act on, in seconds.
const STAYS: f64 = 8.0;

pub fn notices(ui: &mut Ui, w: &mut Window) {
    let refusal = match &w.adding {
        Adding::Refused(layer, refusal) => Some((layer.name.clone(), *refusal)),
        _ => None,
    };
    let texts = w.scene().map(Scene::notices).unwrap_or_default();
    let saving = w.scene().map(|s| &s.saving);
    let progress = saving.and_then(|s| s.progress());
    let what = saving.map_or("", |s| s.what());
    let said = saving.and_then(|s| s.said.clone());
    // It is no news for long. What went wrong stays.
    let done = said
        .as_ref()
        .is_some_and(|s| s.as_deref() == Ok(save::MOVIE_SAVED));
    let since = egui::Id::unique(("movie saved", w.tab));
    let over = match done {
        false => {
            ui.data_mut(|d| d.remove_temp::<f64>(since));
            false
        }
        true => {
            let now = ui.input(|i| i.time);
            let since = ui.data_mut(|d| *d.get_temp_mut_or(since, now));
            ui.ctx().request_repaint_after_secs(1.0);
            now - since > STAYS
        }
    };
    let (mut anyway, mut stop, mut read, mut cancel) = (false, false, false, false);
    ui.vertical(|ui| {
        for text in &texts {
            ui.add(egui::Label::new(RichText::new(text).color(theme::WARN).size(12.0)).wrap());
        }
        if let Some((done, total)) = progress {
            ui.horizontal(|ui| {
                ui.label(format!("{what}: {done} of {total}"));
                theme::progress(ui, 200.0, fraction(done, total));
                cancel = ui.button("Cancel saving").clicked();
            });
        }
        if let Some(said) = &said {
            let (Ok(text) | Err(text)) = said;
            let color = if said.is_ok() {
                theme::TEXT
            } else {
                theme::ERROR
            };
            ui.horizontal_wrapped(|ui| {
                ui.colored_label(color, text);
                read = ui.button("Close message").clicked();
            });
        }
        match &w.adding {
            Adding::Finding(..) | Adding::Loading(..) => {
                ui.horizontal(|ui| {
                    ui.label("Loading the other series");
                    if let Adding::Loading(_, job) = &w.adding {
                        let p = job.progress();
                        theme::progress(ui, 200.0, fraction(p.done, p.total));
                    }
                    stop = ui.button("Cancel the other series").clicked();
                });
            }
            Adding::Failed(reason) => {
                ui.horizontal_wrapped(|ui| {
                    let text = "The other series cannot be laid over this one.";
                    ui.colored_label(theme::ERROR, format!("{text} {reason}"));
                    stop = ui.button("Close message").clicked();
                });
            }
            // Asked below, or nothing to say.
            Adding::Refused(..) | Adding::Nothing => {}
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
    if let Some(scene) = w.scene_mut().filter(|_| read || cancel || over) {
        scene.saving.cancel();
        scene.saving.said = None;
    }
    if anyway {
        w.fuse_anyway();
    } else if stop {
        w.stop_adding();
    }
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
            let patient = w.study.as_ref().map(|s| draw::who(&s.row));
            views(ui, scene, patient.as_ref(), f);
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

/// Where each view goes. At the start `main` is large at the left and the others are one above
/// the other at the right of it, or it is above them in an area that is higher than wide.
pub fn places(
    area: Rect,
    how: Arrangement,
    (enlarged, main): (Option<View>, View),
    gap: f32,
) -> Vec<(View, Rect)> {
    if let Some(view) = enlarged {
        return vec![(view, area)];
    }
    // Between parts of its width or height, on whole pixels.
    let part = |i: usize, n: usize| -> [f32; 2] {
        let at = |of: f32, i: usize| (of * i as f32 / n as f32).round();
        [at(area.width(), i), at(area.height(), i)]
    };
    let cell = |[column, columns]: [usize; 2], [row, rows]: [usize; 2]| {
        let (left, right) = (part(column, columns)[0], part(column + 1, columns)[0]);
        let (top, bottom) = (part(row, rows)[1], part(row + 1, rows)[1]);
        let before = |i: usize, n: usize| if i + 1 < n { gap } else { 0.0 };
        Rect::from_min_max(
            area.min + vec2(left, top),
            area.min + vec2(right - before(column, columns), bottom - before(row, rows)),
        )
    };
    let cells = match how {
        Arrangement::Main => {
            // Three fifths of the longer side.
            let whole = |along: f32, i: usize| {
                let end = (along * 0.6).round();
                if i == 0 {
                    [0.0, end - gap]
                } else {
                    [end, along]
                }
            };
            let half = |along: f32, i: usize| {
                let middle = (along / 2.0).round();
                if i == 1 {
                    [0.0, middle - gap]
                } else {
                    [middle, along]
                }
            };
            let mut views = vec![main];
            views.extend(View::ALL.into_iter().filter(|v| *v != main));
            let wide = area.width() >= area.height();
            let place = |i: usize| {
                let (long, short) = if wide {
                    (area.width(), area.height())
                } else {
                    (area.height(), area.width())
                };
                let along = whole(long, i);
                let across = if i == 0 { [0.0, short] } else { half(short, i) };
                let (x, y) = if wide {
                    (along, across)
                } else {
                    (across, along)
                };
                Rect::from_min_max(area.min + vec2(x[0], y[0]), area.min + vec2(x[1], y[1]))
            };
            return views
                .into_iter()
                .enumerate()
                .map(|(i, v)| (v, place(i)))
                .collect();
        }
        Arrangement::Normal if area.height() > area.width() => {
            [([0, 2], [0, 2]), ([1, 2], [0, 2]), ([0, 1], [1, 2])]
        }
        Arrangement::Normal => [([0, 2], [0, 2]), ([0, 2], [1, 2]), ([1, 2], [0, 1])],
        Arrangement::Horizontal => [0, 1, 2].map(|i| ([0, 1], [i, 3])),
        Arrangement::Vertical => [0, 1, 2].map(|i| ([i, 3], [0, 1])),
    };
    let views = View::ALL.into_iter().zip(cells);
    views.map(|(v, (c, r))| (v, cell(c, r))).collect()
}

fn views(ui: &mut Ui, scene: &mut Scene, patient: Option<&[String; 3]>, f: &mut Frame) {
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
    let places: Vec<(View, Rect)> = places(
        area,
        f.settings.arrangement,
        (scene.enlarged, scene.main),
        GAP,
    )
    .into_iter()
    .filter(|(_, r)| r.width() >= 8.0 && r.height() >= 8.0)
    .collect();
    let points = |r: Rect| Rect::from_min_max(r.min / scale, r.max / scale);
    guide::seen(ui, guide::chapters::IMAGES, "mpr", ui.max_rect());
    let covered: Vec<_> = places.iter().map(|p| points(p.1)).collect();
    theme::fill_around(ui, ui.max_rect(), &covered, theme::LINE);
    scene.begin_frame(f.settings);
    let responses: Vec<_> = places
        .iter()
        .map(|(view, r)| {
            let size = [r.width() as u32, r.height() as u32];
            scene.planes.resize(*view, size);
            let covered = scene.dock.map_or(0.0, |dock| dock.covered(points(*r)));
            scene.planes.leave_free(*view, covered.into());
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
        mouse_position: f.settings.mouse_position,
        framed: places.len() > 1,
        taken: places_taken(ui.ctx()),
    };
    let mut main = scene.main;
    for ((out, response), (_, r)) in outs.iter().zip(&responses).zip(&places) {
        let tag = draw::view(ui, scene, out, points(*r), response, &input);
        let small = places.len() > 1 && f.settings.arrangement == Arrangement::Main;
        if small && out.view != scene.main && make_large(ui, tag, out.view) {
            main = out.view;
        }
        // While something is measured the image has the whole view.
        if scene.measures.tool().is_none()
            && let Some(said) = draw::clicked_text(ui, out.view)
        {
            scene.active = out.view;
            bar::ask(ui.ctx(), said);
        }
    }
    scene.main = main;
    waiting(ui, scene, f);
}

/// The name of a small plane is a button that makes it the large one.
pub fn make_large(ui: &Ui, tag: Rect, view: View) -> bool {
    if !tag.is_positive() {
        return false;
    }
    let button = ui.interact(
        tag,
        ui.scope_id().with(("large", view)),
        egui::Sense::click(),
    );
    let hint = format!(
        "Make the {} view the large one",
        format!("{view:?}").to_lowercase()
    );
    let enabled = ui.is_enabled();
    button.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, &hint));
    if button.hovered() {
        ui.painter().rect_stroke(
            tag.expand(2.0),
            4.0,
            (1.0, theme::DIM),
            egui::StrokeKind::Outside,
        );
    }
    button.on_hover_text(hint).clicked()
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
        let wide = Rect::from_min_size(pos2(236.0, 71.0), vec2(1001.0, 613.0));
        let high = Rect::from_min_size(pos2(236.0, 71.0), vec2(613.0, 1001.0));
        use Arrangement as A;
        for (area, how) in [
            (wide, A::Main),
            (high, A::Main),
            (wide, A::Normal),
            (high, A::Normal),
            (wide, A::Horizontal),
            (wide, A::Vertical),
        ] {
            let three = places(area, how, (None, View::Coronal), GAP);
            for (i, (_, a)) in three.iter().enumerate() {
                assert!(area.contains_rect(*a) && a.is_positive());
                for n in [a.min.x, a.min.y, a.max.x, a.max.y] {
                    assert_eq!(n, n.round());
                }
                for (_, b) in &three[i + 1..] {
                    assert!(!a.intersect(*b).is_positive());
                }
            }
            let gaps = 1001.0 * 613.0 - three.iter().map(|p| p.1.area()).sum::<f32>();
            assert!(gaps < 3.0 * 2004.0, "{gaps}");
            let one = places(area, how, (Some(View::Coronal), View::Axial), GAP);
            assert_eq!(one, [(View::Coronal, area)]);
        }
        // As in Horos: axial above coronal, and sagittal beside both.
        let three = places(wide, A::Normal, (None, View::Axial), GAP);
        assert!(three[0].1.bottom() < three[1].1.top());
        assert!(three[1].1.right() < three[2].1.left());
        assert_eq!(three[2].1.height(), wide.height());
        // At the start the chosen one has more than half.
        let three = places(wide, A::Main, (None, View::Coronal), GAP);
        assert_eq!(three[0].0, View::Coronal);
        assert!(three[0].1.area() > 0.59 * wide.area());
    }
}
