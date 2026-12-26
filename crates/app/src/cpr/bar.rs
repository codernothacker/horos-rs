//! The toolbar of the window for curved reformation, in the order and with the words of
//! Horos, and the line below it with what there is to know about the path.

use super::curve::{APART_MM, Curve, FIELD_MM, Layout, On, Tool, WIDTH_MM};
use super::files::Said;
use super::icons::Icon;
use super::save;
use super::window::Window;
use super::work::Kind;
use crate::look::Glyph;
use crate::made;
use crate::mpr::bar::{self, item, row};
use crate::mpr::draw::Drag;
use crate::mpr::icons::Icon as PlaneIcon;
use crate::mpr::scene::Scene;
use crate::mpr::ui::{Frame, Wish};
use crate::mpr::ui::{has_notices, notices as notices_of};
use crate::theme;
use crate::toolbar::floating::{self, About, Row, Stage};
use crate::toolbar::{self, Entry, Place};
use eframe::egui::{self, Button, Color32, DragValue, Label, RichText, Slider, Ui, vec2};
use std::ops::RangeInclusive;

/// Of the menus in the groups.
const MENU: f32 = 118.0;
pub const NAME: &str = "cpr";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum What {
    Tools,
    Levels,
    Angle,
    Kind,
    Assistant,
    Views,
    Slab,
    Sections,
    Reset,
    Path,
    Undo,
    PathFile,
    File,
    Axis,
    CurvedAxis,
    MousePosition,
    SyncZoom,
    Text,
    Fit,
    Film,
}

fn row_of(what: What) -> Row {
    use What as W;
    match what {
        W::Tools => Row::Hand(7),
        W::Views => Row::Tools(5),
        W::Undo => Row::Tools(2),
        W::Levels | W::Path => Row::Menu,
        W::Angle => Row::Opens(Glyph::Turn),
        W::Kind => Row::Opens(Glyph::Layout),
        W::Slab => Row::Opens(Glyph::Slab),
        W::Sections => Row::Opens(Glyph::Layers),
        W::Film => Row::Opens(Glyph::Film),
        _ => Row::Tools(1),
    }
}

/// A series in time has its player there at the start.
fn first(w: &Window) -> Option<What> {
    let in_time = w.scene().is_some_and(|s| s.time.is_some());
    in_time.then_some(What::Film)
}

pub fn escape(ui: &Ui, id: egui::Id) -> bool {
    floating::escape::<What>(ui, id)
}

/// The one that is lowest goes into the menu first.
fn entries(w: &Window) -> Vec<Entry<What>> {
    use Place::{Always, Offered, Usual};
    use What as W;
    let mut entries = Vec::new();
    if let Some(scene) = w.scene() {
        let automatic = w.curve.tool == Tool::Automatic;
        entries.extend([
            item(W::Tools, "Tools", Usual, 20, true),
            item(W::Levels, "WL & WW", Usual, 17, false),
            item(W::Angle, "Curved MPR Angle", Usual, 16, false),
            item(W::Kind, "Reformation Type", Usual, 15, false),
            item(W::Assistant, "Path Assistant", Usual, 14, automatic),
            item(W::Views, "Views", Usual, 13, false),
            item(W::Slab, "Thick Slab", Usual, 12, false),
            item(W::Sections, "Cross Sections", Usual, 10, false),
            Entry::Space,
            item(W::Reset, "Reset", Usual, 9, false),
            item(W::Path, "Curved Path", Usual, 18, false),
            item(W::Undo, "Undo", Usual, 11, false),
            item(W::PathFile, "Path File", Usual, 8, false),
            item(W::File, "DICOM File", Usual, 8, false),
            item(W::Axis, "Axis", Usual, 7, false),
            item(W::CurvedAxis, "CPR Axis", Usual, 6, false),
            item(W::MousePosition, "Mouse Position", Usual, 4, false),
            item(W::SyncZoom, "Sync Zoom", Usual, 5, false),
            item(W::Text, "Annotations", Usual, 3, false),
            item(W::Fit, "Fit", Offered, 2, false),
        ]);
        if scene.time.is_some() {
            entries.push(item(W::Film, "4D Player", Always, 0, false));
        }
    }
    entries
}

