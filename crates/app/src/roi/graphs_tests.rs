//! Histogram, plot, layers, repulsor, merged brushes, and files for Horos. Every number that is
//! expected is worked out here from the formula of the made-up images.

use super::commands::Exported;
use super::commands_tests::{by_image, command, drop_file, go_to, notes, rectangle};
use super::graphs::{Found, Kind};
use super::tests::{at, button, last, program, pull, rois, settle, study, take};
use super::{horos_file, store_tests};
use crate::testing::make_test_data::roi::{SPACING, value};
use crate::testing::{Program, until, view};
use eframe::egui::{Event, Key, Modifiers, vec2};
use egui_kittest::kittest::Queryable;
use std::path::Path;
use viewer_migrate::XmlRoi;
use viewer_roi::{Roi, Shape};
use viewer_roi_tools::{Change, Tool};

fn all(p: &mut Program) -> Vec<viewer_roi_tools::RoiId> {
    let key = rois(p).active_canvas().unwrap().key;
    rois(p).document.rois(key).map(|r| r.0).collect()
}

fn count(p: &mut Program) -> usize {
    all(p).len()
}

/// Waits until a panel has the values of the ROI as it is now.
fn found(p: &mut Program, kind: Kind) {
    until(p, "graph", |a| {
        let r = view(a).unwrap().rois();
        let graph = r.graphs[usize::from(kind == Kind::Profile)].as_ref();
        graph.is_some_and(|g| g.is_of(r))
    });
    p.run_steps(2);
}

#[test]
fn the_histogram_follows_the_roi() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    go_to(&mut p, 0);
    // The columns 170 to 179 and the rows 40 to 44, beside the panel.
    take(&mut p, Key::Q);
    pull(&mut p, &[(169.5, 39.5), (179.5, 44.5)]);
    settle(&mut p);
    rois(&mut p).start_graph(Kind::Histogram);
    for moved in [0, 7] {
        found(&mut p, Kind::Histogram);
        let values = (40..45).flat_map(|y| (170..180).map(move |x| value(x + moved, y, 1)));
        let values: Vec<f64> = values.collect();
        let min = values.iter().copied().fold(f64::MAX, f64::min);
        let max = values.iter().copied().fold(f64::MIN, f64::max);
        let r = rois(&mut p);
        let graph = r.graphs[0].as_ref().unwrap();
        let Some(Found::Histogram(h)) = graph.result() else {
            panic!()
        };
        assert_eq!((h.first, h.counts.len()), (min, 64));
        assert!((h.first + 64.0 * h.width - max).abs() < 1e-9);
        for (i, n) in h.counts.iter().enumerate() {
            let [from, to] = [i, i + 1].map(|i| min + (max - min) * i as f64 / 64.0);
            let is_in = |v: &&f64| **v >= from && (**v < to || i == 63 && **v <= to);
            assert_eq!(*n, values.iter().filter(is_in).count() as u64, "{i}");
        }
        assert!(p.query_by_label("Total: 50 pixels").is_some());
        // Seven columns to the right.
        take(&mut p, Key::M);
        if moved == 0 {
            pull(&mut p, &[(174.0, 42.0), (178.0, 42.0), (181.0, 42.0)]);
            settle(&mut p);
            let ends = last(&mut p).shape.ends();
            assert!((ends[0].x - 176.5).abs() < 0.05, "{ends:?}");
        }
    }
    // Without a selection there is nothing to show, and no old values.
    command(&mut p, |r, _| r.editor.select([]));
    p.run_steps(2);
    assert!(p.query_by_label("Total: 50 pixels").is_none());
    assert!(p.query_by_label("Select one ROI with an area").is_some());
}

