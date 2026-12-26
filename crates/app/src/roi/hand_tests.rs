//! Sizes and values of pixels that are set by hand, groups, and ROIs between drawn ones, with
//! the panels in the program. The expected numbers are worked out by hand.

use super::pixels::Kind;
use super::tests::{at, last, lines, program, pull, rois, settle, study, take};
use crate::app::App;
use crate::testing::make_test_data::roi::{self as data, HEIGHT, WIDTH};
use crate::testing::{Program, app, texts, until, view};
use eframe::egui::{self, Key};
use egui_kittest::kittest::Queryable;
use viewer_engine::{CancelToken, Command, FrameSource};
use viewer_roi::Shape;
use viewer_types::{FrameRef, Pixels};

pub fn show(p: &mut Program, series: &str) {
    let id = study(p).series_named(series).unwrap();
    let a = app(p);
    let v = view(a).unwrap().id;
    a.with_view(v, |view, services| view.show_series(0, id, services));
    settle(p);
    take(p, Key::M);
}

fn go_to(p: &mut Program, image: usize) {
    study(p).apply(Command::GoTo(image));
    p.step();
    settle(p);
    if rois(p).tool().is_none() {
        take(p, Key::M);
    }
    described(p);
}

fn described(p: &mut Program) {
    until(p, "description", |a| {
        view(a).unwrap().rois().active_facts().is_some()
    });
}

fn click(p: &mut Program, name: &str) {
    p.run_steps(2);
    let rect = p.get_by_label(name).rect();
    let free = rois(p).active_canvas().unwrap().room;
    assert!(
        free.contains_rect(rect),
        "{name} at {rect} is not in {free}"
    );
    p.get_by_label(name).click();
    p.run_steps(3);
}

/// Nothing is on its way any more.
fn calm(p: &mut Program) {
    p.run_steps(2);
    until(p, "all done", |a| {
        view(a).is_some_and(|v| v.settled() && v.rois().pending.is_none())
    });
    described(p);
    p.run_steps(2);
}

fn command(p: &mut Program, run: impl FnOnce(&mut super::Rois, &egui::Ui)) {
    let ctx = p.ctx.clone();
    let area = egui::UiBuilder::new().max_rect(ctx.content_rect());
    let ui = egui::Ui::new(ctx, egui::Id::unique("command-of-a-test"), area);
    run(rois(p), &ui);
}

fn on_image(p: &mut Program) -> Vec<String> {
    let rect = p.ctx.content_rect();
    texts(p, rect)
}

fn has(all: &[String], text: &str) -> bool {
    all.iter().any(|t| t.contains(text))
}

/// 10 columns by 5 rows.
fn rectangle(p: &mut Program) {
    take(p, Key::Q);
    pull(p, &[(19.5, 39.5), (29.5, 44.5)]);
    settle(p);
}

/// As the program shows it now, and as the file has it.
fn values(p: &mut Program) -> [Vec<f32>; 2] {
    let rois = rois(p);
    let place = rois.active_canvas().unwrap().place.source.clone();
    let read = |source: &dyn FrameSource, place: &FrameRef| {
        let loaded = source.decode(place, &CancelToken::default()).unwrap();
        let Pixels::Gray(values) = &loaded.frame.pixels else {
            panic!()
        };
        values.to_vec()
    };
    [
        read(&crate::films::source(), &place),
        read(&viewer_engine::DicomSource::default(), &place),
    ]
}

fn named(p: &mut Program, name: &str) {
    let r = rois(p);
    let id = *r.editor.selection().iter().next().unwrap();
    let roi = viewer_roi::Roi {
        name: name.into(),
        ..viewer_roi::Roi::clone(r.document.get(id).unwrap())
    };
    r.document
        .apply([viewer_roi_tools::Change::Replace { id, roi }])
        .unwrap();
}

fn series_values(p: &mut Program) -> Vec<Vec<f32>> {
    let place = rois(p).active_canvas().unwrap().place.clone();
    let order = rois(p).order.clone().unwrap();
    let source = crate::films::source();
    let read = |place: &super::Place| {
        let loaded = source.decode(&place.source, &CancelToken::default());
        match loaded.unwrap().frame.pixels {
            Pixels::Gray(values) => values.to_vec(),
            Pixels::Rgba8(_) => panic!(),
        }
    };
    let series = order.series_of(&place).unwrap();
    series.places.iter().map(read).collect()
}

