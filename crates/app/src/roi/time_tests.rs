//! Region growing and changed values in all phases of a series in time, and a grown region as a
//! new series. The expected pixels are those of the discs, by formula.

use super::growing::{Fill, Kind, Limits};
use super::images::Known;
use super::pixels::{self, Scope};
use super::tests::{at, button, pull, rois, settle, study, take};
use crate::testing::make_test_data::grow::{
    self as data, HEIGHT, MIDDLE, PHASES, SLICES, WIDTH, is_inside,
};
use crate::testing::{Program, open, until, view, with_data};
use eframe::egui::{Key, Modifiers};
use egui_kittest::kittest::Queryable;
use viewer_engine::{CancelToken, Command, FrameSource, Phases};
use viewer_roi_tools::ImageKey;
use viewer_types::{FrameRef, Pixels};

fn program(folder: &std::path::Path) -> Program {
    let mut p = with_data(folder, 1, data::make);
    open(&mut p, "Growing");
    settle(&mut p);
    take(&mut p, Key::M);
    p
}

/// Every pixel as `f(x, y)`, row after row.
fn all(f: impl Fn(u32, u32) -> f64) -> Vec<f32> {
    let pixels = (0..HEIGHT).flat_map(|y| (0..WIDTH).map(move |x| (x, y)));
    pixels.map(|(x, y)| f(x, y).round() as f32).collect()
}

fn original(phase: u32, slice: u32) -> Vec<f32> {
    all(|x, y| data::value(x, y, slice, phase))
}

fn pixels_of(frame: &FrameRef) -> Vec<f32> {
    let loaded = crate::films::source().decode(frame, &CancelToken::default());
    match loaded.unwrap().frame.pixels {
        Pixels::Gray(values) => values.to_vec(),
        Pixels::Rgba8(_) => panic!(),
    }
}

/// Of the series "Dynamic", phase after phase.
fn frames(p: &mut Program) -> Vec<FrameRef> {
    let id = study(p).series_named("Dynamic").unwrap();
    let order = rois(p).order.clone().unwrap();
    let series = order.series.iter().find(|s| s.id == id).unwrap();
    series.places.iter().map(|p| p.source.clone()).collect()
}

/// By the number in the whole series. The viewer shows one phase of it.
fn go_to(p: &mut Program, image: usize) {
    rois(p).go_to_image(image).unwrap();
    p.step();
}

fn grow(p: &mut Program, limits: Limits) {
    if rois(p).growing.is_none() {
        rois(p).start_growing();
    }
    rois(p).growing.as_mut().unwrap().limits = limits;
    p.step();
    let pos = at(p, f64::from(MIDDLE[0]), f64::from(MIDDLE[1]));
    p.hover_at(pos);
    p.step();
    button(p, pos, true, Modifiers::NONE);
    button(p, pos, false, Modifiers::NONE);
    until(p, "region", |a| {
        let growing = view(a).unwrap().rois().growing.as_ref();
        growing.is_none_or(|g| !g.is_running())
    });
    settle(p);
    p.run_steps(3);
}

/// Pixels of the preview, by phase and slice.
fn grown(p: &mut Program) -> Vec<Vec<usize>> {
    let order = rois(p).order.clone().unwrap();
    let id = study(p).series_named("Dynamic").unwrap();
    let series = order.series.iter().find(|s| s.id == id).unwrap();
    let r = rois(p);
    let mut count = |place| {
        let key = r.images.key(place);
        let mask = r
            .growing
            .as_ref()
            .unwrap()
            .preview(key)?
            .mask(WIDTH, HEIGHT);
        mask.map(|m| m.count())
    };
    let counts: Vec<usize> = series
        .places
        .iter()
        .map(|p| count(p).unwrap_or(0))
        .collect();
    counts.chunks(SLICES as usize).map(<[_]>::to_vec).collect()
}

fn disc(phase: u32, slice: u32) -> usize {
    let inside = |y| (0..WIDTH).filter(move |x| is_inside(*x, y, slice, phase));
    (0..HEIGHT).flat_map(inside).count()
}

fn discs(phases: std::ops::Range<u32>) -> Vec<Vec<usize>> {
    let one = |phase| (0..SLICES).map(|slice| disc(phase, slice)).collect();
    phases.map(one).collect()
}

const NOTHING: [usize; SLICES as usize] = [0; SLICES as usize];