#[test]
fn the_plot_has_the_values_along_the_line() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    go_to(&mut p, 1);
    take(&mut p, Key::L);
    pull(&mut p, &[(10.0, 20.0), (20.0, 30.0), (40.0, 60.0)]);
    settle(&mut p);
    rois(&mut p).start_graph(Kind::Profile);
    found(&mut p, Kind::Profile);
    let r = rois(&mut p);
    let Some(Found::Profile(profile)) = r.graphs[1].as_ref().unwrap().result() else {
        panic!()
    };
    // One for each row. 30 columns of 0.5 mm and 40 rows of 0.8 mm.
    assert_eq!(profile.samples.len(), 41);
    let length = (30.0 * SPACING[0]).hypot(40.0 * SPACING[1]);
    for (i, s) in profile.samples.iter().enumerate() {
        let part = i as f64 / 40.0;
        assert!((s.distance - part * length).abs() < 0.02, "{s:?}");
        let (x, y) = (10.0 + 30.0 * part, 20.0 + 40.0 * part);
        assert!((s.at.x - x).hypot(s.at.y - y) < 0.02, "{s:?}");
        // The ends are where the pointer was, to a hundredth of a pixel, so between two
        // columns either is right.
        let near = [x - 0.02, x + 0.02].map(|x| value(x.round() as u32, y.round() as u32, 2));
        assert!(near.contains(&s.value.unwrap()), "{s:?} {near:?}");
    }
    let text = format!("41 pixels along {:.3} cm", length / 10.0);
    assert!(p.query_by_label(&text).is_some(), "{text}");
    let text = "Min 20  Max 40  Difference 20 HU";
    assert!(p.query_by_label(text).is_some());

    // The place in the plot is marked on the image.
    assert!(rois(&mut p).marked.is_none());
    let hint = p.get_by_label_contains("Point at the curve").rect();
    p.hover_at(hint.center_top() - eframe::egui::vec2(0.0, 60.0));
    p.run_steps(3);
    let (key, at) = rois(&mut p).marked.unwrap();
    assert_eq!(key, rois(&mut p).active_canvas().unwrap().key);
    assert!(
        (at.x - 25.0).abs() < 6.0 && (at.y - 40.0).abs() < 8.0,
        "{at:?}"
    );
}

#[test]
fn a_layer_is_made_moved_and_undone() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    go_to(&mut p, 0);
    rectangle(&mut p);
    command(&mut p, |r, ui| r.start_layer(ui));
    until(&mut p, "layer", |a| {
        view(a).unwrap().rois().on_image(0).len() == 2
    });
    let roi = last(&mut p);
    let Shape::Layer(layer) = &roi.shape else {
        panic!()
    };
    assert_eq!((&*roi.name, layer.picture.size()), ("Layer", [10, 5]));
    assert_eq!((layer.corners[0].x, layer.corners[0].y), (29.5, 29.5));
    // Grey, larger to the right and smaller below, as the values are.
    let pixels = layer.picture.rgba().as_chunks::<4>().0;
    assert!(
        pixels
            .iter()
            .all(|p| p[0] == p[1] && p[1] == p[2] && p[3] == 255)
    );
    assert!(pixels[0][0] < pixels[9][0] && pixels[0][0] >= pixels[40][0]);
    p.run_steps(2);
    assert!(
        rois(&mut p)
            .labels
            .iter()
            .any(|l| { l.lines.iter().any(|l| l == super::layer::WHAT) })
    );

    take(&mut p, Key::M);
    pull(&mut p, &[(34.0, 32.0), (50.0, 40.0), (54.0, 42.0)]);
    let Shape::Layer(moved) = last(&mut p).shape.clone() else {
        panic!()
    };
    let off = (moved.corners[0].x - 49.5).hypot(moved.corners[0].y - 39.5);
    assert!(off < 0.05, "{:?}", moved.corners);
    rois(&mut p).document.undo();
    assert_eq!(last(&mut p).shape, roi.shape);
    rois(&mut p).document.undo();
    assert_eq!(count(&mut p), 1);

    // Not of a line.
    take(&mut p, Key::L);
    pull(&mut p, &[(10.0, 20.0), (40.0, 60.0)]);
    command(&mut p, |r, ui| r.start_layer(ui));
    p.run_steps(3);
    assert_eq!(count(&mut p), 2);
}

