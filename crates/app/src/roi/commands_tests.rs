//! Copies, region growing, brushes, volumes, tables, files of Horos and the list. Every number
//! that is expected here is worked out by hand or by counting in the test itself.

use super::commands::{Scope, Table};
use super::growing::{Kind, Limits};
use super::tests::{at, button, last, lines, program, pull, rois, settle, study, take};
use super::{horos_file, is_roi_series};
use crate::app::App;
use crate::testing::make_test_data::roi::{self as data, HEIGHT, SLICES, WIDTH};
use crate::testing::{Program, app, open, until, view};
use eframe::egui::{self, Event, Key, Modifiers};
use egui_kittest::kittest::Queryable;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use viewer_engine::Command;
use viewer_library::SeriesId;
use viewer_roi::{Roi, Shape};
use viewer_roi_tools::Placement;

/// An invented archive with the closed polygon (10, 10), (20.5, 10), (10, 30.25).
const POLYGON: &[u8] = include_bytes!("../../../roi/tests/fixtures/v11.bin");

fn go_to(p: &mut Program, image: usize) {
    study(p).apply(Command::GoTo(image));
    p.step();
    settle(p);
    if rois(p).tool().is_none() {
        take(p, Key::M);
    }
    until(p, "description", |a| {
        view(a).unwrap().rois().active_facts().is_some()
    });
}

/// 10 columns by 5 rows, which are 20 square millimetres.
fn rectangle(p: &mut Program) {
    take(p, Key::Q);
    pull(p, &[(19.5, 39.5), (29.5, 44.5)]);
    settle(p);
}

/// How many ROIs each image of the series has.
fn by_image(p: &mut Program) -> Vec<usize> {
    let rois = rois(p);
    let order = rois.order.clone().unwrap();
    let places = &order.series[0].places;
    let on = |place| {
        let key = rois.images.key(place);
        rois.document.rois(key).count()
    };
    places.iter().map(on).collect()
}

/// Something that needs the area it is drawn in, as from the menu.
fn command(p: &mut Program, run: impl FnOnce(&mut super::Rois, &egui::Ui)) {
    let ctx = p.ctx.clone();
    let area = egui::UiBuilder::new().max_rect(ctx.content_rect());
    let ui = egui::Ui::new(ctx, egui::Id::unique("command-of-a-test"), area);
    run(rois(p), &ui);
}

fn notes(p: &mut Program) -> String {
    rois(p).notes.join("\n")
}

#[derive(Debug)]
struct Dropped(PathBuf);

impl egui::DroppedFile for Dropped {
    fn path(&self) -> &Path {
        &self.0
    }
    fn bytes(&self) -> Result<Vec<u8>, String> {
        unreachable!("only the path is used")
    }
}

fn drop_file(p: &mut Program, path: &Path) {
    let file: egui::DroppedFileHandle = Arc::new(Dropped(path.into()));
    p.input_mut().dropped_files.push(file);
    p.step();
}

#[test]
fn a_dropped_file_of_horos_goes_to_the_image_that_is_shown() {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("one.ROI");
    std::fs::write(&file, POLYGON).unwrap();
    let mut p = program(folder.path());
    go_to(&mut p, 2);
    drop_file(&mut p, &file);
    until(&mut p, "opened", |a| {
        !view(a).unwrap().rois().on_image(0).is_empty()
    });
    assert_eq!(by_image(&mut p), [0, 0, 1, 0, 0]);
    let Shape::ClosedPolygon(points) = &last(&mut p).shape else {
        panic!()
    };
    let points: Vec<_> = points.iter().map(|p| (p.x, p.y)).collect();
    // Horos counts from the corner of the first pixel, and this program from its centre.
    assert_eq!(points, [(9.5, 9.5), (20.0, 9.5), (9.5, 29.75)]);
    // The file has no size of pixels that fits, and that is said.
    let text = notes(&mut p);
    assert!(
        text.contains("make sure that it is the right one"),
        "{text}"
    );
    assert!(app(&mut p).importing().is_none());

    // One step back takes it away.
    rois(&mut p).document.undo();
    assert_eq!(by_image(&mut p), [0; 5]);

    // The ROIs of a whole series have no place.
    rois(&mut p).notes.clear();
    let series = folder.path().join("all.rois_series");
    std::fs::write(&series, POLYGON).unwrap();
    drop_file(&mut p, &series);
    until(&mut p, "refused", |a| {
        !view(a).unwrap().rois().notes.is_empty()
    });
    assert_eq!(notes(&mut p), horos_file::SERIES_REFUSED);
    assert_eq!(by_image(&mut p), [0; 5]);

    // Damaged files change nothing.
    rois(&mut p).notes.clear();
    std::fs::write(&file, &POLYGON[..200]).unwrap();
    drop_file(&mut p, &file);
    until(&mut p, "refused", |a| {
        !view(a).unwrap().rois().notes.is_empty()
    });
    assert!(notes(&mut p).contains("one.ROI"), "{}", notes(&mut p));
    assert_eq!(by_image(&mut p), [0; 5]);
}

