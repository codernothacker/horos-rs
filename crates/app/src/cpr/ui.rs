//! The widgets of a window for curved reformation.

use super::curve::{APART_MM, Curve, FIELD_MM, Layout, MODES, On, Tool, WIDTH_MM};
use super::draw::{self, Map};
use super::icons::Icon;
use super::window::Window;
use super::work::Kind;
use crate::mpr::draw as planes;
use crate::mpr::icons::Icon as PlaneIcon;
use crate::mpr::scene::Scene;
use crate::mpr::ui::{self as mpr_ui, Frame, Wish, heading};
use crate::mpr::window::Stage;
use crate::overflow::{self, Part};
use crate::theme;
use eframe::egui::{self, Align, Key, Layout as Flow, Modifiers, Rect, RichText, Slider, Ui, pos2};
use viewer_library::display_name;
use viewer_mpr::View;

const PANEL: f32 = 244.0;
/// Lines between the views, in screen pixels.
const GAP: f32 = 2.0;

pub fn window(ui: &mut Ui, w: &mut Window, f: &mut Frame) {
    w.planes.drawn = true;
    let salt = ("cpr", w.planes.tab);
    if f.keys && !ui.ctx().egui_wants_keyboard_input() {
        keys(ui, w, f);
    }
    egui::Panel::top(ui.scope_id().with((salt, "tools")))
        .frame(theme::bar(f.own_window))
        .show_separator_line(true)
        .show(ui, |ui| tools(ui, w, f));
    if !matches!(w.planes.stage, Stage::Ready(_)) {
        egui::CentralPanel::no_frame().show(ui, |ui| mpr_ui::stage(ui, &mut w.planes, f));
        return;
    }
    egui::Panel::left(ui.scope_id().with((salt, "side")))
        .frame(theme::well().inner_margin(8))
        .exact_size(PANEL)
        .resizable(false)
        .show(ui, |ui| {
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| side(ui, w));
        });
    mpr_ui::notices(ui, &mut w.planes, f);
    if w.scene().is_some_and(|s| s.time.is_some()) {
        egui::Panel::bottom(ui.scope_id().with((salt, "time")))
            .frame(theme::bar(f.own_window))
            .show_separator_line(true)
            .show(ui, |ui| {
                if let Some(scene) = w.planes.scene_mut() {
                    mpr_ui::time_line(ui, scene, f.env.needs_gpu);
                }
            });
    }
    egui::CentralPanel::no_frame().show(ui, |ui| views(ui, w, f));
}

// Tools

fn tools(ui: &mut Ui, w: &mut Window, f: &mut Frame) {
    let study = w.planes.study.as_ref();
    let patient = study.map(|s| display_name(&s.row.patient_name));
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        if let Stage::Ready(scene) = &mut w.planes.stage {
            path_tools(ui, scene, &mut w.curve, f);
        } else {
            ui.label(super::NAME);
        }
        ui.with_layout(Flow::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            if theme::tool(ui, theme::Close, false, "Close curved MPR").clicked() {
                f.wishes.push(Wish::Close);
            }
            let (icon, hint, wish) = if f.own_window {
                (PlaneIcon::Dock, "Back to the main window", Wish::Dock)
            } else {
                (PlaneIcon::OwnWindow, "Own window", Wish::TearOff)
            };
            if theme::tool(ui, icon, false, hint).clicked() {
                f.wishes.push(wish);
            }
            if let Some(name) = patient.filter(|_| f.own_window && !f.hide_identity) {
                theme::gap(ui);
                ui.add(egui::Label::new(name).truncate());
            }
        });
    });
}

const TOOLS: [(Tool, Icon, &str); 4] = [
    (
        Tool::Path,
        Icon::Path,
        "Path (P): click sets a point, or puts one on the path; drag moves one; Delete removes \
         the chosen one",
    ),
    (
        Tool::Automatic,
        Icon::Automatic,
        "Automatic path (A): click both ends inside a bright vessel",
    ),
    (
        Tool::Position,
        Icon::Position,
        "Position (S): shows a place in all views",
    ),
    (
        Tool::Measure,
        Icon::Measure,
        "Measure (M): in the curved view and in the cross sections",
    ),
];

