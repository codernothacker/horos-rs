//! With a clipboard and a file manager of its own: those of the user are not touched.

use super::*;
use crate::tasks::lock;
use crate::testing::make_test_data::handout as data;
use crate::testing::*;
use egui_kittest::kittest::Queryable;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use viewer_engine::Command as Change;
use viewer_roi_tools::Tool;

type Clipboard = Arc<Mutex<Vec<ColorImage>>>;

/// The tilted slices of this patient on the screen, and what is copied.
fn viewed(folder: &Path, patient: &str) -> (Program, Clipboard) {
    let mut p = with_data(folder, data::STUDIES, data::make);
    let clipboard = Clipboard::default();
    let sink = Arc::clone(&clipboard);
    app(&mut p).report = None;
    app(&mut p).handout.copier = Arc::new(move |image| {
        lock(&sink).push(image.clone());
        Ok(())
    });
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
    until(p, "a copy", |a| a.notice.is_some());
    let mut all = std::mem::take(&mut *lock(clipboard));
    assert_eq!(all.len(), 1);
    Copied {
        image: Arc::new(all.remove(0)),
        text: app(p).notice.take().unwrap(),
    }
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

        let id = view(app(&mut p)).unwrap().id;
        app(&mut p).copy_image(id, true);
        let named = copied(&mut p, &clipboard);
        assert!(named.text.starts_with("Copied WITH the name"));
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
    assert_eq!(lock(&clipboard).len(), 0);
    assert!(app(&mut p).features.movie.copied.is_none());

    app(&mut p).view_mut(id).unwrap().rois_mut().set_tool(None);
    p.run_steps(2);
    press_copy(&mut p);
    let with_roi = copied(&mut p, &clipboard);
    let green = with_roi.image.pixels().iter();
    let green = green.filter(|c| c.g() > 200 && c.r() < 60 && c.b() < 60);
    assert!(green.count() > 50, "the ROI is in the picture");
}

#[test]
fn it_says_copied_only_when_the_picture_is_in_the_clipboard() {
    let folder = tempfile::tempdir().unwrap();
    let (mut p, clipboard) = viewed(folder.path(), "EX-6200");
    press_copy(&mut p);
    let first = copied(&mut p, &clipboard);
    app(&mut p).notice = Some(first.text);

    // Another program never lets go of it.
    let tries = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&tries);
    app(&mut p).handout.copier = Arc::new(move |_| {
        count.fetch_add(1, Ordering::Relaxed);
        Err("occupied".into())
    });
    press_copy(&mut p);
    until(&mut p, "a message", |a| a.trouble.is_some());
    let trouble = app(&mut p).trouble.take().unwrap();
    assert!(trouble.starts_with("The image was not copied: another program is using"));
    assert!(trouble.contains("may still hold what was there before"));
    assert_eq!(
        app(&mut p).notice,
        None,
        "nor is the former one still there"
    );
    assert_eq!(tries.load(Ordering::Relaxed), TRIES.len());

    // It lets go after a moment.
    let (sink, left) = (Arc::clone(&clipboard), AtomicUsize::new(2));
    app(&mut p).handout.copier = Arc::new(move |image| {
        let less = |n: usize| n.checked_sub(1);
        if left
            .try_update(Ordering::Relaxed, Ordering::Relaxed, less)
            .is_ok()
        {
            return Err("occupied".into());
        }
        lock(&sink).push(image.clone());
        Ok(())
    });
    press_copy(&mut p);
    let copy = copied(&mut p, &clipboard);
    assert!(copy.text.starts_with("Copied without"));
    assert_eq!(app(&mut p).trouble, None);
}

#[test]
fn of_two_pictures_the_last_one_stays_in_the_clipboard() {
    let tasks = Tasks::new(&egui::Context::default()).unwrap();
    let clipboard = Clipboard::default();
    let (sink, first) = (Arc::clone(&clipboard), AtomicUsize::new(1));
    let mut handout = Handout {
        // The first one has to wait.
        copier: Arc::new(move |image| {
            if first.swap(0, Ordering::Relaxed) == 1 {
                return Err("occupied".into());
            }
            lock(&sink).push(image.clone());
            Ok(())
        }),
        ..Default::default()
    };
    for text in ["one", "two"] {
        let grey = egui::Color32::from_gray(text.len() as u8 + text.as_bytes()[0]);
        handout.copy(Copied {
            image: Arc::new(ColorImage::filled([1, 1], grey)),
            text: text.into(),
        });
    }
    let mut told = Vec::new();
    while told.len() < 2 {
        told.extend(handout.logic(&tasks));
        std::thread::yield_now();
    }
    assert_eq!(told, [Ok("one".into()), Ok("two".into())]);
    let all: Vec<u8> = lock(&clipboard).iter().map(|i| i.pixels()[0].r()).collect();
    assert_eq!(all, [3 + b'o', 3 + b't']);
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