#[test]
fn a_file_of_horos_without_an_image_is_refused() {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("one.roi");
    std::fs::write(&file, POLYGON).unwrap();
    let mut p = program(folder.path());
    p.get_by_label("Close study").click();
    p.step();
    until(&mut p, "closed", |a| view(a).is_none());
    drop_file(&mut p, &file);
    let told = app(&mut p).trouble.take();
    assert_eq!(told.as_deref(), Some(horos_file::NO_IMAGE));
    assert!(app(&mut p).importing().is_none());
}

#[test]
fn files_with_rois_are_no_images_in_the_list() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    rectangle(&mut p);
    take(&mut p, Key::B);
    pull(&mut p, &[(90.0, 80.0), (110.0, 80.0)]);
    let saved = |a: &App| view(a).is_some_and(|v| !v.rois().is_unsaved());
    until(&mut p, "saved", saved);
    // The list of a study is read when the study is opened.
    p.get_by_label("Close study").click();
    p.step();
    until(&mut p, "closed", |a| view(a).is_none());
    open(&mut p, "Regions");
    until(&mut p, "list", |a| {
        view(a).is_some_and(|v| v.series_rows().iter().filter(|s| is_roi_series(s)).count() == 2)
    });
    p.run_steps(3);
    let rows = study(&mut p).series_rows().to_vec();
    let shown = study(&mut p).tile_series(0);
    for row in rows.iter().filter(|s| is_roi_series(s)) {
        let a = app(&mut p);
        let v = view(a).unwrap().id;
        let id: SeriesId = row.id;
        a.with_view(v, |view, services| view.show_series(0, id, services));
        p.run_steps(2);
        assert_eq!(study(&mut p).tile_series(0), shown);
    }
    assert_eq!(p.query_all_by_label_contains("1 file, ROIs").count(), 2);
}

#[test]
fn copies_go_to_other_images_and_back_in_one_step() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    rectangle(&mut p);
    let first = last(&mut p);
    p.event(Event::Copy);
    p.step();
    go_to(&mut p, 3);
    p.event(Event::Paste("anything".into()));
    p.step();
    assert_eq!(by_image(&mut p), [1, 0, 0, 1, 0]);
    assert_eq!(last(&mut p).shape, first.shape);
    // Of its own image: 2 * 24.5 - 42 + 40.
    let text = lines(&mut p);
    assert!(text.iter().any(|t| t.starts_with("Mean 47 HU")), "{text:?}");
    rois(&mut p).document.undo();
    assert_eq!(by_image(&mut p), [1, 0, 0, 0, 0]);

    // Over a range. The image that it comes from has it already.
    go_to(&mut p, 0);
    let id = first_id(&mut p);
    command(&mut p, |r, ui| {
        r.editor.select([id]);
        r.ask_range(ui);
        let range = r.range.as_mut().unwrap();
        (range.from, range.to) = (4, 1);
        r.begin_range();
    });
    until(&mut p, "copies", |a| {
        view(a).unwrap().rois().range.is_none()
    });
    assert_eq!(by_image(&mut p), [1, 1, 1, 1, 0], "{}", notes(&mut p));
    assert!(
        notes(&mut p).contains("3 ROIs were copied"),
        "{}",
        notes(&mut p)
    );
    rois(&mut p).document.undo();
    assert_eq!(by_image(&mut p), [1, 0, 0, 0, 0]);

    // An image without a position gets it at the same pixels only.
    command(&mut p, |r, ui| r.copy(ui));
    let id = study(&mut p).series_ids()[2];
    let a = app(&mut p);
    let v = view(a).unwrap().id;
    a.with_view(v, |view, services| view.show_series(0, id, services));
    settle(&mut p);
    take(&mut p, Key::M);
    command(&mut p, |r, ui| r.paste(ui, Placement::PatientPosition));
    assert!(rois(&mut p).on_image(0).is_empty());
    command(&mut p, |r, ui| r.paste(ui, Placement::SamePixels));
    assert_eq!(last(&mut p).shape, first.shape);
}

