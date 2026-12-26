//! Filters, subtraction, colours, the order of images and the panels, on the made-up studies
//! of the part "tools" of the flow.

use super::controls::Panel;
use super::flat::Shades;
use super::less::{How, Mode};
use super::order::By;
use super::slab::Slab;
use super::{Content, StudyView};
use crate::app::App;
use crate::print::collect::{Collected, Order, What, collect};
use crate::roi::tests::until_described;
use crate::testing::make_test_data::{mpr, tools as data};
use crate::testing::*;
use dicom_dictionary_std::tags;
use eframe::egui::{Key, Modifiers, PointerButton, Pos2, Rect, vec2};
use egui_kittest::kittest::Queryable;
use std::path::Path;
use std::sync::Arc;
use viewer_dicom_core::DicomFile;
use viewer_engine::{
    CancelToken, Channel, Command, FrameSource, Kernel, Limits, LoadedFrame, Primary, SlabKind,
};
use viewer_roi_tools::Tool;
use viewer_types::{Pixels, Window};

pub(super) fn program(folder: &Path, study: &str, series: &[&str]) -> Program {
    let mut p = with_data(folder, data::STUDIES, data::make);
    app(&mut p).report = None;
    open(&mut p, study);
    let a = app(&mut p);
    let id = view(a).unwrap().id;
    a.set_layout(id, 1, series.len() as u32);
    for (tile, name) in series.iter().enumerate() {
        let of = self::study(&mut p).series_named(name).unwrap();
        app(&mut p).with_view(id, |v, s| v.show_series(tile, of, s));
    }
    study_of(&mut p).activate(0);
    settle(&mut p);
    until(&mut p, "positions", |a: &App| {
        view(a)
            .and_then(StudyView::active)
            .is_some_and(Content::is_placed)
    });
    p
}

pub(super) fn study(p: &mut Program) -> &mut StudyView {
    let a = app(p);
    let id = view(a).unwrap().id;
    a.view_mut(id).unwrap()
}

fn study_of(p: &mut Program) -> &mut StudyView {
    study(p)
}

pub(super) fn active(p: &mut Program) -> &mut Content {
    study(p).active_mut().unwrap()
}

pub(super) fn settle(p: &mut Program) {
    p.run_steps(3);
    until(p, "view", |a: &App| view(a).is_some_and(StudyView::settled));
    p.run_steps(3);
    until(p, "view", |a: &App| view(a).is_some_and(StudyView::settled));
}

pub(super) fn go(p: &mut Program, image: usize) {
    study(p).apply(Command::GoTo(image - 1));
    settle(p);
}

fn values(p: &mut Program) -> Vec<f32> {
    let (_, frame) = active(p).shown().expect("an image");
    match &frame.frame.pixels {
        Pixels::Gray(v) => v.to_vec(),
        Pixels::Rgba8(_) => panic!("grey"),
    }
}

fn colours(p: &mut Program) -> Vec<u8> {
    let (_, frame) = active(p).shown().expect("an image");
    match &frame.frame.pixels {
        Pixels::Rgba8(v) => v.to_vec(),
        Pixels::Gray(_) => panic!("colours"),
    }
}

pub(super) fn written(p: &mut Program, tile: usize) -> Vec<String> {
    let cells = study(p).tiles()[tile].content().unwrap().cells();
    let all = cells.iter().flat_map(|c| &c.written);
    all.map(|(text, _)| text.replace('\u{a0}', " ")).collect()
}

fn says(p: &mut Program, text: &str) {
    let all = written(p, 0);
    assert!(all.iter().any(|t| t.contains(text)), "{text}: {all:?}");
}

/// The instance numbers of the images in their order.
fn instances(p: &mut Program) -> Vec<i32> {
    let entries = active(p).key_images.entries();
    entries.iter().map(|e| e.instance_number.unwrap()).collect()
}

fn instance(p: &mut Program) -> i32 {
    let header = active(p).shown().unwrap().1.header.clone();
    header.file.instance_number.unwrap()
}

/// By hand: the kernel as it is written, and the edge goes on outside.
fn by_hand(image: &[f32], wide: usize, kernel: [[f64; 3]; 3], by: f64) -> Vec<f64> {
    let high = image.len() / wide;
    let at = |x: i64, y: i64| {
        let x = x.clamp(0, wide as i64 - 1) as usize;
        let y = y.clamp(0, high as i64 - 1) as usize;
        f64::from(image[y * wide + x])
    };
    let mut all = Vec::new();
    for y in 0..high as i64 {
        for x in 0..wide as i64 {
            let mut sum = 0.0;
            for (j, row) in kernel.iter().enumerate() {
                for (i, k) in row.iter().enumerate() {
                    sum += k * at(x + i as i64 - 1, y + j as i64 - 1);
                }
            }
            all.push(sum / by);
        }
    }
    all
}

fn same(found: &[f32], wanted: &[f64], close: f64) {
    assert_eq!(found.len(), wanted.len());
    for (i, (f, w)) in found.iter().zip(wanted).enumerate() {
        assert!((f64::from(*f) - w).abs() <= close, "{i}: {f} and {w}");
    }
}

#[test]
fn a_filter_changes_the_values_and_says_so() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path(), "EX-4001", &["Mixed order"]);
    go(&mut p, 3);
    let file = values(&mut p);
    let kernel = Kernel {
        name: "Test".into(),
        size: 3,
        normalization: 9,
        matrix: vec![1, 2, 0, 0, 3, 0, 0, 1, 2],
    };
    let wanted = by_hand(
        &file,
        128,
        [[1.0, 2.0, 0.0], [0.0, 3.0, 0.0], [0.0, 1.0, 2.0]],
        9.0,
    );
    active(&mut p).set_filter(Some(kernel), false);
    settle(&mut p);
    same(&values(&mut p), &wanted, 1e-3);
    says(&mut p, "Filter: Test");
    // Always, also when the annotations are switched off.
    app(&mut p).settings_mut().viewer.annotations = false;
    p.run_steps(2);
    says(&mut p, "Filter: Test");
    app(&mut p).settings_mut().viewer.annotations = true;

    // Both values are under the pointer.
    let image = p.get_by_label("Image 3 of 12").rect();
    p.hover_at(image.center());
    p.run_steps(2);
    let probe = |t: &String| t.contains("HU (Test), before: ");
    assert!(written(&mut p, 0).iter().any(probe));

    // All images have it, or only this one.
    go(&mut p, 5);
    says(&mut p, "Filter: Test");
    let of_five = values(&mut p);
    let kernel = active(&mut p).filter().cloned();
    active(&mut p).set_filter(kernel, true);
    settle(&mut p);
    assert_eq!(values(&mut p), of_five);
    go(&mut p, 3);
    assert_eq!(values(&mut p), file);
    assert!(!written(&mut p, 0).iter().any(|t| t.contains("Filter")));

    // It comes back with the view.
    go(&mut p, 5);
    let saved = study(&mut p).save();
    let text = serde_json::to_string(&saved).unwrap();
    let again: super::SavedView = serde_json::from_str(&text).unwrap();
    assert_eq!(again, saved);
    let told = again.pictures()[0].as_ref().unwrap().changes.clone();
    assert_eq!(told.told().as_deref(), Some("filter"));
}