#[test]
fn a_line_of_known_length_gives_the_size() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    show(&mut p, "No size");
    take(&mut p, Key::L);
    pull(&mut p, &[(10.0, 80.0), (110.0, 80.0)]);
    assert!(has(&lines(&mut p), "Length 100.0 pixels"));
    rois(&mut p).start_calibration();
    p.run_steps(3);
    // Nothing is calibrated before the true length is there.
    click(&mut p, "Calibrate");
    assert!(has(&lines(&mut p), "Length 100.0 pixels"));
    rois(&mut p).calibrate.as_mut().unwrap().mm = 25.0;
    click(&mut p, "Calibrate");
    calm(&mut p);
    let text = lines(&mut p);
    assert!(has(&text, "Length 2.500 cm calibrated by hand"), "{text:?}");
    let written = on_image(&mut p);
    assert!(has(&written, "cm calibrated by hand"), "{written:?}");
    // 10 by 5 pixels of 0.25 mm. The panel lies there.
    rois(&mut p).calibrate = None;
    rectangle(&mut p);
    let text = lines(&mut p);
    let area = "Area 3.125 mm\u{b2} calibrated by hand";
    assert!(has(&text, area), "{text:?}");

    // At the detector it is another thing.
    take(&mut p, Key::L);
    pull(&mut p, &[(10.0, 100.0), (110.0, 100.0)]);
    rois(&mut p).start_calibration();
    let panel = rois(&mut p).calibrate.as_mut().unwrap();
    assert!(panel.square && (panel.size[0] - 0.25).abs() < 1e-6);
    (panel.typed, panel.size, panel.at_detector) = (true, [0.5, 0.5], true);
    click(&mut p, "Calibrate");
    calm(&mut p);
    let text = lines(&mut p);
    let area = "Area 12.500 mm\u{b2} at the detector, calibrated by hand";
    assert!(has(&text, area), "{text:?}");

    // What is saved says it as well.
    let unsaved = |a: &App| view(a).unwrap().rois().is_unsaved();
    until(&mut p, "saved", |a| !unsaved(a));
    let store = super::store::Store {
        library: rois(&mut p).store.library.clone(),
        study: rois(&mut p).store.study,
    };
    let measured = super::measured(&store.library, store.study, true, None).unwrap();
    let set = measured.set.unwrap();
    let table = viewer_report::measurement_table(&set, |_| "Image".into(), super::value_of);
    let rows: Vec<String> = table.rows.iter().map(|r| r.join("|")).collect();
    assert!(has(
        &rows,
        "12.500 mm\u{b2} at the detector, calibrated by hand"
    ));

    // Back in two steps, and nothing of it is left.
    click(&mut p, "Undo");
    calm(&mut p);
    assert!(has(
        &lines(&mut p),
        "Area 3.125 mm\u{b2} calibrated by hand"
    ));
    click(&mut p, "Undo");
    calm(&mut p);
    let text = lines(&mut p);
    assert!(
        has(&text, "Area 50.0 pixels") && !has(&text, "hand"),
        "{text:?}"
    );
}