#[test]
fn a_region_grows_in_every_phase_for_itself() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let mut limits = Limits {
        through_series: true,
        below: 10.0,
        above: 10.0,
        ..Limits::default()
    };
    // Through the phase on the screen, the first one.
    grow(&mut p, limits);
    let mut wanted = vec![discs(0..1).remove(0), NOTHING.to_vec(), NOTHING.to_vec()];
    assert_eq!(grown(&mut p), wanted);
    p.get_by_label("Through this phase");
    limits.all_phases = true;
    grow(&mut p, limits);
    assert_eq!(grown(&mut p), discs(0..PHASES));
    p.get_by_label("In all 3 phases");
    p.get_by_label_contains(" pixels on 12 images in 3 of 3 phases");
    // The same slice of all phases.
    limits.through_series = false;
    grow(&mut p, limits);
    for (phase, now) in grown(&mut p).into_iter().enumerate() {
        assert_eq!(now, [disc(phase as u32, 0), 0, 0, 0]);
    }
    // Values that only the later ones have.
    limits.through_series = true;
    (limits.kind, limits.low, limits.high) = (Kind::Range, 140.0, 300.0);
    grow(&mut p, limits);
    wanted = discs(0..PHASES);
    wanted[0] = NOTHING.to_vec();
    assert_eq!(grown(&mut p), wanted);
    p.get_by_label_contains("Not in phase 1");
    // ROIs of all phases are one step.
    p.get_by_label("Make ROIs").click();
    p.run_steps(3);
    settle(&mut p);
    assert_eq!(rois(&mut p).document.images().count(), 8);
    rois(&mut p).document.undo();
    let r = rois(&mut p);
    let left = r
        .document
        .images()
        .filter(|key| r.document.rois(*key).next().is_some());
    assert_eq!(left.count(), 0);
}

#[test]
fn two_images_at_a_place_without_a_reason_are_refused() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    super::hand_tests::show(&mut p, "Twice");
    let limits = Limits {
        through_series: true,
        ..Limits::default()
    };
    grow(&mut p, limits);
    let error = rois(&mut p).growing.as_ref().unwrap().error().unwrap();
    assert!(
        error.contains("at the same position. The images do not tell"),
        "{error}"
    );
    assert!(p.query_by_label_contains("In all").is_none());
}

#[test]
fn a_region_becomes_a_new_series_with_the_same_phases() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let files = frames(&mut p);
    let bytes = |files: &[FrameRef]| -> Vec<Vec<u8>> {
        files
            .iter()
            .map(|f| std::fs::read(&f.path).unwrap())
            .collect()
    };
    let before = bytes(&files);
    let limits = Limits {
        through_series: true,
        all_phases: true,
        below: 10.0,
        above: 10.0,
        ..Limits::default()
    };
    grow(&mut p, limits);
    let fill = Fill {
        inside: None,
        outside: Some(-50.0),
    };
    let growing = rois(&mut p).growing.as_mut().unwrap();
    growing.fill = Some(fill);
    // What the panel has now is not what the region was found with.
    growing.limits.below = 77.0;
    p.run_steps(2);
    p.get_by_label("Save 12 Images as a New Series").click();
    p.run_steps(2);
    until(&mut p, "a new series", |a| {
        let v = view(a).unwrap();
        let rows = v.series_rows().iter();
        v.rois().saving_series().said.is_some()
            && rows
                .clone()
                .any(|s| s.description.starts_with("Region growing: "))
    });
    let said = rois(&mut p).saving_series().said.clone().unwrap().unwrap();
    assert!(said.starts_with("12 derived images"), "{said}");
    let rows = study(&mut p).series_rows().to_vec();
    let is_new = |s: &&_| -> bool {
        let row: &viewer_library::SeriesRow = s;
        row.description.starts_with("Region growing: ")
    };
    let row = rows.iter().find(is_new).unwrap();
    assert!(row.description.contains("not for diagnostic use"));
    let library = rois(&mut p).store.library.clone();
    let source = viewer_engine::DicomSource::default();
    let new: Vec<FrameRef> = library
        .frame_entries(row.id)
        .unwrap()
        .into_iter()
        .map(|e| e.source)
        .collect();
    let headers: Vec<_> = new
        .iter()
        .map(|f| std::sync::Arc::new(source.header(f).unwrap()))
        .collect();
    let phases = Phases::of(&headers).unwrap();
    assert_eq!((phases.count(), phases.slices()), (3, 4));
    let mut uids = std::collections::HashSet::new();
    for phase in 0..PHASES {
        for slice in 0..SLICES {
            let i = phases.image(phase as usize, slice as usize).unwrap();
            let wanted = all(|x, y| match is_inside(x, y, slice, phase) {
                true => data::value(x, y, slice, phase),
                false => -50.0,
            });
            assert!(pixels_of(&new[i]) == wanted, "{phase} {slice}");
            let file = viewer_dicom_core::DicomFile::open(&new[i].path).unwrap();
            crate::volume3d::save::is_complete(&file);
            let text = |tag| {
                let element = file.data_set().get(tag).unwrap();
                element.to_str().unwrap().to_string()
            };
            use dicom_dictionary_std::tags;
            assert!(text(tags::IMAGE_TYPE).starts_with("DERIVED"));
            let how = text(tags::DERIVATION_DESCRIPTION);
            for part in [
                "Not for diagnostic use. Region growing, from column 121 and row 91 of image 1",
                "from 10 HU below its value to 10 above, in each of 3 phases for itself",
                "pixels outside it have the value -50.",
            ] {
                assert!(how.contains(part), "{how}");
            }
            uids.insert(text(tags::SOP_INSTANCE_UID));
        }
    }
    for file in &files {
        let file = viewer_dicom_core::DicomFile::open(&file.path).unwrap();
        uids.insert(file.metadata().sop_instance_uid.clone().unwrap());
    }
    assert_eq!(uids.len(), 24);
    // The original images are as they were, and shown so.
    assert!(bytes(&files) == before);
    assert!(pixels_of(&files[0]) == original(0, 0));
    assert!(!crate::films::source().header(&files[0]).unwrap().changed);
}