/// Everything that floats above the views.
pub fn controls(ui: &mut Ui, w: &mut Window, f: &mut Frame, stage: &Stage) {
    let about = About {
        close: "Close curved MPR",
        own_window: f.own_window,
        notes: &f.notes,
    };
    let ways = stage.around(ui, &about);
    bar::go(f, ways);
    let ready = w.scene().is_some();
    let says = ready && !stage.hidden || w.curve.is_proposed();
    let notices = has_notices(&w.planes);
    if says || notices {
        stage.told(ui, |ui| {
            if says {
                status(ui, &mut w.curve);
            }
            if notices {
                notices_of(ui, &mut w.planes);
            }
        });
    }
    if stage.hidden || !ready {
        return;
    }
    let entries = entries(w);
    let mut look = std::mem::take(&mut f.settings.curved_toolbar);
    let how = (row_of, first(w));
    let changed = stage.dock(ui, NAME, &mut look, &entries, how, |ui, what| {
        tool(ui, w, f, what);
    });
    f.settings.curved_toolbar = look;
    if changed {
        f.wishes.push(Wish::SaveSettings);
    }
}

fn tool(ui: &mut Ui, w: &mut Window, f: &mut Frame, what: What) {
    let (tab, first) = (w.planes.tab, first(w));
    if what == What::PathFile {
        path_file(ui, w, f);
        return;
    }
    let curve = &mut w.curve;
    let Some(scene) = w.planes.scene_mut() else {
        return;
    };
    match what {
        What::Tools => {
            if let Some((tool, drag)) = mouse_tools(ui, scene, curve) {
                // What belongs to the tool is above the dock, until it is clicked again.
                let id = floating::id(NAME, tab);
                match (tool, drag) {
                    (Tool::Path, _) => floating::toggle(ui.ctx(), id, What::Path, first),
                    (Tool::View, Drag::Levels) => {
                        floating::toggle(ui.ctx(), id, What::Levels, first);
                    }
                    _ => floating::show::<What>(ui.ctx(), id, first),
                }
            }
        }
        What::Levels => {
            toolbar::group(ui, "WL & WW", |ui| bar::levels(ui, &mut scene.base));
        }
        What::Angle => angle(ui, curve),
        What::Kind => kind(ui, curve),
        What::Assistant => {
            let hint = "Automatic path (A): click both ends inside a bright vessel";
            let on = curve.tool == Tool::Automatic;
            if toolbar::button(ui, "Path Assistant", Icon::Automatic, on, hint).clicked() {
                choose(curve, if on { Tool::Path } else { Tool::Automatic });
            }
        }
        What::Views => layouts(ui, scene, curve),
        What::Slab => slab(ui, curve),
        What::Sections => sections(ui, scene, curve),
        What::Reset => {
            let hint = "Planes as at the start, and everything in sight (R)";
            if toolbar::button(ui, "Reset", PlaneIcon::Reset, false, hint).clicked() {
                reset(scene, curve);
            }
        }
        What::Path => path(ui, scene, curve),
        What::Undo => undo(ui, curve),
        What::PathFile => {}
        What::File => files(ui, scene, curve, f),
        What::Axis => bar::axis(ui, scene),
        What::CurvedAxis => {
            let hint = "CPR axis: path and cross sections in the curved view";
            let on = curve.axis;
            if toolbar::button(ui, "CPR Axis", Icon::CurvedAxis, on, hint).clicked() {
                curve.axis = !on;
            }
        }
        What::MousePosition => bar::mouse_position(ui, scene, f),
        What::SyncZoom => bar::sync_zoom(ui, scene, f),
        What::Text => bar::annotations(ui, f),
        What::Fit => {
            let hint = "Everything in sight (F)";
            if toolbar::button(ui, "Fit", PlaneIcon::Fit, false, hint).clicked() {
                fit(scene, curve);
            }
        }
        What::Film => bar::film(ui, scene, f.env.needs_gpu),
    }
}

pub fn choose(curve: &mut Curve, tool: Tool) {
    curve.tool = tool;
    curve.search_from = None;
    curve.not_measured = None;
}

pub fn fit(scene: &mut Scene, curve: &mut Curve) {
    (curve.zoom, curve.center) = (1.0, None);
    for view in scene.views() {
        scene.fit(view);
    }
}