#[test]
fn brushes_become_one_and_the_repulsor_pushes() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    go_to(&mut p, 0);
    take(&mut p, Key::B);
    pull(&mut p, &[(50.0, 50.0), (60.0, 50.0)]);
    let first = last(&mut p);
    command(&mut p, |r, _| r.editor.select([]));
    pull(&mut p, &[(120.0, 90.0), (130.0, 90.0)]);
    assert_eq!(count(&mut p), 2);
    let pixels = |roi: &Roi| match &roi.shape {
        Shape::Brush(mask) => mask.count(),
        _ => panic!(),
    };
    let second = last(&mut p);
    let ids = all(&mut p);
    command(&mut p, |r, ui| {
        r.editor.select(ids);
        r.merge_brushes(ui);
    });
    assert_eq!(count(&mut p), 1);
    assert_eq!(pixels(&last(&mut p)), pixels(&first) + pixels(&second));
    rois(&mut p).document.undo();
    assert_eq!(count(&mut p), 2);

    take(&mut p, Key::L);
    pull(&mut p, &[(40.0, 120.0), (160.0, 120.0)]);
    take(&mut p, Key::U);
    let before = count(&mut p);
    for (x, y) in [(40.0, 130.0), (160.0, 130.0)] {
        let pos = at(&mut p, x, y);
        p.input_mut().time = Some(p.ctx.input(|i| i.time) + 1.0);
        p.hover_at(pos);
        p.step();
        // With Shift it begins on the values of another ROI too.
        button(&mut p, pos, true, Modifiers::SHIFT);
        button(&mut p, pos, false, Modifiers::SHIFT);
    }
    p.key_press(Key::Enter);
    p.step();
    assert_eq!(count(&mut p), before + 1);
    let straight = last(&mut p);
    p.key_press_modifiers(Modifiers::SHIFT, Key::R);
    p.step();
    assert_eq!(rois(&mut p).tool(), Some(Tool::Repulsor));
    // From below, up through the line.
    pull(
        &mut p,
        &[
            (100.0, 142.0),
            (100.0, 138.0),
            (100.0, 134.0),
            (100.0, 131.0),
        ],
    );
    let Shape::OpenPolygon(points) = &last(&mut p).shape else {
        panic!()
    };
    assert!(points.len() > 2, "{points:?}");
    let top = points.iter().map(|p| p.y).fold(f64::MAX, f64::min);
    // The circle has 0.8 of the distance of 12 rows, and goes up to row 131.
    assert!((top - (131.0 - 9.6)).abs() < 1.5, "{top}");
    assert!((points[0].y - 130.0).abs() < 0.05);
    rois(&mut p).undo(true);
    assert_eq!(last(&mut p).shape, straight.shape);
}

/// As the dialog does, and waits for the answer.
fn save(p: &mut Program, whole: bool, path: &Path) -> String {
    rois(p).notes.clear();
    let order = match whole {
        true => rois(p).series_for_horos(),
        false => rois(p).selected_for_horos(),
    };
    let r = rois(p);
    r.for_horos = Some(order.unwrap());
    r.write_for_horos(Some(path.into()));
    told(p)
}

fn told(p: &mut Program) -> String {
    until(p, "note", |a| !view(a).unwrap().rois().notes.is_empty());
    let text = notes(p);
    rois(p).notes.clear();
    text
}

