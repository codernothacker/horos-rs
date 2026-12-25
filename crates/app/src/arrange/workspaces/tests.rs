use super::*;
use crate::testing::make_test_data::compare;
use crate::testing::*;
use crate::viewer::StudyView;
use viewer_library::Library;

/// The program with "Now" and two studies of the patient beside others.
fn opened(folder: &Path) -> (Program, StudyId, StudyId, StudyId) {
    let mut p = with_data(folder, compare::STUDIES, compare::make);
    app(&mut p).report = None;
    let study = |p: &mut Program, name: &str| {
        let a = app(p);
        let rows = (0..compare::STUDIES).filter_map(|i| a.browser.row(i));
        let found: Vec<_> = rows
            .filter(|r| r.description == name)
            .map(|r| r.id)
            .collect();
        found[0]
    };
    let now = study(&mut p, "Now");
    let same = study(&mut p, "Same coordinates");
    let other = study(&mut p, "Sagittal only");
    (p, now, same, other)
}

/// Studies behind other tabs are not read further.
fn in_sight(a: &crate::app::App) -> bool {
    let read = |v: &StudyView| v.tile_series(0).is_some();
    a.views()
        .all(|v| v.settled() || (read(v) && !a.is_in_front(v.id)))
}

fn draft(p: &mut Program, study: StudyId) -> Draft {
    let session = app(p).session();
    Draft {
        session,
        study,
        sync: [false, true, true],
    }
}

fn library(p: &mut Program) -> Library {
    app(p).library().unwrap().clone()
}

#[test]
fn only_studies_of_one_patient_are_saved_and_come_back() {
    let folder = tempfile::tempdir().unwrap();
    let (mut p, now, same, other) = opened(folder.path());
    let first = app(&mut p).open(now, None).unwrap();
    app(&mut p).set_layout(first, 1, 2);
    app(&mut p).open(other, None).unwrap();
    app(&mut p).open(same, None).unwrap();
    until(&mut p, "studies", in_sight);
    let draft = draft(&mut p, now);
    let library = library(&mut p);
    let (workspace, left_out) = Workspace::new(&library, &draft, " Follow-up ").unwrap();
    assert_eq!((workspace.name.as_str(), left_out), ("Follow-up", 1));
    assert_eq!(workspace.counts(), [2, 0]);
    let opened = workspace.open(&library).unwrap();
    assert_eq!(opened.notes, Vec::<String>::new());
    assert_eq!(opened.sync, Some([false, true, true]));
    let studies = opened.session.studies.iter().map(|s| s.view.study());
    assert_eq!(studies.collect::<Vec<_>>(), [Some(now), None, Some(same)]);
    // The file names nobody.
    let text = serde_json::to_string(&workspace).unwrap();
    for name in ["Compare", "Anna", "EX-", "19600203"] {
        assert!(!text.contains(name), "{name} in {text}");
    }
    // From the study of the other patient it is about that one.
    let of_other = Draft {
        study: other,
        ..draft
    };
    let (workspace, left_out) = Workspace::new(&library, &of_other, "x").unwrap();
    assert_eq!((workspace.counts(), left_out), ([1, 0], 2));
}

#[test]
fn numbers_of_another_library_are_found_again_by_their_uids() {
    let folder = tempfile::tempdir().unwrap();
    let (mut p, now, _, other) = opened(folder.path());
    let first = app(&mut p).open(now, None).unwrap();
    until(&mut p, "study", in_sight);
    let series = app(&mut p).view(first).unwrap().tile_series(0).unwrap();
    let draft = draft(&mut p, now);
    let library = library(&mut p);
    let (good, _) = Workspace::new(&library, &draft, "x").unwrap();
    // As after the database was made again: the numbers belong to other studies and series.
    let mut text = serde_json::to_value(&good).unwrap();
    let (new_study, new_series) = (other.0, series.0 + 5000);
    text["studies"][0]["id"] = json!(new_study);
    for s in text["series"].as_array_mut().unwrap() {
        if s["id"] == json!(series.0) {
            s["id"] = json!(new_series);
        }
    }
    let view = &mut text["session"]["studies"][0]["view"];
    view["study"] = json!(new_study);
    view["tiles"][0]["series"] = json!(new_series);
    view["tiles"][0]["changes"]["mask"] = json!([[77, 0], 1.0, [0.0, 0.0]]);
    let moved: Workspace = serde_json::from_value(text.clone()).unwrap();
    let opened = moved.open(&library).unwrap();
    let view = serde_json::to_value(&opened.session.studies[0].view).unwrap();
    assert_eq!(view["study"], json!(now.0));
    assert_eq!(view["tiles"][0]["series"], json!(series.0));
    // Images have other numbers, too.
    assert!(view["tiles"][0]["changes"]["mask"].is_null());
    assert_eq!(opened.notes, Vec::<String>::new());

    // The patient has another name than then.
    text["patient"] = json!(5);
    let changed: Workspace = serde_json::from_value(text.clone()).unwrap();
    let opened = changed.open(&library).unwrap();
    assert!(opened.notes[0].contains("Check that it is the right patient"));
    // Without a UID only the same number of the same patient counts.
    text["studies"][0]["uid"] = Value::Null;
    let nobody: Workspace = serde_json::from_value(text).unwrap();
    assert!(
        nobody
            .open(&library)
            .unwrap_err()
            .contains("not in the library")
    );
    assert!(nobody.patient(&library).is_none());
}

