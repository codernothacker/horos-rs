//! Speed with 20,000 images, and the public test files.

use std::time::Instant;

use super::*;

#[test]
fn queries_with_twenty_thousand_images() {
    let t = Setup::new();
    // 199 studies of 50 images and one of 10,050 in one series.
    t.library.insert_generated_rows((1..=20_000).map(|i| {
        let study = if i <= 9_950 { (i - 1) / 50 + 1 } else { 200 };
        (study, i)
    }));
    let timed = |what: &str, f: &dyn Fn() -> usize| {
        let start = Instant::now();
        let n = f();
        let time = start.elapsed();
        println!("{what}: {n} rows in {:.2} ms", time.as_secs_f64() * 1e3);
        // Very wide, so that a busy machine does not fail the test.
        assert!(time < Duration::from_secs(2), "{what} took {time:?}");
        n
    };
    let list = |query: &StudyQuery| t.library.studies(query).unwrap().rows.len();
    assert_eq!(timed("all studies", &|| list(&StudyQuery::default())), 200);
    let search = StudyQuery {
        filter: StudyFilter {
            text: "nummer patient".into(),
            modalities: vec!["CT".into()],
            ..Default::default()
        },
        sort: StudySort::ImageCount,
        limit: Some(50),
        ..Default::default()
    };
    assert_eq!(timed("search, first page", &|| list(&search)), 50);
    let query = StudyQuery {
        sort: StudySort::ImageCount,
        limit: Some(1),
        ..Default::default()
    };
    let largest = t.library.studies(&query).unwrap().rows.remove(0);
    assert_eq!(largest.image_count, 10_050);
    let series = t.library.series(largest.id).unwrap();
    timed("series of the largest study", &|| {
        t.library.series(largest.id).unwrap().len()
    });
    let frames = timed("frames of 10,050 images", &|| {
        t.library.frames(series[0].id).unwrap().len()
    });
    assert_eq!(frames, 10_050);
}

#[test]
fn sorting_ten_thousand_studies() {
    let t = Setup::new();
    let images = (1..=10_000).map(|i| (i, i));
    t.library.insert_generated_rows(images);
    let query = |sort, limit| StudyQuery {
        sort,
        limit,
        ..Default::default()
    };
    let all = t.library.studies(&query(StudySort::StudyDate, None));
    let all: Vec<StudyId> = all.unwrap().rows.iter().map(|r| r.id).collect();
    let notes = all.iter().map(|id| {
        let title = "Comment 3".into();
        let text = format!("text {}", id.0 % 100);
        Annotation::Note(*id, StudyNote { title, text })
    });
    t.library.fill_in(&notes.collect::<Vec<_>>()).unwrap();
    for name in ["A", "B"] {
        let album = t.library.create_album(name).unwrap();
        t.library.add_to_album(album, &all).unwrap();
    }
    for sort in [
        StudySort::StudyDate,
        StudySort::PerformingPhysician,
        StudySort::Comment3,
        StudySort::Albums,
    ] {
        let start = Instant::now();
        let page = t.library.studies(&query(sort, Some(100))).unwrap();
        let time = start.elapsed();
        println!("{sort:?}: {:.1} ms", time.as_secs_f64() * 1e3);
        assert_eq!(page.rows.len(), 100);
        assert!(time < Duration::from_secs(2), "{sort:?} took {time:?}");
    }
    let start = Instant::now();
    let query = query(StudySort::PatientName, None);
    t.library.other_patient(&query, all[0], true).unwrap();
    println!("next patient: {:?}", start.elapsed());
}