#[test]
fn a_true_size_is_replaced_only_after_a_question() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    rectangle(&mut p);
    let mut copy = |image: usize| {
        go_to(&mut p, image);
        pull(&mut p, &[(19.5, 39.5), (29.5, 44.5)]);
        settle(&mut p);
    };
    copy(2);
    assert!(has(&lines(&mut p), "Area 20.000 mm\u{b2}"));
    rois(&mut p).start_calibration();
    let panel = rois(&mut p).calibrate.as_mut().unwrap();
    // As the file has it, and not square.
    assert_eq!((panel.size, panel.square), ([0.5, 0.8], false));
    (panel.typed, panel.size, panel.series) = (true, [1.0, 1.0], true);
    calm(&mut p);
    click(&mut p, "Calibrate");
    calm(&mut p);
    assert!(has(&lines(&mut p), "Area 20.000 mm\u{b2}"), "not asked");
    click(&mut p, "Replace the true size by mine");
    click(&mut p, "Calibrate");
    calm(&mut p);
    let text = lines(&mut p);
    assert!(
        has(&text, "Area 50.000 mm\u{b2} calibrated by hand"),
        "{text:?}"
    );

    // Nothing is cut through such images. The images are 3 mm apart all the same: 50 mm² over
    // 6 mm.
    let place = rois(&mut p).active_canvas().unwrap().place.source.clone();
    let header = crate::films::source().header(&place).unwrap();
    assert!(header.by_hand && header.geometry.is_none());
    command(&mut p, |r, ui| {
        let key = r.active_canvas().unwrap().key;
        let id = r.document.rois(key).next().unwrap().0;
        r.editor.select([id]);
        r.start_volume(ui);
    });
    until(&mut p, "volume", |a| {
        view(a).unwrap().rois().volume_text().is_some()
    });
    let text = rois(&mut p).volume_text().unwrap();
    assert_eq!(
        text[0], "Volume 300.00 mm\u{b3} calibrated by hand",
        "{text:?}"
    );
    let sources = "By hand: the areas, from the size of the pixels that was calibrated by hand. \
                   From the files: the distances between the images.";
    assert!(text.iter().any(|t| t == sources), "{text:?}");
    p.run_steps(3);
    p.get_by_label(sources);
    rois(&mut p).volume = None;

    click(&mut p, "Size of the File");
    calm(&mut p);
    let text = lines(&mut p);
    assert!(
        has(&text, "Area 20.000 mm\u{b2}") && !has(&text, "hand"),
        "{text:?}"
    );
    let header = crate::films::source().header(&place).unwrap();
    assert!(!header.by_hand && header.geometry.is_some());
}

#[test]
fn pixel_values_are_set_and_brought_back_exactly() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    rectangle(&mut p);
    rois(&mut p).start_pixels();
    let panel = rois(&mut p).set_pixels.as_mut().unwrap();
    assert_eq!(panel.which, Kind::Named);
    (panel.value, panel.scope) = (Some(-500.0), super::pixels::Scope::Image);
    calm(&mut p);
    click(&mut p, "Set");
    calm(&mut p);
    let text = lines(&mut p);
    assert!(has(&text, "Mean -500 HU  SD 0"), "{text:?}");
    assert!(has(&text, "Pixel values changed by hand"), "{text:?}");
    let written = on_image(&mut p);
    let marks = written.iter().filter(|t| *t == viewer_engine::CHANGED);
    assert!(marks.count() >= 1, "{written:?}");
    let [now, file] = values(&mut p);
    for (i, (now, file)) in now.iter().zip(&file).enumerate() {
        let (x, y) = (i as u32 % WIDTH, i as u32 / WIDTH);
        let inside = (20..30).contains(&x) && (40..45).contains(&y);
        assert_eq!(*file, data::value(x, y, 1) as f32);
        assert_eq!(*now, if inside { -500.0 } else { *file }, "{x} {y}");
    }

    // Outside, only values from 100 to 200, both included.
    let panel = rois(&mut p).set_pixels.as_mut().unwrap();
    (panel.outside, panel.value) = (true, Some(7.0));
    (panel.limited, panel.limits) = ([true; 2], [100.0, 200.0]);
    click(&mut p, "Set");
    calm(&mut p);
    let [now, _] = values(&mut p);
    let limited = now.iter().zip(&file).filter(|(now, _)| **now == 7.0);
    let within = file.iter().filter(|v| (100.0..=200.0).contains(*v)).count();
    // Those of the file, but for the one inside: 2 * 20 - 43 + 10.
    let seven = file.iter().filter(|v| **v == 7.0).count();
    assert_eq!(limited.count(), within + seven - 1);
    click(&mut p, "Undo");
    calm(&mut p);
    let [now, _] = values(&mut p);
    assert_eq!(now.iter().zip(&file).filter(|(a, b)| a != b).count(), 50);
    click(&mut p, "Restore All");
    calm(&mut p);
    let [now, file] = values(&mut p);
    assert!(now == file && !has(&lines(&mut p), "changed by hand"));
    let place = rois(&mut p).active_canvas().unwrap().place.source.clone();
    assert!(!crate::films::source().header(&place).unwrap().changed);
}

