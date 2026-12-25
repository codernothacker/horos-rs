//! What changes how studies and files are kept: with clicks, in the whole program.

use super::tests::{click, enabled, files, idle, key, library, select, small, study, total};
use crate::roi;
use crate::testing::*;
use eframe::egui::{self, Key, Modifiers};
use egui_kittest::kittest::Queryable;
use viewer_library::StudyId;

const NONE: Modifiers = Modifiers::NONE;

fn ask_merge(p: &mut Program) {
    app(p).browser.ask_merge();
    idle(p);
}

#[test]
fn studies_of_two_patients_are_merged_only_after_a_decision() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = small(folder.path(), 4);
    let before: Vec<StudyId> = (0..4).map(|i| study(&mut p, i)).collect();
    let names: Vec<String> = (0..2)
        .map(|i| app(&mut p).browser.row(i).unwrap().patient_name.clone())
        .collect();
    let kept = files(&folder.path().join("library"));
    select(&mut p, &[0, 1]);
    ask_merge(&mut p);
    p.get_by_label("These studies may be of different patients");
    // Both are seen beside each other.
    p.get_by_label("Not the same: name and ID. Compare them here.");
    let places: Vec<egui::Rect> = names
        .iter()
        .map(|n| {
            let shown = viewer_library::display_name(n);
            let all: Vec<_> = p.query_all_by_label(&shown).map(|n| n.rect()).collect();
            *all.last().unwrap()
        })
        .collect();
    assert!((places[0].center().y - places[1].center().y).abs() < 3.0);
    // Enter does not merge, and without the tick nobody can.
    assert!(p.get_by_label("Cancel").is_focused());
    assert!(!enabled(&p, "Merge in spite of the differences"));
    key(&mut p, NONE, Key::Enter);
    assert_eq!(total(&mut p), 4);
    ask_merge(&mut p);
    click(&mut p, "Study 2");
    click(
        &mut p,
        "I have compared the patients, and these studies belong together",
    );
    click(&mut p, "Merge in spite of the differences");
    assert_eq!(total(&mut p), 3);
    let lib = library(&mut p);
    assert_eq!(lib.shown_in(before[0]), before[1]);
    let row = lib.study(before[1]).unwrap().unwrap();
    assert!(row.merged_patients && row.merged_count == 1);
    assert_eq!(files(&folder.path().join("library")), kept);

    // It is seen in the list, and can be taken apart.
    let index = (0..3)
        .find(|i| study(&mut p, *i) == before[1])
        .expect("in the list");
    select(&mut p, &[index]);
    app(&mut p).browser.show_merged();
    idle(&mut p);
    p.get_by_label("Merged Studies");
    p.get_by_label_contains("Another patient");
    click(&mut p, "Take out");
    assert_eq!(total(&mut p), 4);
    let after: Vec<StudyId> = (0..4).map(|i| study(&mut p, i)).collect();
    assert_eq!(after, before);
}

#[test]
fn a_question_about_studies_that_changed_merges_nothing() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = small(folder.path(), 3);
    let ids: Vec<StudyId> = (0..3).map(|i| study(&mut p, i)).collect();
    select(&mut p, &[0, 1]);
    ask_merge(&mut p);
    // Another window merges one of them meanwhile: it now has a third patient.
    library(&mut p).merge_studies(ids[1], &[ids[2]]).unwrap();
    click(
        &mut p,
        "I have compared the patients, and these studies belong together",
    );
    click(&mut p, "Merge in spite of the differences");
    idle(&mut p);
    let lib = library(&mut p);
    assert_eq!(lib.shown_in(ids[0]), ids[0]);
    assert!(
        p.query_by_label_contains("the studies have changed")
            .is_some()
    );
}

/// Regions on a merged study are kept with the study of their images, so they are still
/// there when it is taken apart.
#[test]
fn regions_stay_with_the_study_of_their_images() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = small(folder.path(), 2);
    let ids: Vec<StudyId> = (0..2).map(|i| study(&mut p, i)).collect();
    let lib = library(&mut p);
    lib.merge_studies(ids[0], &[ids[1]]).unwrap();
    let saved = roi::save_one_on_every_image(&lib, ids[0]);
    assert_eq!(saved, 2);
    assert_eq!(roi::saved_regions(&lib, ids[0]), 2);
    let own = |study| {
        let mut own = lib.study_files(study).unwrap();
        own.retain(|f| f.study == study && !f.has_pixels);
        own.len()
    };
    assert_eq!((own(ids[0]), own(ids[1])), (1, 1));
    lib.unmerge(&[ids[1]]).unwrap();
    assert_eq!(roi::saved_regions(&lib, ids[0]), 1);
    assert_eq!(roi::saved_regions(&lib, ids[1]), 1);
}
