//! A day at the desk with any studies: the list, sending, retrieving, copies without names, and
//! an export that is imported again. Only with `VIEWER_DESK_STUDIES`, folders of DICOM files
//! separated as in `PATH`. It prints numbers and times, and nothing about the studies.

use super::*;
use crate::media::export_page::ExportPage;
use crate::media::{Page, Purpose as MediaPurpose};
use std::collections::{BTreeMap, BTreeSet};
use viewer_library::{ImportOptions, StudyFilter, StudySort, display_name};

/// The files of every study, by their SOP Instance UIDs.
fn contents(library: &Library) -> BTreeMap<String, BTreeSet<String>> {
    let rows = library.studies(&StudyQuery::default()).unwrap().rows;
    let mut out = BTreeMap::new();
    for row in rows {
        let files = library.study_files(row.id).unwrap();
        let uids = files.into_iter().filter_map(|f| f.sop_instance_uid);
        let study: &mut BTreeSet<String> = out
            .entry(row.study_instance_uid.unwrap_or_default())
            .or_default();
        study.extend(uids);
    }
    out
}

fn said(what: &str, since: Instant, more: String) {
    println!(
        "DESK {what}: {:.2} s, {more}",
        since.elapsed().as_secs_f64()
    );
}

/// As [`until`], for work that takes long with large studies.
fn wait(p: &mut Program, what: &str, done: impl Fn(&App) -> bool) {
    let started = Instant::now();
    loop {
        p.step();
        if done(app(p)) {
            return;
        }
        assert!(started.elapsed() < Duration::from_secs(1200), "{what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn a_day_with_studies_of_the_user() {
    let Some(folders) = std::env::var_os("VIEWER_DESK_STUDIES") else {
        println!("VIEWER_DESK_STUDIES is not set, so nothing is tested");
        return;
    };
    let folder = tempfile::tempdir().unwrap();
    let since = Instant::now();
    let folders: Vec<_> = std::env::split_paths(&folders).collect();
    let mut p = start(folder.path().join("library"), folders);
    wait(&mut p, "import", |a| a.report.is_some() && a.browser.idle());
    app(&mut p).report = None;
    let library = app(&mut p).library().unwrap().clone();
    let all = contents(&library);
    let images: usize = all.values().map(BTreeSet::len).sum();
    said(
        "import",
        since,
        format!("{} studies, {images} files", all.len()),
    );

    // The list: every order has every study, and each is found by what it says.
    let rows = library.studies(&StudyQuery::default()).unwrap().rows;
    let since = Instant::now();
    for sort in [
        StudySort::PatientName,
        StudySort::StudyDate,
        StudySort::Modality,
    ] {
        app(&mut p).browser.sort(sort);
        wait(&mut p, "sorted", |a| a.browser.idle());
        assert_eq!(app(&mut p).browser.total(), Some(rows.len() as u32));
    }
    said("three orders", since, String::new());
    let since = Instant::now();
    let mut searches = 0;
    for row in &rows {
        for text in [
            display_name(&row.patient_name),
            row.patient_id.clone(),
            display_name(&row.referring_physician),
            row.institution.clone(),
            row.study_id.clone(),
            row.modalities.first().cloned().unwrap_or_default(),
        ] {
            if text.trim().is_empty() {
                continue;
            }
            let filter = StudyFilter {
                text,
                all_texts: true,
                ..StudyFilter::default()
            };
            let found = library.studies(&StudyQuery {
                filter,
                ..StudyQuery::default()
            });
            assert!(found.unwrap().rows.iter().any(|r| r.id == row.id));
            searches += 1;
        }
    }
    said("searches", since, format!("{searches}"));

    // Everything goes to another viewer on this computer, and is the same there.
    let other = Other::start(None);
    let config = other.node("Ward");
    // It lets this one search and fetch, too. Both have the usual AE title.
    let mut settings = other.service.settings();
    settings.listener.answers = true;
    let asker = NodeConfig::new("Desk", "127.0.0.1", 104, settings.ae_title.clone());
    other.service.add_node(&asker).unwrap();
    other.service.set_settings(&settings).unwrap();
    until(&mut p, "service", |a| desk(a).is_open());
    with_desk(&mut p, move |d, _| {
        d.common.link.ask(move |service, _| {
            service.add_node(&config).unwrap();
        });
        d.common.read_all();
    });
    until(&mut p, "nodes", |a| desk(a).common.nodes.len() == 1);
    let since = Instant::now();
    let ids: Vec<StudyId> = rows.iter().map(|r| r.id).collect();
    app(&mut p).request(Request::To(Kind::Pacs, Command::SendStudies(ids)));
    wait(&mut p, "dialog", |a| {
        desk(a).send.as_ref().is_some_and(|s| s.found.is_some())
    });
    let ward = id(&mut p, "Ward");
    with_desk(&mut p, |d, _| {
        let dialog = d.send.as_mut().unwrap();
        dialog.node = Some(ward);
        dialog.send(&d.common);
    });
    let whole: usize = images;
    let there = other.library.clone();
    wait(&mut p, "sent", |_| {
        contents(&there).values().map(BTreeSet::len).sum::<usize>() >= whole
    });
    assert!(contents(&other.library) == all, "not everything arrived");
    said("sent", since, format!("{images} files"));

    // Two studies are deleted here and come back.
    let mut small = rows.clone();
    small.sort_by_key(|r| r.image_count);
    let gone: Vec<StudyId> = small.iter().take(2).map(|r| r.id).collect();
    library.delete_studies(&gone).unwrap();
    let since = Instant::now();
    tab(&mut p, QUERY);
    search(&mut p, true);
    searched(&mut p);
    assert_eq!(desk(app(&mut p)).query.rows.len(), all.len());
    with_desk(&mut p, |d, _| {
        d.query.select_all();
        d.query.fetch_selected(&d.common, &mut d.retrieves, true);
    });
    wait(&mut p, "retrieved", |a| {
        let list = &desk(a).retrieves.list;
        !list.is_empty() && list.iter().all(|r| !r.is_running())
    });
    let now = library.clone();
    wait(&mut p, "stored", |_| contents(&now).len() == all.len());
    assert!(contents(&library) == all, "not everything came back");
    said("retrieved", since, format!("{} studies", gone.len()));

    // Each patient is asked for, and only studies of the same one are without a doubt.
    let since = Instant::now();
    for row in &rows {
        let patient = viewer_pacs::PatientKey {
            name: row.patient_name.clone(),
            id: row.patient_id.clone(),
            birth_date: row.patient_birth_date.clone(),
        };
        if !patient.can_be_found() {
            continue;
        }
        let command = Command::QueryPatient(patient);
        app(&mut p).request(Request::To(Kind::Pacs, command));
        p.run_steps(3);
        with_desk(&mut p, |d, cx| {
            if d.query.asks_patient {
                d.query.ask_for_patient(&d.common, cx);
            }
        });
        searched(&mut p);
        let found = &desk(app(&mut p)).query.rows;
        assert!(!found.is_empty(), "a patient is not found");
        for r in found.iter().filter(|r| r.doubts.is_empty()) {
            assert!(r.study.patient_id == row.patient_id, "another patient");
        }
    }
    said("patients asked for", since, String::new());

    // Copies with new names, which come into the library.
    let since = Instant::now();
    let out = folder.path().join("copies");
    std::fs::create_dir(&out).unwrap();
    let ids: Vec<StudyId> = library
        .studies(&StudyQuery::default())
        .unwrap()
        .rows
        .iter()
        .map(|r| r.id)
        .collect();
    app(&mut p).request(Request::To(Kind::Pacs, Command::Anonymize(ids)));
    p.run_steps(3);
    with_desk(&mut p, |d, _| {
        d.export.picked(Purpose::ExportFolder, &out);
        d.export.names.own = true;
        d.export.import = true;
    });
    wait(&mut p, "patients", |a| desk(a).export.settled());
    with_desk(&mut p, |d, cx| {
        d.export.names.number_them();
        d.export.start(&d.common, cx);
        assert!(d.export.wrong.is_none(), "{:?}", d.export.wrong);
    });
    wait(&mut p, "copies", |a| {
        desk(a).export.outcome.is_some() && desk(a).export.settled()
    });
    let (written, total, look) = with_desk(&mut p, |d, cx| {
        let outcome = d.export.outcome.as_ref().unwrap();
        assert!(outcome.stopped.is_none(), "{:?}", outcome.stopped);
        let numbers = (outcome.written, outcome.total, outcome.items.len());
        d.export.looked = true;
        if d.export.finished.is_none() {
            d.export.finish(&d.common, cx);
        }
        numbers
    });
    wait(&mut p, "import of the copies", |a| {
        desk(a).export.finished.is_some() && a.importing().is_none() && a.report.is_some()
    });
    let now = library.studies(&StudyQuery::default()).unwrap().rows;
    let copies: Vec<_> = now
        .iter()
        .filter(|r| r.patient_id.starts_with("Case "))
        .collect();
    assert!(!copies.is_empty());
    for copy in &copies {
        let old = |r: &&viewer_library::StudyRow| {
            (!r.patient_id.is_empty() && r.patient_id == copy.patient_id)
                || (r.patient_birth_date.len() == 8
                    && r.patient_birth_date == copy.patient_birth_date)
        };
        assert!(rows.iter().find(old).is_none(), "a copy says whose it is");
    }
    let text = format!(
        "{written} of {total} files, {look} to look at, {} studies came back",
        copies.len()
    );
    said("copies without names", since, text);

    // An export is a whole library again.
    let since = Instant::now();
    app(&mut p).report = None;
    let ids: Vec<StudyId> = now
        .iter()
        .filter(|r| !r.patient_id.starts_with("Case "))
        .map(|r| r.id)
        .collect();
    app(&mut p).request(Request::To(Kind::Media, Command::Export(ids)));
    p.run_steps(3);
    let target = folder.path().join("export");
    std::fs::create_dir(&target).unwrap();
    let with_page =
        |p: &mut Program, work: &mut dyn FnMut(&mut ExportPage, &mut FeatureContext)| {
            let done = app(p).with_features(|f, cx| {
                for page in f.media.pages.values_mut() {
                    if let Page::Export(page) = page {
                        work(page, cx);
                    }
                }
            });
            done.unwrap();
        };
    wait(&mut p, "sources", |a| a.features.media.settled());
    with_page(&mut p, &mut |page, cx| {
        page.picked(MediaPurpose::Folder, &target);
        page.name = "set".into();
        page.start(cx);
        assert!(page.wrong.is_none(), "{:?}", page.wrong);
    });
    wait(&mut p, "export", |a| {
        let mut pages = a.features.media.pages.values();
        pages.any(|p| matches!(p, Page::Export(e) if e.outcome.is_some() && !e.is_running()))
    });
    let again = tempfile::tempdir().unwrap();
    let again = Library::open(again.path().join("library")).unwrap();
    let import = again
        .import(vec![target], ImportOptions::default())
        .unwrap();
    import.wait().unwrap();
    assert!(contents(&again) == all, "the export is not everything");
    said("export and import", since, format!("{images} files"));
}