#[test]
fn content_is_erased_through_the_slices_and_saved_as_a_new_series() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    rectangle(&mut p);
    named(&mut p, "Bed");
    go_to(&mut p, 2);
    take(&mut p, Key::Q);
    pull(&mut p, &[(29.5, 39.5), (39.5, 44.5)]);
    named(&mut p, "Bed");
    settle(&mut p);
    let original = series_values(&mut p);
    command(&mut p, |r, ui| r.start_content(ui, false));
    calm(&mut p);
    // Between both, in the middle.
    go_to(&mut p, 1);
    let made = last(&mut p);
    assert!(made.is_generated() && made.name == "Bed");
    let Shape::Rect { .. } = &made.shape else {
        panic!("{made:?}")
    };
    assert!(has(&lines(&mut p), "Generated between drawn ROIs"));
    let now = series_values(&mut p);
    // The smallest value of the series: 0 * 2 - 159 + 10.
    for (slice, left) in [(0, 20), (1, 25), (2, 30)] {
        for y in 0..HEIGHT {
            for x in 0..WIDTH {
                let i = (y * WIDTH + x) as usize;
                let inside = (left..left + 10).contains(&x) && (40..45).contains(&y);
                let wanted = if inside { -149.0 } else { original[slice][i] };
                assert_eq!(now[slice][i], wanted, "{slice} {x} {y}");
            }
        }
    }
    assert!(now[3..] == original[3..]);

    rois(&mut p).save_series();
    until(&mut p, "a derived series", |a| {
        let v = view(a).unwrap();
        v.rois().saving_series().said.is_some()
            && v.series_rows()
                .iter()
                .any(|s| s.description.contains("Changed by hand"))
    });
    let said = rois(&mut p).saving_series().said.clone().unwrap().unwrap();
    assert!(said.starts_with("5 derived images"), "{said}");
    let rows = study(&mut p).series_rows().to_vec();
    let row = rows
        .iter()
        .find(|s| s.description.contains("Changed by hand"))
        .unwrap();
    assert!(row.description.contains("not for diagnostic use"));
    let library = rois(&mut p).store.library.clone();
    let files = library.series_files(row.id).unwrap();
    assert_eq!(files.len(), 5);
    let source = viewer_engine::DicomSource::default();
    let mut heights = Vec::new();
    for entry in library.frame_entries(row.id).unwrap() {
        let loaded = source
            .decode(&entry.source, &CancelToken::default())
            .unwrap();
        let Pixels::Gray(values) = &loaded.frame.pixels else {
            panic!()
        };
        let plane = loaded.header.geometry.unwrap();
        heights.push(plane.origin[2]);
        let slice = (plane.origin[2] / 3.0).round() as usize - 1;
        assert!(values[..] == now[slice][..], "{slice}");
        assert_eq!([plane.col_spacing, plane.row_spacing], data::SPACING);
        assert_eq!(loaded.header.unit, viewer_engine::PixelUnit::Hounsfield);
        let file = viewer_dicom_core::DicomFile::open(&entry.source.path).unwrap();
        crate::volume3d::save::is_complete(&file);
        let text = |tag| {
            file.data_set()
                .get(tag)
                .unwrap()
                .to_str()
                .unwrap()
                .to_string()
        };
        assert!(text(dicom_dictionary_std::tags::IMAGE_TYPE).starts_with("DERIVED"));
        let derivation = text(dicom_dictionary_std::tags::DERIVATION_DESCRIPTION);
        let words = if slice < 3 {
            "Pixel values changed by hand."
        } else {
            "as they were"
        };
        assert!(derivation.contains(words), "{derivation}");
    }
    heights.sort_by(f64::total_cmp);
    assert_eq!(heights, [3.0, 6.0, 9.0, 12.0, 15.0]);

    calm(&mut p);
    // The restored ones are exactly those of the files, and only one is generated.
    command(&mut p, |r, ui| {
        let key = r.active_canvas().unwrap().key;
        let id = r
            .document
            .rois(key)
            .next()
            .unwrap_or_else(|| panic!("{key:?} {:?}", r.document.images().collect::<Vec<_>>()))
            .0;
        r.editor.select([id]);
        r.start_content(ui, true);
    });
    calm(&mut p);
    assert!(series_values(&mut p) == original);
    assert_eq!(rois(&mut p).generated_rois().len(), 1);
}