fn choose(curve: &mut Curve, tool: Tool) {
    curve.tool = tool;
    curve.search_from = None;
    curve.not_measured = None;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Item {
    /// The place in [`TOOLS`].
    Tool(usize),
    Undo,
    Redo,
    /// The place in [`LAYOUTS`].
    Layout(usize),
    Fit,
    Text,
}

const LAYOUTS: [(Layout, &str); 3] = [
    (Layout::All, "All views"),
    (Layout::Planes, "Planes"),
    (Layout::Curved, "Curved view"),
];

/// What goes into the menu first has the lowest rank.
fn path_tools(ui: &mut Ui, scene: &mut Scene, curve: &mut Curve, f: &mut Frame) {
    use Item as I;
    let part = |(group, rank, what)| Part {
        what,
        group,
        rank,
        active: match what {
            I::Tool(i) => curve.tool == TOOLS[i].0,
            I::Layout(i) => curve.layout == LAYOUTS[i].0,
            _ => false,
        },
    };
    let parts = [
        (0, 10, I::Tool(0)),
        (0, 9, I::Tool(1)),
        (0, 7, I::Tool(2)),
        (0, 8, I::Tool(3)),
        (1, 6, I::Undo),
        (1, 1, I::Redo),
        (2, 5, I::Layout(0)),
        (2, 3, I::Layout(1)),
        (2, 4, I::Layout(2)),
        (3, 2, I::Fit),
        (3, 0, I::Text),
    ];
    let parts = parts.map(part);
    let room = ui.available_width() - mpr_ui::RIGHT;
    overflow::line(ui, &parts, room, |ui, item| {
        path_tool(ui, scene, curve, f, item);
    });
}

fn path_tool(ui: &mut Ui, scene: &mut Scene, curve: &mut Curve, f: &mut Frame, item: Item) {
    match item {
        Item::Tool(i) => {
            let (tool, icon, hint) = TOOLS[i];
            if theme::tool(ui, icon, curve.tool == tool, hint).clicked() {
                choose(curve, tool);
            }
        }
        Item::Undo => {
            ui.add_enabled_ui(curve.editor().can_undo(), |ui| {
                let hint = "Undo the change of the path";
                if theme::tool(ui, PlaneIcon::Undo, false, hint).clicked() {
                    curve.undo();
                }
            });
        }
        Item::Redo => {
            ui.add_enabled_ui(curve.editor().can_redo(), |ui| {
                let hint = "Redo the change of the path";
                if theme::tool(ui, PlaneIcon::Redo, false, hint).clicked() {
                    curve.redo();
                }
            });
        }
        Item::Layout(i) => {
            let (layout, text) = LAYOUTS[i];
            if ui.selectable_label(curve.layout == layout, text).clicked() {
                curve.layout = layout;
                scene.enlarged = None;
            }
        }
        Item::Fit => {
            if theme::tool(ui, PlaneIcon::Fit, false, "Everything in sight (F)").clicked() {
                fit(scene, curve);
            }
        }
        Item::Text => {
            if theme::tool(ui, PlaneIcon::Text, f.settings.text, "Text on images").clicked() {
                f.settings.text = !f.settings.text;
                f.wishes.push(Wish::SaveSettings);
            }
        }
    }
}

fn fit(scene: &mut Scene, curve: &mut Curve) {
    (curve.zoom, curve.center) = (1.0, None);
    for view in scene.views() {
        scene.planes.fit(view);
    }
}

fn keys(ui: &Ui, w: &mut Window, f: &mut Frame) {
    let pressed = |modifiers, key| ui.input_mut(|i| i.count_and_consume_key(modifiers, key));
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
            choose(curve, tool);
        }
    }
    if pressed(Modifiers::NONE, Key::I) % 2 == 1 {
        let look = &mut scene.windowed().look;
        look.invert = !look.invert;
    }
    if pressed(Modifiers::NONE, Key::F) > 0 {
        fit(scene, curve);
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

// Side

fn side(ui: &mut Ui, w: &mut Window) {
    let Stage::Ready(scene) = &mut w.planes.stage else {
        return;
    };
    let curve = &mut w.curve;
    ui.add(egui::Label::new(RichText::new(&scene.base.name).strong()).truncate());
    path(ui, scene, curve);
    curved(ui, curve);
    sections(ui, scene, curve);
    measures(ui, curve);
    heading(ui, "Window and colours");
    mpr_ui::look(ui, &mut scene.base, "cpr");
}

fn wrapped(ui: &mut Ui, text: &str, color: egui::Color32) {
    ui.add(egui::Label::new(RichText::new(text).size(12.0).color(color)).wrap());
}

fn path(ui: &mut Ui, scene: &mut Scene, curve: &mut Curve) {
    heading(ui, "Path");
    if curve.path.is_some() {
        let length = curve.length_mm();
        ui.label(format!("{length:.1} mm along the centreline"));
    } else if let (Some(e), 2..) = (curve.path_error, curve.points().len()) {
        wrapped(ui, &super::curve::words(e), theme::ERROR);
    } else if curve.points().len() == 1 {
        wrapped(ui, "One point. A path needs two or more.", theme::DIM);
    } else {
        wrapped(ui, "No points yet.", theme::DIM);
    }
    if let Some(e) = curve.refused {
        wrapped(ui, &super::curve::words(e), theme::WARN);
    }
    if curve.is_proposed() {
        let text = "Found automatically. Check in the planes and cross sections that it stays \
                    in the vessel. Every point can be moved.";
        wrapped(ui, text, theme::WARN);
        if ui.button("Path is checked").clicked() {
            curve.accept();
        }
    }
    search(ui, curve);
    let (mut chosen, mut delete) = (None, None);
    let points = curve.points().to_vec();
    if !points.is_empty() {
        egui::ScrollArea::vertical()
            .id_salt("points")
            .max_height(132.0)
            .auto_shrink([false, true])
            .show_rows(ui, 20.0, points.len(), |ui, range| {
                for i in range {
                    ui.horizontal(|ui| {
                        let arc = curve.path.as_ref().and_then(|p| p.arc_of_point(i));
                        let arc = arc.map_or(String::new(), |a| format!("   at {a:.1} mm"));
                        let text = format!("Point {}{arc}", i + 1);
                        let on = curve.selected == Some(i);
                        if ui.selectable_label(on, text).clicked() {
                            chosen = Some(i);
                        }
                        let right = Flow::right_to_left(Align::Center);
                        ui.with_layout(right, |ui| {
                            let hint = format!("Remove point {}", i + 1);
                            if theme::tool(ui, theme::Close, false, &hint).clicked() {
                                delete = Some(i);
                            }
                        });
                    });
                }
            });
        ui.horizontal(|ui| {
            let hint = "The path then begins at its other end";
            if ui.button("Reverse").on_hover_text(hint).clicked() {
                curve.reverse();
            }
            if ui.button("Clear path").clicked() {
                curve.clear();
            }
        });
    }
    if let Some(i) = chosen {
        curve.select(scene, i);
    }
    if let Some(i) = delete {
        curve.delete(i);
    }
}

fn search(ui: &mut Ui, curve: &mut Curve) {
    if let Some(search) = &curve.search {
        let seconds = search.seconds();
        ui.horizontal(|ui| {
            ui.add(egui::Spinner::new().size(14.0));
            ui.label(format!("Searching, {seconds:.0} s"));
            if ui.button("Cancel search").clicked() {
                curve.stop_search();
            }
        });
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(250));
    } else if curve.tool == Tool::Automatic {
        let text = if curve.search_from.is_some() {
            "Now click the other end inside the same vessel."
        } else {
            "Click the start inside a bright vessel."
        };
        wrapped(ui, text, theme::TEXT);
    }
    if let Some(e) = &curve.search_error {
        wrapped(ui, &format!("No automatic path. {e}"), theme::ERROR);
    }
}

