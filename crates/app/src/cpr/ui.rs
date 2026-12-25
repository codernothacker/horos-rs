//! The widgets of a window for curved reformation.

use super::bar;
use super::curve::{Layout, Tool};
use super::draw::{self, Map};
use super::window::Window;
use crate::keys;
use crate::mpr::bar::Arrangement;
use crate::mpr::draw as planes;
use crate::mpr::ui::{self as mpr_ui, Frame, Wish};
use crate::mpr::window::Stage;
use crate::theme;
use crate::toolbar::floating;
use crate::viewer::places_taken;
use eframe::egui::{self, Key, Modifiers, Rect, Ui, pos2};
use viewer_mpr::View;

/// Lines between the views, in screen pixels.
const GAP: f32 = 1.0;

pub fn window(ui: &mut Ui, w: &mut Window, f: &mut Frame) {
    w.planes.drawn = true;
    let id = floating::id(bar::NAME, w.planes.tab);
    if f.keys && !ui.ctx().egui_wants_keyboard_input() && !bar::escape(ui, id) {
        keys(ui, w, f);
    }
    let stage = floating::Stage::of(ui, id, f.controls_hidden);
    mpr_ui::ground(ui, &w.planes, &stage);
    let builder = egui::UiBuilder::new().max_rect(stage.images());
    ui.scope_builder(builder, |ui| {
        if matches!(w.planes.stage, Stage::Ready(_)) {
            views(ui, w, f, stage.dock_top());
        } else {
            mpr_ui::stage(ui, &mut w.planes, f);
        }
    });
    if !w.scene().is_some_and(|s| s.bare) {
        bar::controls(ui, w, f, &stage);
    }
}

fn keys(ui: &Ui, w: &mut Window, f: &mut Frame) {
    let pressed = |modifiers, key| keys::pressed(ui, keys::Scope::Cpr, modifiers, key);
    if pressed(Modifiers::NONE, Key::J) % 2 == 1 {
        f.wishes.push(Wish::Controls);
    }
    let Stage::Ready(scene) = &mut w.planes.stage else {
        let failed = matches!(w.planes.stage, Stage::Failed(..));
        if pressed(Modifiers::NONE, Key::Escape) > 0 && failed {
            f.wishes.push(Wish::Close);
        }
        return;
    };
    let curve = &mut w.curve;
    // Along the path, or through the slices while there is none.
    let step = scene.planes.get().grid().smallest_voxel_side();
    for (key, steps) in [
        (Key::ArrowUp, -1.0),
        (Key::ArrowLeft, -1.0),
        (Key::ArrowDown, 1.0),
        (Key::ArrowRight, 1.0),
        (Key::PageUp, -10.0),
        (Key::PageDown, 10.0),
    ] {
        for _ in 0..pressed(Modifiers::NONE, key) {
            if curve.path.is_some() {
                curve.go(scene, curve.arc + steps * step, None);
            } else {
                let view = scene.active;
                scene.apply(viewer_mpr::Command::Scroll { view, steps });
            }
        }
    }
    for (key, tool) in [
        (Key::P, Tool::Path),
        (Key::A, Tool::Automatic),
        (Key::S, Tool::Position),
        (Key::M, Tool::Measure),
    ] {
        if pressed(Modifiers::NONE, key) > 0 {
            bar::choose(curve, tool);
        }
    }
    if pressed(Modifiers::NONE, Key::I) % 2 == 1 {
        let look = &mut scene.windowed().look;
        look.invert = !look.invert;
    }
    if pressed(Modifiers::NONE, Key::F) > 0 {
        bar::fit(scene, curve);
    }
    if pressed(Modifiers::NONE, Key::R) > 0 {
        bar::reset(scene, curve);
    }
    if let Some(time) = &mut scene.time
        && pressed(Modifiers::NONE, Key::Space) % 2 == 1
    {
        time.playing = !time.playing;
    }
    let delete = pressed(Modifiers::NONE, Key::Delete) + pressed(Modifiers::NONE, Key::Backspace);
    if delete > 0
        && let Some(i) = curve.selected
    {
        curve.delete(i);
    }
    let redo = Modifiers::COMMAND | Modifiers::SHIFT;
    if pressed(redo, Key::Z) + pressed(Modifiers::COMMAND, Key::Y) > 0 {
        curve.redo();
    } else if pressed(Modifiers::COMMAND, Key::Z) > 0 {
        curve.undo();
    }
    let busy = curve.search.is_some() || curve.search_from.is_some();
    let large = scene.enlarged.is_some() || curve.layout != Layout::All;
    if (busy || f.full_screen || large) && pressed(Modifiers::NONE, Key::Escape) > 0 {
        if busy {
            curve.stop_search();
        } else if f.full_screen {
            f.wishes.push(Wish::LeaveFullScreen);
        } else {
            (scene.enlarged, curve.layout) = (None, Layout::All);
        }
    }
}

// Views