#[test]
fn a_group_moves_as_one() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    rectangle(&mut p);
    pull(&mut p, &[(59.5, 109.5), (69.5, 114.5)]);
    settle(&mut p);
    command(&mut p, |r, _| {
        let key = r.active_canvas().unwrap().key;
        let ids: Vec<_> = r.document.rois(key).map(|r| r.0).collect();
        viewer_roi_tools::edit::group(&mut r.document, &ids).unwrap();
        r.editor.select([]);
    });
    take(&mut p, Key::M);
    let _ = at(&mut p, 24.0, 42.0);
    // The selecting tool.
    rois(&mut p).set_tool(Some(viewer_roi_tools::Tool::Select));
    p.step();
    let ids = rois(&mut p).on_image(0).len();
    assert_eq!(
        (ids, rois(&mut p).tool()),
        (2, Some(viewer_roi_tools::Tool::Select))
    );
    pull(&mut p, &[(24.5, 39.5), (28.0, 42.0), (34.5, 49.5)]);
    settle(&mut p);
    let all = rois(&mut p).on_image(0);
    let left: Vec<f64> = all
        .iter()
        .map(|r| match r.shape {
            Shape::Rect { a, b } => a.x.min(b.x),
            _ => panic!(),
        })
        .collect();
    assert!(
        (left[0] - 29.5).abs() < 0.1 && (left[1] - 69.5).abs() < 0.1,
        "{left:?}"
    );
}

#[test]
fn the_menu_groups_locks_and_makes_unselectable_and_it_is_saved() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    crate::testing::show_menu_bar(&mut p);
    rectangle(&mut p);
    pull(&mut p, &[(59.5, 109.5), (69.5, 114.5)]);
    settle(&mut p);
    let select = |p: &mut Program| {
        command(p, |r, _| {
            let key = r.active_canvas().unwrap().key;
            let ids: Vec<_> = r.document.rois(key).map(|r| r.0).collect();
            r.editor.select(ids);
        });
    };
    let state = |p: &mut Program| -> Vec<_> {
        let all = rois(p).on_image(0);
        all.iter()
            .map(|r| (r.group.is_some(), r.locked, r.selectable))
            .collect()
    };
    for (entry, wanted) in [
        ("Group Selected ROIs", (true, false, true)),
        ("Lock Selected ROI(s)", (true, true, true)),
        ("Make Selected ROI(s) Unselectable", (true, true, false)),
        ("Make All ROIs Selectable", (true, true, true)),
        ("Unlock Selected ROI(s)", (true, false, true)),
        ("Ungroup Selected ROIs", (false, false, true)),
        ("Group Selected ROIs", (true, false, true)),
    ] {
        select(&mut p);
        crate::testing::choose(&mut p, "ROI", entry);
        assert_eq!(state(&mut p), [wanted; 2], "{entry}");
    }
    until(&mut p, "saved", |a| !view(a).unwrap().rois().is_unsaved());
    crate::testing::tool(&mut p, "Close study");
    p.step();
    until(&mut p, "closed", |a| view(a).is_none());
    crate::testing::open(&mut p, "Regions");
    until(&mut p, "read again", |a| {
        !view(a).unwrap().rois().on_image(0).is_empty()
    });
    assert_eq!(state(&mut p), [(true, false, true); 2]);

    // The panels are reached there as well.
    described(&mut p);
    for (entry, title) in [
        ("Calibrate Resolution\u{2026}", "Close Calibrate Resolution"),
        (
            "Set Pixel Values to\u{2026}",
            "Close Set Pixel Values to\u{2026}",
        ),
    ] {
        crate::testing::open_menu(&mut p, "ROI");
        // The menu is higher than this window.
        p.get_by_label(entry).scroll_to_me();
        p.run_steps(4);
        p.get_by_label(entry).click();
        p.run_steps(3);
        click(&mut p, title);
        assert!(p.query_by_label(title).is_none());
    }
}

/// With the right button where nothing is drawn.
fn open_menu(p: &mut Program, x: f64, y: f64) {
    let pos = at(p, x, y);
    p.hover_at(pos);
    p.step();
    for pressed in [true, false] {
        p.event(egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Secondary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        });
        p.step();
    }
    p.run_steps(3);
}