#[test]
fn rois_go_to_files_for_horos_and_come_back() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    go_to(&mut p, 0);
    let keys: Vec<_> = {
        let r = rois(&mut p);
        let places = r.order.clone().unwrap().series[0].places.clone();
        places.iter().map(|place| r.images.key(place)).collect()
    };
    // Of every kind on the second image, and one on the last.
    let some = store_tests::all_kinds().into_iter().map(|roi| Change::Add {
        image: keys[1],
        roi,
    });
    rois(&mut p).document.apply(some).unwrap();
    let one = Change::Add {
        image: keys[4],
        roi: Roi::new(Shape::Point(viewer_roi::Point::new(7.25, 9.5))),
    };
    rois(&mut p).document.apply([one]).unwrap();
    assert_eq!(by_image(&mut p), [0, 15, 0, 0, 1]);

    let file = folder.path().join("all.rois_series");
    let text = save(&mut p, true, &file);
    assert!(
        text.starts_with("16 ROIs of a series with 5 images saved for Horos."),
        "{text}"
    );
    assert!(
        text.contains("The names of 1 text ROI are not in it"),
        "{text}"
    );
    let drawn = |p: &mut Program| {
        let document = &rois(p).document;
        let of = |key: &_| document.rois(*key).map(|r| Roi::clone(r.1)).collect();
        keys.iter().map(of).collect::<Vec<Vec<Roi>>>()
    };
    let before = drawn(&mut p);

    drop_file(&mut p, &file);
    until(&mut p, "opened", |a| {
        !view(a).unwrap().rois().notes.is_empty()
    });
    assert_eq!(by_image(&mut p), [0, 30, 0, 0, 2]);
    let text = notes(&mut p);
    assert!(
        text.contains("placed on the images of the series"),
        "{text}"
    );
    for wrong in ["another study", "another size", "another place", "left out"] {
        assert!(!text.contains(wrong), "{text}");
    }
    let after = drawn(&mut p);
    for (old, all) in before.iter().zip(&after) {
        for (a, b) in old.iter().zip(&all[old.len()..]) {
            match (&a.shape, &b.shape) {
                (Shape::Text { .. }, Shape::Text { .. }) => {}
                _ => assert_eq!(a.name, b.name),
            }
            let is_same = match (&a.shape, &b.shape) {
                (Shape::Brush(a), Shape::Brush(b)) => a.cropped() == b.cropped(),
                (a, b) => a == b,
            };
            assert!(is_same, "{a:?} {b:?}");
            assert_eq!(a.comments, b.comments);
        }
    }
    // One step for all of it.
    rois(&mut p).document.undo();
    assert_eq!(by_image(&mut p), [0, 15, 0, 0, 1]);
    rois(&mut p).notes.clear();

    // The same file on a series with one image: nothing of it is taken.
    let id = study(&mut p).series_ids()[2];
    let a = crate::testing::app(&mut p);
    let v = view(a).unwrap().id;
    a.with_view(v, |view, services| view.show_series(0, id, services));
    settle(&mut p);
    take(&mut p, Key::M);
    drop_file(&mut p, &file);
    let text = told(&mut p);
    assert!(
        text.contains("is for 5 images, and the series that is shown has 1"),
        "{text}"
    );
    assert_eq!(count(&mut p), 0);

    // The selected ones of an image, on another one.
    take(&mut p, Key::Q);
    pull(&mut p, &[(19.5, 39.5), (29.5, 44.5)]);
    let ids = all(&mut p);
    command(&mut p, |r, _| r.editor.select(ids));
    let file = folder.path().join("one.roi");
    let text = save(&mut p, false, &file);
    assert!(text.starts_with("1 ROI saved for Horos."), "{text}");
    let shape = last(&mut p).shape.clone();
    let id = study(&mut p).series_ids()[0];
    let a = crate::testing::app(&mut p);
    a.with_view(v, |view, services| view.show_series(0, id, services));
    settle(&mut p);
    go_to(&mut p, 2);
    drop_file(&mut p, &file);
    let text = told(&mut p);
    assert!(
        text.contains("make sure that it is the right one"),
        "{text}"
    );
    // Without a size there, with one here.
    assert!(text.contains("pixels of another size"), "{text}");
    assert_eq!(last(&mut p).shape, shape);
}