#[test]
fn the_menu_has_the_filters_of_horos_and_own_ones() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path(), "EX-4001", &["Mixed order"]);
    let file = values(&mut p);
    let own = Kernel {
        name: "My edges".into(),
        size: 3,
        normalization: 0,
        matrix: vec![0, 0, 0, -1, 0, 1, 0, 0, 0],
    };
    app(&mut p).settings_mut().viewer.filters.push(own.clone());
    open_menu(&mut p, "Filters & Series");
    entry_with_menu(&mut p, "Convolution Filters");
    p.run_steps(4);
    for kernel in Kernel::known() {
        assert!(p.query_by_label(&kernel.name).is_some(), "{}", kernel.name);
    }
    p.get_by_label("My edges").click();
    settle(&mut p);
    let edges = [[0.0; 3], [-1.0, 0.0, 1.0], [0.0; 3]];
    same(&values(&mut p), &by_hand(&file, 128, edges, 1.0), 1e-3);
    // The pill has come, and its button ends it.
    p.key_press(Key::Escape);
    p.run_steps(2);
    p.key_press(Key::Escape);
    p.run_steps(2);
    p.get_by_label("No Filter").click();
    settle(&mut p);
    assert_eq!(values(&mut p), file);
}

/// Also with several images in one: the filter comes after the slab.
#[test]
fn rois_measure_the_values_before_a_filter() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path(), "EX-4001", &["Mixed order"]);
    active(&mut p).sort(By::LocationUp);
    settle(&mut p);
    let points = [[30.0, 50.0], [50.0, 70.0]];
    study(&mut p).rois_mut().set_tool(Some(Tool::Oval));
    settle(&mut p);
    until_described(&mut p);
    let rois = study(&mut p).rois_mut();
    rois.draw(0, Tool::Oval, &points, false).unwrap();
    settle(&mut p);
    let label = |p: &mut Program| study(p).rois().labels()[0].lines.clone();
    let before = label(&mut p);
    assert!(before.iter().any(|l| l.contains("Mean")), "{before:?}");
    let laplace = Kernel {
        name: "Second".into(),
        size: 3,
        normalization: 0,
        matrix: vec![0, -1, 0, -1, 4, -1, 0, -1, 0],
    };
    active(&mut p).set_filter(Some(laplace.clone()), false);
    settle(&mut p);
    assert_eq!(label(&mut p), before);
    says(&mut p, "ROIs measure the values before these changes");

    active(&mut p).set_filter(None, false);
    let slab = Slab {
        kind: SlabKind::Max,
        images: 3,
    };
    active(&mut p).set_slab(Some(slab));
    settle(&mut p);
    let thick = values(&mut p);
    let of_slab = label(&mut p);
    active(&mut p).set_filter(Some(laplace), false);
    settle(&mut p);
    let kernel = [[0.0, -1.0, 0.0], [-1.0, 4.0, -1.0], [0.0, -1.0, 0.0]];
    same(&values(&mut p), &by_hand(&thick, 128, kernel, 1.0), 1e-3);
    assert_eq!(label(&mut p), of_slab);
    says(&mut p, ", MIP ");
    says(&mut p, "Filter: Second");
}

#[test]
fn the_vessels_are_left_when_the_mask_is_moved_by_the_known_way() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path(), "EX-4000", &["Contrast run"]);
    go(&mut p, 9);
    // All tools have room, so that nothing is scrolled.
    p.set_size(vec2(1600.0, 1500.0));
    p.run_steps(4);
    open_menu(&mut p, "Filters & Series");
    p.get_by_label_contains("Subtraction").click();
    p.run_steps(4);
    p.get_by_label("Subtract").click();
    p.run_steps(2);
    for _ in 0..2 {
        p.key_press(Key::Escape);
        p.run_steps(2);
    }
    settle(&mut p);
    // The tools open above the dock.
    p.hover_at(Pos2::new(800.0, 1445.0));
    p.run_steps(8);
    // The second image, as in Horos.
    says(&mut p, "Subtraction: less image 2");
    let side = data::SIDE;
    let time = f64::from(9 - (data::MOVED_FROM - 1));
    // Away from the number in the corner and from the edges.
    let vessel = |i: usize| {
        let [x, y] = [i % side, i / side].map(|v| v as f64);
        data::vessels(x - data::MOVED[0], y - data::MOVED[1], time)
    };
    let inner = |i: &usize| {
        let (x, y) = (i % side, i / side);
        (6..side - 6).contains(&x) && (40..side - 6).contains(&y)
    };
    let left_over = |v: &[f32]| {
        let all = (0..side * side)
            .filter(inner)
            .filter(|i| vessel(*i) < 0.002);
        let squares: Vec<f64> = all.map(|i| f64::from(v[i]).powi(2)).collect();
        (squares.iter().sum::<f64>() / squares.len() as f64).sqrt()
    };
    let without = left_over(&values(&mut p));
    assert!(without > 40.0, "{without}");
    p.get_by_label_contains("Find Shift of the Mask").click();
    settle(&mut p);
    let (mask, how) = active(&mut p).subtraction().unwrap();
    assert_eq!(mask, 2);
    for (found, moved) in how.shift.iter().zip(data::MOVED) {
        assert!((found - moved).abs() < 0.1, "{:?}", how.shift);
    }
    let shown = values(&mut p);
    let with = left_over(&shown);
    // The noise of two images with 17 steps is 6.9.
    assert!(with < 9.0, "{with}");
    let mut darkest = 0;
    for i in (0..side * side).filter(inner).filter(|i| vessel(*i) > 0.97) {
        assert!(
            (f64::from(shown[i]) + data::CONTRAST).abs() < 60.0,
            "{}",
            shown[i]
        );
        darkest += 1;
    }
    assert!(darkest > 50);
    says(&mut p, "mask moved +2.4");

    // ROIs measure the image of the file, and MPR and paper do not get the changed one.
    let saved = study(&mut p).save();
    let again: super::SavedView =
        serde_json::from_str(&serde_json::to_string(&saved).unwrap()).unwrap();
    assert_eq!(again, saved);
    let told = again.pictures()[0].as_ref().unwrap().changes.clone();
    assert_eq!(told.told().as_deref(), Some("subtraction"));
    assert!(active(&mut p).planes(None).window.is_none());

    // By hand, a pixel and a tenth of one.
    p.get_by_label("The mask one pixel to the right").click();
    settle(&mut p);
    let moved = active(&mut p).subtraction().unwrap().1.shift;
    assert!((moved[0] - how.shift[0] - 1.0).abs() < 0.01, "{moved:?}");
    p.get_by_label("Subtract").click();
    settle(&mut p);
    assert!(active(&mut p).subtraction().is_none());
    let window = active(&mut p).viewport.windowing().unwrap().window;
    assert_eq!([window.center, window.width], [2100.0, 2200.0]);
}

