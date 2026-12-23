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
            ImportEvent::Conflict { .. } | ImportEvent::Progress { .. } => {}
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
    assert_eq!(again.duplicates, summary.imported + summary.duplicates);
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
