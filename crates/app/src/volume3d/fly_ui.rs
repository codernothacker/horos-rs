//! The panel for flights: the way through an organ, the key positions, and what is made of them.

use super::endo;
use super::fly::Shift;
use super::scene::Scene;
use super::turning::{Goal, Route};
use super::ui::Frame;
use crate::look::{Glyph, widgets};
use crate::theme;
use crate::toolbar;
use eframe::egui::{
    self, Button, Checkbox, Color32, DragValue, FontId, Pos2, Rect, RichText, Role, ScrollArea,
    Sense, Slider, Stroke, StrokeKind, TextureId, Ui, Vec2, WidgetInfo, pos2, vec2,
};

/// Of a small button with a picture.
const SIDE: f32 = 26.0;
/// Of the picture of a key position, and what is between two of them.
const TILE: f32 = 64.0;
const BETWEEN: f32 = 5.0;
/// Of pictures that are seen without scrolling.
const ROWS: f32 = 3.0;

fn heading(ui: &mut Ui, text: &str) {
    ui.add_space(10.0);
    ui.label(RichText::new(text).size(13.5).strong());
    ui.add_space(2.0);
}

fn small(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).size(theme::SMALL).color(theme::DIM));
}

pub fn panel(ui: &mut Ui, scene: &mut Scene, f: &mut Frame) {
    // A flight that is being written changes the view all the time.
    let busy = scene.turning.is_busy();
    if scene.endo.is_some() {
        ui.add_enabled_ui(!busy, |ui| assistant(ui, scene));
    }
    ui.add_enabled_ui(!busy, |ui| {
        keys(ui, scene, f.env.needs_gpu);
        flight(ui, scene);
    });
    results(ui, scene, f);
    if let Some(Ok(text)) = &scene.fly.said {
        ui.add_space(6.0);
        small(ui, text);
    }
}

/// From one point to another through the middle of an organ.
fn assistant(ui: &mut Ui, scene: &mut Scene) {
    heading(ui, "Path Assistant");
    if scene.fly.is_finding() {
        ui.horizontal(|ui| {
            ui.label("Looking for the way");
            ui.spinner();
            if ui.button("Stop").clicked() {
                scene.fly.stop_finding();
            }
        });
        return;
    }
    let camera = scene.endo.map(|e| e.pose.at);
    for (i, name) in ["A: start", "B: end"].into_iter().enumerate() {
        ui.horizontal(|ui| {
            let on = scene.fly.placing == Some(i);
            let hint = "Then click the place in one of the planes at the right";
            let choose = widgets::plain(ui, SIDE, Glyph::Point, on, &format!("Set {name}"), "");
            if choose.on_hover_text(hint).clicked() {
                scene.fly.placing = (!on).then_some(i);
            }
            ui.label(name);
            let there = scene.fly.ends[i].is_some();
            let text = match (on, there) {
                (true, _) => "click in a plane",
                (_, true) => "is set",
                _ => "not set",
            };
            ui.label(RichText::new(text).size(theme::SMALL).color(theme::DIM));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let hint = format!("Set {name} where the camera is");
                if ui.small_button("Here").on_hover_text(hint).clicked() {
                    scene.fly.ends[i] = camera;
                    scene.fly.placing = None;
                }
            });
        });
    }
    ui.checkbox(&mut scene.fly.back, "Look backwards")
        .on_hover_text("From the start to the end, looking to where it came from");
    let ready = scene.fly.ends.iter().all(Option::is_some);
    let find = ui.add_enabled(ready, Button::new("Find the way"));
    let find = find.on_disabled_hover_text("Set A and B first");
    let hint = "Lays a flight through the middle of the organ. It replaces the key positions";
    if find.on_hover_text(hint).clicked() {
        scene.find_way();
    }
    if let Some(mm) = scene.fly.length {
        small(
            ui,
            &format!("The way is about {:.0} cm long, computed.", mm / 10.0),
        );
    }
    if let Some(endo) = &mut scene.endo {
        ui.horizontal(|ui| {
            ui.label("Angle of view");
            let mut angle = endo.pose.size;
            let field = DragValue::new(&mut angle)
                .range(endo::ANGLES[0]..=endo::ANGLES[1])
                .max_decimals(0)
                .suffix("°");
            if ui.add(field).changed() {
                endo.set_angle(angle);
            }
        });
    }
}