/// Every byte of a file counts nothing until it is checked.
#[test]
fn damaged_series_files_change_nothing_they_should_not() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    go_to(&mut p, 0);
    let good = include_bytes!("../../../roi/tests/fixtures/series_v11.bin");
    let file = folder.path().join("bad.rois_series");
    for (n, at) in [(1, 30), (2, 60), (3, good.len() / 2), (4, good.len() - 3)] {
        std::fs::write(&file, &good[..at]).unwrap();
        drop_file(&mut p, &file);
        let text = told(&mut p);
        assert!(
            text.starts_with("bad.rois_series was not opened"),
            "{n} {text}"
        );
    }
    assert_eq!(by_image(&mut p), [0; 5]);
    assert!(horos_file::is_horos_file(&file));
    p.event(Event::PointerGone);
    p.step();
}

/// Its place follows the size of the window, and is not over the ROI.
#[test]
fn a_panel_does_not_cover_the_roi_in_a_window_of_another_size() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    go_to(&mut p, 0);
    take(&mut p, Key::Q);
    // On the left of the image, where the panel would be.
    pull(&mut p, &[(4.0, 60.0), (40.0, 100.0)]);
    settle(&mut p);
    rois(&mut p).start_graph(Kind::Histogram);
    found(&mut p, Kind::Histogram);
    for size in [1600.0, 2000.0, 1200.0, 1000.0, 1600.0] {
        p.set_size(vec2(size, 900.0));
        p.run_steps(4);
        settle(&mut p);
        let roi = rois(&mut p).selected_extent().unwrap();
        let panel = p.get_by_label("Histogram of Selected ROI").rect();
        let panel = panel.expand2(vec2(10.0, 0.0));
        assert!(
            panel.right() < roi.left() || panel.left() > roi.right() || panel.top() > roi.bottom(),
            "{size}: {panel:?} {roi:?}"
        );
    }
}

fn export(p: &mut Program, which: Exported, path: &Path) -> String {
    rois(p).notes.clear();
    let order = rois(p).for_xml(which).unwrap();
    let r = rois(p);
    r.for_horos = Some(order);
    r.write_for_horos(Some(path.into()));
    told(p)
}

/// Opens an XML file, up to the question.
fn offer(p: &mut Program, path: &Path) {
    drop_file(p, path);
    until(p, "question", |a| view(a).unwrap().rois().offered.is_some());
    p.run_steps(3);
}

fn exported(path: &Path) -> Vec<XmlRoi> {
    let found = viewer_migrate::read_roi_xml(&std::fs::read(path).unwrap()).unwrap();
    assert_eq!(found.refused, 0);
    found.rois
}