#[test]
fn a_file_that_mixes_patients_shows_one_of_them() {
    let folder = tempfile::tempdir().unwrap();
    let (mut p, now, _, other) = opened(folder.path());
    app(&mut p).open(now, None).unwrap();
    app(&mut p).open(other, None).unwrap();
    until(&mut p, "studies", in_sight);
    let draft = draft(&mut p, now);
    let library = library(&mut p);
    let (good, _) = Workspace::new(&library, &draft, "x").unwrap();
    let uid = library.study(other).unwrap().unwrap().study_instance_uid;
    let mut mixed = good.clone();
    mixed.studies.push(KnownStudy { id: other.0, uid });
    mixed.session["studies"][1]["view"] = json!({ "version": 1, "study": other.0 });
    let opened = mixed.open(&library).unwrap();
    assert_eq!(opened.session.studies[1].view.study(), None);
    assert!(
        opened.notes[0].contains("not of this patient"),
        "{:?}",
        opened.notes
    );

    // A series that is gone, and values that make no sense.
    let mut lost = good.clone();
    lost.series[0].uids = vec!["1.2.3".into()];
    lost.series[0].id += 1000;
    let opened = lost.open(&library).unwrap();
    assert!(
        opened.notes[0].contains("not there any more"),
        "{:?}",
        opened.notes
    );
    for session in [
        json!(7),
        json!({ "studies": 4 }),
        json!({ "studies": [{ "view": 3 }] }),
    ] {
        let strange = Workspace {
            session,
            ..good.clone()
        };
        assert!(strange.open(&library).is_err());
    }
}

#[test]
fn numbers_in_saved_windows_follow_the_series() {
    let now = BTreeMap::from([(3, 30), (4, 40)]);
    let marked = |id| Marked::Keys.id(Some(SeriesId(id))).0;
    let mut window = json!({
        "tab": 1, "series": 3,
        "scene": { "phase": 3, "over": { "series": 9, "opacity": 0.5 } },
        "others": [{ "series": [3, 4] }, { "series": marked(4) }, { "series": marked(9) }]
    });
    let mut found = BTreeSet::new();
    series_in(&window, &mut found);
    assert_eq!(found, BTreeSet::from([3, 4, 9]));
    assert!(renumber(&mut window, &now));
    assert_eq!(
        window,
        json!({
            "tab": 1, "series": 30,
            "scene": { "phase": 3, "over": null },
            "others": [{ "series": [30, 40] }, { "series": marked(40) }, null]
        })
    );
    assert!(!renumber(&mut json!({ "series": 5 }), &now));
}

#[test]
fn a_damaged_file_is_kept_and_does_no_harm() {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join(FILE);
    let one = |name: &str| Workspace {
        name: name.into(),
        ..Workspace::default()
    };
    assert_eq!(read(folder.path()).unwrap(), Kept::default());
    change(folder.path(), |all| all.push(one("a"))).unwrap();
    let kept = change(folder.path(), |all| all.push(one("b"))).unwrap();
    assert_eq!(kept.all.iter().map(|w| w.id).collect::<Vec<_>>(), [1, 2]);

    // What cannot be read stays in the file.
    let mut all: Vec<Value> = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    all.push(json!({ "id": "x", "name": "from a later version" }));
    all.push(json!(5));
    std::fs::write(&file, serde_json::to_vec(&all).unwrap()).unwrap();
    let kept = change(folder.path(), |all| all.retain(|w| w.name != "a")).unwrap();
    assert_eq!((kept.all.len(), kept.strange.len()), (1, 2));
    assert_eq!(read(folder.path()).unwrap(), kept);

    std::fs::write(&file, "[{\"id\": 1,").unwrap();
    assert!(read(folder.path()).unwrap().damaged);
    let kept = change(folder.path(), |all| all.push(one("c"))).unwrap();
    assert_eq!((kept.all.len(), kept.damaged), (1, false));
    let old = std::fs::read(folder.path().join(DAMAGED)).unwrap();
    assert!(old.starts_with(b"[{\"id\": 1,"));
}

#[test]
fn a_window_is_never_larger_than_the_screen() {
    let mut window = crate::session::OpenWindow {
        size: [3000.0, 700.0],
        maximised: false,
    };
    window.fit([1920.0, 1080.0]);
    assert_eq!(window.size, [1824.0, 700.0]);
    window.fit([0.0, 0.0]);
    assert_eq!(window.size, [1824.0, 700.0]);
}