fn rois_key(p: &mut Program) -> viewer_roi_tools::ImageKey {
    rois(p).active_canvas().unwrap().key
}

/// Of the image that is shown.
fn first_id(p: &mut Program) -> viewer_roi_tools::RoiId {
    let key = rois_key(p);
    rois(p).document.rois(key).next().unwrap().0
}

fn grow_at(p: &mut Program, limits: Limits, (x, y): (f64, f64)) {
    if rois(p).growing.is_none() {
        rois(p).start_growing();
    }
    rois(p).growing.as_mut().unwrap().limits = limits;
    p.step();
    let pos = at(p, x, y);
    p.hover_at(pos);
    p.step();
    button(p, pos, true, Modifiers::NONE);
    button(p, pos, false, Modifiers::NONE);
    until(p, "region", |a| {
        let growing = view(a).unwrap().rois().growing.as_ref();
        growing.is_none_or(|g| !g.is_running())
    });
}

/// Pixels of a slice with a value in a range. They hang together, because the values rise
/// evenly.
fn count(slice: u32, low: f64, high: f64) -> u64 {
    let all = (0..HEIGHT).flat_map(|y| (0..WIDTH).map(move |x| (x, y)));
    let inside = |(x, y): &(u32, u32)| (low..=high).contains(&data::value(*x, *y, slice));
    all.filter(inside).count() as u64
}

#[test]
fn region_growing_finds_the_pixels_that_a_count_finds() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    take(&mut p, Key::M);
    let mut limits = Limits {
        below: 12.0,
        above: 7.0,
        ..Limits::default()
    };
    // The value there is 2 * 50 - 60 + 10.
    grow_at(&mut p, limits, (50.0, 60.0));
    let key = rois_key(&mut p);
    let growing = rois(&mut p).growing.as_ref().unwrap();
    assert_eq!(growing.error(), None);
    let Shape::Brush(mask) = &growing.preview(key).unwrap().shape else {
        panic!()
    };
    assert_eq!(mask.count() as u64, count(1, 38.0, 57.0));
    // It is only looked at so far.
    assert_eq!(by_image(&mut p), [0; 5]);

    limits.through_series = true;
    (limits.kind, limits.low, limits.high) = (Kind::Range, 45.0, 55.0);
    grow_at(&mut p, limits, (50.0, 60.0));
    let growing = rois(&mut p).growing.as_ref().unwrap();
    assert_eq!((growing.error(), growing.images()), (None, SLICES as usize));
    p.get_by_label("Make ROIs").click();
    p.run_steps(2);
    assert_eq!(by_image(&mut p), [1; 5]);
    let r = rois(&mut p);
    let places = r.order.clone().unwrap().series[0].places.clone();
    for (place, slice) in places.iter().zip(1..) {
        let key = r.images.key(place);
        let roi = r.document.rois(key).next().unwrap().1;
        let Shape::Brush(mask) = &roi.shape else {
            panic!()
        };
        assert_eq!(mask.count() as u64, count(slice, 45.0, 55.0), "{slice}");
    }
    rois(&mut p).document.undo();
    assert_eq!(by_image(&mut p), [0; 5]);

    // Closed without the button, nothing is made. A click outside the range finds nothing.
    limits.through_series = false;
    grow_at(&mut p, limits, (150.0, 20.0));
    assert!(rois(&mut p).growing.as_ref().unwrap().error().is_some());
    rois(&mut p).growing = None;
    p.step();
    assert_eq!(by_image(&mut p), [0; 5]);
}

#[test]
fn a_series_without_positions_is_no_volume_to_grow_in() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let id = study(&mut p).series_ids()[2];
    let a = app(&mut p);
    let v = view(a).unwrap().id;
    a.with_view(v, |view, services| view.show_series(0, id, services));
    settle(&mut p);
    take(&mut p, Key::M);
    let limits = Limits {
        through_series: true,
        ..Limits::default()
    };
    grow_at(&mut p, limits, (50.0, 60.0));
    let growing = rois(&mut p).growing.as_ref().unwrap();
    let error = growing.error().unwrap_or_default();
    assert!(error.contains("no position"), "{error}");
}