/// Images whose values are not those of the file, by phase and slice.
fn changed(p: &mut Program, files: &[FrameRef]) -> Vec<[u32; 2]> {
    let _ = &p;
    let all = (0..PHASES).flat_map(|phase| (0..SLICES).map(move |slice| [phase, slice]));
    let all = all.zip(files);
    all.filter(|([phase, slice], file)| pixels_of(file) != original(*phase, *slice))
        .map(|(at, _)| at)
        .collect()
}

fn set(p: &mut Program, scope: Scope, own_rois: bool) {
    if rois(p).set_pixels.is_none() {
        rois(p).start_pixels();
    }
    let panel = rois(p).set_pixels.as_mut().unwrap();
    (panel.value, panel.scope, panel.own_rois) = (Some(7.0), scope, own_rois);
    p.run_steps(3);
    // The count is there when all images are described.
    let (_, all) = rois(p).active_series().unwrap();
    until(p, "descriptions", |a| {
        let images = &view(a).unwrap().rois().images;
        all.iter().all(|key| images.facts(*key).is_some())
    });
    settle(p);
    p.run_steps(3);
}

fn press(p: &mut Program, name: &str) {
    p.get_by_label(name).click();
    p.run_steps(3);
    settle(p);
    p.run_steps(2);
}

#[test]
fn values_change_in_all_phases_as_one_step() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let files = frames(&mut p);
    go_to(&mut p, 1);
    p.step();
    settle(&mut p);
    take(&mut p, Key::Q);
    pull(&mut p, &[(9.5, 19.5), (29.5, 39.5)]);
    settle(&mut p);
    set(&mut p, Scope::Series, false);
    p.get_by_label("This phase");
    p.get_by_label("1 image would be changed.");
    set(&mut p, Scope::AllPhases, true);
    p.get_by_label("1 image would be changed.");
    set(&mut p, Scope::AllPhases, false);
    p.get_by_label("3 images would be changed.");
    press(&mut p, "Set");
    p.get_by_label_contains("Pixel values were changed on 3 images.");
    assert_eq!(changed(&mut p, &files), [[0, 1], [1, 1], [2, 1]]);
    for phase in 0..PHASES {
        let inside = |x: u32, y: u32| (10..30).contains(&x) && (20..40).contains(&y);
        let wanted = all(|x, y| match inside(x, y) {
            true => 7.0,
            false => data::value(x, y, 1, phase),
        });
        let file = &files[(phase * SLICES + 1) as usize];
        assert!(pixels_of(file) == wanted, "{phase}");
    }
    assert_eq!(rois(&mut p).value_steps.len(), 1);
    press(&mut p, "Undo");
    assert_eq!(changed(&mut p, &files), [[0; 2]; 0]);

    // Everything, and only what was changed is restored.
    rois(&mut p).set_pixels.as_mut().unwrap().which = pixels::Kind::Everything;
    set(&mut p, Scope::Series, false);
    p.get_by_label("4 images would be changed.");
    press(&mut p, "Set");
    rois(&mut p).set_pixels.as_mut().unwrap().restore = true;
    set(&mut p, Scope::AllPhases, false);
    p.get_by_label("4 images would be restored.");
    press(&mut p, "Restore");
    assert_eq!(changed(&mut p, &files), [[0; 2]; 0]);
}