pub fn reset(scene: &mut Scene, curve: &mut Curve) {
    (curve.zoom, curve.center) = (1.0, None);
    scene.reset();
}

/// What a click does, and what a drag does beside lines and points.
const TOOLS: [(Tool, Drag); 7] = [
    (Tool::Path, Drag::Levels),
    (Tool::View, Drag::Levels),
    (Tool::View, Drag::Move),
    (Tool::View, Drag::Zoom),
    (Tool::View, Drag::Next),
    (Tool::Measure, Drag::Levels),
    (Tool::Position, Drag::Levels),
];

/// Two kinds of icons in one row.
#[derive(Clone, Copy)]
enum Both {
    Own(Icon),
    Plane(PlaneIcon),
}

impl theme::Symbol for Both {
    fn draw(&self, painter: &egui::Painter, center: egui::Pos2, color: Color32) {
        match self {
            Self::Own(i) => i.draw(painter, center, color),
            Self::Plane(i) => i.draw(painter, center, color),
        }
    }
}

fn mouse_tools(ui: &mut Ui, scene: &mut Scene, curve: &mut Curve) -> Option<(Tool, Drag)> {
    let drawn = |tool: (Tool, Drag)| match tool {
        (Tool::Path | Tool::Automatic, _) => (
            Both::Own(Icon::Path),
            "Curved path (P): click sets a point, or puts one on the path; drag moves one; \
             Delete removes the chosen one",
        ),
        (Tool::Measure, _) => (
            Both::Own(Icon::Measure),
            "Length (M): in the curved view and in the cross sections",
        ),
        (Tool::Position, _) => (
            Both::Own(Icon::Position),
            "Position (S): click shows a place in all views",
        ),
        (Tool::View, drag) => {
            let (_, icon, hint) = bar::DRAGS[drag as usize];
            (Both::Plane(icon), hint)
        }
    };
    let choices = TOOLS.map(|t| {
        let (icon, hint) = drawn(t);
        let on = curve.tool == t.0 && (t.0 != Tool::View || scene.tool == t.1);
        (t, icon, on, hint)
    });
    let clicked = toolbar::group(ui, "Tools", |ui| floating::hand(ui, choices));
    if let Some((tool, drag)) = clicked {
        choose(curve, tool);
        scene.tool = drag;
    }
    clicked
}

/// A path is kept for later, or for the same images on another computer.
fn path_file(ui: &mut Ui, w: &mut Window, f: &Frame) {
    let hint = "Saves the curved path in a file, or opens one that was made on these images";
    toolbar::menu(ui, "Path File", Icon::File, hint, true, |ui| {
        ui.set_width(260.0);
        let ready = w.scene().is_some_and(|s| s.base.volume.is_some()) && !w.files.is_busy();
        let (curve, planes, tasks) = (&mut w.curve, &w.planes, f.env.services.tasks);
        let has_path = ready && curve.path.is_some();
        let save = ui.add_enabled(has_path, Button::new("Save curved path..."));
        let save = save.on_disabled_hover_text("As soon as there is a path");
        if save.clicked() {
            w.files.save(curve, planes, tasks);
            ui.close();
        }
        let open = Button::new("Open curved path...");
        if ui.add_enabled(ready, open).clicked() {
            w.files.open(curve, planes, tasks);
            ui.close();
        }
        let text = "The file has the points of the path and to which series they belong, and no \
                    name. On other images it is refused.";
        bar::file_note(ui, text);
    });
}