struct Places {
    planes: Vec<(View, Rect)>,
    curved: Option<Rect>,
    sections: Vec<Rect>,
}

/// As in Horos: two planes one above the other at the left, the third at the right, and below
/// it the curved view with the cross sections beside it.
/// `free` is where nothing floats below any more: the small cross sections end there.
fn places(area: Rect, layout: Layout, enlarged: Option<View>, free: f32) -> Places {
    let middle = area.left() + (area.width() * 0.5).round();
    let half = area.top() + (area.height() * 0.5).round();
    let left = Rect::from_min_max(area.min, pos2(middle - GAP, area.bottom()));
    let right = Rect::from_min_max(pos2(middle, area.top()), area.max);
    let upper = |r: Rect| Rect::from_min_max(r.min, pos2(r.right(), half - GAP));
    let lower = |r: Rect| Rect::from_min_max(pos2(r.left(), half), r.max);
    let two = [(View::Axial, upper(left)), (View::Coronal, lower(left))];
    let (planes, curved) = match (layout, enlarged) {
        (Layout::Curved, _) => (Vec::new(), Some(area)),
        (Layout::Planes, Some(view)) => (vec![(view, area)], None),
        (Layout::Planes, None) => {
            let [a, b] = two;
            (vec![a, b, (View::Sagittal, right)], None)
        }
        (Layout::Horizontal, view) => {
            let view = view.unwrap_or(View::Sagittal);
            (vec![(view, upper(area))], Some(lower(area)))
        }
        (_, Some(view)) => (vec![(view, left)], Some(right)),
        (Layout::Vertical, None) => (two.into(), Some(right)),
        (Layout::All, None) => {
            let [a, b] = two;
            let planes = vec![a, b, (View::Sagittal, upper(right))];
            (planes, Some(lower(right)))
        }
    };
    let Some(right) = curved else {
        return Places {
            planes,
            curved: None,
            sections: Vec::new(),
        };
    };
    let bottom = right.bottom().min(free).max(right.top() + 60.0);
    let third = ((bottom - right.top() - 2.0 * GAP) / 3.0).floor();
    let width = third.min((right.width() * 0.3).round());
    let start = right.right() - width;
    let curved = Rect::from_min_max(right.min, pos2(start - GAP, right.bottom()));
    let sections = (0..3).map(|i| {
        let y = right.top() + i as f32 * (third + GAP);
        // The last one takes what is left over.
        let end = if i == 2 { bottom } else { y + third };
        Rect::from_min_max(pos2(start, y), pos2(right.right(), end))
    });
    Places {
        planes,
        curved: Some(curved),
        sections: sections.collect(),
    }
}