/// The images are not read again, so what the user has set stays.
#[test]
fn an_image_of_another_phase_is_shown_as_the_one_before() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let files = frames(&mut p);
    study(&mut p).apply(Command::SetZoom(viewer_engine::Zoom::Scale(2.0)));
    let zoom = |p: &mut Program| study(p).active().unwrap().viewport.state().zoom;
    let before = zoom(&mut p);
    for (image, phase) in [(9, 2), (4, 1), (2, 0)] {
        go_to(&mut p, image);
        // At once, without another answer of the library.
        let content = study(&mut p).active().unwrap();
        assert_eq!(content.source(), Some(&files[image]));
        assert_eq!(content.phase(), Some(phase));
        assert_eq!(zoom(&mut p), before);
        settle(&mut p);
    }
}

#[test]
fn erasing_stays_in_the_phase_on_the_screen() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let files = frames(&mut p);
    // On the first and the third slice of the second phase.
    for image in [4, 6] {
        go_to(&mut p, image);
        p.step();
        settle(&mut p);
        take(&mut p, Key::Q);
        pull(&mut p, &[(9.5, 19.5), (29.5, 39.5)]);
        settle(&mut p);
    }
    super::commands_tests::command(&mut p, |r, ui| r.start_content(ui, false));
    settle(&mut p);
    assert_eq!(changed(&mut p, &files), [[1, 0], [1, 1], [1, 2]]);
}

#[test]
fn changed_values_keep_to_their_memory() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let files = frames(&mut p);
    take(&mut p, Key::Q);
    pull(&mut p, &[(9.5, 19.5), (29.5, 39.5)]);
    settle(&mut p);
    // 20 rows of 12 bytes for all phases together.
    rois(&mut p).value_bytes = 239;
    set(&mut p, Scope::AllPhases, false);
    press(&mut p, "Set");
    p.get_by_label_contains("Nothing was changed: the places of all changed pixels");
    assert_eq!(changed(&mut p, &files), [[0; 2]; 0]);
    rois(&mut p).value_bytes = 240;
    press(&mut p, "Set");
    assert_eq!(changed(&mut p, &files), [[0, 0], [1, 0], [2, 0]]);
    assert_eq!(rois(&mut p).value_steps.len(), 1);
}

#[test]
fn what_is_pressed_is_seen_in_a_low_window() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    p.set_size(eframe::egui::vec2(1000.0, 640.0));
    p.run_steps(4);
    settle(&mut p);
    let all = Limits {
        through_series: true,
        all_phases: true,
        ..Limits::default()
    };
    grow(&mut p, all);
    let is_seen = |p: &mut Program, buttons: [&str; 2]| {
        p.run_steps(3);
        let bars = crate::viewer::places_taken(&p.ctx).into_iter();
        let bar = bars.filter(|r| r.width() > 400.0 && r.top() > 320.0);
        let bar = bar.map(|r| r.top()).fold(640.0, f32::min);
        for button in buttons {
            let rect = p.get_by_label(button).rect();
            assert!(rect.bottom() < bar, "{button}: {rect:?}, {bar}");
        }
    };
    is_seen(&mut p, ["Make ROIs", "Save 12 Images as a New Series"]);
    rois(&mut p).growing = None;
    take(&mut p, Key::Q);
    pull(&mut p, &[(9.5, 19.5), (29.5, 39.5)]);
    settle(&mut p);
    set(&mut p, Scope::AllPhases, false);
    is_seen(&mut p, ["Set", "Undo"]);
}

#[test]
fn nothing_is_saved_while_a_new_search_runs() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let mut limits = Limits {
        through_series: true,
        ..Limits::default()
    };
    grow(&mut p, limits);
    limits.below = 7.0;
    let r = rois(&mut p);
    r.growing.as_mut().unwrap().limits = limits;
    r.search();
    assert_eq!(r.save_grown(), Err("There is no region yet.".into()));
    assert!(r.saving_series().said.is_none());
}