fn collected(p: &mut Program, what: What) -> Result<Collected, String> {
    let library = app(p).library().unwrap().clone();
    let saved = study(p).save();
    let order = Order {
        study: saved.study().unwrap(),
        shown: Some(saved),
        what,
        every: 1,
        same_part: true,
        shutter: true,
        smooth: true,
        made: None,
    };
    let source = crate::films::source();
    collect(
        &library,
        &source,
        &order,
        None,
        &CancelToken::default(),
        &mut |_, _| {},
    )
}

/// The picture for paper has the pixels, the window and the words of the image on the screen.
fn is_as_on_the_screen(p: &mut Program, picture: &viewer_film::Picture, words: &[&str]) {
    let maker = picture.maker.as_ref().expect("a changed image");
    let made = maker.make(&crate::films::source(), &CancelToken::default());
    let made = made.unwrap();
    assert_eq!(*made.header, *picture.header);
    let windowing = active(p).viewport.windowing();
    let content = active(p);
    let shown = content.shown().unwrap().1;
    let bits = |f: &viewer_engine::LoadedFrame| -> Vec<u32> {
        match &f.frame.pixels {
            Pixels::Gray(v) => v.iter().map(|v| v.to_bits()).collect(),
            Pixels::Rgba8(v) => v.iter().map(|v| u32::from(*v)).collect(),
        }
    };
    assert!(bits(&made) == bits(shown), "{words:?}");
    assert_eq!(made.header.done_to_it(), shown.header.done_to_it());
    let viewport = picture
        .viewport
        .showing(0, viewer_engine::ImageInfo::of(&made));
    assert_eq!(viewport.windowing(), windowing, "{words:?}");
    let said = made.header.done_to_it().join(" / ");
    for word in words {
        assert!(said.contains(word), "{word} in {said}");
    }
}

/// Paper has the changed image as it is on the screen, and its words.
#[test]
fn paper_has_the_changes_and_the_order_of_the_screen() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path(), "EX-4001", &["Mixed order"]);
    active(&mut p).sort(By::LocationDown);
    settle(&mut p);
    go(&mut p, 2);
    let wanted = instance(&mut p);
    let order_shown = instances(&mut p);
    let one = collected(&mut p, What::Image).unwrap();
    let numbers = |c: &Collected| -> Vec<i32> {
        let all = c.pictures.iter();
        all.map(|i| i.header.file.instance_number.unwrap())
            .collect()
    };
    assert_eq!(numbers(&one), [wanted]);
    assert!(one.pictures[0].maker.is_none());
    let row = active(&mut p).row.id;
    let all = collected(&mut p, What::Series(row)).unwrap();
    assert_eq!(numbers(&all), order_shown);

    let id = study(&mut p).id;
    active(&mut p).set_filter(Some(Kernel::sharpen()), false);
    settle(&mut p);
    study(&mut p).apply(Command::DragWindow { dx: 25.0, dy: 7.0 });
    let one = collected(&mut p, What::Image).unwrap();
    is_as_on_the_screen(&mut p, &one.pictures[0], &["Filter: "]);
    let all = collected(&mut p, What::Series(row)).unwrap();
    assert_eq!(numbers(&all), order_shown);
    is_as_on_the_screen(&mut p, &all.pictures[1], &["Filter: "]);
    let noted = |c: &Collected| c.notes.iter().any(|n| n.contains("filter"));
    assert!(noted(&all), "{:?}", all.notes);

    app(&mut p).with_view(id, |v, s| v.subtract_with(Some(3), s.loader));
    settle(&mut p);
    let mut how = active(&mut p).subtraction().unwrap().1;
    how.shift = [1.25, -2.0];
    active(&mut p).set_subtraction(how);
    settle(&mut p);
    let one = collected(&mut p, What::Image).unwrap();
    let words = ["less image 4", "+1.25 right, -2.00 down", "Filter: "];
    is_as_on_the_screen(&mut p, &one.pictures[0], &words);

    active(&mut p).set_colour(Some(Channel::Green));
    active(&mut p).set_filter(None, false);
    settle(&mut p);
    let one = collected(&mut p, What::Image).unwrap();
    is_as_on_the_screen(&mut p, &one.pictures[0], &["Converted to RGB"]);

    app(&mut p).with_view(id, |v, s| v.subtract_with(None, s.loader));
    active(&mut p).set_colour(None);
    let slab = Slab {
        kind: SlabKind::Max,
        images: 3,
    };
    active(&mut p).set_slab(Some(slab));
    settle(&mut p);
    let one = collected(&mut p, What::Image).unwrap();
    is_as_on_the_screen(&mut p, &one.pictures[0], &["MIP of 3 images"]);
    let all = collected(&mut p, What::Series(row)).unwrap();
    assert!(all.pictures[1].maker.is_none());
    assert!(all.notes.iter().any(|n| n.contains("not the thick slab")));
}

#[test]
fn paper_has_a_flattened_fusion() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path(), "EX-3001", &["CT"]);
    let pet = study(&mut p).series_named("PET").unwrap();
    let id = study(&mut p).id;
    app(&mut p).with_view(id, |v, s| v.fuse(0, pet, s));
    settle(&mut p);
    go(&mut p, 30);
    let why = collected(&mut p, What::Image).unwrap_err();
    assert!(why.contains("Flatten Fused Image"), "{why}");
    active(&mut p).set_flat(true);
    settle(&mut p);
    let one = collected(&mut p, What::Image).unwrap();
    is_as_on_the_screen(
        &mut p,
        &one.pictures[0],
        &["Flattened: PT PET is in the pixels"],
    );
}

/// Saves the active image or series, and gives the images of the new one as our reader has
/// them, with a text of each file.
pub(super) fn saved(p: &mut Program, all: bool) -> (String, Vec<(LoadedFrame, DicomFile)>) {
    let before: Vec<_> = study(p).series_rows().iter().map(|r| r.id).collect();
    let id = study(p).id;
    app(p).with_view(id, |v, s| v.save_changed(all, s));
    until(p, "an answer", |a| view(a).unwrap().saving().said.is_some());
    study(p).saving().said.clone().unwrap().unwrap();
    until(p, "a derived series", |a| {
        view(a).unwrap().series_rows().len() > before.len()
    });
    // The images are opened again then, and until that is done nothing can be changed.
    settle(p);
    let rows = study(p).series_rows().to_vec();
    let row = rows.into_iter().find(|r| !before.contains(&r.id)).unwrap();
    let library = app(p).library().unwrap().clone();
    if let Ok(to) = std::env::var("KEEP_DERIVED") {
        // For a look at them, and at what they were made of, with another program.
        for id in before.iter().chain([&row.id]) {
            let to = Path::new(&to).join(study(p).study.0.to_string());
            let to = to.join(format!("{}-{}", row.id.0, id.0));
            std::fs::create_dir_all(&to).unwrap();
            for file in library.series_files(*id).unwrap() {
                std::fs::copy(&file.path, to.join(file.path.file_name().unwrap())).unwrap();
            }
        }
    }
    let source = viewer_engine::DicomSource::default();
    let entries = library.frame_entries(row.id).unwrap();
    let read = entries.into_iter().map(|e| {
        let loaded = source.decode(&e.source, &CancelToken::default()).unwrap();
        let file = DicomFile::open(&e.source.path).unwrap();
        crate::volume3d::save::is_complete(&file);
        (loaded, file)
    });
    (row.description, read.collect())
}

