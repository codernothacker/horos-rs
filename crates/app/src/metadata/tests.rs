//! The window with made-up files.

use super::page::MetaDataPage;
use super::*;
use crate::app::App;
use crate::testing::make_test_data::metadata::{LONG, MANY, make};
use crate::testing::*;
use eframe::egui::{Key, Modifiers, OutputCommand};
use egui_kittest::kittest::Queryable;
use std::fs;
use viewer_library::StudyQuery;

const BUTTON: &str = "Meta-Data: all DICOM elements of this image";

fn page(app: &App) -> &MetaDataPage {
    app.features.meta_data.pages.values().last().expect("a tab")
}

fn change<R>(p: &mut Program, work: impl FnOnce(&mut MetaDataPage, &mut FeatureContext) -> R) -> R {
    let done = app(p).with_features(|f, cx| {
        let page = f.meta_data.pages.values_mut().last().expect("a tab");
        work(page, cx)
    });
    done.expect("the library is open")
}

fn settle(p: &mut Program) {
    p.run_steps(3);
    until(p, "meta-data", |a| page(a).settled());
    p.run_steps(3);
}

fn program(folder: &std::path::Path) -> Program {
    let mut p = with_data(folder, 1, make);
    app(&mut p).with_features(|f, _| {
        f.meta_data.dialog = |_, _, _| Err("no dialogs in tests".into());
    });
    p
}

/// From the button of the viewer.
fn opened(folder: &std::path::Path) -> Program {
    let mut p = program(folder);
    open(&mut p, "EX-9000");
    tool(&mut p, BUTTON);
    settle(&mut p);
    p
}

fn names(a: &App) -> Vec<String> {
    let page = page(a);
    let read = page.read.as_ref().unwrap().1.as_ref().ok().unwrap();
    let of = |r: &u32| read.all.rows[*r as usize].name().into_owned();
    page.rows.iter().map(of).collect()
}

fn row(a: &App, name: &str) -> u32 {
    page(a).line_of(name).expect(name)
}

/// What the window shows of an image, without the window.
fn number(a: &App) -> Option<(usize, usize)> {
    page(a).place().map(|(at, count)| (at + 1, count))
}

#[test]
fn it_opens_beside_the_viewer_and_shows_its_image() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = opened(folder.path());
    assert_eq!(app(&mut p).features.meta_data.pages.len(), 1);
    assert_eq!(number(app(&mut p)), Some((1, 3)));
    let tab = FeatureTab(Kind::MetaData, 1);
    assert_eq!(
        app(&mut p).feature_window(tab),
        Some(true),
        "its own window"
    );

    // The next image of the viewer, the same line.
    let line = row(app(&mut p), "ImageComments");
    change(&mut p, |page, _| page.select(line, Modifiers::NONE));
    let id = view(app(&mut p)).unwrap().id;
    let go = viewer_engine::Command::GoTo(2);
    app(&mut p).view_mut(id).unwrap().apply(go);
    p.run_steps(3);
    settle(&mut p);
    assert_eq!(number(app(&mut p)), Some((3, 3)));
    let text = page(app(&mut p)).copied();
    assert!(
        text.starts_with("ImageComments (0020,4000) Comment 3 "),
        "{text}"
    );

    // Its own next image leaves the viewer where it is.
    change(&mut p, |page, _| page.step(false));
    settle(&mut p);
    assert_eq!(number(app(&mut p)), Some((2, 3)));
    assert!(!page(app(&mut p)).follows);
    assert_eq!(shown(&mut p).0, 3);

    // The button brings it back.
    tool(&mut p, BUTTON);
    settle(&mut p);
    assert_eq!(app(&mut p).features.meta_data.pages.len(), 1);
    assert_eq!(number(app(&mut p)), Some((3, 3)));
}