/// All kinds, in one file with the numbers of the images, and back as Horos would take them.
#[test]
fn rois_go_to_xml_and_come_back() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    go_to(&mut p, 0);
    let keys: Vec<_> = {
        let r = rois(&mut p);
        let places = r.order.clone().unwrap().series[0].places.clone();
        places.iter().map(|place| r.images.key(place)).collect()
    };
    let some = store_tests::all_kinds().into_iter().map(|roi| Change::Add {
        image: keys[1],
        roi,
    });
    rois(&mut p).document.apply(some).unwrap();
    let one = Change::Add {
        image: keys[4],
        roi: Roi {
            name: "Far".into(),
            ..Roi::new(Shape::Point(viewer_roi::Point::new(7.25, 9.5)))
        },
    };
    rois(&mut p).document.apply([one]).unwrap();
    assert_eq!(by_image(&mut p), [0, 15, 0, 0, 1]);

    let file = folder.path().join("all.xml");
    let text = export(&mut p, Exported::Series, &file);
    assert!(text.starts_with("15 ROIs exported to XML."), "{text}");
    assert!(
        text.contains("Of 11 ROIs only the outline is in the file"),
        "{text}"
    );
    assert!(text.contains("1 ROI left out"), "{text}");
    let written = exported(&file);
    let slices: Vec<_> = written.iter().map(|r| r.slice.unwrap()).collect();
    assert_eq!(slices, [&[2; 14][..], &[5]].concat());
    // 0.5 more than here, as the corner of a pixel is 0, 0 there.
    assert_eq!(written[14].points, [[7.75, 10.0]]);

    // It is said where they go before anything is added.
    offer(&mut p, &file);
    assert_eq!(by_image(&mut p), [0, 15, 0, 0, 1]);
    p.get_by_label("Image 2: 14 ROIs");
    p.get_by_label("Image 5: 1 ROI");
    p.get_by_label_contains("only the numbers of the images. Make sure");
    p.get_by_label("Add 15 ROIs").click();
    p.run_steps(3);
    settle(&mut p);
    assert_eq!(by_image(&mut p), [0, 29, 0, 0, 2]);
    let document = &rois(&mut p).document;
    let back: Vec<_> = document.rois(keys[1]).skip(15).collect();
    for (roi, of) in back.iter().zip(&written) {
        assert_eq!(roi.1.name, of.name);
        assert_eq!(roi.1.comments, of.comments);
        assert_eq!(Some(&roi.1.shape), of.shape().as_ref());
    }
    let far = document.rois(keys[4]).nth(1).unwrap().1;
    assert_eq!(far.shape, Shape::Point(viewer_roi::Point::new(7.25, 9.5)));
    assert_eq!(far.name, "Far");
    rois(&mut p).document.undo();
    assert_eq!(by_image(&mut p), [0, 15, 0, 0, 1]);

    // On a series with one image only what has an image there, and nothing of an offer for the
    // series before.
    offer(&mut p, &file);
    let id = study(&mut p).series_ids()[2];
    let a = crate::testing::app(&mut p);
    let v = view(a).unwrap().id;
    a.with_view(v, |view, services| view.show_series(0, id, services));
    settle(&mut p);
    drop_file(&mut p, &file);
    until(&mut p, "other question", |a| {
        view(a).unwrap().rois().offered_rois() == Some(0)
    });
    p.run_steps(3);
    p.get_by_label("15 ROIs of all.xml left out: this series has only 1 image.");
    p.get_by_label("Add 0 ROIs").click();
    p.run_steps(2);
    p.get_by_label("Cancel").click();
    p.run_steps(3);
    assert!(rois(&mut p).offered.is_none());
    assert_eq!(by_image(&mut p), [0, 15, 0, 0, 1]);
}

/// The file of one ROI has what is measured, and is for the image that is shown.
#[test]
fn one_roi_goes_to_xml_with_its_values() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    go_to(&mut p, 0);
    // The columns 20 to 29 and the rows 40 to 44.
    take(&mut p, Key::Q);
    pull(&mut p, &[(19.5, 39.5), (29.5, 44.5)]);
    settle(&mut p);
    let file = folder.path().join("one.xml");
    let text = export(&mut p, Exported::Selected, &file);
    assert!(text.starts_with("1 ROI exported to XML."), "{text}");
    assert!(text.contains("names and comments"), "{text}");
    let written = std::fs::read_to_string(&file).unwrap();
    let numbers = |key: &str| {
        let from = written.find(&format!("<key>{key}</key>")).unwrap();
        let rest = &written[from + key.len() + 11..];
        let end = rest.find("<key>").or(rest.find("</dict>")).unwrap();
        let parts = rest[..end].split(['<', '>']);
        let all: Vec<f64> = parts.filter_map(|t| t.trim().parse().ok()).collect();
        all
    };
    let values = (40..45).flat_map(|y| (20..30).map(move |x| value(x, y, 1)));
    let values: Vec<f64> = values.collect();
    assert_eq!(numbers("DataValues"), values);
    let near = |key: &str, wanted: f64| {
        let is = numbers(key)[0];
        assert!(
            (is - wanted).abs() < 1e-6 * wanted.abs(),
            "{key}: {is}, {wanted}"
        );
    };
    near("Mean", values.iter().sum::<f64>() / 50.0);
    near("Total", values.iter().sum());
    let area = 50.0 * SPACING[0] * SPACING[1] / 100.0;
    let is = numbers("AreaCM2")[0];
    assert!((is - area).abs() < 0.02 * area, "{is}, {area}");
    let one = exported(&file).remove(0);
    assert_eq!((one.slice, one.points.len()), (None, 4));

    go_to(&mut p, 2);
    offer(&mut p, &file);
    p.get_by_label_contains("does not say to which image it belongs");
    p.get_by_label("Image 3, shown now: 1 ROI");
    p.get_by_label("Add 1 ROI").click();
    p.run_steps(3);
    settle(&mut p);
    assert_eq!(by_image(&mut p), [1, 0, 1, 0, 0]);
    let Shape::ClosedPolygon(corners) = &last(&mut p).shape else {
        panic!()
    };
    assert!((corners[2].x - 29.5).abs() < 0.05 && (corners[2].y - 44.5).abs() < 0.05);

    // Those of a name, with their images.
    let id = all(&mut p)[0];
    let roi = Roi {
        name: "This".into(),
        ..Roi::clone(&last(&mut p))
    };
    let named = Change::Replace { id, roi };
    rois(&mut p).document.apply([named]).unwrap();
    let text = export(&mut p, Exported::Named, &file);
    assert!(text.starts_with("1 ROI exported to XML."), "{text}");
    assert_eq!(exported(&file)[0].slice, Some(3));
}