#[test]
fn the_right_button_opens_a_menu_while_a_tool_is_used() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let calibrate = "Calibrate Resolution\u{2026}";
    rectangle(&mut p);
    for (key, times) in [(Key::M, 1), (Key::Q, 2), (Key::L, 3)] {
        take(&mut p, key);
        let tool = rois(&mut p).tool();
        assert!(p.query_by_label(calibrate).is_none());
        open_menu(&mut p, 100.0, 100.0);
        for entry in [
            "Copy ROIs",
            "Paste ROIs",
            "Delete Selected ROI(s)",
            "Group Selected ROIs",
            "Lock Selected ROI(s)",
            "Make All ROIs Selectable",
            "Set Pixel Values to\u{2026}",
        ] {
            assert!(p.query_by_label(entry).is_some(), "{entry}, {times}");
        }
        // It neither draws nor puts the tool away.
        assert_eq!(rois(&mut p).on_image(0).len(), 1);
        assert_eq!(rois(&mut p).tool(), tool);
        p.get_by_label(calibrate).click();
        p.run_steps(3);
        assert!(p.query_by_label(calibrate).is_none(), "it stays open");
        assert!(rois(&mut p).is_calibrating());
        assert_eq!(rois(&mut p).on_image(0).len(), 1);
        rois(&mut p).close_panels();
        p.run_steps(2);
    }

    // What is chosen is done to the selected one.
    take(&mut p, Key::M);
    command(&mut p, |r, _| r.select_on(0, 0));
    p.run_steps(2);
    open_menu(&mut p, 100.0, 100.0);
    p.get_by_label("Lock Selected ROI(s)").click();
    p.run_steps(3);
    assert!(last(&mut p).locked);
    open_menu(&mut p, 100.0, 100.0);
    p.get_by_label("Unlock Selected ROI(s)").click();
    p.run_steps(3);
    open_menu(&mut p, 100.0, 100.0);
    p.get_by_label("Delete Selected ROI(s)").click();
    p.run_steps(3);
    assert!(rois(&mut p).on_image(0).is_empty());
    // Without a tool the right button is for the images again.
    rois(&mut p).set_tool(None);
    p.run_steps(2);
    open_menu(&mut p, 100.0, 100.0);
    assert!(p.query_by_label(calibrate).is_none());
}

#[test]
fn tables_and_regions_have_panels_that_leave_the_controls_free() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    rectangle(&mut p);
    for width in [1000.0, 1600.0, 2752.0] {
        p.set_size(egui::vec2(width, 900.0));
        rois(&mut p).set_tool(Some(viewer_roi_tools::Tool::Select));
        p.run_steps(4);
        // What floats already.
        let others = crate::viewer::places_taken(&p.ctx);
        assert!(others.len() > 3);
        let window = p.ctx.content_rect();
        let inside = |p: &mut Program, names: &[&str]| {
            p.run_steps(3);
            for name in names {
                let rect = p.get_by_label(name).rect();
                assert!(window.contains_rect(rect), "{width}: {name} {rect}");
                let under = others.iter().find(|o| o.intersects(rect));
                assert!(under.is_none(), "{width}: {name} {rect} over {under:?}");
            }
        };
        let choose = |p: &mut Program, name: &str| {
            p.get_by_label(name).click();
            p.run_steps(3);
        };
        rois(&mut p).start_table();
        let all = "All ROIs of the study";
        inside(&mut p, &[all, "Save\u{2026}", "Close Values as a table"]);
        choose(&mut p, all);
        choose(&mut p, "Close Values as a table");
        assert!(p.query_by_label(all).is_none());

        let region = |a: &App| view(a).unwrap().rois().has_region();
        rois(&mut p).try_growing(0, [100.0, 100.0], 10.0).unwrap();
        until(&mut p, "a region", region);
        inside(&mut p, &["This image", "Make ROIs", "Close Region growing"]);
        choose(&mut p, "This image");
        until(&mut p, "a region", region);
        choose(&mut p, "Close Region growing");
        assert!(p.query_by_label("Make ROIs").is_none());
        assert!(!rois(&mut p).has_region());
    }
}