fn curved(ui: &mut Ui, curve: &mut Curve) {
    heading(ui, "Curved view");
    ui.horizontal(|ui| {
        for (kind, text, hint) in [
            (
                Kind::Straightened,
                "Straightened",
                "The path as a straight line. Lengths along it and straight across it are true.",
            ),
            (
                Kind::Stretched,
                "Stretched",
                "The path keeps its bends in the picture. Lengths are true along it and along a \
                 row.",
            ),
        ] {
            let on = curve.shape.kind == kind;
            if ui.selectable_label(on, text).on_hover_text(hint).clicked() && !on {
                curve.shape.kind = kind;
                (curve.zoom, curve.center) = (1.0, None);
                curve.not_measured = None;
            }
        }
    });
    let mut turn = curve.shape.turn.to_degrees();
    ui.horizontal(|ui| {
        ui.label("Turn");
        ui.spacing_mut().slider_width = 110.0;
        let slider = Slider::new(&mut turn, -180.0..=180.0)
            .suffix("\u{b0}")
            // Fixed decimals would round the value itself, in every frame.
            .custom_formatter(|v, _| format!("{v:.0}"));
        if ui.add(slider).on_hover_text("About the path").changed() {
            curve.shape.turn = turn.to_radians();
        }
    });
    let number = |ui: &mut Ui, name: &str, value: &mut f64, range, hint: &str| {
        ui.horizontal(|ui| {
            ui.label(name);
            let field = egui::DragValue::new(value)
                .range(range)
                .speed(0.5)
                .max_decimals(1)
                .suffix(" mm");
            ui.add(field).on_hover_text(hint);
        });
    };
    let hint = "Shown on both sides of the path together";
    number(ui, "Width", &mut curve.shape.width_mm, WIDTH_MM, hint);
    let hint = "0 is a thin surface. Across the picture, half on each side of it";
    let slab = &mut curve.shape.slab;
    number(ui, "Slab", &mut slab.thickness, 0.0..=100.0, hint);
    if slab.thickness > 0.0 {
        ui.horizontal(|ui| {
            for mode in MODES {
                ui.selectable_value(&mut slab.mode, mode, planes::mode_name(mode));
            }
        });
    }
}