pub(super) fn text(file: &DicomFile, tag: dicom_core::Tag) -> String {
    let element = file.data_set().get(tag).unwrap();
    element.to_str().unwrap().trim().to_string()
}

fn made_of(file: &DicomFile) -> usize {
    let element = file.data_set().get(tags::SOURCE_IMAGE_SEQUENCE).unwrap();
    element.items().unwrap().len()
}

fn grey(frame: &LoadedFrame) -> Vec<f32> {
    match &frame.frame.pixels {
        Pixels::Gray(v) => v.to_vec(),
        Pixels::Rgba8(_) => panic!("grey"),
    }
}

/// Values worked out here from those of the files, and not read from the screen.
#[test]
fn a_changed_series_is_saved_with_its_values_and_places() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path(), "EX-4001", &["Mixed order"]);
    active(&mut p).sort(By::LocationUp);
    settle(&mut p);
    let mut files = Vec::new();
    for i in 1..=data::SLICES as usize {
        go(&mut p, i);
        files.push(values(&mut p));
    }
    let id = study(&mut p).id;
    app(&mut p).with_view(id, |v, s| v.subtract_with(Some(4), s.loader));
    active(&mut p).move_to([10.0, 0.0, -2.5]);
    settle(&mut p);
    let window = active(&mut p).viewport.windowing().unwrap().window;
    let (name, images) = saved(&mut p, true);
    assert!(name.contains("less image 5"), "{name}");
    assert!(
        name.contains("not for diagnostic use") && name.contains("CT Mi"),
        "{name}"
    );
    assert_eq!(images.len(), files.len());
    let mut uids = std::collections::HashSet::new();
    for (i, (image, file)) in images.iter().enumerate() {
        let wanted: Vec<f32> = files[i].iter().zip(&files[4]).map(|(a, b)| a - b).collect();
        assert!(grey(image) == wanted, "{i}");
        let plane = image.header.geometry.unwrap();
        let z = i as f64 * data::APART;
        assert_eq!(plane.origin, [-85.25, -95.25, z - 2.5]);
        assert_eq!([plane.col_spacing, plane.row_spacing], [1.5; 2]);
        assert_eq!(image.header.unit, viewer_engine::PixelUnit::Hounsfield);
        let given = image.frame.default_window.unwrap();
        assert!(
            (given.width - window.width).abs() < 1e-3,
            "{given:?} {window:?}"
        );
        assert!(text(file, tags::IMAGE_TYPE).starts_with("DERIVED"));
        let words = text(file, tags::DERIVATION_DESCRIPTION);
        for word in [
            "Not for diagnostic use",
            "Subtraction: less image 5",
            "moved by hand",
        ] {
            assert!(words.contains(word), "{words}");
        }
        assert_eq!(made_of(file), 2);
        assert!(uids.insert(text(file, tags::SOP_INSTANCE_UID)));
    }
    // The files that it was made of are as they were.
    app(&mut p).with_view(id, |v, s| v.subtract_with(None, s.loader));
    active(&mut p).move_to([0.0; 3]);
    go(&mut p, 3);
    assert_eq!(values(&mut p), files[2]);

    // A thick slab is between its first and last image, and as thick as both and the way.
    let slab = Slab {
        kind: SlabKind::Mean,
        images: 3,
    };
    active(&mut p).set_slab(Some(slab));
    settle(&mut p);
    let (name, images) = saved(&mut p, false);
    assert!(name.starts_with("Mean of 3"), "{name}");
    let [(image, file)] = images.as_slice() else {
        panic!("{}", images.len())
    };
    let mean = (0..files[0].len()).map(|i| {
        let all = [2, 3, 4].map(|n: usize| f64::from(files[n][i]));
        all.iter().sum::<f64>() / 3.0
    });
    // Thirds are rounded to steps.
    let step: f64 = text(file, tags::RESCALE_SLOPE).parse().unwrap();
    assert!(step <= 0.05, "{step}");
    same(&grey(image), &mean.collect::<Vec<_>>(), step * 0.51);
    assert_eq!(image.header.geometry.unwrap().origin[2], 3.0 * data::APART);
    assert_eq!(image.header.slice_thickness, Some(3.0 * data::APART));
    assert_eq!(made_of(file), 3);
}