#[test]
fn sequences_open_and_words_are_found_inside_them() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = opened(folder.path());
    let all = names(app(&mut p));
    assert!(all.iter().any(|n| n == "PatientName"));
    assert!(all.iter().any(|n| n == "Private (EXAMPLE MAKER)"));
    assert!(!all.iter().any(|n| n == "CodeMeaning"), "still closed");

    change(&mut p, |page, cx| page.look_for("DEEPEST", cx));
    settle(&mut p);
    assert_eq!(page(app(&mut p)).found.as_ref().unwrap().len(), 1);
    // With all that it is in.
    assert_eq!(
        names(app(&mut p)),
        [
            "ViewCodeSequence",
            "Item 1",
            "ViewModifierCodeSequence",
            "Item 1",
            "CodeMeaning"
        ]
    );
    for words in ["(0010,0010)", "00100010", "0010,0010"] {
        change(&mut p, |page, cx| page.look_for(words, cx));
        settle(&mut p);
        assert_eq!(names(app(&mut p)), ["PatientName"], "{words}");
    }
    change(&mut p, |page, cx| page.look_for("not in it", cx));
    settle(&mut p);
    assert_eq!(names(app(&mut p)), [""; 0]);
    change(&mut p, |page, cx| page.look_for("", cx));
    settle(&mut p);
    assert_eq!(names(app(&mut p)), all);
}

#[test]
fn thirty_thousand_items_open_and_are_searched() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = opened(folder.path());
    change(&mut p, |page, _| page.step(true));
    settle(&mut p);
    change(&mut p, |page, _| page.open_all(true));
    settle(&mut p);
    assert!(page(app(&mut p)).rows.len() > 2 * MANY);
    change(&mut p, |page, cx| page.look_for("number 0029999", cx));
    settle(&mut p);
    let last = format!("Item {MANY}");
    let shown = names(app(&mut p));
    assert_eq!(shown[1..], [last, "CodeMeaning".to_owned()]);
    change(&mut p, |page, _| page.open_all(false));
    change(&mut p, |page, cx| page.look_for("", cx));
    settle(&mut p);
    assert!(page(app(&mut p)).rows.len() < 100);
}

#[test]
fn a_damaged_sequence_is_told_and_the_rest_is_there() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = opened(folder.path());
    change(&mut p, |page, _| {
        page.step(true);
        page.step(true);
    });
    settle(&mut p);
    let page = page(app(&mut p));
    let read = page.read.as_ref().unwrap().1.as_ref().ok().unwrap();
    assert_eq!(read.all.faults.len(), 1);
    assert!(read.all.faults[0].text.contains("damaged"));
    assert!(names(app(&mut p)).iter().any(|n| n == "PixelData"));
}

#[test]
fn lines_are_chosen_and_copied_with_the_keyboard() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let library = app(&mut p).library().unwrap();
    let study = library.studies(&StudyQuery::default()).unwrap().rows[0].id;
    // From the list of studies it is a tab.
    app(&mut p).request(ask(study, None));
    p.run_steps(2);
    settle(&mut p);
    assert_eq!(number(app(&mut p)), Some((1, 3)));
    let first = row(app(&mut p), "PatientName");
    change(&mut p, |page, _| page.select(first, Modifiers::NONE));
    p.key_press_modifiers(Modifiers::SHIFT, Key::ArrowDown);
    p.step();
    p.event(eframe::egui::Event::Copy);
    p.step();
    let copied = p
        .output()
        .platform_output
        .commands
        .iter()
        .find_map(|c| match c {
            OutputCommand::CopyText(text) => Some(text.clone()),
            _ => None,
        });
    let expected = "PatientName (0010,0010) Example^Elements\r\nPatientID (0010,0020) EX-9000";
    assert_eq!(copied.as_deref(), Some(expected));

    // The whole of a long value once it is read.
    let long = row(app(&mut p), "ImageComments");
    change(&mut p, |page, _| page.select(long, Modifiers::NONE));
    settle(&mut p);
    assert!(page(app(&mut p)).copied().len() > LONG);
    p.get_by_label_contains("Read only");
}