/// A window does not take the volume of another one that was made before the size was set.
#[test]
fn volumes_from_before_are_not_shared() {
    use crate::feature::{Command as Do, Kind, Request};
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let series = study(&mut p).series_named("Slices").unwrap();
    app(&mut p).request(Request::To(Kind::Mpr, Do::OpenSeries(series)));
    until(&mut p, "MPR", |a| a.features.mpr.loaded().len() == 1);
    let id = view(app(&mut p)).unwrap().study;
    app(&mut p).open(id, None);
    rois(&mut p).set_tool(Some(viewer_roi_tools::Tool::Select));
    calm(&mut p);
    rois(&mut p).replace_true_size([1.0, 1.0]);
    calm(&mut p);
    assert!(app(&mut p).features.mpr.loaded().is_empty());
    for (tab, command) in [(1, Do::OpenSeries(series)), (2, Do::OpenEndoscopy(series))] {
        app(&mut p).request(Request::To(Kind::Volume3d, command));
        until(&mut p, "an answer", |a| {
            let window = a.features.volume3d.window(tab);
            window.is_some_and(|w| w.scene().is_some() || w.error().is_some())
        });
        let window = app(&mut p).features.volume3d.window(tab).unwrap();
        let why = window.error().expect("it was not refused");
        assert!(why.contains("calibrated by hand"), "{why}");
    }
    app(&mut p).request(Request::To(Kind::Cpr, Do::OpenSeries(series)));
    until(&mut p, "an answer", |a| {
        let window = a.features.cpr.window(1);
        window.is_some_and(|w| w.scene().is_some() || w.error().is_some())
    });
    let window = app(&mut p).features.cpr.window(1).unwrap();
    assert!(
        window
            .error()
            .is_some_and(|e| e.contains("calibrated by hand"))
    );
}

/// Horos asks nothing here, and can take it back.
#[test]
fn all_rois_of_the_series_are_deleted_and_come_back() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let count = |p: &mut Program| {
        let r = rois(p);
        let all = r.document.images().map(|k| r.document.rois(k).count());
        all.sum::<usize>()
    };
    for (image, name) in [(0, "Aorta"), (1, "Liver"), (2, "Aorta")] {
        go_to(&mut p, image);
        rectangle(&mut p);
        named(&mut p, name);
    }
    command(&mut p, |r, ui| {
        r.select_series(ui);
        assert_eq!(r.editor.selection().len(), 3);
        // The names of those that are selected, here of the first one.
        r.editor.select(Vec::new());
        r.remove_named(ui);
        assert_eq!(
            r.document
                .images()
                .map(|k| r.document.rois(k).count())
                .sum::<usize>(),
            3
        );
    });
    p.run_steps(2);
    assert!(has(
        &on_image(&mut p),
        "Select an ROI with this name first."
    ));
    // One that is gone has no name, and that is not the name of all.
    command(&mut p, |r, ui| {
        let on = r.active_canvas().unwrap().key;
        let ids: Vec<_> = r.document.rois(on).map(|x| x.0).collect();
        viewer_roi_tools::edit::remove(&mut r.document, &ids).unwrap();
        r.editor.select(ids);
        r.remove_named(ui);
    });
    assert_eq!(count(&mut p), 2);
    rois(&mut p).document.undo();
    let select = |r: &mut super::Rois, names: &[&str]| {
        let all: Vec<_> = r.document.images().collect();
        let all = all.iter().flat_map(|k| r.document.rois(*k));
        let ids = all
            .filter(|x| names.contains(&x.1.name.as_str()))
            .map(|x| x.0);
        let ids: Vec<_> = ids.collect();
        r.editor.select(ids);
    };
    command(&mut p, |r, ui| {
        select(r, &["Aorta", "Liver"]);
        r.remove_named(ui);
    });
    assert_eq!(count(&mut p), 0);
    rois(&mut p).document.undo();
    command(&mut p, |r, ui| {
        select(r, &["Aorta"]);
        let first = r.editor.selection().iter().next().copied();
        r.editor.select(first);
        r.remove_named(ui);
    });
    assert_eq!(count(&mut p), 1);
    p.run_steps(2);
    let said = "2 ROIs (\u{201c}Aorta\u{201d}) are deleted.";
    assert!(has(&on_image(&mut p), said), "{:?}", on_image(&mut p));
    assert!(rois(&mut p).undoes());
    rois(&mut p).document.undo();
    assert_eq!(count(&mut p), 3);

    // What is locked stays. Nobody needs a tool to take it back.
    command(&mut p, |r, ui| {
        let on = r.active_canvas().unwrap().key;
        let ids: Vec<_> = r.document.rois(on).map(|x| x.0).collect();
        viewer_roi_tools::edit::set_locked(&mut r.document, &ids, true).unwrap();
        r.set_tool(None);
        r.remove_series(ui);
    });
    assert_eq!(count(&mut p), 1);
    p.run_steps(2);
    assert!(has(&on_image(&mut p), "2 ROIs are deleted. 1 locked stay."));
    p.key_press_modifiers(egui::Modifiers::COMMAND, Key::Z);
    p.step();
    assert_eq!(count(&mut p), 3);
}