/// The same two series, multiplied and as colours of one image.
#[test]
fn two_series_are_multiplied_or_become_colours_of_one_image() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path(), "EX-4002", &["With contrast"]);
    let id = study(&mut p).id;
    go(&mut p, 10);
    let file = values(&mut p);
    let window = Window {
        center: 100.0,
        width: 400.0,
    };
    active(&mut p).apply(Command::SetWindowValues(window));
    let join = |p: &mut Program, mode: Mode| {
        let of = study(p).series_named("Without contrast").unwrap();
        app(p).with_view(id, |v, s| v.join_series(of, mode, s));
        settle(p);
    };
    join(&mut p, Mode::Less);
    let less = values(&mut p);

    join(&mut p, Mode::Times);
    says(&mut p, "Multiplied by CT Without contrast");
    let all = written(&mut p, 0);
    assert!(!all.iter().any(|t| t.contains("WL: ")), "{all:?}");
    // The button is called after what is on.
    p.run_steps(3);
    p.get_by_label_contains("Multiplied: tools");
    let product = values(&mut p);
    let mut seen = 0;
    for ((product, image), less) in product.iter().zip(&file).zip(&less) {
        if less.is_finite() {
            let wanted = image * (image - less);
            assert!(
                (product - wanted).abs() <= wanted.abs() * 1e-5,
                "{product} {wanted}"
            );
            seen += 1;
        }
    }
    assert!(seen > 1000);
    let header = Arc::clone(&active(&mut p).shown().unwrap().1.header);
    assert_eq!(header.unit, viewer_engine::PixelUnit::Unspecified);

    // With the window that the image had before, not with that of the product.
    let theirs = Window {
        center: 0.0,
        width: 2000.0,
    };
    study(&mut p)
        .over_in(0, |over| over.look.as_mut().unwrap().window = theirs)
        .unwrap();
    join(&mut p, Mode::Colour(Primary::Red, None));
    says(&mut p, "CT Without contrast in red");
    p.run_steps(3);
    p.get_by_label_contains("In red: tools");
    // The window of a CT is a LINEAR one: 100 and 400 is from -100 to 299, both included.
    let exact = Window {
        center: 99.5,
        width: 399.0,
    };
    says(&mut p, "The image in the other colours, WL: 100 WW: 399");
    let light = |v: f32, w: Window| {
        let part = (f64::from(v) - w.center) / w.width + 0.5;
        (part.clamp(0.0, 1.0) * 255.0).round() as i32
    };
    let colours = |p: &mut Program| {
        let frame = &active(p).shown().unwrap().1.frame;
        let Pixels::Rgba8(all) = &frame.pixels else {
            panic!("the image is grey")
        };
        all.as_chunks::<4>().0.to_vec()
    };
    let red = colours(&mut p);
    for ((pixel, image), less) in red.iter().zip(&file).zip(&less) {
        let grey = light(*image, exact);
        assert_eq!([pixel[1], pixel[2]].map(i32::from), [grey; 2]);
        if less.is_finite() {
            let other = light(image - less, theirs);
            assert!((i32::from(pixel[0]) - other).abs() <= 1);
        }
    }
    join(&mut p, Mode::Colour(Primary::Blue, None));
    let blue = colours(&mut p);
    assert!(blue.iter().zip(&red).all(|(b, r)| b[2] == r[0]));

    // It comes back with the view, and paper has the same.
    let saved_view = study(&mut p).save();
    let written = serde_json::to_string(&saved_view).unwrap();
    let again: super::SavedView = serde_json::from_str(&written).unwrap();
    // The values of the other series are read again.
    assert_eq!(serde_json::to_string(&again).unwrap(), written);
    let changes = again.pictures()[0].as_ref().unwrap().changes.clone();
    assert_eq!(changes.told().as_deref(), Some("a series as a colour"));
    let one = collected(&mut p, What::Image).unwrap();
    is_as_on_the_screen(&mut p, &one.pictures[0], &["in blue"]);

    // The series ends it, and the values and the window are those of the file.
    app(&mut p).with_view(id, |v, _| v.end_fusion(0));
    settle(&mut p);
    assert_eq!(values(&mut p), file);
    let now = active(&mut p).viewport.windowing().unwrap().window;
    assert_eq!(now, window);
}

/// CT with contrast, less one without, after the patient has moved.
#[test]
fn one_series_is_taken_off_another_one_at_the_same_place() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path(), "EX-4002", &["With contrast"]);
    let id = study(&mut p).id;
    let subtract = |p: &mut Program, name: &str| {
        let of = study(p).series_named(name).unwrap();
        app(p).with_view(id, |v, s| v.subtract_series(of, s));
        settle(p);
    };
    go(&mut p, 10);
    let own = active(&mut p).viewport.windowing();
    let file = values(&mut p);
    subtract(&mut p, "Without contrast");
    says(&mut p, "Subtraction: less CT Without contrast");
    // Bone beside bone, as long as the way of the patient is not known.
    let worst = |v: &[f32]| v.iter().fold(0.0_f32, |a, b| a.max(b.abs()));
    assert!(worst(&values(&mut p)) > 800.0);
    study(&mut p)
        .over_in(0, |over| over.moved = data::STEPPED)
        .unwrap();
    settle(&mut p);
    says(&mut p, "moved by hand X +3.00, Y -2.00, Z +4.00 mm");
    let [wide, high] = data::LEGS;
    let place = |i: usize| {
        let [x, y] = [(i % wide) as f64, (i / wide) as f64];
        let [x, y] = [x - wide as f64 / 2.0, y - high as f64 / 2.0];
        [x - data::STEPPED[0], y - data::STEPPED[1]]
    };
    // The other one ends three columns after the edge of this one, and two rows before.
    let covered = |i: usize| i % wide >= 3 && i / wide < high - 2;
    let difference = values(&mut p);
    let mut arteries = 0;
    for (i, v) in difference.iter().enumerate() {
        let [x, y] = place(i);
        let artery = data::is_artery(x, y);
        arteries += u32::from(artery);
        match covered(i) {
            true => assert_eq!(*v, if artery { 290.0 } else { 0.0 }, "{i}"),
            false => assert!(v.is_nan(), "{i}: {v}"),
        }
    }
    assert!(arteries > 40);

    // With the limits of Horos: soft tissue 50 and less, and all the rest is air.
    let limits = Limits {
        bone: Some(Limits::BONE),
        ..Limits::default()
    };
    let how = How {
        limits: Some(limits),
        ..How::default()
    };
    active(&mut p).set_less(Some(how));
    settle(&mut p);
    says(&mut p, "Only between limits: image 10 to 500");
    let z = 9.0 * 2.0 - data::STEPPED[2];
    for (i, v) in values(&mut p)
        .iter()
        .enumerate()
        .filter(|(i, _)| covered(*i))
    {
        let [x, y] = place(i);
        let without = data::leg(x, y, z);
        let wanted = match () {
            _ if data::is_artery(x, y) && (-30.0..=100.0).contains(&without) => 290.0,
            _ if without > 200.0 => without + 500.0,
            _ => -1000.0,
        };
        assert_eq!(f64::from(*v), wanted, "{i}");
    }

    // It comes back with the view.
    let saved_view = study(&mut p).save();
    let written = serde_json::to_string(&saved_view).unwrap();
    let again: super::SavedView = serde_json::from_str(&written).unwrap();
    let changes = again.pictures()[0].as_ref().unwrap().changes.clone();
    assert_eq!(changes.told().as_deref(), Some("subtraction of a series"));
    let one = collected(&mut p, What::Image).unwrap();
    is_as_on_the_screen(&mut p, &one.pictures[0], &["less CT Without contrast"]);

    // As a series: the first two images lie before the other one.
    active(&mut p).set_less(Some(How::default()));
    settle(&mut p);
    let (name, images) = saved(&mut p, true);
    assert!(name.starts_with("less CT Without"), "{name}");
    let said = study(&mut p).saving().said.clone().unwrap().unwrap();
    assert!(said.contains("2 images are left out"), "{said}");
    assert_eq!(images.len(), 18);
    for (i, (image, file)) in images.iter().enumerate() {
        let z = (i as f64 + 2.0) * 2.0;
        assert_eq!(image.header.geometry.unwrap().origin, [-64.0, -48.0, z]);
        // One slice of each.
        assert_eq!(made_of(file), 2, "{i}");
        for (n, v) in grey(image).iter().enumerate().filter(|(n, _)| covered(*n)) {
            let [x, y] = place(n);
            assert_eq!(*v, if data::is_artery(x, y) { 290.0 } else { 0.0 });
        }
    }

    // MPR takes the new series.
    let row = study(&mut p).series_rows().to_vec();
    let row = row.iter().find(|r| r.description == name).unwrap();
    let library = app(&mut p).library().unwrap().clone();
    let frames = library.frame_entries(row.id).unwrap();
    let headers: Vec<_> = frames
        .iter()
        .map(|e| {
            let source = viewer_engine::DicomSource::default();
            std::sync::Arc::new(source.header(&e.source).unwrap())
        })
        .collect();
    let all: Vec<usize> = (0..headers.len()).collect();
    let plan = viewer_mpr::StackPlan::new(&headers, &all, &viewer_mpr::BuildOptions::default());
    assert_eq!(plan.unwrap().grid().dims(), [128, 96, 18]);

    // And back to the image of the file.
    study(&mut p).end_fusion(0);
    settle(&mut p);
    assert_eq!(values(&mut p), file);
    assert_eq!(active(&mut p).viewport.windowing(), own);
    // What does not fit is refused, and says why.
    let refused = |p: &mut Program| match active(p).state() {
        crate::viewer::State::Failed(why) => why,
        state => panic!("{state:?}"),
    };
    subtract(&mut p, "Thick slices");
    let why = refused(&mut p);
    assert!(
        why.contains("distances between slices differ: 2.00 and 5.00 mm"),
        "{why}"
    );
    let why = {
        active(&mut p);
        subtract(&mut p, "Other frame");
        refused(&mut p)
    };
    assert!(!why.is_empty());
    study(&mut p).accept_fusion(0);
    settle(&mut p);
    says(&mut p, "Subtracted by user choice");
}

