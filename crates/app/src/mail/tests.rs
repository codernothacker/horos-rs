//! From the list and from the viewer to a made-up mail program.

use super::mapi::{Draft, Outcome};
use super::*;
use crate::app::App;
use crate::testing::*;
use egui_kittest::kittest::Queryable;
use std::fs::File;
use std::io::Read;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};
use viewer_library::StudyQuery;

fn page(app: &App) -> Option<&MailPage> {
    app.features.mail.pages.values().last()
}

fn with_page<R>(p: &mut Program, work: impl FnOnce(&mut MailPage, &FeatureContext) -> R) -> R {
    let done = app(p).with_features(|f, cx| work(f.mail.pages.values_mut().last().unwrap(), cx));
    done.unwrap()
}

fn program(folder: &std::path::Path, opener: mapi::Opener) -> Program {
    let mut p = with_studies(folder);
    app(&mut p).features.mail.opener = opener;
    p
}

fn first(p: &mut Program) -> viewer_library::StudyRow {
    let library = app(p).library().unwrap().clone();
    let rows = library.studies(&StudyQuery::default()).unwrap().rows;
    let named = |r: &&viewer_library::StudyRow| r.patient_name.len() > 5 && r.image_count > 2;
    rows.iter().find(named).unwrap().clone()
}

fn prepared(app: &App) -> bool {
    page(app).is_some_and(|p| p.settled() && p.prepared.is_some())
}

/// All bytes of all files in a zip file.
fn inside(path: &std::path::Path) -> (Vec<String>, Vec<u8>) {
    let mut zip = zip::ZipArchive::new(File::open(path).unwrap()).unwrap();
    let (mut names, mut bytes) = (Vec::new(), Vec::new());
    for i in 0..zip.len() {
        let mut file = zip.by_index(i).unwrap();
        names.push(file.name().unwrap().into_owned());
        file.read_to_end(&mut bytes).unwrap();
    }
    (names, bytes)
}

fn has(bytes: &[u8], text: &str) -> bool {
    bytes.windows(text.len()).any(|w| w == text.as_bytes())
}

static DRAFTS: Mutex<Vec<(String, String, usize)>> = Mutex::new(Vec::new());

fn takes(draft: &Draft) -> Outcome {
    assert!(draft.files.iter().all(|f| f.is_file()));
    let seen = (draft.subject.clone(), draft.text.clone(), draft.files.len());
    DRAFTS.lock().unwrap().push(seen);
    Outcome::Handed
}

#[test]
fn a_study_goes_without_its_patient_unless_somebody_decides_otherwise_each_time() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path(), takes);
    let study = first(&mut p);
    app(&mut p).request(ask(vec![study.id], None));
    until(&mut p, "tab", |a| page(a).is_some());
    p.run_steps(3);
    p.get_by_label("Put 1 study into a zip file").click();
    p.run_steps(2);
    until(&mut p, "copies", prepared);
    let made = with_page(&mut p, |page, _| page.prepared.clone()).unwrap();
    let made = made.unwrap();
    assert!(!made.identified);
    let (names, bytes) = inside(&made.files[0]);
    assert!(names.len() >= study.image_count as usize);
    assert!(names.iter().all(|n| n.ends_with(".dcm")), "{names:?}");
    let family = study.patient_name.split('^').next().unwrap().to_owned();
    assert!(!has(&bytes, &family) && !has(&bytes, &study.patient_id));
    // Nothing else is left there.
    assert_eq!(std::fs::read_dir(&made.folder).unwrap().count(), 1);

    p.run_steps(3);
    p.get_by_label("Open a new message").click();
    p.run_steps(2);
    until(&mut p, "handed", |a| page(a).unwrap().outcome.is_some());
    let drafts = std::mem::take(&mut *DRAFTS.lock().unwrap());
    assert_eq!(drafts.len(), 1);
    assert!(!drafts[0].0.contains(&family) && !drafts[0].1.contains(&family));

    // The mail program may read them only when it sends the message.
    let earlier = made.folder;

    // The same with the data of the patient: a question, and another one the next time.
    with_page(&mut p, |page, cx| {
        let library = cx.services.library.clone();
        page.identified = true;
        page.prepare(&library, cx);
    });
    until(&mut p, "originals", prepared);
    let made = with_page(&mut p, |page, _| page.prepared.clone()).unwrap();
    let (_, bytes) = inside(&made.unwrap().files[0]);
    assert!(has(&bytes, &family));
    for _ in 0..2 {
        p.run_steps(3);
        p.get_by_label("Open a new message").click();
        p.run_steps(3);
        assert!(DRAFTS.lock().unwrap().is_empty());
        p.get_by_label("Open the message with patient data").click();
        p.run_steps(2);
        until(&mut p, "handed", |a| {
            page(a).unwrap().settled() && !DRAFTS.lock().unwrap().is_empty()
        });
        DRAFTS.lock().unwrap().clear();
    }
    assert!(earlier.join("DICOM study.zip").is_file());
    work::remove(&earlier);
    let folder = with_page(&mut p, |page, _| match &page.prepared {
        Some(Ok(made)) => made.folder.clone(),
        _ => unreachable!(),
    });
    // A message that is closed after one that was handed over changes nothing about that one.
    with_page(&mut p, |page, _| {
        page.receive(Step::Opened(Outcome::Closed))
    });
    let last = *app(&mut p).features.mail.pages.keys().last().unwrap();
    app(&mut p).request(Request::Close(FeatureTab(Kind::Mail, last)));
    until(&mut p, "closed", |a| a.features.mail.pages.is_empty());
    assert!(folder.exists());
    work::remove(&folder);
}

