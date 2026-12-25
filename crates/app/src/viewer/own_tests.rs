//! The magnifying glass, and what the user makes, with the mouse and the keyboard.

use super::StudyView;
use super::settings::Annotations;
use super::tools_tests::{active, go, meet, program, settle, study, written};
use crate::app::App;
use crate::testing::*;
use eframe::egui::{Key, Modifiers, PointerButton, Pos2, Rect, Role, vec2};
use egui_kittest::kittest::{NodeT, Queryable};
use std::sync::{Mutex, MutexGuard, PoisonError};
use viewer_engine::{AnnotationField, Clut, Own, OwnColorTable, color_table};
use viewer_roi_tools::Tool;

/// The own tables are one list for the whole process.
static ALONE: Mutex<()> = Mutex::new(());

struct Alone(#[allow(dead_code)] MutexGuard<'static, ()>);

fn alone() -> Alone {
    Alone(ALONE.lock().unwrap_or_else(PoisonError::into_inner))
}

impl Drop for Alone {
    fn drop(&mut self) {
        Own::default().install();
    }
}

fn own(p: &mut Program) -> Own {
    app(p).settings_mut().viewer.own.clone()
}

fn click(p: &mut Program, name: &str) {
    p.get_by_label(name).click();
    p.run_steps(3);
}

/// Into the field for the name, in place of what is there.
fn name(p: &mut Program, name: &str) {
    p.get_by_role(Role::TextInput).focus();
    p.run_steps(2);
    p.key_press_modifiers(Modifiers::COMMAND, Key::A);
    p.get_by_role(Role::TextInput).type_text(name);
    p.run_steps(2);
}

fn find_settings(folder: &std::path::Path) -> std::path::PathBuf {
    let file = folder.join("library").join("viewer-settings.json");
    assert!(file.exists());
    file
}

fn middle(p: &mut Program) -> Pos2 {
    let [x, y, width, height] = active(p).cells()[0].place.map(|v| v as f32);
    Rect::from_min_size(Pos2::new(x, y), vec2(width, height)).center()
}

#[test]
fn the_glass_follows_the_pointer() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path(), "EX-4001", &["Mixed order"]);
    let at = middle(&mut p);
    p.hover_at(at);
    settle(&mut p);
    assert!(active(&mut p).lens().is_none());
    p.key_press(Key::Z);
    p.run_steps(3);
    let lens = active(&mut p).lens().expect("a glass").clone();
    assert!((lens.factor - 3.0).abs() < 1e-9);
    assert!((lens.rect.center() - at).length() < 1.5, "{lens:?}");
    // The same window and colours.
    let image = active(&mut p).viewport.clone();
    assert_eq!(lens.viewport.windowing(), image.windowing());
    assert_eq!(lens.viewport.state().clut, image.state().clut);
    assert_eq!(lens.viewport.state().frame, image.state().frame);
    // The wheel with Shift is for the glass, and without it for the images.
    let before = shown(&mut p).0;
    wheel(&mut p, 1.0, Modifiers::SHIFT);
    settle(&mut p);
    let larger = active(&mut p).lens().expect("a glass").factor;
    assert!(larger > 3.05, "{larger}");
    assert_eq!(shown(&mut p).0, before);
    wheel(&mut p, -1.0, Modifiers::NONE);
    settle(&mut p);
    assert_ne!(shown(&mut p).0, before);
    // The image is seen while it is dragged and while ROIs are drawn.
    p.hover_at(at);
    p.event(eframe::egui::Event::PointerButton {
        pos: at,
        button: PointerButton::Primary,
        pressed: true,
        modifiers: Modifiers::NONE,
    });
    p.run_steps(2);
    assert!(active(&mut p).lens().is_none());
    p.event(eframe::egui::Event::PointerButton {
        pos: at,
        button: PointerButton::Primary,
        pressed: false,
        modifiers: Modifiers::NONE,
    });
    p.run_steps(3);
    assert!(active(&mut p).lens().is_some());
    study(&mut p).rois_mut().set_tool(Some(Tool::Length));
    p.run_steps(3);
    assert!(active(&mut p).lens().is_none());
    study(&mut p).rois_mut().set_tool(None);
    p.run_steps(3);
    p.key_press(Key::Z);
    p.run_steps(3);
    assert!(active(&mut p).lens().is_none());
}