/// The curved picture and the cross sections as derived images.
fn files(ui: &mut Ui, scene: &mut Scene, curve: &mut Curve, f: &Frame) {
    bar::file_menu(ui, |ui| {
        ui.set_width(300.0);
        let ready = scene.saving.study.is_some()
            && scene.base.volume.is_some()
            && curve.path.is_some()
            && !scene.saving.is_busy();
        ui.add_enabled_ui(ready, |ui| {
            if ui.button("Add the curved view to the study").clicked() {
                bar::add_images(scene, save::curved(scene, curve), f);
                ui.close();
            }
            ui.separator();
            if ui.button("Add the cross sections in sight").clicked() {
                let order = save::sections(scene, curve, &curve.sections());
                bar::add_images(scene, order, f);
                ui.close();
            }
            let along = save::along(curve);
            let possible = (2..=crate::mpr::save::MOST).contains(&along.len());
            let text = format!(
                "Add {} cross sections, one every {:.1} mm",
                along.len(),
                curve.apart_mm
            );
            if ui.add_enabled(possible, Button::new(text)).clicked() {
                bar::add_images(scene, save::sections(scene, curve, &along), f);
                ui.close();
            }
        })
        .response
        .on_disabled_hover_text("As soon as there is a path");
        ui.separator();
        if let Some(to) = made::buttons(ui, "The curved view", ready, &made::ALL) {
            bar::hand_on(
                scene,
                save::curved_picture(scene, curve),
                to,
                f.env.services,
            );
            ui.close();
        }
        if let Some(to) = made::buttons(ui, "The cross sections in sight", ready, &made::ALL) {
            bar::hand_on(
                scene,
                save::sections_picture(scene, curve),
                to,
                f.env.services,
            );
            ui.close();
        }
        let text = "The curved view has no place in the patient, so nothing can be measured in \
                    its image. Cross sections have one. All are marked as derived and not for \
                    diagnostic use.";
        bar::file_note(ui, text);
    });
}

fn angle(ui: &mut Ui, curve: &mut Curve) {
    toolbar::group(ui, "Curved MPR Angle", |ui| {
        toolbar::rows(ui, |ui| {
            // From 0 to 360 on the screen, and to half a turn on each side otherwise.
            let mut turn = curve.shape.turn.to_degrees().rem_euclid(360.0);
            ui.spacing_mut().slider_width = 110.0;
            let hint = "Turns the curved view and the cross sections about the path";
            let slider = Slider::new(&mut turn, 0.0..=360.0).show_value(false);
            let slider = ui.add(slider).on_hover_text(hint);
            toolbar::across(ui, |ui| {
                let ends = !toolbar::floats(ui);
                if ends {
                    ui.label("0");
                    ui.add_space(24.0);
                }
                let field = DragValue::new(&mut turn)
                    .range(0.0..=360.0)
                    .suffix("\u{b0}")
                    // Fixed decimals would round the value itself, in every frame.
                    .custom_formatter(|v, _| format!("{v:.0}"));
                let field = ui.add_sized(vec2(42.0, toolbar::line(ui)), field);
                if field.on_hover_text(hint).changed() || slider.changed() {
                    let half = if turn > 180.0 { turn - 360.0 } else { turn };
                    curve.shape.turn = half.to_radians();
                }
                if ends {
                    ui.label("360");
                }
            });
        });
    });
}

fn kind(ui: &mut Ui, curve: &mut Curve) {
    toolbar::group(ui, "Reformation Type", |ui| {
        toolbar::rows(ui, |ui| {
            toolbar::choices(ui);
            for (kind, text, hint) in [
                (
                    Kind::Straightened,
                    "Straightened",
                    "The path as a straight line. Lengths along it and straight across it are \
                     true.",
                ),
                (
                    Kind::Stretched,
                    "Stretched",
                    "The path keeps its bends in the picture. Lengths are true along it and \
                     along the green scale.",
                ),
            ] {
                let on = curve.shape.kind == kind;
                if toolbar::choice(ui, on, text).on_hover_text(hint).clicked() && !on {
                    curve.shape.kind = kind;
                    (curve.zoom, curve.center) = (1.0, None);
                    curve.not_measured = None;
                }
            }
        });
    });
}

fn layouts(ui: &mut Ui, scene: &mut Scene, curve: &mut Curve) {
    const HINTS: [(Layout, &str); 5] = [
        (Layout::All, "All views"),
        (Layout::Horizontal, "Sagittal plane above the curved view"),
        (
            Layout::Vertical,
            "Two planes beside the curved view, which is upright",
        ),
        (Layout::Planes, "Planes only"),
        (Layout::Curved, "Curved view only (or double-click it)"),
    ];
    let choices = HINTS.map(|(l, hint)| (l, Icon::Layout(l), curve.layout == l, hint));
    let clicked = toolbar::group(ui, "Views", |ui| toolbar::segments(ui, choices));
    if let Some(layout) = clicked {
        if curve.layout.lies() != layout.lies() {
            (curve.zoom, curve.center) = (1.0, None);
        }
        curve.layout = layout;
        scene.enlarged = None;
    }
}