#[test]
fn outlines_become_brushes_with_the_same_pixels() {
    use viewer_roi_tools::edit;
    use viewer_roi_tools::morphology::Operation;
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    rectangle(&mut p);
    command(&mut p, |r, ui| {
        r.edit(ui, |r, ids, image| {
            edit::to_brush(&mut r.document, image, ids)
        });
    });
    let Shape::Brush(mask) = last(&mut p).shape.clone() else {
        panic!()
    };
    assert_eq!(mask.count(), 50);
    let text = lines(&mut p);
    assert!(text.iter().any(|t| t.starts_with("Mean 17 HU")), "{text:?}");
    let radius = viewer_roi_tools::Radius::Pixels(1.0);
    command(&mut p, |r, ui| {
        r.edit(ui, |r, ids, image| {
            edit::morphology(&mut r.document, image, ids, Operation::Erode, radius)
        });
    });
    let Shape::Brush(mask) = last(&mut p).shape.clone() else {
        panic!()
    };
    assert_eq!(mask.count(), 8 * 3);
    // A radius that leaves nothing is refused, and the brush stays.
    let radius = viewer_roi_tools::Radius::Pixels(9.0);
    command(&mut p, |r, ui| {
        r.edit(ui, |r, ids, image| {
            edit::morphology(&mut r.document, image, ids, Operation::Erode, radius)
        });
    });
    assert_eq!(rois(&mut p).on_image(0).len(), 1);
}

#[test]
fn a_volume_is_of_the_rois_as_they_are_now() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let named = |roi: &Arc<Roi>| {
        let mut roi = Roi::clone(roi);
        roi.name = "Cyst".into();
        roi
    };
    rectangle(&mut p);
    let roi = named(&last(&mut p));
    let order = rois(&mut p).order.clone().unwrap();
    // On the images 1, 2 and 4. Number 3 is left out.
    let r = rois(&mut p);
    r.document.undo();
    for i in [0, 1, 3] {
        let key = r.images.key(&order.series[0].places[i]);
        let change = viewer_roi_tools::Change::Add {
            image: key,
            roi: roi.clone(),
        };
        r.document.apply([change]).unwrap();
    }
    let id = first_id(&mut p);
    command(&mut p, |r, ui| {
        r.editor.select([id]);
        r.start_volume(ui);
    });
    let known = |a: &App| view(a).unwrap().rois().volume_text().is_some();
    until(&mut p, "volume", known);
    let text = rois(&mut p).volume_text().unwrap();
    // 20 square millimetres over the 9 mm from the first to the last image.
    assert_eq!(text[0], "Volume 180.00 mm\u{b3}", "{text:?}");
    assert_eq!(text[1], "3 ROIs on 3 images");
    assert!(text[2].ends_with("6.00 mm"), "{text:?}");
    assert!(text[3].contains("in between: 3."), "{text:?}");

    // After a change the old number is gone at once, and the new one comes.
    rois(&mut p).document.undo();
    assert_eq!(rois(&mut p).volume_text(), None);
    until(&mut p, "volume", known);
    let text = rois(&mut p).volume_text().unwrap();
    assert_eq!(text[0], "Volume 60.00 mm\u{b3}", "{text:?}");
}

#[test]
fn a_table_names_the_patient_only_when_asked() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    rectangle(&mut p);
    go_to(&mut p, 1);
    rectangle(&mut p);
    let path = folder.path().join("rois.csv");
    for (scope, patient, n) in [
        (Scope::Study, false, 2),
        (Scope::Image, false, 1),
        (Scope::Series, true, 2),
    ] {
        let r = rois(&mut p);
        r.notes.clear();
        r.table = Some(Table {
            scope,
            patient,
            busy: true,
        });
        r.write_table(Some(path.clone()));
        until(&mut p, "table", |a| view(a).unwrap().rois().table.is_none());
        let said = notes(&mut p);
        assert!(said.contains("was written"), "{said}");
        let bytes = std::fs::read(&path).unwrap();
        let text = String::from_utf8(bytes).unwrap();
        assert_eq!(text.trim_end().lines().count(), n + 1, "{text}");
        for private in ["Example", "EX-9000"] {
            assert_eq!(text.contains(private), patient, "{text}");
        }
        // The mean of the second image is 27 HU.
        assert!(text.contains("27"), "{text}");
    }
    let left = std::fs::read_dir(folder.path()).unwrap();
    let names = left.map(|f| f.unwrap().file_name().into_string().unwrap());
    assert!(!names.into_iter().any(|n| n.ends_with(".part")));
}