#[test]
fn a_colour_table_is_made_kept_and_removed() {
    let _alone = alone();
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path(), "EX-4001", &["Mixed order"]);
    study(&mut p).edit_colors();
    p.run_steps(3);
    // A name of the program is refused.
    let save = "Among the own tables, and on the image";
    name(&mut p, "Jet");
    click(&mut p, save);
    assert!(own(&mut p).colors.is_empty());
    name(&mut p, "Mine");
    // One more colour in the middle of the strip.
    click(&mut p, "Add a colour");
    click(&mut p, save);
    settle(&mut p);
    let made = own(&mut p).colors;
    assert_eq!((made.len(), made[0].stops.len()), (1, 3));
    let named = Clut::Named("Mine".into());
    assert_eq!(active(&mut p).viewport.state().clut, named);
    // Black to white, so the middle is grey.
    assert_eq!(color_table("Mine").unwrap()[128][..3], [128; 3]);
    // It is written on another thread.
    let file = find_settings(folder.path());
    until(&mut p, "saved", |_| {
        std::fs::read_to_string(&file).is_ok_and(|text| text.contains("Mine"))
    });
    click(&mut p, "This own table is deleted");
    settle(&mut p);
    assert!(own(&mut p).colors.is_empty());
    assert_eq!(active(&mut p).viewport.state().clut, Clut::Gray);
}

#[test]
fn an_own_window_is_for_its_unit_only() {
    let _alone = alone();
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path(), "EX-3001", &["PET"]);
    go(&mut p, 18);
    let before = active(&mut p).viewport.windowing().unwrap().window;
    study(&mut p).add_window();
    p.run_steps(3);
    name(&mut p, "Tumour");
    click(&mut p, "Add this window to the menu for these images");
    settle(&mut p);
    let made = own(&mut p).windows;
    assert_eq!(made.len(), 1);
    assert_eq!(
        (made[0].modality.as_str(), made[0].unit.as_str()),
        ("PT", "SUV")
    );
    let factor = active(&mut p).header().unwrap().suv_factor.unwrap();
    assert!((made[0].width - before.width * factor).abs() < 1e-6 * before.width.max(1.0));
    let offered = |p: &mut Program| {
        let (usual, _) = study(p).presets();
        usual.into_iter().find(|w| w.name == "Tumour")
    };
    let window = offered(&mut p).expect("in the menu").window();
    assert!((window.width - before.width).abs() < 1e-6 * before.width);
    // Not for the CT of the same study.
    let id = study(&mut p).id;
    let ct = study(&mut p).series_named("CT").unwrap();
    app(&mut p).with_view(id, |v, s| v.show_series(0, ct, s));
    settle(&mut p);
    assert!(offered(&mut p).is_none());
    // Its card has become higher by this row.
    click(&mut p, "The window Tumour is deleted");
    assert!(own(&mut p).windows.is_empty());
}

#[test]
fn texts_move_and_the_name_stays() {
    let _alone = alone();
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path(), "EX-4001", &["Mixed order"]);
    p.set_size(vec2(1600.0, 1000.0));
    app(&mut p).settings_mut().viewer.annotations = true;
    app(&mut p)
        .settings_mut()
        .viewer
        .set_level(Annotations::Full);
    study(&mut p).edit_texts();
    settle(&mut p);
    let there = |p: &mut Program, text: &str| written(p, 0).iter().any(|t| t.contains(text));
    assert!(there(&mut p, "Example") && there(&mut p, "Mixed order"));
    // Of the name there is no way to hide it.
    click(&mut p, "Place of: Patient name");
    assert!(p.query_all_by_label("Bottom left").count() > 0);
    let hidden = |p: &Program| p.query_all_by_label("Not shown").count();
    let with_name = hidden(&p);
    p.key_press(Key::Escape);
    p.run_steps(3);
    p.get_by_label("Place of: Series description")
        .scroll_to_me();
    p.run_steps(3);
    click(&mut p, "Place of: Series description");
    assert_eq!(hidden(&p), with_name + 1);
    p.get_all_by_label("Not shown")
        .find(|n| n.accesskit_node().role() != Role::Label)
        .unwrap()
        .click();
    settle(&mut p);
    assert!(there(&mut p, "Example") && !there(&mut p, "Mixed order"));
    let texts = own(&mut p).texts;
    let layout = texts.layout(Some("CT"));
    let place = layout.place(AnnotationField::SeriesDescription);
    assert_eq!(place, None, "{texts:?} {:?}", written(&mut p, 0));
    // By hand in the file, too.
    let mut layout = layout.clone();
    layout.top_left.clear();
    layout.top_right.clear();
    layout.bottom_left.clear();
    layout.bottom_right.clear();
    StudyView::keep_texts(None, layout, &mut app(&mut p).settings_mut().viewer);
    settle(&mut p);
    assert!(there(&mut p, "Example"));
}