fn number(
    ui: &mut Ui,
    name: &str,
    value: &mut f64,
    range: RangeInclusive<f64>,
    hint: &str,
) -> egui::Response {
    row(ui, name, 38.0, |ui| {
        let field = DragValue::new(value)
            .range(range)
            .speed(0.5)
            .max_decimals(1)
            .suffix(" mm");
        let field = ui.add_sized(vec2(62.0, toolbar::line(ui)), field);
        field.on_hover_text(hint)
    })
}

fn slab(ui: &mut Ui, curve: &mut Curve) {
    let shape = &mut curve.shape;
    let slab = &mut shape.slab;
    bar::thick_slab(ui, &mut slab.thickness, &mut slab.mode, |ui| {
        let hint = "Width of the curved view, on both sides of the path together";
        number(ui, "Width:", &mut shape.width_mm, WIDTH_MM, hint);
    });
    slab.thickness = slab.thickness.min(100.0);
}

fn sections(ui: &mut Ui, scene: &mut Scene, curve: &mut Curve) {
    toolbar::group(ui, "Cross Sections", |ui| {
        toolbar::rows(ui, |ui| {
            let mut arc = curve.arc;
            let along = 0.0..=curve.length_mm();
            let hint = "Position of cross section B along the centreline";
            ui.add_enabled_ui(curve.path.is_some(), |ui| {
                if number(ui, "At:", &mut arc, along, hint).changed() {
                    curve.go(scene, arc, None);
                }
            });
            let hint = "Between two cross sections, along the centreline";
            number(ui, "Apart:", &mut curve.apart_mm, APART_MM, hint);
            let hint = "Size of a cross section";
            number(ui, "Size:", &mut curve.field_mm, FIELD_MM, hint);
        });
    });
}

fn undo(ui: &mut Ui, curve: &mut Curve) {
    toolbar::group(ui, "Undo", |ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        ui.add_enabled_ui(curve.editor().can_undo(), |ui| {
            let hint = "Undo the change of the path (Ctrl+Z)";
            if toolbar::cell(ui, PlaneIcon::Undo, false, hint).clicked() {
                curve.undo();
            }
        });
        ui.add_enabled_ui(curve.editor().can_redo(), |ui| {
            let hint = "Redo the change of the path (Ctrl+Y)";
            if toolbar::cell(ui, PlaneIcon::Redo, false, hint).clicked() {
                curve.redo();
            }
        });
    });
}

// The path

fn path(ui: &mut Ui, scene: &mut Scene, curve: &mut Curve) {
    toolbar::group(ui, "Curved Path", |ui| {
        toolbar::rows(ui, |ui| {
            let count = |n: usize, what: &str| match n {
                0 => format!("No {what}s"),
                1 => format!("1 {what}"),
                n => format!("{n} {what}s"),
            };
            let shown = count(curve.points().len(), "point");
            toolbar::popup(ui, "Points of the path", &shown, MENU, true, |ui| {
                points(ui, scene, curve);
            });
            // Lines on another path would mean something else now, so they are not listed.
            let current: Vec<usize> = (0..curve.measures.len())
                .filter(|i| curve.is_of_this_path(&curve.measures[*i]))
                .collect();
            let shown = count(current.len(), "length");
            ui.add_enabled_ui(!current.is_empty(), |ui| {
                toolbar::popup(ui, "Measured lengths", &shown, MENU, true, |ui| {
                    lengths(ui, curve, &current);
                });
            });
            let length = match &curve.path {
                Some(_) => format!("{:.1} mm", curve.length_mm()),
                None => "No path".into(),
            };
            let width = if toolbar::floats(ui) { 70.0 } else { MENU };
            ui.add_sized(vec2(width, toolbar::line(ui)), Label::new(length));
        });
    });
}