#[test]
fn it_is_saved_as_text_but_never_into_the_library() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = opened(folder.path());
    let library = app(&mut p).library().unwrap().root().to_owned();
    let before = files_below(folder.path());
    change(&mut p, |page, cx| page.save(library.join("a.txt"), cx));
    settle(&mut p);
    let said = page(app(&mut p)).said.clone().unwrap().unwrap_err();
    assert!(said.contains("belongs to the library"), "{said}");
    assert_eq!(files_below(&folder.path().join("data")), before);

    let to = folder.path().join("Elements");
    change(&mut p, |page, cx| page.save(to.clone(), cx));
    settle(&mut p);
    assert_eq!(
        page(app(&mut p)).said,
        Some(Ok("The meta-data are saved.".into()))
    );
    let text = fs::read_to_string(to.with_extension("txt")).unwrap();
    assert!(
        text.contains("\r\n0010,0010 PN PatientName: Example^Elements"),
        "{text}"
    );
    assert!(text.contains("0008,0104 LO CodeMeaning: Deepest text"));
    assert!(text.len() > LONG, "the whole comment");
    // The name was made by the program, so nobody was asked about it.
    change(&mut p, |page, cx| page.save(to.clone(), cx));
    settle(&mut p);
    let said = page(app(&mut p)).said.clone().unwrap().unwrap_err();
    assert!(said.contains("already"), "{said}");
    let left = fs::read_dir(folder.path()).unwrap();
    let left = left.filter(|f| {
        let name = f.as_ref().unwrap().file_name();
        name.to_string_lossy().ends_with(".part")
    });
    assert_eq!(left.count(), 0);
}

/// The originals with what is in them.
/// The window knows the places of the files from before.
#[test]
fn files_are_read_that_were_compressed_meanwhile() {
    use std::io;
    use viewer_media::{Recode, Unsuitable};
    struct Smaller;
    impl viewer_library::Recoder<Unsuitable> for Smaller {
        fn space(&self, from: &std::path::Path) -> io::Result<Result<u64, Unsuitable>> {
            Recode::Compress.space(from)
        }
        fn write(
            &self,
            from: &std::path::Path,
            to: &mut fs::File,
        ) -> io::Result<Result<(), Unsuitable>> {
            Recode::Compress.write(from, to)
        }
    }
    let folder = tempfile::tempdir().unwrap();
    let mut p = with_studies(folder.path());
    open(&mut p, "EX-0001");
    tool(&mut p, BUTTON);
    settle(&mut p);
    let library = app(&mut p).library().unwrap().clone();
    let study = library.studies(&StudyQuery::default()).unwrap().rows;
    let study = study.iter().find(|s| s.patient_id == "EX-0001").unwrap().id;
    let files = library.study_files(study).unwrap();
    let images: Vec<_> = files.iter().map(|f| f.image).collect();
    let no = Default::default();
    let done = library.recode(&images, 0, &Smaller, &no, &|_| {}).unwrap();
    assert_eq!(done.done, files.len());
    let series = page(app(&mut p)).series.unwrap();
    let last = files.iter().rfind(|f| f.series == series).unwrap().image;
    change(&mut p, |page, _| {
        page.follows = false;
        page.go_to(series, last);
    });
    settle(&mut p);
    let read = page(app(&mut p)).read.as_ref().unwrap();
    assert_eq!((read.0, read.1.as_ref().err()), (last, None));
    // The old files go with the window.
    let old = || files.iter().filter(|f| f.path.exists()).count();
    assert!(old() > 0);
    app(&mut p).with_features(|f, _| f.meta_data.pages.clear());
    let begun = std::time::Instant::now();
    while old() > 0 {
        assert!(begun.elapsed().as_secs() < 10);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

fn files_below(folder: &std::path::Path) -> Vec<Vec<u8>> {
    let data = if folder.ends_with("data") {
        folder.to_owned()
    } else {
        folder.join("data")
    };
    let mut names: Vec<_> = fs::read_dir(data.join("elements"))
        .unwrap()
        .map(|f| f.unwrap().path())
        .collect();
    names.sort();
    names.iter().map(|n| fs::read(n).unwrap()).collect()
}

#[test]
fn windows_come_back_in_the_next_session() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = opened(folder.path());
    let saved = app(&mut p)
        .with_features(|f, _| f.meta_data.save())
        .unwrap();
    app(&mut p).with_features(|f, cx| {
        f.meta_data.tab_closed(1);
        f.meta_data.restore(&saved, cx);
    });
    settle(&mut p);
    assert_eq!(number(app(&mut p)), Some((1, 3)));
}