/// Each card alone in the smallest window, and beside the others in large ones.
#[test]
fn the_cards_cover_nothing() {
    let _alone = alone();
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path(), "EX-4001", &["Mixed order"]);
    app(&mut p).settings_mut().viewer.annotations = true;
    app(&mut p)
        .settings_mut()
        .viewer
        .set_level(Annotations::Full);
    for (wide, high) in [(1000.0, 640.0), (1600.0, 940.0), (2752.0, 1600.0)] {
        for (n, open) in [
            StudyView::edit_colors,
            StudyView::edit_opacity,
            StudyView::add_window,
            StudyView::edit_texts,
        ]
        .into_iter()
        .enumerate()
        {
            p.set_size(vec2(wide, high));
            p.run_steps(4);
            study(&mut p).show_position(true);
            open(study(&mut p));
            p.run_steps(4);
            settle(&mut p);
            let what = format!("{wide} card {n}");
            assert_eq!(study(&mut p).tools.position_on, wide > 1400.0, "{what}");
            let window = Rect::from_min_size(Pos2::ZERO, vec2(wide, high));
            let taken = super::floating_places(&p.ctx);
            for (i, a) in taken.iter().enumerate() {
                assert!(window.contains_rect(*a), "{what}: {a}");
                for b in &taken[..i] {
                    let one = a.contains_rect(*b) || b.contains_rect(*a);
                    assert!(one || !meet(*a, *b), "{what}: {a} and {b}");
                }
            }
            let content = study(&mut p).active().unwrap();
            for (text, at) in &content.cells()[0].written {
                for place in &taken {
                    assert!(!meet(*at, *place), "{what}: {text} at {at} and {place}");
                }
            }
        }
    }
}

/// Tables of files are not trusted: the message is there, and nothing else happens.
#[test]
fn a_file_is_read_or_refused() {
    let _alone = alone();
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path(), "EX-4001", &["Mixed order"]);
    let path = folder.path().join("Example.plist");
    let mut settings = app(&mut p).settings_mut().viewer.clone();
    std::fs::write(&path, "<plist><dict>").unwrap();
    study(&mut p).read_tables(&path, &mut settings);
    p.run_steps(3);
    assert_eq!(settings.own, Own::default());
    p.get_by_label_contains("no file with tables");
    let mut table = OwnColorTable::new();
    table.stops[0].color = [9, 0, 0];
    let text = viewer_migrate::write_color_table(&table.colors());
    std::fs::write(&path, text).unwrap();
    study(&mut p).read_tables(&path, &mut settings);
    p.run_steps(3);
    assert_eq!(settings.own.colors.len(), 1);
    assert_eq!(settings.own.colors[0].name, "Example");
    assert_eq!(settings.own.colors[0].colors(), table.colors());
    p.get_by_label_contains("1 colour table");
    let _: &App = app(&mut p);
}

#[test]
fn a_table_that_cannot_be_saved_says_so() {
    let folder = tempfile::tempdir().unwrap();
    let there = folder.path().join("table.plist");
    assert_eq!(super::own::write_table(&there, "text"), Ok(None));
    assert_eq!(std::fs::read_to_string(&there).unwrap(), "text");
    let nowhere = folder.path().join("missing").join("table.plist");
    let why = super::own::write_table(&nowhere, "text").unwrap_err();
    assert!(why.starts_with("The colour table was not saved"), "{why}");
}
