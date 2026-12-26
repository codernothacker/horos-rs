//! With a clipboard and a file manager of its own: those of the user are not touched.

use super::*;
use crate::app::App;
use crate::testing::make_test_data::handout as data;
use crate::testing::*;
use egui_kittest::kittest::Queryable;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Mutex;
use viewer_engine::Command as Change;
use viewer_roi_tools::Tool;

type Clipboard = Rc<RefCell<Vec<Copied>>>;

/// The tilted slices of this patient on the screen, and what is copied.
fn viewed(folder: &Path, patient: &str) -> (Program, Clipboard) {
    let mut p = with_data(folder, data::STUDIES, data::make);
    let clipboard = Clipboard::default();
    let sink = Rc::clone(&clipboard);
    app(&mut p).report = None;
    app(&mut p).handout.copier = Box::new(move |_, copied| sink.borrow_mut().push(copied.clone()));
    app(&mut p).handout.shower = |_| panic!("no window of the system in tests");
    show(&mut p, patient);
    (p, clipboard)
}

fn show(p: &mut Program, patient: &str) {
    open(p, patient);
    let shown = view(app(p)).unwrap();
    let id = shown.id;
    let series = shown.series_named("Tilted slices").unwrap();
    // One tile, however many series there are.
    app(p).set_layout(id, 1, 1);
    app(p).with_view(id, |v, s| v.show_series(0, series, s));
    until(p, "slices", |a| view(a).unwrap().settled());
    app(p).view_mut(id).unwrap().apply(Change::GoTo(3));
    p.run_steps(3);
}

/// Ctrl+C, as the window tells it.
fn press_copy(p: &mut Program) {
    p.event(egui::Event::Copy);
    p.run_steps(3);
}

fn copied(p: &mut Program, clipboard: &Clipboard) -> Copied {
    until(p, "a copy", |_| !clipboard.borrow().is_empty());
    let mut all = clipboard.take();
    assert_eq!(all.len(), 1);
    all.remove(0)
}

fn notice(app: &App) -> &str {
    app.notice.as_deref().unwrap_or_default()
}

#[test]
fn nobody_can_be_told_apart_in_a_copy_without_names() {
    // Two patients with the same images, and other names, IDs and descriptions.
    let copies = ["EX-6200", "EX-6201"].map(|patient| {
        let folder = tempfile::tempdir().unwrap();
        let (mut p, clipboard) = viewed(folder.path(), patient);
        press_copy(&mut p);
        let without = copied(&mut p, &clipboard);
        assert!(
            without
                .text
                .starts_with("Copied without the patient's name")
        );
        assert!(without.text.contains("image 4,"), "{}", without.text);
        assert_eq!(notice(app(&mut p)), without.text);

        let id = view(app(&mut p)).unwrap().id;
        app(&mut p).copy_image(id, true);
        let named = copied(&mut p, &clipboard);
        assert!(named.text.starts_with("Copied WITH the name"));
        assert_eq!(notice(app(&mut p)), named.text);
        (without.image, named.image)
    });
    let [(one, named_one), (other, named_other)] = copies;
    assert_eq!(one.resolution(), other.resolution());
    assert!(one == other, "something in the picture tells who it is");
    assert!(named_one != named_other && named_one != one);
    // It is the image: a mark that is white in this window.
    let white = one.pixels().iter().filter(|c| c.r() > 250 && c.g() > 250);
    assert!(white.count() > 100);
}

#[test]
fn selected_rois_are_copied_instead_as_in_horos() {
    let folder = tempfile::tempdir().unwrap();
    let (mut p, clipboard) = viewed(folder.path(), "EX-6200");
    let id = view(app(&mut p)).unwrap().id;
    let view_of = app(&mut p).view_mut(id).unwrap();
    view_of.rois_mut().set_tool(Some(Tool::Select));
    p.run_steps(2);
    crate::roi::tests::until_described(&mut p);
    let view_of = app(&mut p).view_mut(id).unwrap();
    let line = [[8.0, 12.0], [50.0, 30.0]];
    view_of
        .rois_mut()
        .draw(0, Tool::Length, &line, false)
        .unwrap();
    p.run_steps(3);
    assert_eq!(view(app(&mut p)).unwrap().rois().on_image(0).len(), 1);
    press_copy(&mut p);
    p.run_steps(20);
    assert_eq!(clipboard.borrow().len(), 0);
    assert!(app(&mut p).features.movie.copied.is_none());

    app(&mut p).view_mut(id).unwrap().rois_mut().set_tool(None);
    p.run_steps(2);
    press_copy(&mut p);
    let with_roi = copied(&mut p, &clipboard);
    let green = with_roi.image.pixels().iter();
    let green = green.filter(|c| c.g() > 200 && c.r() < 60 && c.b() < 60);
    assert!(green.count() > 50, "the ROI is in the picture");
}

static SHOWN: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

#[test]
fn the_folder_opens_only_after_the_warning() {
    let folder = tempfile::tempdir().unwrap();
    let (mut p, _) = viewed(folder.path(), "EX-6200");
    app(&mut p).handout.shower = |file| {
        SHOWN.lock().unwrap().push(file.to_owned());
        match file.exists() {
            true => Ok(()),
            false => Err("It is gone.".into()),
        }
    };
    let image = view(app(&mut p)).unwrap().front().unwrap().1;
    let library = app(&mut p).library().unwrap().clone();
    let file = library.image_file(image).unwrap().path;
    let ask = |p: &mut Program| {
        show_menu_bar(p);
        p.get_by_label("File").click();
        p.run_steps(3);
        p.get_by_label("Show in the Folder\u{2026}").click();
        p.run_steps(3);
        assert!(app(p).handout.asks());
        p.get_by_label_contains("do not change, rename, move or delete");
    };
    ask(&mut p);
    p.get_by_label("Cancel").click();
    p.run_steps(3);
    assert!(!app(&mut p).handout.asks() && SHOWN.lock().unwrap().is_empty());

    show_menu_bar(&mut p);
    ask(&mut p);
    p.get_by_label("Show the Folder").click();
    until(&mut p, "the folder", |_| SHOWN.lock().unwrap().len() == 1);
    assert_eq!(SHOWN.lock().unwrap()[0], file);
    assert_eq!(app(&mut p).trouble, None);

    std::fs::remove_file(&file).unwrap();
    show_menu_bar(&mut p);
    ask(&mut p);
    p.key_press(Key::Enter);
    until(&mut p, "a message", |a| a.trouble.is_some());
    assert_eq!(app(&mut p).trouble.as_deref(), Some("It is gone."));
}