fn sections(ui: &mut Ui, scene: &mut Scene, curve: &mut Curve) {
    heading(ui, "Cross sections");
    let length = curve.length_mm();
    if curve.path.is_some() {
        ui.horizontal(|ui| {
            ui.label("At");
            ui.spacing_mut().slider_width = 110.0;
            let mut arc = curve.arc;
            let slider = Slider::new(&mut arc, 0.0..=length)
                .suffix(" mm")
                .custom_formatter(|v, _| format!("{v:.1}"));
            let hint = "Position of cross section B along the centreline";
            if ui.add(slider).on_hover_text(hint).changed() {
                curve.go(scene, arc, None);
            }
        });
    }
    ui.horizontal(|ui| {
        for (name, value, range, hint) in [
            (
                "Apart",
                &mut curve.apart_mm,
                APART_MM,
                "Between two cross sections, along the centreline",
            ),
            ("Size", &mut curve.field_mm, FIELD_MM, "Of a cross section"),
        ] {
            ui.label(name);
            let field = egui::DragValue::new(value)
                .range(range)
                .speed(0.2)
                .max_decimals(1)
                .suffix(" mm");
            ui.add(field).on_hover_text(hint);
        }
    });
}

fn measures(ui: &mut Ui, curve: &mut Curve) {
    if let Some(why) = curve.not_measured {
        heading(ui, "Lengths");
        wrapped(ui, why, theme::WARN);
    }
    // Lines on another path would mean something else now, so they are not listed either.
    let current: Vec<usize> = (0..curve.measures.len())
        .filter(|i| {
            let m = &curve.measures[*i];
            curve.is_of_this_path(m)
        })
        .collect();
    if current.is_empty() {
        return;
    }
    if curve.not_measured.is_none() {
        heading(ui, "Lengths");
    }
    let mut delete = None;
    for i in current {
        let m = &curve.measures[i];
        let shown = curve.is_shown(m);
        let place = match m.on {
            On::Curved(Kind::Straightened, _) => "Straightened".to_owned(),
            On::Curved(Kind::Stretched, _) => "Stretched".to_owned(),
            On::Cross { arc, .. } => format!("Cross section at {arc:.1} mm"),
        };
        let other = if shown { "" } else { ", not in sight" };
        let text = format!("{}\n{place}{other}", m.said);
        ui.horizontal(|ui| {
            let color = if shown { theme::TEXT } else { theme::DIM };
            ui.label(RichText::new(text).size(12.0).color(color));
            ui.with_layout(Flow::right_to_left(Align::Center), |ui| {
                if theme::tool(ui, theme::Close, false, "Remove this length").clicked() {
                    delete = Some(i);
                }
            });
        });
    }
    if let Some(i) = delete {
        curve.measures.remove(i);
    }
}