/// `VIEWER_CORPUS=<folder> cargo test -p viewer-library corpus -- --nocapture`
#[test]
fn corpus() {
    let Some(corpus) = std::env::var_os("VIEWER_CORPUS") else {
        eprintln!("VIEWER_CORPUS is not set: the corpus import is skipped");
        return;
    };
    let t = Setup::new();
    let start = Instant::now();
    let job = t
        .library
        .import(vec![corpus.clone().into()], ImportOptions::default())
        .unwrap();
    let mut problems = std::collections::BTreeMap::new();
    let mut summary = ImportSummary::default();
    for event in &job.events {
        match event {
            ImportEvent::FileFailed(issue) => {
                *problems.entry(issue.problem.to_string()).or_insert(0) += 1;
            }
            ImportEvent::Finished(s) => summary = s,
            ImportEvent::Conflict { .. }
            | ImportEvent::Imported(_)
            | ImportEvent::LeftOut(_)
            | ImportEvent::Progress { .. } => {}
        }
    }
    println!(
        "import in {:.2} s: {summary:?}",
        start.elapsed().as_secs_f64()
    );
    println!("problems: {problems:#?}");
    assert_eq!(summary.stopped, None);
    assert!(summary.imported > 100);
    assert_consistent(&t.library);

    let start = Instant::now();
    let (mut made, mut failed, mut split) = (0, 0, 0);
    for study in t.library.studies(&StudyQuery::default()).unwrap().rows {
        for series in t.library.series(study.id).unwrap() {
            split += u32::from(!series.split_label.is_empty());
            if let Some(entry) = series.representative {
                match t.library.thumbnail(entry.image, entry.source.frame) {
                    Ok(_) => made += 1,
                    Err(_) => failed += 1,
                }
            }
        }
    }
    println!(
        "thumbnails: {made} made, {failed} failed in {:.2} s",
        start.elapsed().as_secs_f64()
    );
    println!("{split} display series are parts of a DICOM series");
    let start = Instant::now();
    let again = import(&t.library, corpus.into(), ImportMode::Copy);
    println!("again in {:.2} s", start.elapsed().as_secs_f64());
    assert_eq!((again.imported, again.restored), (0, 0));
    assert_eq!(again.conflicts, 0);
    assert_eq!(
        again.duplicates,
        summary.imported + summary.duplicates + summary.conflicts
    );
    let mut kinds = std::collections::BTreeMap::new();
    for conflict in t.library.conflicts().unwrap() {
        let found = t.library.differences(conflict.id).unwrap();
        let names: Vec<_> = found.attributes.into_iter().map(|a| a.tag).collect();
        let kind = format!("{:?}, same pixels: {:?}", conflict.kind, found.same_pixels);
        println!("{kind}: {} attributes", names.len());
        *kinds.entry(kind).or_insert(0) += 1;
    }
    println!("conflicts: {kinds:#?}");
}

#[test]
fn receiving_one_by_one() {
    let t = Setup::new();
    let incoming = t.library.incoming_dir();
    let files: Vec<_> = (1..=100)
        .map(|i| {
            let path = incoming.join(format!("{i}.dcm"));
            Dicom::new(1, 1, i).size(512, 512).write(&path);
            path
        })
        .collect();
    let start = Instant::now();
    for path in &files {
        t.library.import_received(path).unwrap();
    }
    println!(
        "100 received files in {:.2} s",
        start.elapsed().as_secs_f64()
    );
    assert_eq!(t.only_study().image_count, 100);
}

/// Side length of the images in `VIEWER_TEST_SIZE`, 64 when it is not set.
#[test]
#[ignore = "only prints times"]
fn known_files_again() {
    let size = std::env::var("VIEWER_TEST_SIZE").map_or(64, |s| s.parse().unwrap());
    let t = Setup::new();
    for i in 1..=2000 {
        t.add(&format!("{i}"), &Dicom::new(1, 1, i).size(size, size));
    }
    assert_eq!(t.import().imported, 2000);
    for _ in 0..3 {
        let start = Instant::now();
        assert_eq!(t.import().duplicates, 2000);
        println!(
            "2,000 known files of {size} x {size} again in {:.2} s",
            start.elapsed().as_secs_f64()
        );
    }
    let incoming = t.library.incoming_dir();
    for i in 1..=200 {
        Dicom::new(1, 1, i)
            .size(size, size)
            .write(&incoming.join(i.to_string()));
    }
    let start = Instant::now();
    for path in files_in(&incoming) {
        let got = t.library.import_received(&path).unwrap();
        assert!(matches!(got, Received::Duplicate { .. }));
    }
    println!(
        "200 known files received again in {:.2} s",
        start.elapsed().as_secs_f64()
    );
}