#[test]
fn sorting_and_flipping_keep_everything_on_its_image() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path(), "EX-4001", &["Mixed order", "Across"]);
    let by_number: Vec<i32> = (1..=data::SLICES as i32).collect();
    let mut by_place = by_number.clone();
    by_place.sort_by_key(|i| data::place(*i as u32));
    active(&mut p).sort(By::InstanceUp);
    settle(&mut p);
    assert_eq!(instances(&mut p), by_number);

    // A key image and a ROI on the image with the number 7.
    go(&mut p, 7);
    let a = app(&mut p);
    let id = view(a).unwrap().id;
    a.with_view(id, |v, s| v.toggle_key(s));
    until(&mut p, "the mark", |a| {
        view(a).unwrap().active().unwrap().is_key()
    });
    let points = [[30.0, 50.0], [50.0, 70.0]];
    study(&mut p).rois_mut().set_tool(Some(Tool::Oval));
    settle(&mut p);
    until_described(&mut p);
    let rois = study(&mut p).rois_mut();
    rois.draw(0, Tool::Oval, &points, false).unwrap();
    study(&mut p).rois_mut().set_tool(None);
    settle(&mut p);

    for (by, wanted) in [
        (By::LocationUp, by_place.clone()),
        (By::LocationDown, by_place.iter().rev().copied().collect()),
        (By::InstanceDown, by_number.iter().rev().copied().collect()),
        (By::LocationUp, by_place.clone()),
    ] {
        active(&mut p).sort(by);
        settle(&mut p);
        assert_eq!(instances(&mut p), wanted, "{by:?}");
        // At the first image, as in Horos.
        assert_eq!(instance(&mut p), wanted[0], "{by:?}");
        says(&mut p, &format!("Sorted by {}", by.name()));
        let place = wanted.iter().position(|i| *i == 7).unwrap();
        go(&mut p, place + 1);
        assert_eq!(instance(&mut p), 7);
        assert!(active(&mut p).is_key());
        assert_eq!(study(&mut p).rois().on_image(0).len(), 1);
        go(&mut p, (place + 1) % 12 + 1);
        assert!(!active(&mut p).is_key());
        assert!(study(&mut p).rois().on_image(0).is_empty());
        // The line on the other view is where the image is.
        let z = f64::from(data::place(instance(&mut p) as u32)) * data::APART;
        let lines = study(&mut p).tiles()[1]
            .content()
            .unwrap()
            .marks
            .lines
            .clone();
        assert!(!lines.is_empty());
        let current = lines.iter().find(|l| l.2).unwrap();
        let row = current.1.from[1];
        assert!((94.0 - row * 1.5 - z).abs() < 0.01, "{row} for {z}");
    }

    // The image stays when the series is flipped, and so does what is on the other view.
    go(&mut p, 4);
    let now = instance(&mut p);
    let a = app(&mut p);
    a.with_view(id, |v, s| v.active_mut().unwrap().flip_series(s.loader));
    settle(&mut p);
    assert_eq!(instance(&mut p), now);
    assert_eq!(active(&mut p).viewport.state().frame, 12 - 4);
    let flipped: Vec<i32> = by_place.iter().rev().copied().collect();
    assert_eq!(instances(&mut p), flipped);
    says(&mut p, "flipped");
    // And with the view it comes back.
    let saved = study(&mut p).save();
    let again: super::SavedView =
        serde_json::from_str(&serde_json::to_string(&saved).unwrap()).unwrap();
    assert_eq!(again, saved);
    let order = again.pictures()[0].as_ref().unwrap().order.clone().unwrap();
    let mut entries = active(&mut p).key_images.entries();
    entries.sort_by_key(|e| e.image.0);
    order.arrange(&mut entries);
    let found: Vec<i32> = entries.iter().map(|e| e.instance_number.unwrap()).collect();
    assert_eq!(found, flipped);
}

/// Two views of the same slices in different orders show the same place.
#[test]
fn linked_scrolling_follows_the_place_and_not_the_number() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path(), "EX-4001", &["Mixed order", "Mixed order"]);
    active(&mut p).sort(By::LocationUp);
    settle(&mut p);
    study(&mut p).activate(1);
    active(&mut p).sort(By::LocationDown);
    settle(&mut p);
    study(&mut p).activate(0);
    let numbers = |p: &mut Program| {
        let of = |t: &super::Tile| {
            let header = t.content().unwrap().shown().unwrap().1.header.clone();
            header.file.instance_number
        };
        study(p).tiles().iter().map(of).collect::<Vec<_>>()
    };
    for image in [3, 8, 11] {
        go(&mut p, image);
        let now = numbers(&mut p);
        assert_eq!(now[0], now[1], "{image}");
    }
    let image = p.get_all_by_label_contains("of 12").next().unwrap().rect();
    p.hover_at(image.center());
    wheel(&mut p, -1.0, Modifiers::NONE);
    settle(&mut p);
    let now = numbers(&mut p);
    assert_eq!(now[0], now[1]);

    // With one of them moved by hand, the other shows the image at the new place.
    study(&mut p).activate(0);
    go(&mut p, 4);
    active(&mut p).move_to([0.0, 0.0, 2.0 * data::APART]);
    settle(&mut p);
    says(&mut p, "Position moved by hand");
    let other = study(&mut p).tiles()[1].content().unwrap();
    let z = other.header().unwrap().geometry.unwrap().origin[2];
    assert!((z - 5.0 * data::APART).abs() < 1e-6, "{z}");
}