/// `dock_top` is calculated and not remembered: what the dock was in the window before would let
/// all pictures be made twice when the size changes.
fn views(ui: &mut Ui, w: &mut Window, f: &mut Frame, dock_top: f32) {
    let study = w.planes.study.as_ref();
    let patient = study.map(|s| planes::who(&s.row));
    let Stage::Ready(scene) = &mut w.planes.stage else {
        return;
    };
    let curve = &mut w.curve;
    let scale = ui.pixels_per_point();
    if let Some(error) = scene.gpu_error() {
        if f.own_window {
            ui.painter().rect_filled(ui.max_rect(), 0.0, theme::PANEL);
        }
        mpr_ui::no_room(ui, scene, &error, f);
        return;
    }
    let area = ui.max_rect();
    let area = Rect::from_min_max(
        (area.min.to_vec2() * scale).round().to_pos2(),
        (area.max.to_vec2() * scale).round().to_pos2(),
    );
    let mut places = if curve.path.is_some() {
        let free = if f.controls_hidden || scene.bare {
            area.bottom()
        } else {
            ((dock_top - 6.0) * scale).round()
        };
        places(area, curve.layout, scene.enlarged, free)
    } else {
        // There is nothing to show beside the planes before two points are set.
        let shown = (scene.enlarged, scene.main);
        Places {
            planes: mpr_ui::places(area, f.settings.arrangement, shown, GAP),
            curved: None,
            sections: Vec::new(),
        }
    };
    let large = |r: &Rect| r.width() >= 8.0 && r.height() >= 8.0;
    places.planes.retain(|p| large(&p.1));
    places.sections.retain(large);
    let points = |r: Rect| Rect::from_min_max(r.min / scale, r.max / scale);
    let whole = |r: Rect| [r.left(), r.top(), r.width(), r.height()].map(|n| n as u32);
    // The dock lies below the cross sections, and there is no picture under it.
    let last = places.sections.last();
    let below = last.map(|r| points(Rect::from_min_max(r.left_bottom(), area.max)));
    let below = below.filter(Rect::is_positive);
    if let Some(below) = below {
        ui.painter().rect_filled(below, 0.0, theme::IMAGE);
    }
    let planes = places.planes.iter().map(|p| p.1);
    let covered = planes.chain(places.curved.filter(large));
    let covered = covered.chain(places.sections.iter().copied()).map(points);
    let covered: Vec<_> = covered.chain(below).collect();
    theme::fill_around(ui, ui.max_rect(), &covered, theme::LINE);

    scene.begin_frame(f.settings);
    // First the mouse on all views, so that they all show the same position.
    curve.follow(scene.planes.get().crosshair());
    let extent = curve.extent().unwrap_or([curve.shape.width_mm, 100.0]);
    let on_planes: Vec<_> = places
        .planes
        .iter()
        .map(|(view, r)| {
            let size = [r.width() as u32, r.height() as u32];
            scene.planes.resize(*view, size);
            draw::plane_mouse(ui, scene, curve, *view, points(*r))
        })
        .collect();
    curve.follow(scene.planes.get().crosshair());
    let on_curved = places.curved.filter(large).map(|r| {
        let r = points(r);
        (r, draw::curved_mouse(ui, scene, curve, r, extent))
    });
    let on_sections: Vec<_> = places
        .sections
        .iter()
        .enumerate()
        .map(|(i, r)| {
            let size = [r.width() as u32, r.height() as u32];
            let out = draw::section_output(scene, curve, i, size);
            draw::section_mouse(ui, scene, curve, i, out.as_ref(), points(*r))
        })
        .collect();

    // Then the pictures for where it is now.
    let outs: Vec<_> = places
        .planes
        .iter()
        .map(|p| scene.planes.output(p.0))
        .collect();
    let cuts: Vec<_> = places
        .sections
        .iter()
        .enumerate()
        .map(|(i, r)| {
            let size = [r.width() as u32, r.height() as u32];
            draw::section_output(scene, curve, i, size)
        })
        .collect();
    if let Some(gfx) = f.env.gfx {
        scene.draw(gfx, &outs, ui.ctx());
        draw::update_sections(scene, curve, &cuts, gfx, ui.ctx());
    }
    // The size of the sheet may have changed with the path.
    let known = curve.extent();
    let extent = known.as_ref().copied().unwrap_or(extent);
    if let Some((r, _)) = &on_curved {
        let map = Map::new(*r, scale, extent, curve);
        let volume = scene.base.volume.clone();
        let order = volume
            .filter(|_| known.is_ok())
            .and_then(|v| curve.order(&v, map.mm(), extent));
        match order {
            // Without the shaders there is nothing to show it with yet.
            Some(order) if f.env.gfx.is_some() || !f.env.needs_gpu => {
                curve.curved.update(&order, f.env.gfx, ui.ctx());
            }
            Some(_) => {}
            None => curve.curved.refuse(),
        }
    }
    scene.places = places.planes.iter().map(|(v, r)| (*v, whole(*r))).collect();
    curve.place = places.curved.map(whole);
    curve.cross_places = std::array::from_fn(|i| places.sections.get(i).copied().map(whole));

    let input = planes::Input {
        gfx: f.env.gfx,
        text: f.settings.text,
        patient: patient.as_ref().filter(|_| !f.hide_identity),
        mouse_position: f.settings.mouse_position,
        framed: places.planes.len() > 1,
        taken: places_taken(ui.ctx()),
    };
    let mut main = scene.main;
    let small = curve.path.is_none()
        && places.planes.len() > 1
        && f.settings.arrangement == Arrangement::Main;
    for ((out, response), (_, r)) in outs.iter().zip(&on_planes).zip(&places.planes) {
        let r = points(*r);
        let tag = planes::view(ui, scene, out, r, response, &input);
        if small && out.view != scene.main && mpr_ui::make_large(ui, tag, out.view) {
            main = out.view;
        }
        if scene.bare {
            continue;
        }
        draw::on_plane(ui, scene, curve, out, r);
    }
    scene.main = main;
    if let Some((r, response)) = &on_curved {
        draw::curved(ui, scene, curve, *r, extent, response, &input);
    }
    for (i, (out, response)) in cuts.iter().zip(&on_sections).enumerate() {
        draw::section(ui, scene, curve, i, out.as_ref(), response, &input);
    }
    mpr_ui::waiting(ui, scene, f);
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::vec2;

    #[test]
    fn views_do_not_overlap() {
        let area = Rect::from_min_size(pos2(3.0, 5.0), vec2(1001.0, 703.0));
        for layout in [
            Layout::All,
            Layout::Horizontal,
            Layout::Vertical,
            Layout::Planes,
            Layout::Curved,
        ] {
            for enlarged in [None, Some(View::Coronal)] {
                let p = places(area, layout, enlarged, area.bottom());
                let mut all: Vec<Rect> = p.planes.iter().map(|p| p.1).collect();
                all.extend(p.curved);
                all.extend(p.sections);
                for (i, a) in all.iter().enumerate() {
                    assert!(area.contains_rect(*a) && a.is_positive(), "{a:?}");
                    assert_eq!(a.min, a.min.round());
                    for b in &all[..i] {
                        assert!(!a.intersect(*b).is_positive(), "{a:?} {b:?}");
                    }
                }
            }
        }
    }
}