// Views

struct Places {
    planes: Vec<(View, Rect)>,
    curved: Option<Rect>,
    sections: Vec<Rect>,
}

/// The planes on the left; the curved view on the right with the cross sections below it.
fn places(area: Rect, layout: Layout, enlarged: Option<View>) -> Places {
    let middle = area.left() + (area.width() * 0.5).round();
    let left = match layout {
        Layout::All => Rect::from_min_max(area.min, pos2(middle - GAP, area.bottom())),
        _ => area,
    };
    let right = match layout {
        Layout::All => Rect::from_min_max(pos2(middle, area.top()), area.max),
        _ => area,
    };
    let planes = match (layout, enlarged) {
        (Layout::Curved, _) => Vec::new(),
        (_, Some(view)) => vec![(view, left)],
        _ => {
            let half = left.top() + (left.height() * 0.55).round();
            let center = left.left() + (left.width() / 2.0).round();
            let upper = Rect::from_min_max(left.min, pos2(left.right(), half - GAP));
            let a = Rect::from_min_max(pos2(left.left(), half), pos2(center - GAP, left.bottom()));
            let b = Rect::from_min_max(pos2(center, half), left.max);
            vec![
                (View::Axial, upper),
                (View::Coronal, a),
                (View::Sagittal, b),
            ]
        }
    };
    if layout == Layout::Planes {
        return Places {
            planes,
            curved: None,
            sections: Vec::new(),
        };
    }
    let third = ((right.width() - 2.0 * GAP) / 3.0).floor();
    let height = third.min((right.height() * 0.36).round());
    let top = right.bottom() - height;
    let curved = Rect::from_min_max(right.min, pos2(right.right(), top - GAP));
    let sections = (0..3).map(|i| {
        let x = right.left() + i as f32 * (third + GAP);
        // The last one takes what is left over.
        let end = if i == 2 { right.right() } else { x + third };
        Rect::from_min_max(pos2(x, top), pos2(end, right.bottom()))
    });
    Places {
        planes,
        curved: Some(curved),
        sections: sections.collect(),
    }
}

fn views(ui: &mut Ui, w: &mut Window, f: &mut Frame) {
    let study = w.planes.study.as_ref();
    let patient = study.map(|s| display_name(&s.row.patient_name));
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
    let mut places = places(area, curve.layout, scene.enlarged);
    let large = |r: &Rect| r.width() >= 8.0 && r.height() >= 8.0;
    places.planes.retain(|p| large(&p.1));
    places.sections.retain(large);
    let points = |r: Rect| Rect::from_min_max(r.min / scale, r.max / scale);
    let whole = |r: Rect| [r.left(), r.top(), r.width(), r.height()].map(|n| n as u32);
    ui.painter().rect_filled(ui.max_rect(), 0.0, theme::LINE);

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
        patient: patient.as_deref().filter(|_| !f.hide_identity),
    };
    for ((out, response), (view, r)) in outs.iter().zip(&on_planes).zip(&places.planes) {
        let r = points(*r);
        planes::view(ui, scene, out, r, response, &input);
        if scene.bare {
            continue;
        }
        draw::on_plane(ui, scene, curve, out, r);
        if places.planes.len() > 1 && *view == scene.active {
            let line = egui::Stroke::new(1.0, planes::colour(*view));
            ui.painter()
                .rect_stroke(r, 0.0, line, egui::StrokeKind::Inside);
        }
    }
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
        for layout in [Layout::All, Layout::Planes, Layout::Curved] {
            for enlarged in [None, Some(View::Coronal)] {
                let p = places(area, layout, enlarged);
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