fn keys(ui: &mut Ui, scene: &mut Scene, needs_gpu: bool) {
    heading(ui, "Fly Thru: key positions");
    let count = scene.fly.flight.keys.len();
    if count == 0 {
        small(
            ui,
            "Set the view as it shall be, and add it. A flight needs two of them or more.",
        );
    } else {
        tiles(ui, scene, count, needs_gpu);
    }
    let tool = |ui: &mut Ui, text: &str, hint: &str, enabled| {
        let button = ui.add_enabled(enabled, Button::new(text));
        button.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, hint));
        button.on_hover_text(hint).clicked()
    };
    let chosen = scene.fly.chosen;
    let some = chosen.is_some();
    ui.horizontal(|ui| {
        if tool(ui, "Add", "Add this view as a key position", true) {
            scene.add_key();
        }
        let hint = "Replace the key position by this view";
        if tool(ui, "Replace", hint, some) {
            scene.replace_key();
        }
        if tool(ui, "Remove", "Remove the key position", some) {
            scene.fly.remove();
        }
    });
    ui.horizontal(|ui| {
        let hint = "Move the key position forward";
        if tool(ui, "Earlier", hint, chosen > Some(0)) {
            scene.fly.shift(Shift::Up);
        }
        let last = chosen.is_none_or(|i| i + 1 >= count);
        if tool(ui, "Later", "Move the key position back", !last) {
            scene.fly.shift(Shift::Down);
        }
        if tool(ui, "Remove all", "Remove all key positions", count > 0) {
            scene.fly.reset();
        }
    });
}

/// A small picture of each position with its number. Of a long path only a part is seen.
fn tiles(ui: &mut Ui, scene: &mut Scene, count: usize, needs_gpu: bool) {
    let across = ((ui.available_width() + BETWEEN) / (TILE + BETWEEN)).floor();
    let across = (across as usize).max(1);
    let (mut go, mut seen) = (None, Vec::new());
    let chosen = scene.fly.chosen;
    let follow = ui.scope_id().with("chosen key");
    // The list follows a flight.
    let moved = ui.data_mut(|d| {
        let before = d.get_temp::<Option<usize>>(follow).flatten();
        d.insert_temp(follow, chosen);
        before != chosen
    });
    ScrollArea::vertical()
        .id_salt("keys")
        .max_height(ROWS * (TILE + BETWEEN) + 4.0)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            let rows = count.div_ceil(across) as f32;
            let size = vec2(ui.available_width(), rows * (TILE + BETWEEN) + 2.0);
            let (all, _) = ui.allocate_exact_size(size, Sense::hover());
            for i in 0..count {
                let [column, row] = [i % across, i / across].map(|n| n as f32 * (TILE + BETWEEN));
                let corner = all.min + vec2(column, row) + Vec2::splat(2.0);
                let place = Rect::from_min_size(corner, Vec2::splat(TILE));
                let on = chosen == Some(i);
                let id = ui.scope_id().with(("key", i));
                let button = ui.interact(place, id, Sense::click());
                let hint = format!("Go to key position {}", i + 1);
                let enabled = ui.is_enabled();
                button.widget_info(|| WidgetInfo::selected(Role::Button, enabled, on, &hint));
                if on && moved || button.gained_focus() {
                    ui.scroll_to_rect(place.expand(2.0), None);
                }
                if ui.is_rect_visible(place) {
                    seen.push((i, place, button.hovered() || button.has_focus()));
                }
                if button.on_hover_text(&hint).clicked() {
                    go = Some(i);
                }
            }
            let which: Vec<usize> = seen.iter().map(|s| s.0).collect();
            let pictures = scene.key_pictures(ui.ctx(), &which, needs_gpu);
            for ((i, place, near), picture) in seen.into_iter().zip(pictures) {
                tile(ui, i, place, picture, chosen == Some(i), near);
            }
        });
    if let Some(i) = go {
        scene.go_to_key(i);
    }
}

fn tile(ui: &Ui, i: usize, place: Rect, picture: Option<TextureId>, on: bool, near: bool) {
    let painter = ui.painter();
    painter.rect_filled(place, 0.0, theme::IMAGE);
    if let Some(picture) = picture {
        let whole = Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0));
        painter.image(picture, place, whole, Color32::WHITE);
    }
    let number = (i + 1).to_string();
    let font = FontId::proportional(theme::SMALL);
    let galley = painter.layout_no_wrap(number, font, theme::TEXT);
    let size = galley.size() + vec2(6.0, 1.0);
    let plate = Rect::from_min_size(place.left_bottom() - vec2(0.0, size.y), size);
    let (ground, ink) = match on {
        true => (theme::ACCENT, theme::IMAGE),
        false => (Color32::from_black_alpha(190), theme::TEXT),
    };
    painter.rect_filled(plate, 0.0, ground);
    let at = plate.min + vec2(3.0, 0.5);
    painter.galley_with_override_text_color(at, galley, ink);
    if on || near {
        let color = if on { theme::ACCENT } else { theme::DIM };
        let line = Stroke::new(if on { 2.0 } else { 1.0 }, color);
        painter.rect_stroke(place, 0.0, line, StrokeKind::Outside);
    }
}