#[test]
fn the_list_leads_to_the_image_and_its_histogram_has_every_pixel() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    app(&mut p).settings_mut().viewer.rois.list = true;
    rectangle(&mut p);
    go_to(&mut p, 4);
    assert!(rois(&mut p).on_image(0).is_empty());
    p.run_steps(3);
    let row = "Rectangle, Area 20.000 mm\u{b2}";
    p.get_by_label_contains(row).click();
    p.run_steps(2);
    settle(&mut p);
    assert_eq!(rois(&mut p).on_image(0).len(), 1, "the image is shown");
    until(&mut p, "histogram", |a| {
        let rois = view(a).unwrap().rois();
        rois.measured.values().any(|m| m.histogram.is_some())
    });
    p.run_steps(2);
    let r = rois(&mut p);
    let measured = r.measured.values().next().unwrap();
    let histogram = measured.histogram.as_ref().unwrap().as_ref().unwrap();
    assert_eq!(histogram.counts.iter().sum::<u64>(), 50);
    assert_eq!(histogram.first, 6.0);
    // The mean, the median and the sum of the 50 values.
    for text in ["17", "850", "50 pixels"] {
        assert!(p.query_all_by_label(text).next().is_some(), "{text}");
    }

    // An ROI of another series brings that series.
    let id = study(&mut p).series_ids()[1];
    let a = app(&mut p);
    let v = view(a).unwrap().id;
    a.with_view(v, |view, services| view.show_series(0, id, services));
    settle(&mut p);
    assert!(rois(&mut p).on_image(0).is_empty());
    p.run_steps(2);
    p.get_by_label_contains(row).click();
    p.run_steps(2);
    settle(&mut p);
    assert_eq!(rois(&mut p).on_image(0).len(), 1);
}

#[test]
fn a_locked_study_is_only_looked_at() {
    use viewer_roi_tools::edit;
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("one.roi");
    std::fs::write(&file, POLYGON).unwrap();
    let mut p = program(folder.path());
    rectangle(&mut p);
    command(&mut p, |r, ui| r.copy(ui));
    let limits = Limits::default();
    grow_at(&mut p, limits, (50.0, 60.0));
    let before = last(&mut p);
    let revision = rois(&mut p).document.revision();
    rois(&mut p).set_locked(true);
    command(&mut p, |r, ui| {
        r.paste(ui, Placement::SamePixels);
        r.edit(ui, |r, ids, image| {
            edit::to_brush(&mut r.document, image, ids)
        });
    });
    p.step();
    // The button is there, and does nothing.
    p.get_by_label("Make ROIs").click();
    p.run_steps(2);
    drop_file(&mut p, &file);
    until(&mut p, "refused", |a| {
        !view(a).unwrap().rois().notes.is_empty()
    });
    assert!(notes(&mut p).contains("locked"), "{}", notes(&mut p));
    assert_eq!(rois(&mut p).document.revision(), revision);
    assert_eq!(last(&mut p), before);
    // Values can still be written.
    let path = folder.path().join("rois.csv");
    rois(&mut p).table = Some(Table {
        scope: Scope::Image,
        patient: false,
        busy: true,
    });
    rois(&mut p).write_table(Some(path.clone()));
    until(&mut p, "table", |a| view(a).unwrap().rois().table.is_none());
    assert!(path.exists());
}

#[test]
fn the_note_before_copies_fits_the_profile() {
    let mut profile = viewer_deid::Profile::default();
    let text = super::note_on_copies(&profile);
    assert!(text.contains("left out") && text.contains("without their names"));
    profile.allow_structured_reports = true;
    profile.clean_descriptors = false;
    let text = super::note_on_copies(&profile);
    assert!(text.contains("emptied") && text.contains("name nobody"));
}
