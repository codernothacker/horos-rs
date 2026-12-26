//! ROIs in a library that was filled from a database of Horos.

use super::horos_tests::{TASKS, compare};
use super::tests::{lines, rois, settle, study};
use crate::testing::make_test_data::migrate::{horos, make};
use crate::testing::{Program, app, open, until, view, with_data};
use crate::viewer::StudyView;
use eframe::egui;
use egui_kittest::kittest::Queryable;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use viewer_engine::Command;
use viewer_library::Library;
use viewer_migrate::{OpenOptions, Options, Preview, Report, Source, migrate, records_dir};
use viewer_roi_tools::Change;

fn take_over(folder: &Path, library: &Library) -> (Preview, Report) {
    let options = OpenOptions {
        horos_is_closed: true,
        ..OpenOptions::default()
    };
    let source = Source::open(folder, &records_dir(library), &options).unwrap();
    let no = AtomicBool::new(false);
    let preview = source.preview(library, &no, &mut |_| {}).unwrap();
    let report = migrate(&source, library, &Options::default(), &no, &mut |_| {}).unwrap();
    assert!(report.adds_up() && report.source_unchanged);
    assert_eq!(report.stopped, None);
    (preview, report)
}

fn go_to(p: &mut Program, image: usize) {
    study(p).apply(Command::GoTo(image));
    p.step();
    settle(p);
    p.step();
}

fn close(p: &mut Program) {
    let id = view(app(p)).unwrap().id;
    app(p).close_view(id);
    p.step();
    until(p, "closed", |a| view(a).is_none());
}

fn names(p: &mut Program) -> Vec<String> {
    let all = rois(p).on_image(0);
    let mut names: Vec<_> = all.iter().map(|r| r.name.clone()).collect();
    names.sort();
    names
}

#[test]
fn rois_of_horos_are_shown_and_changes_here_stay() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = with_data(folder.path(), 1, make);
    // One ROI has a Japanese text, for which the fonts of the program show boxes.
    p.ctx
        .set_missing_glyph_policy(egui::MissingGlyphPolicy::Tofu);
    let base = horos(&folder.path().join("data"));
    let library = app(&mut p).library().unwrap().clone();
    let (preview, first) = take_over(&base, &library);
    // What was promised is what came.
    assert_eq!(preview.rois, first.rois);
    let r = first.rois;
    assert_eq!((r.found, r.usable, r.other_kind), (18, 16, 1));
    assert_eq!(
        (r.without_image, r.unreadable, r.changed_in_horos),
        (1, 0, 0)
    );

    app(&mut p).browser.refresh();
    until(&mut p, "list", |a| a.browser.total() == Some(6));
    open(&mut p, "EX-9001");
    go_to(&mut p, 3);
    let every = rois(&mut p).on_image(0).len();
    assert_eq!(every as u64 + 2, r.usable);
    let told = rois(&mut p).notes().join(" ");
    assert!(told.contains("its picture is not a PNG picture"), "{told}");
    // Two files are for this image, and Horos shows the ROIs of both.
    go_to(&mut p, 4);
    assert_eq!(names(&mut p).len(), 2);
    assert!(!lines(&mut p).is_empty());
    assert!(!rois(&mut p).is_unsaved());

    // One goes, and that is a new version here.
    let key = rois(&mut p).on_screen[0].1.key;
    let id = rois(&mut p).document.rois(key).next().unwrap().0;
    rois(&mut p)
        .document
        .apply([Change::Remove { id }])
        .unwrap();
    p.run_steps(3);
    // The ones of other kinds would not be in it, so it asks.
    p.get_by_label("Save without them").click();
    p.step();
    until(&mut p, "saved", |a| {
        view(a).is_some_and(|v| !v.rois().is_unsaved())
    });
    let left = names(&mut p);
    assert_eq!(left.len(), 1);
    close(&mut p);

    let (preview, again) = take_over(&base, &library);
    assert_eq!((preview.rois, again.rois), (r, r));
    assert_eq!((again.files.imported, again.files.duplicates), (0, 99));
    open(&mut p, "EX-9001");
    go_to(&mut p, 4);
    assert_eq!(names(&mut p), left);
    go_to(&mut p, 3);
    assert_eq!(rois(&mut p).on_image(0).len(), every);
    assert!(rois(&mut p).conflict.is_none());
}

/// On this computer only, with the database that Horos 4.0.1 made. Nothing of it is in the
/// repository. Set `VIEWER_HOROS_SESSION` to the folder of the session.
#[test]
fn rois_of_a_real_database_are_shown_as_in_horos() {
    let Some(session) = std::env::var_os("VIEWER_HOROS_SESSION").map(PathBuf::from) else {
        println!("SKIPPED: VIEWER_HOROS_SESSION is not set");
        return;
    };
    let folder = tempfile::tempdir().unwrap();
    let mut p = crate::testing::start(folder.path().join("library"), Vec::new());
    until(&mut p, "library", crate::app::App::library_open);
    let library = app(&mut p).library().unwrap().clone();
    let (preview, report) = take_over(&session.join("database/Horos Data"), &library);
    assert_eq!(preview.rois, report.rois);
    let r = report.rois;
    assert_eq!((r.found, r.usable, r.other_kind), (31, 29, 2));
    let mut all = 0;
    for (task, _, reports) in TASKS {
        // The study is the one with the image that the exported report names.
        let files = std::fs::read_dir(session.join("roi")).unwrap().flatten();
        let file = files.map(|e| e.path()).find(|path| {
            let name = path.file_name().unwrap().to_string_lossy();
            name.starts_with(reports) && name.ends_with("_sr.dcm")
        });
        let bytes = std::fs::read(file.unwrap()).unwrap();
        let read = viewer_roi_store::read(bytes, &mut |_| None).unwrap();
        let uid = &read.images[0].image.sop_instance_uid;
        let found = library.files_by_sop_instance_uid(uid).unwrap();
        assert_eq!(found.len(), 1);
        all += compare(&mut p, found[0].study, &session, task);
        assert!(view(app(&mut p)).is_some_and(StudyView::settled));
        close(&mut p);
    }
    assert_eq!(all, 31);
}