fn points(ui: &mut Ui, scene: &mut Scene, curve: &mut Curve) {
    let points = curve.points().len();
    let text = match points {
        0 => "No points yet. Click along a vessel in the planes.",
        1 => "One point. A path needs two or more.",
        _ => "",
    };
    if !text.is_empty() {
        ui.colored_label(theme::DIM, text);
    }
    let (mut chosen, mut delete) = (None, None);
    egui::ScrollArea::vertical()
        .id_salt("points")
        .max_height(320.0)
        .show(ui, |ui| {
            for i in 0..points {
                ui.horizontal(|ui| {
                    let arc = curve.path.as_ref().and_then(|p| p.arc_of_point(i));
                    let arc = arc.map_or(String::new(), |a| format!("   at {a:.1} mm"));
                    let text = format!("Point {}{arc}", i + 1);
                    let button = Button::selectable(curve.selected == Some(i), text);
                    let button = button.min_size(vec2(150.0, theme::ROW));
                    if ui.add(button).clicked() {
                        chosen = Some(i);
                    }
                    let hint = format!("Remove point {}", i + 1);
                    if theme::tool(ui, theme::Close, false, &hint).clicked() {
                        delete = Some(i);
                    }
                });
            }
        });
    ui.add_enabled_ui(points > 0, |ui| {
        ui.separator();
        let hint = "The path then begins at its other end";
        if ui.button("Reverse").on_hover_text(hint).clicked() {
            curve.reverse();
        }
        if ui.button("Clear path").clicked() {
            curve.clear();
        }
    });
    if let Some(i) = chosen {
        curve.select(scene, i);
    }
    if let Some(i) = delete {
        curve.delete(i);
    }
}

fn lengths(ui: &mut Ui, curve: &mut Curve, current: &[usize]) {
    let mut delete = None;
    for i in current {
        let m = &curve.measures[*i];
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
            ui.label(RichText::new(text).color(color));
            if theme::tool(ui, theme::Close, false, "Remove this length").clicked() {
                delete = Some(*i);
            }
        });
    }
    if let Some(i) = delete {
        curve.measures.remove(i);
    }
}

/// One line that is always there, so that the views stay where they are when there is
/// something to say.
pub fn status(ui: &mut Ui, curve: &mut Curve) {
    ui.horizontal_wrapped(|ui| {
        if curve.path.is_some() {
            let length = curve.length_mm();
            ui.label(format!("{length:.1} mm along the centreline"));
        }
        let say = |ui: &mut Ui, text: &str, color: Color32| {
            ui.label(RichText::new(text).color(color));
        };
        match &curve.said {
            Some(Said::Fine(text)) => say(ui, text, theme::TEXT),
            Some(Said::Other(text)) => say(ui, text, theme::WARN),
            Some(Said::Failed(text)) => say(ui, text, theme::ERROR),
            None => {}
        }
        if let Some(search) = &curve.search {
            ui.add(egui::Spinner::new().size(14.0));
            say(
                ui,
                &format!("Searching, {:.0} s", search.seconds()),
                theme::TEXT,
            );
            let stop = ui.button("Cancel search").clicked();
            let again = std::time::Duration::from_millis(250);
            ui.ctx().request_repaint_after(again);
            if stop {
                curve.stop_search();
            }
        } else if curve.is_proposed() {
            let text = "Found automatically. Check in the planes and cross sections that it \
                        stays in the vessel. Every point can be moved.";
            say(ui, text, theme::WARN);
            if ui.button("Path is checked").clicked() {
                curve.accept();
            }
        } else if let Some(e) = &curve.search_error {
            say(ui, &format!("No automatic path. {e}"), theme::ERROR);
        } else if curve.tool == Tool::Automatic {
            let text = if curve.search_from.is_some() {
                "Now click the other end inside the same vessel."
            } else {
                "Click the start inside a bright vessel."
            };
            say(ui, text, theme::TEXT);
        } else if let Some(e) = curve.refused {
            say(ui, &super::curve::words(e), theme::WARN);
        } else if let Some(why) = curve.not_measured {
            say(ui, why, theme::WARN);
        } else if let (Some(e), 2..) = (curve.path_error, curve.points().len()) {
            say(ui, &super::curve::words(e), theme::ERROR);
        } else if curve.path.is_none() {
            let text = match curve.points().len() {
                0 => "Click along a vessel in the planes, or use the path assistant.",
                _ => "Click the next point along the vessel.",
            };
            say(ui, text, theme::TEXT);
        }
    });
}