#[test]
fn pictures_are_chosen_on_the_page_for_exporting_them() {
    static ASKED: AtomicU32 = AtomicU32::new(0);
    fn none(_: &Draft) -> Outcome {
        ASKED.fetch_add(1, Ordering::Relaxed);
        Outcome::NoProgram
    }
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path(), none);
    let study = first(&mut p);
    app(&mut p).request(ask(vec![study.id], None));
    until(&mut p, "tab", |a| page(a).is_some());
    p.run_steps(3);
    p.get_by_label("Choose pictures (JPEG, PNG)…").click();
    p.run_steps(2);
    until(&mut p, "pictures", |a| {
        let pages = &a.features.movie.pages;
        pages
            .values()
            .next()
            .is_some_and(|m| m.settled() && m.ready())
    });
    p.run_steps(2);
    assert!(p.query_by_label("Save…").is_none());
    // Neither names nor dates nor descriptions in the corners.
    let movie = app(&mut p).features.movie.pages.values().next().unwrap();
    let identity = movie.film().unwrap().layout().identity;
    assert_eq!(identity, viewer_engine::Identity::HideAll);
    p.get_by_label("Into an e-mail…").click();
    p.run_steps(2);
    until(&mut p, "written", |a| {
        a.features.mail.pages.len() == 2 && prepared(a)
    });
    assert!(app(&mut p).features.movie.pages.is_empty());
    let made = with_page(&mut p, |page, _| page.prepared.clone()).unwrap();
    let made = made.unwrap();
    assert!(!made.identified);
    assert!(made.what.ends_with("pictures"), "{}", made.what);
    let family = study.patient_name.split('^').next().unwrap();
    let texts = made.files.iter().map(|f| f.to_string_lossy());
    assert!(texts.into_iter().all(|n| !n.contains(family)));
    p.run_steps(2);
    p.get_by_label("Open a new message").click();
    p.run_steps(2);
    until(&mut p, "told", |a| page(a).unwrap().outcome.is_some());
    p.run_steps(2);
    p.get_by_label_contains("There is no mail program on this computer");
    assert_eq!(ASKED.load(Ordering::Relaxed), 1);
    // Nobody has got them, so they are gone with the tab.
    assert!(made.folder.exists());
    let last = *app(&mut p).features.mail.pages.keys().last().unwrap();
    app(&mut p).request(Request::Close(FeatureTab(Kind::Mail, last)));
    until(&mut p, "closed", |a| a.features.mail.pages.len() == 1);
    assert!(!made.folder.exists());
}

/// Two studies that somebody has joined by mistake look like one.
#[test]
fn a_joined_study_of_two_patients_says_so() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path(), takes);
    let library = app(&mut p).library().unwrap().clone();
    let rows = library.studies(&StudyQuery::default()).unwrap().rows;
    let one = &rows[0];
    let other = rows
        .iter()
        .find(|r| r.patient_id != one.patient_id)
        .unwrap();
    let alone = work::studies(&library, &[one.id], true, |_, _| true).unwrap();
    assert_eq!((alone.patients, alone.warnings.len()), (1, 0));
    work::remove(&alone.folder);
    library.merge_studies(one.id, &[other.id]).unwrap();
    app(&mut p).request(ask(vec![one.id], None));
    until(&mut p, "tab", |a| page(a).is_some());
    with_page(&mut p, |page, cx| {
        page.identified = true;
        page.prepare(&library, cx);
    });
    until(&mut p, "files", prepared);
    p.run_steps(3);
    p.get_by_label_contains("The files are of 2 different patients");
    p.get_by_label("Open a new message").click();
    p.run_steps(3);
    p.get_by_label_contains("The files name 2 different patients");
}