/// A slab with the order of before has the same images after a flip.
#[test]
fn a_slab_stays_the_same_when_the_series_is_flipped() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path(), "EX-4001", &["Mixed order"]);
    active(&mut p).sort(By::LocationUp);
    settle(&mut p);
    go(&mut p, 4);
    let slab = Slab {
        kind: SlabKind::Mean,
        images: 3,
    };
    active(&mut p).set_slab(Some(slab));
    settle(&mut p);
    let before = values(&mut p);
    let id = study(&mut p).id;
    let flip = |v: &mut StudyView, s: crate::tasks::Services| {
        v.active_mut().unwrap().flip_series(s.loader);
    };
    app(&mut p).with_view(id, flip);
    settle(&mut p);
    let after: Vec<f64> = values(&mut p).iter().map(|v| f64::from(*v)).collect();
    same(&before, &after, 1e-3);
}

#[test]
fn colours_become_grey_and_come_back() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path(), "EX-4001", &["Colours"]);
    // In the middle of the large square.
    let at = 50 * 120 + 40;
    assert_eq!(colours(&mut p)[at * 4..at * 4 + 3], data::COLOUR);
    let [r, g, b] = data::COLOUR.map(f32::from);
    for (channel, wanted) in [
        (Channel::Red, r),
        (Channel::Green, g),
        (Channel::Blue, b),
        (Channel::All, (r + g + b) / 3.0),
    ] {
        active(&mut p).set_gray(Some(channel));
        settle(&mut p);
        let found = values(&mut p)[at];
        assert!((found - wanted).abs() < 1e-3, "{channel:?}: {found}");
        says(&mut p, "Converted to BW");
    }
    active(&mut p).set_gray(None);
    settle(&mut p);
    assert_eq!(colours(&mut p)[at * 4..at * 4 + 3], data::COLOUR);
    assert!(!written(&mut p, 0).iter().any(|t| t.contains("Converted")));
}

/// Values become colours with the window that is on the screen.
#[test]
fn grey_becomes_a_colour_with_the_window() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path(), "EX-4001", &["Mixed order"]);
    let window = viewer_types::Window {
        center: 100.0,
        width: 400.0,
    };
    study(&mut p).apply(Command::SetWindowValues(window));
    settle(&mut p);
    // Between the ball and the step: 40 HU.
    let at = 63 * 128 + 65;
    assert_eq!(values(&mut p)[at], 40.0);
    active(&mut p).set_colour(Some(Channel::Red));
    settle(&mut p);
    // DICOM PS3.3 C.11.2.1.2: ((40 - 99.5) / 399 + 0.5) * 255.
    let red = f64::from(colours(&mut p)[at * 4]);
    assert!(
        (red - ((40.0 - 99.5) / 399.0 + 0.5) * 255.0).abs() <= 1.0,
        "{red}"
    );
    assert_eq!(colours(&mut p)[at * 4 + 1..at * 4 + 4], [0, 0, 255]);
    says(&mut p, "Converted to RGB: red only");
}

#[test]
fn the_table_of_the_file_can_be_left_out() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path(), "EX-4001", &["With a table"]);
    let lut = |p: &mut Program| active(p).shown().unwrap().1.frame.voi_lut.is_some();
    assert!(lut(&mut p));
    choose(&mut p, "Filters & Series", "Use VOI LUT");
    settle(&mut p);
    assert!(!lut(&mut p));
    assert!(!app(&mut p).settings_mut().viewer.use_voi_lut);
    says(&mut p, "The VOI LUT of the file is not used");
    let window = active(&mut p).viewport.windowing().unwrap().window;
    assert_eq!([window.center, window.width], [128.0, 256.0]);
    p.key_press(Key::Escape);
    p.run_steps(2);
    app(&mut p).settings_mut().viewer.use_voi_lut = true;
    settle(&mut p);
    assert!(lut(&mut p));
}

#[test]
fn a_pet_changes_between_suv_and_the_unit_of_its_file() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path(), "EX-3001", &["PET"]);
    let factor = |p: &mut Program| active(p).header().unwrap().suv_factor;
    assert!((factor(&mut p).unwrap() - mpr::SUV_FACTOR).abs() < 1e-6);
    choose(&mut p, "Filters & Series", "Convert from/to SUV");
    settle(&mut p);
    assert_eq!(factor(&mut p), None);
    says(&mut p, "Not in SUV");
    let image = p.get_by_label_contains("of 36").rect();
    p.key_press(Key::Escape);
    p.run_steps(2);
    p.hover_at(image.center());
    p.run_steps(2);
    let all = written(&mut p, 0);
    assert!(!all.iter().any(|t| t.contains("SUVbw")), "{all:?}");
}

/// Its pixels are those that were on the screen.
#[test]
fn a_flattened_fusion_has_the_colours_of_the_fusion() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path(), "EX-3001", &["CT"]);
    let pet = study(&mut p).series_named("PET").unwrap();
    let id = study(&mut p).id;
    app(&mut p).with_view(id, |v, s| v.fuse(0, pet, s));
    settle(&mut p);
    until(&mut p, "fusion", |a| {
        let content = view(a).unwrap().active().unwrap();
        content.cells()[0].slice().is_some() && content.settled()
    });
    let plane = active(&mut p).header().unwrap().geometry.unwrap();
    let at = plane.origin[2];
    let near = (mpr::HOT[2] - at) / 2.0;
    study(&mut p).apply(Command::GoTo(near.round() as usize));
    settle(&mut p);
    let window = viewer_types::Window {
        center: 500.0,
        width: 2000.0,
    };
    study(&mut p).apply(Command::SetWindowValues(window));
    settle(&mut p);
    let content = active(&mut p);
    let alone = Shades::of(&content.viewport)
        .draw(content.shown().unwrap().1)
        .unwrap();
    active(&mut p).set_flat(true);
    settle(&mut p);
    says(&mut p, "Flattened: ");
    let made = colours(&mut p);
    // SUV 8 is above the window, where the table is white and covers all. In the rest of the
    // body it is 0.7 of 6, so little of the CT is covered by a dark colour.
    let plane = active(&mut p).header().unwrap().geometry.unwrap();
    let at = |point: [f64; 3]| {
        let (x, y, _) = plane.patient_to_pixel(point);
        (y.round() as usize * 100 + x.round() as usize) * 4
    };
    let hot = at(mpr::HOT);
    assert_eq!(made[hot..hot + 3], [255; 3]);
    assert!(alone[hot] < 250, "{}", alone[hot]);
    let body = at([20.0, 25.0, mpr::HOT[2]]);
    let [before, after] = [&alone, &made].map(|v| f64::from(v[body]));
    let part = 1.0 - 0.7 / 6.0;
    assert!(before > 50.0 && after < before, "{before} {after}");
    assert!(after >= (before * part).floor(), "{before} {after}");
    // Far from the body there is nothing.
    let grey = made[..3].to_vec();
    assert!(grey.iter().all(|v| *v < 20), "{grey:?}");
    // In a file it has the same colours at the same place, and names what it was made of.
    let (name, images) = saved(&mut p, false);
    assert!(name.starts_with("flattened: CT"), "{name}");
    let [(image, file)] = images.as_slice() else {
        panic!("{}", images.len())
    };
    let Pixels::Rgba8(stored) = &image.frame.pixels else {
        panic!("colours")
    };
    assert!(stored[..] == made[..]);
    assert_eq!(text(file, tags::PHOTOMETRIC_INTERPRETATION), "RGB");
    let words = text(file, tags::DERIVATION_DESCRIPTION);
    assert!(words.contains("Flattened: PT PET"), "{words}");
    assert!(made_of(file) >= 2);
    assert_eq!(image.header.geometry.unwrap().origin, plane.origin);
    // And back.
    active(&mut p).set_flat(false);
    settle(&mut p);
    values(&mut p);
}