fn flight(ui: &mut Ui, scene: &mut Scene) {
    let count = scene.fly.flight.count();
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        let flight = &mut scene.fly.flight;
        for (smooth, name, hint) in [
            (
                true,
                "Smooth",
                "A curve through the positions. It needs three of them",
            ),
            (false, "Straight", "Straight from one position to the next"),
        ] {
            let choice = ui.radio(flight.smooth == smooth, name);
            if choice.on_hover_text(hint).clicked() {
                flight.smooth = smooth;
            }
        }
        ui.checkbox(&mut flight.closed, "Loop")
            .on_hover_text("Goes on to the first position, again and again");
    });
    ui.horizontal(|ui| {
        let flight = &mut scene.fly.flight;
        // Each key position is an image, so there are never fewer.
        let mut count = flight.count().max(flight.frames);
        let least = flight.keys.len().max(2) as u32;
        let field = DragValue::new(&mut count).range(least..=viewer_flight::MAX_FRAMES.max(least));
        if ui
            .add(field)
            .on_hover_text("Images of the whole flight")
            .changed()
        {
            flight.frames = count;
        }
        ui.label("images,");
        let field = DragValue::new(&mut scene.fly.rate).range(1.0..=60.0);
        ui.add(field.max_decimals(0));
        ui.label("in a second");
    });
    if count == 0 {
        return;
    }
    ui.horizontal(|ui| {
        let playing = scene.fly.is_playing();
        let (glyph, hint) = match playing {
            true => (Glyph::Stop, "Stop the flight"),
            false => (Glyph::Play, "Fly"),
        };
        if widgets::plain(ui, 32.0, glyph, playing, hint, "Space").clicked() {
            match playing {
                true => scene.fly.stop(),
                false => scene.play(),
            }
        }
        let mut frame = scene.fly.frame.min(count - 1) + 1;
        ui.spacing_mut().slider_width = 108.0;
        let slider = ui.add(Slider::new(&mut frame, 1..=count));
        if slider.on_hover_text("Image of the flight").changed() {
            scene.fly.stop();
            scene.go_to_frame(frame - 1);
        }
    });
}

/// Files of the path, and of its pictures.
fn results(ui: &mut Ui, scene: &mut Scene, f: &mut Frame) {
    heading(ui, "Path file");
    let mut done = Ok(());
    ui.horizontal(|ui| {
        let idle = !scene.turning.is_busy();
        let some = !scene.fly.flight.keys.is_empty();
        if ui.add_enabled(some, Button::new("Save…")).clicked() {
            done = scene.save_flight(&f.env.services);
        }
        if ui.add_enabled(idle, Button::new("Open…")).clicked() {
            done = scene.open_flight(&f.env.services);
        }
    });
    if let Err(e) = done {
        scene.fly.said = Some(Err(e));
    }
    heading(ui, "Pictures of the flight");
    export(ui, scene, f);
}

/// As a film and as a series. Also in the menu of Movie Export.
pub fn export(ui: &mut Ui, scene: &mut Scene, f: &Frame) {
    let count = scene.fly.flight.count();
    let name = Checkbox::new(&mut scene.saving.with_name, "With names on them");
    ui.add_enabled(!f.hide_identity, name)
        .on_hover_text("Those of the patient and of the series");
    let ready = count > 0 && scene.is_full() && !scene.turning.is_busy();
    let why = match count {
        0 => "A flight needs two key positions",
        _ => "As soon as the full picture is there",
    };
    let mut result = Ok(());
    toolbar::across(ui, |ui| {
        let save = ui.add_enabled(ready, Button::new("Save flight as movie…"));
        if save.on_disabled_hover_text(why).clicked() {
            result = scene.ask_for_film(Route::Flight, &f.env.services);
        }
    });
    let study = ui.add_enabled(
        ready && scene.ids.is_some(),
        Button::new("Add flight to the study"),
    );
    let [w, h] = scene.seen_size().map(u64::from);
    let mb = (w * h * 3 * u64::from(count)).div_ceil(1 << 20);
    let hint = format!("A new series of {count} images, about {mb} MB");
    if study
        .on_disabled_hover_text(why)
        .on_hover_text(hint)
        .clicked()
        && let Some((study, series)) = scene.ids
    {
        // The name for the pictures comes later, as for a file.
        scene
            .turning
            .give((Goal::Study(study, series), Route::Flight));
    }
    if let Err(e) = result {
        scene.turning.said = Some(Err(e));
    }
}