/// The panel for all phases, with a ROI, when its images are only being read. Gives what was
/// known of them.
fn unread(p: &mut Program) -> Vec<(ImageKey, Known)> {
    take(p, Key::Q);
    pull(p, &[(9.5, 19.5), (29.5, 39.5)]);
    settle(p);
    set(p, Scope::AllPhases, false);
    let r = rois(p);
    let (_, all) = r.active_series().unwrap();
    let known = |key: &ImageKey| (*key, r.images.known(*key).unwrap().clone());
    let known: Vec<_> = all.iter().map(known).collect();
    for key in &all[1..] {
        r.images.learn(*key, Known::Asked);
    }
    p.run_steps(5);
    p.get_by_label("Reading the images\u{2026}");
    known
}

fn found(p: &mut Program, known: Vec<(ImageKey, Known)>) {
    for (key, known) in known {
        rois(p).images.learn(key, known);
    }
}

#[test]
fn a_press_counts_also_when_the_images_are_read_during_it() {
    for size in [[1200.0, 800.0], [1000.0, 640.0]] {
        let folder = tempfile::tempdir().unwrap();
        let mut p = program(folder.path());
        p.set_size(size.into());
        p.run_steps(4);
        let files = frames(&mut p);
        let known = unread(&mut p);
        let place = p.get_by_label("Set").rect();
        p.hover_at(place.center());
        p.step();
        // Between the pointer coming there and its button going down.
        found(&mut p, known);
        p.run_steps(4);
        p.get_by_label("3 images would be changed.");
        assert_eq!(p.get_by_label("Set").rect(), place, "{size:?}");
        button(&mut p, place.center(), true, Modifiers::NONE);
        button(&mut p, place.center(), false, Modifiers::NONE);
        settle(&mut p);
        assert_eq!(changed(&mut p, &files), [[0, 0], [1, 0], [2, 0]]);
    }
}

#[test]
fn a_press_waits_for_the_phases() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let files = frames(&mut p);
    let known = unread(&mut p);
    found(&mut p, known);
    p.run_steps(3);
    let press = |p: &mut Program, down| {
        let place = p.get_by_label("Set").rect();
        button(p, place.center(), down, Modifiers::NONE);
    };
    let unknown = |p: &mut Program| {
        let id = study(p).series_named("Dynamic").unwrap();
        (id, rois(p).phases.insert(id, None).unwrap())
    };
    // The study is read again between the two halves of a click.
    press(&mut p, true);
    let (id, phases) = unknown(&mut p);
    press(&mut p, false);
    p.run_steps(3);
    assert_eq!(changed(&mut p, &files), [[0; 2]; 0]);
    assert!(!rois(&mut p).answered());
    p.get_by_label("Reading the images\u{2026}");
    rois(&mut p).phases.insert(id, phases);
    p.run_steps(3);
    settle(&mut p);
    assert_eq!(changed(&mut p, &files), [[0, 0], [1, 0], [2, 0]]);

    // It is for the image that was there then.
    rois(&mut p).undo_values();
    settle(&mut p);
    let (id, phases) = unknown(&mut p);
    p.run_steps(3);
    press(&mut p, true);
    press(&mut p, false);
    go_to(&mut p, 5);
    p.run_steps(3);
    rois(&mut p).phases.insert(id, phases);
    p.run_steps(3);
    settle(&mut p);
    assert_eq!(changed(&mut p, &files), [[0; 2]; 0]);
    p.get_by_label_contains("Nothing was changed: another image");
}

#[test]
fn a_panel_stays_when_the_bar_of_the_tools_goes() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let limits = Limits {
        through_series: true,
        all_phases: true,
        ..Limits::default()
    };
    grow(&mut p, limits);
    // The bar comes with another tool, and stays only for a while.
    let bars = |p: &Program| {
        let taken = crate::viewer::places_taken(&p.ctx).into_iter();
        taken
            .filter(|r| r.width() > 400.0 && r.top() > 400.0)
            .count()
    };
    p.key_press(Key::Escape);
    p.step();
    p.key_press(Key::M);
    p.run_steps(4);
    let name = "Save 12 Images as a New Series";
    let place = p.get_by_label(name).rect();
    assert_eq!(bars(&p), 2);
    let steps = (0..200).take_while(|_| {
        p.step();
        bars(&p) == 2
    });
    assert!(steps.count() < 200);
    p.run_steps(3);
    assert_eq!(p.get_by_label(name).rect(), place);
    // In a higher window there is room for more, and all of it is used.
    p.set_size(eframe::egui::vec2(1600.0, 1000.0));
    p.run_steps(12);
    let text = p.get_by_label("Values in a new series").rect();
    assert!(text.bottom() + 60.0 < p.get_by_label_contains("37716 pixels").rect().top());
}