/// The window that a series began with, and not that of the image on the screen, comes back
/// when a change is taken back on another image.
#[test]
fn the_window_of_before_comes_back_on_every_image() {
    type Switch = fn(&mut Program, bool);
    let there_and_back = |p: &mut Program, image: usize, what: &str, switch: Switch| {
        go(p, 1);
        let before = active(p).viewport.windowing().unwrap();
        let state = active(p).viewport.state().window;
        go(p, image);
        // Otherwise this test would say nothing.
        let own = viewer_engine::ImageInfo::of(active(p).shown().unwrap().1);
        let mut alone = viewer_engine::Viewport::new(1, [100.0; 2]);
        alone.set_image(own);
        assert_ne!(alone.windowing(), Some(before), "{what}");
        for _ in 0..2 {
            switch(p, true);
            settle(p);
            assert!(active(p).is_changed(), "{what}");
            switch(p, false);
            settle(p);
            assert_eq!(active(p).viewport.windowing(), Some(before), "{what}");
            assert_eq!(active(p).viewport.state().window, state, "{what}");
        }
    };
    let subtract: Switch = |p, on| {
        let id = study(p).id;
        app(p).with_view(id, |v, s| v.subtract_with(on.then_some(1), s.loader));
    };
    let tint: Switch = |p, on| active(p).set_colour(on.then_some(Channel::Red));
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path(), "EX-3001", &["CT"]);
    there_and_back(&mut p, 30, "subtraction", subtract);
    there_and_back(&mut p, 30, "tint", tint);

    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path(), "EX-3001", &["PET"]);
    // The values stay the same, so the picture does, too.
    go(&mut p, 1);
    study(&mut p).apply(Command::DragWindow { dx: 30.0, dy: 9.0 });
    let chosen = active(&mut p).viewport.windowing();
    go(&mut p, 9);
    active(&mut p).in_file_unit(true);
    settle(&mut p);
    assert_eq!(active(&mut p).viewport.windowing(), chosen);
    active(&mut p).in_file_unit(false);
    settle(&mut p);
    assert_eq!(active(&mut p).viewport.windowing(), chosen);

    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path(), "EX-3001", &["CT"]);
    let pet = study(&mut p).series_named("PET").unwrap();
    let id = study(&mut p).id;
    app(&mut p).with_view(id, |v, s| v.fuse(0, pet, s));
    settle(&mut p);
    until(&mut p, "fusion", |a| {
        let content = view(a).unwrap().active().unwrap();
        content.cells()[0].slice().is_some() && content.settled()
    });
    there_and_back(&mut p, 30, "flattened", |p, on| active(p).set_flat(on));
}

#[test]
fn the_navigator_goes_to_the_image_that_is_clicked() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path(), "EX-4001", &["Mixed order"]);
    p.set_size(vec2(1600.0, 940.0));
    p.run_steps(4);
    choose(&mut p, "Filters & Series", "Navigator Panel");
    p.key_press(Key::Escape);
    settle(&mut p);
    p.get_by_label("Go to image 9").click();
    settle(&mut p);
    assert_eq!(active(&mut p).viewport.state().frame, 8);
    choose(&mut p, "Filters & Series", "Navigator Panel");
    p.key_press(Key::Escape);
    settle(&mut p);
    assert!(p.query_by_label("Go to image 9").is_none());
}

pub(super) fn meet(a: Rect, b: Rect) -> bool {
    let both = a.intersect(b);
    both.width() > 0.5 && both.height() > 0.5
}

/// With all of them open at once.
#[test]
fn the_panels_cover_neither_controls_nor_texts() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path(), "EX-4001", &["Mixed order"]);
    study(&mut p).tools.navigator_on = true;
    for (wide, high) in [(1000.0, 640.0), (1600.0, 940.0), (2752.0, 1600.0)] {
        for panel in [Panel::Filter, Panel::Subtract] {
            p.set_size(vec2(wide, high));
            p.run_steps(4);
            // Small windows have room for one of the two.
            study(&mut p).show_position(false);
            study(&mut p).edit_filter(Some(Kernel::sharpen()));
            // The first makes way for the one that is opened after it.
            p.run_steps(4);
            study(&mut p).show_position(wide > 1400.0 || panel == Panel::Subtract);
            study(&mut p).extra = Some(panel);
            if panel == Panel::Subtract {
                let id = study(&mut p).id;
                app(&mut p).with_view(id, |v, s| v.subtract_with(Some(1), s.loader));
            }
            settle(&mut p);
            let what = format!("{wide} {panel:?}");
            let window = Rect::from_min_size(Pos2::ZERO, vec2(wide, high));
            let taken = super::floating_places(&p.ctx);
            assert!(taken.len() >= 5, "{what}: {taken:?}");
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
            let id = study(&mut p).id;
            app(&mut p).with_view(id, |v, s| v.subtract_with(None, s.loader));
        }
    }
}

/// A panel stays where the user puts it, and the images get the room at the side back.
#[test]
fn a_panel_can_be_moved_by_hand() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path(), "EX-4001", &["Mixed order"]);
    p.set_size(vec2(1600.0, 940.0));
    study(&mut p).show_position(true);
    settle(&mut p);
    let before = p.get_by_label("3D Position").rect();
    assert!(study(&mut p).panels_width() > 100.0);
    let by = vec2(-500.0, 200.0);
    crate::testing::drag(&mut p, PointerButton::Primary, before.center(), by);
    settle(&mut p);
    let after = p.get_by_label("3D Position").rect();
    assert!(
        (after.min - before.min - by).length() < 12.0,
        "{before} {after}"
    );
    assert_eq!(study(&mut p).panels_width(), 0.0);
}