#[test]
fn xml_that_is_no_file_of_rois_changes_nothing() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    go_to(&mut p, 0);
    let file = folder.path().join("bad.xml");
    let entity = "<!DOCTYPE plist [<!ENTITY a SYSTEM \"file:///x\">]><plist><dict>\
         <key>ROIPoints</key><array><string>&a;</string></array></dict></plist>";
    for bad in [entity, "", "<html/>", "<plist><dict/></plist>"] {
        std::fs::write(&file, bad).unwrap();
        drop_file(&mut p, &file);
        let text = told(&mut p);
        assert!(text.starts_with("bad.xml was not opened"), "{text}");
    }
    assert_eq!(by_image(&mut p), [0; 5]);
}

/// The picture gets as large as somebody wants it, and says how much its highest bar is.
#[test]
fn the_histogram_can_be_made_larger() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    // The images have 1122 points, beside the list of the series.
    p.set_size(vec2(1232.0, 800.0));
    p.run_steps(4);
    settle(&mut p);
    go_to(&mut p, 0);
    take(&mut p, Key::Q);
    pull(&mut p, &[(169.5, 39.5), (179.5, 44.5)]);
    settle(&mut p);
    rois(&mut p).start_graph(Kind::Histogram);
    found(&mut p, Kind::Histogram);
    p.run_steps(5);
    let most = {
        let graph = rois(&mut p).graphs[0].as_ref().unwrap();
        let Some(Found::Histogram(h)) = graph.result() else {
            panic!()
        };
        *h.counts.iter().max().unwrap()
    };
    let said = super::store::count(most as usize, "pixel", "pixels");
    let window = p.ctx.content_rect();
    let texts = crate::testing::texts(&p, window);
    assert!(texts.contains(&said), "{said}: {texts:?}");

    let panel = p.get_by_label("Histogram of Selected ROI").rect();
    let grip = p.get_by_label(super::graphs::GRIP).rect().center();
    p.hover_at(grip);
    p.step();
    button(&mut p, grip, true, Modifiers::NONE);
    for by in [10.0, 60.0, 120.0] {
        p.hover_at(grip + vec2(by, by / 2.0));
        p.step();
    }
    button(&mut p, grip + vec2(120.0, 60.0), false, Modifiers::NONE);
    p.run_steps(3);
    let size = rois(&mut p).graph_size;
    assert!(
        (size - super::graphs::USUAL - vec2(120.0, 60.0)).length() < 12.0,
        "{size}"
    );
    // Its beginning stays where it was.
    let now = p.get_by_label("Histogram of Selected ROI").rect();
    assert!(
        (now.left_top() - panel.left_top()).length() < 1.0,
        "{panel} {now}"
    );
}
