//! The way of a report, with made-up studies and without LibreOffice.

use super::*;
use crate::app::App;
use crate::testing::make_test_data::report::{make, pdf};
use crate::testing::*;
use eframe::egui::Role;
use egui_kittest::kittest::{NodeT, Queryable};
use std::cell::RefCell;
use std::fs;
use std::io::Read;
use std::time::Duration;
use viewer_dicom_core::DicomFile;
use viewer_library::StudyRow;
use viewer_report::{Compared, Content, Found, Subject, default_template, fill, pdf_of};

thread_local! {
    /// The file that the user picks.
    static PICKED: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
}
/// What was opened in other programs, by all tests.
static OPENED: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

fn opened(path: &Path, _: &mut dyn FnMut()) -> Result<(), String> {
    lock(&OPENED).push(path.to_owned());
    Ok(())
}

fn quiet(p: &mut Program) {
    let app = app(p);
    app.report = None;
    let report = &mut app.features.report;
    report.office = || None;
    report.opener = opened;
    report.dialog = |_, _, done| {
        done(PICKED.with(|p| p.borrow().clone()));
        Ok(())
    };
}

fn program(folder: &Path) -> Program {
    let mut p = with_data(folder, 1, make);
    quiet(&mut p);
    p
}

fn study(p: &mut Program) -> StudyRow {
    app(p).browser.row(0).unwrap().clone()
}

fn page(app: &App) -> &ReportPage {
    app.features.report.pages.values().last().expect("a tab")
}

fn drafts(app: &App) -> Vec<Info> {
    let uid = page(app).uid();
    app.features.report.of_study(uid.as_deref())
}

fn show(p: &mut Program) {
    let study = study(p).id;
    app(p).request(Request::To(Kind::Report, Command::Reports(study)));
    until(p, "tab", |a| {
        !a.features.report.pages.is_empty() && a.features.report.settled()
    });
    p.run_steps(2);
}

fn click(p: &mut Program, label: &str) {
    let role = match label.ends_with("patient.") {
        true => Role::CheckBox,
        false => Role::Button,
    };
    // A menu of the menu bar can have the same name.
    let all = p.query_all_by_role_and_label(role, label);
    let last = all.max_by(|a, b| a.rect().top().total_cmp(&b.rect().top()));
    last.expect("the button").click();
    p.run_steps(3);
}

fn odt(text: &str) -> Vec<u8> {
    let content = Content {
        fields: [("institutionName".to_owned(), text.to_owned())].into(),
        ..Content::default()
    };
    fill(&default_template().unwrap(), &content).unwrap().odt
}

fn text_of(odt: &Path) -> String {
    let mut zip = zip::ZipArchive::new(fs::File::open(odt).unwrap()).unwrap();
    let mut text = String::new();
    let mut content = zip.by_name("content.xml").unwrap();
    content.read_to_string(&mut text).unwrap();
    text
}

fn state(p: &mut Program) -> &'static str {
    until(p, "list", |a| a.browser.idle());
    p.run_steps(3);
    let row = study(p);
    app(p).features.report.states.of(&row)
}

/// Finishes the newest draft with a PDF that says this.
fn pick(p: &mut Program, folder: &Path, text: &str) {
    let path = folder.join("mine.pdf");
    fs::write(&path, pdf(text)).unwrap();
    PICKED.with(|p| *p.borrow_mut() = Some(path));
    click(p, "Finish with a PDF of yours…");
    until(p, "PDF", |a| page(a).pdf().is_some() && page(a).settled());
    p.run_steps(2);
}

/// The program that the tests are in cannot draw a page, so the PDF must be opened in another.
fn look(p: &mut Program) {
    assert!(!page(app(p)).may_finish());
    click(p, "Open the PDF in another program");
}

#[test]
fn a_report_is_written_finished_and_replaced() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let row = study(&mut p);
    assert_eq!(state(&mut p), "");
    let library = app(&mut p).library().unwrap().clone();
    let series = library.series(row.id).unwrap()[0].id;
    let entry = library.frame_entries(series).unwrap()[4].clone();
    let key = (entry.image, entry.source.frame);
    library.set_key_image(key.0, key.1, true).unwrap();
    show(&mut p);
    p.get_by_label("There is no draft for this study.");
    click(&mut p, "New report");
    until(&mut p, "draft", |a| drafts(a).len() == 1);
    until(&mut p, "copy", |a| {
        matches!(drafts(a)[0].state, State::Kept(_))
    });
    let draft = drafts(app(&mut p)).remove(0);
    let text = text_of(&draft.document);
    let name = viewer_library::display_name(&row.patient_name);
    assert!(
        text.contains(&name) && text.contains(&row.patient_id),
        "{text}"
    );
    assert!(
        text.contains("Pictures/key-image-1.png") && text.contains("image 5"),
        "{text}"
    );
    assert!(text.contains(&dates::of(&row.study_date)));
    assert_eq!(state(&mut p), "Draft");
    assert_eq!(page(app(&mut p)).error, None);

    // It is opened in the program of the user.
    click(&mut p, "Edit");
    until(&mut p, "editor", |_| {
        lock(&OPENED).contains(&draft.document)
    });
    // Windows asks for a program first, and the page says so while the user looks for one.
    app(&mut p).features.report.opener = |_, asks| {
        asks();
        Ok(())
    };
    click(&mut p, "Edit");
    until(&mut p, "question", |a| page(a).asked);
    p.run_steps(2);
    assert!(p.query_by_label(crate::shell::ASKS).is_some());
    app(&mut p).features.report.opener = |_, _| Err("There is no program.".into());
    click(&mut p, "Edit");
    until(&mut p, "error", |a| page(a).error.is_some());
    assert!(!page(app(&mut p)).asked);
    p.run_steps(2);
    assert!(p.query_by_label("There is no program.").is_some());
    app(&mut p).features.report.opener = opened;

    // The PDF of somebody else.
    pick(&mut p, folder.path(), "Sample, Bob EX-9");
    let no = Found::No;
    assert_eq!(
        page(app(&mut p)).compared(),
        Some(Compared::Text { name: no, id: no })
    );
    look(&mut p);
    assert!(!page(app(&mut p)).may_finish());
    p.get_by_label_contains("The name of the patient is not in the text of the PDF.");
    p.get_by_label_contains("The ID of the patient is not in the text of the PDF.");
    p.get_by_label(&dates::of(&row.study_date));
    let finish = p.get_by_label("Finish the report");
    assert!(finish.accesskit_node().is_disabled());
    click(
        &mut p,
        "I have compared the PDF with the study. It is the right patient.",
    );
    assert!(page(app(&mut p)).may_finish());
    click(&mut p, "Cancel");
    assert_eq!(page(app(&mut p)).versions.len(), 0);

    // The right one.
    let words = format!("{name} {}", row.patient_id);
    pick(&mut p, folder.path(), &words);
    look(&mut p);
    assert!(
        page(app(&mut p)).may_finish(),
        "{:?}",
        page(app(&mut p)).compared()
    );
    click(&mut p, "Finish the report");
    until(&mut p, "finished", |a| {
        page(a).done == Some(1) && page(a).versions.len() == 1
    });
    p.run_steps(2);
    p.get_by_label("Version 1 is finished and in the library.");
    let first = page(app(&mut p)).versions[0].clone();
    let bytes = fs::read(&first.path).unwrap();
    assert_eq!(
        pdf_of(&DicomFile::open(&first.path).unwrap()),
        Some(pdf(&words))
    );
    until(&mut p, "nothing open", |a| !drafts(a)[0].open);
    until(&mut p, "row", |a| {
        a.browser
            .row(0)
            .is_some_and(|r| r.image_count == row.image_count + 1)
    });
    assert_eq!(state(&mut p), "Finished");

    // It is written again, and the new version names the first.
    fs::write(&draft.document, odt("Again")).unwrap();
    until(&mut p, "second state", |a| drafts(a)[0].kept.len() == 2);
    assert_eq!(state(&mut p), "New draft");
    pick(&mut p, folder.path(), &words);
    look(&mut p);
    click(&mut p, "Finish the report");
    until(&mut p, "second", |a| {
        page(a).done == Some(2) && page(a).versions.len() == 2
    });
    let versions = page(app(&mut p)).versions.clone();
    let second = versions.iter().find(|v| !v.replaced).unwrap();
    let uid = first.version.object.sop_instance_uid.clone();
    assert_eq!(second.version.before, [uid]);
    assert_eq!(fs::read(&first.path).unwrap(), bytes);

    // A finished one is opened as a copy, which is gone afterwards.
    app(&mut p).with_features(|f, cx| {
        f.report.want(1, Wanted::Open(second.path.clone()), cx);
    });
    let work = library.root().join(WORK);
    let is_copy =
        |path: &PathBuf| path.starts_with(&work) && fs::read(path).is_ok_and(|b| b == pdf(&words));
    until(&mut p, "copy", |_| lock(&OPENED).iter().any(is_copy));
    app(&mut p).close();
    assert!(!work.exists());
}

#[test]
fn the_only_draft_is_opened_at_once() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let count = |document: &Path| lock(&OPENED).iter().filter(|p| *p == document).count();
    show(&mut p);
    click(&mut p, "New report");
    until(&mut p, "draft", |a| {
        drafts(a).len() == 1 && a.features.report.settled()
    });
    let first = drafts(app(&mut p)).remove(0).document;
    let before = count(&first);
    // Once for each press of the button, and not with every picture of the page.
    show(&mut p);
    until(&mut p, "program", |_| count(&first) == before + 1);
    p.run_steps(5);
    assert_eq!(count(&first), before + 1);
    app(&mut p).settings_mut().report.direct = false;
    show(&mut p);
    p.run_steps(5);
    assert_eq!(count(&first), before + 1);
    app(&mut p).settings_mut().report.direct = true;

    // Of two, the user chooses one.
    click(&mut p, "New report");
    until(&mut p, "draft", |a| {
        drafts(a).len() == 2 && a.features.report.settled()
    });
    let second = drafts(app(&mut p)).remove(0).document;
    let both = |_: ()| count(&first) + count(&second);
    let before = both(());
    show(&mut p);
    p.run_steps(5);
    assert_eq!(both(()), before);
}

#[test]
fn templates_are_chosen_from_a_list() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    show(&mut p);
    let mut add = |name: &str, text: &str| {
        let path = folder.path().join(name);
        fs::write(&path, odt(text)).unwrap();
        PICKED.with(|p| *p.borrow_mut() = Some(path.clone()));
        click(&mut p, "Add a template\u{2026}");
        until(&mut p, "template", |a| {
            a.settings().report.template.as_ref() == Some(&path)
        });
        path
    };
    let knee = add("Knee.odt", "Of the knee");
    let skull = add("Skull.odt", "Of the skull");
    assert_eq!(
        app(&mut p).settings_mut().report.templates,
        [knee.clone(), skull]
    );
    p.get_by_role_and_label(Role::ComboBox, "Template").click();
    p.run_steps(3);
    p.get_by_label("Knee.odt").click();
    p.run_steps(3);
    assert_eq!(
        app(&mut p).settings_mut().report.template.as_ref(),
        Some(&knee)
    );
    click(&mut p, "New report");
    until(&mut p, "draft", |a| drafts(a).len() == 1);
    let document = drafts(app(&mut p)).remove(0).document;
    assert!(text_of(&document).contains("Of the knee"));
    // The file stays.
    click(&mut p, "Take it off the list");
    let settings = &app(&mut p).settings_mut().report;
    assert!(settings.template.is_none() && settings.templates.len() == 1 && knee.exists());
}

#[test]
fn drafts_outlive_the_program() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    show(&mut p);
    click(&mut p, "New report");
    until(&mut p, "draft", |a| drafts(a).len() == 1);
    let draft = drafts(app(&mut p)).remove(0);
    // Saved right before the end.
    fs::write(&draft.document, odt("Last")).unwrap();
    let library = app(&mut p).library().unwrap().root().to_owned();
    app(&mut p).close();
    drop(p);
    // And once more while the program does not run. A version had no time to be imported.
    fs::write(&draft.document, odt("Later")).unwrap();
    let id = library.join(DRAFTS).join(&draft.id);
    let mut waits = Draft::open(&id).unwrap();
    assert_eq!(waits.kept().len(), 2);
    let image = {
        let opened = Library::open_within(&library, Duration::from_secs(20)).unwrap();
        let study = opened.studies(&Default::default()).unwrap().rows[0].id;
        let files = opened.study_files(study).unwrap();
        let image = files.iter().find(|f| f.has_pixels).unwrap();
        DicomFile::open(&image.path).unwrap()
    };
    let (reference, bytes) = viewer_report::finish(&viewer_report::NewReport {
        image: &image,
        pdf: &pdf("Waits"),
        title: "Report",
        sources: &[],
        before: &[],
        software: &work::software(),
        now: (viewer_report::Day::new(2026, 12, 24).unwrap(), [1, 2, 3]),
    })
    .unwrap();
    waits
        .finish(1, &reference.sop_instance_uid, &bytes)
        .unwrap();
    drop(waits);

    let mut p = start(library, Vec::new());
    until(&mut p, "library", |a| a.library_open() && a.browser.idle());
    quiet(&mut p);
    show(&mut p);
    until(&mut p, "copy", |a| drafts(a)[0].kept.len() == 3);
    let info = drafts(app(&mut p)).remove(0);
    assert!(info.finished[0].waits.is_none() && info.open);
    assert_eq!(page(app(&mut p)).versions.len(), 1);

    // An earlier state, and the end of the draft.
    p.get_by_label_contains("Saved states").click();
    p.run_steps(30);
    assert_eq!(p.get_all_by_label("Go back to this").count(), 3);
    app(&mut p).with_features(|f, cx| {
        let wanted = Wanted::GoBack {
            draft: info.id.clone(),
            copy: 1,
            is_closed: false,
        };
        f.report.want(1, wanted, cx);
    });
    until(&mut p, "fourth state", |a| drafts(a)[0].kept.len() == 4);
    let kept = drafts(app(&mut p)).remove(0).kept;
    assert_eq!(
        fs::read(&kept[0].path).unwrap(),
        fs::read(&info.document).unwrap()
    );
    click(&mut p, "Discard…");
    click(&mut p, "Discard");
    until(&mut p, "discarded", |a| drafts(a).is_empty());
    assert!(
        id.parent()
            .unwrap()
            .join("discarded")
            .join(&info.id)
            .is_dir()
    );
}

/// Dots of the first key image that are not gray.
fn coloured(odt: &Path) -> usize {
    let mut zip = zip::ZipArchive::new(fs::File::open(odt).unwrap()).unwrap();
    let mut bytes = Vec::new();
    let mut picture = zip.by_name("Pictures/key-image-1.png").unwrap();
    picture.read_to_end(&mut bytes).unwrap();
    let mut reader = png::Decoder::new(std::io::Cursor::new(bytes))
        .read_info()
        .unwrap();
    let mut rgb = vec![0; reader.output_buffer_size().unwrap()];
    reader.next_frame(&mut rgb).unwrap();
    let dots = rgb.as_chunks::<3>().0;
    dots.iter()
        .filter(|d| d[0].abs_diff(d[1]) > 40 || d[1].abs_diff(d[2]) > 40)
        .count()
}

#[test]
fn saved_rois_are_on_the_key_images() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let row = study(&mut p);
    let library = app(&mut p).library().unwrap().clone();
    let series = library.series(row.id).unwrap();
    let series = series.iter().find(|s| s.frame_count > 0).unwrap().id;
    let entry = library.frame_entries(series).unwrap()[3].clone();
    let key = library.set_key_image(entry.image, entry.source.frame, true);
    key.unwrap();
    show(&mut p);
    let begin = |p: &mut Program, count: usize| {
        p.get_by_role_and_label(Role::Button, "New report").click();
        until(p, "draft", |a| drafts(a).len() == count);
        until(p, "settled", |a| page(a).settled());
        p.run_steps(2);
        assert_eq!(page(app(p)).error, None);
        let known: Vec<PathBuf> = drafts(app(p)).into_iter().map(|d| d.document).collect();
        known
    };

    // Usually without names.
    let first = begin(&mut p, 1).remove(0);
    let text = text_of(&first);
    // 34 pixels of 2 mm.
    for wanted in ["Diameter", "6.800 cm", "Region 1", "cm²", " HU"] {
        assert!(text.contains(wanted), "{wanted}: {text}");
    }
    let notes = page(app(&mut p)).notes.clone();
    let said = |what: &str| notes.iter().any(|n| n.starts_with(what));
    assert_eq!(notes.len(), 2, "{notes:?}");
    assert!(
        said("2 ROIs are drawn on the key images without the name")
            && said("1 ROI is not drawn, because names and texts")
    );
    let without = coloured(&first);
    assert!(without > 500, "{without}");
    app(&mut p).settings_mut().report.names = true;
    let both = begin(&mut p, 2);
    let second = both.iter().find(|d| **d != first).unwrap();
    assert_eq!(page(app(&mut p)).notes, [""; 0]);
    let with = coloured(second);
    assert!(with > without + 300, "{with}, {without}");
    app(&mut p).with_features(|f, cx| {
        let id = f.report.drafts.values();
        let id = id.map(|k| &k.info).find(|i| i.document == first);
        let id = id.unwrap().id.clone();
        f.report.want(1, Wanted::Discard(id), cx);
    });
    until(&mut p, "one draft", |a| drafts(a).len() == 1);
    p.run_steps(2);

    // Nothing has changed.
    let words = format!(
        "{} {}",
        viewer_library::display_name(&row.patient_name),
        row.patient_id
    );
    pick(&mut p, folder.path(), &words);
    assert!(p.query_by_label_contains("not as when").is_none());
    click(&mut p, "Cancel");
    // One is moved, and one is deleted.
    crate::roi::save_elsewhere(&library, row.id, |rois| {
        rois[0].shape = rois[0].shape.translated(3.0, 0.0);
        rois.remove(2);
    });
    pick(&mut p, folder.path(), &words);
    p.get_by_label_contains("2 saved ROIs are not as when this report was begun.");
    look(&mut p);
    // Another one while the PDF is looked at.
    crate::roi::save_elsewhere(&library, row.id, |rois| rois.truncate(1));
    click(&mut p, "Finish the report");
    until(&mut p, "refused", |a| page(a).error.is_some());
    assert_eq!(page(app(&mut p)).versions.len(), 0);
    until(&mut p, "PDF", |a| {
        page(a).pdf().is_some() && page(a).settled()
    });
    p.run_steps(2);
    p.get_by_label_contains("3 saved ROIs are not as when this report was begun.");
    look(&mut p);
    click(&mut p, "Finish the report");
    until(&mut p, "finished", |a| page(a).done == Some(1));
}

/// Of merged studies only what is of the patient of the report is in it, with the date of its
/// study when there are several.
#[test]
fn nothing_of_another_patient_is_in_a_report() {
    use super::work::{Origin, Prepared, Wish, finish_report, new_report, prepare};
    use crate::testing::make_test_data::report::make_some;
    let folder = tempfile::tempdir().unwrap();
    let studies = [
        (8001, "EX-A", "20260105"),
        (8002, "EX-A", "20250203"),
        (8003, "EX-B", "20240307"),
    ];
    let mut p = with_data(folder.path(), 3, |data| make_some(data, &studies));
    let library = app(&mut p).library().unwrap().clone();
    let rows: Vec<StudyRow> = (0..3)
        .map(|i| app(&mut p).browser.row(i).unwrap().clone())
        .collect();
    let [now, before, other] =
        studies.map(|(_, _, date)| rows.iter().find(|r| r.study_date == date).unwrap());
    let key = |study: &StudyRow| {
        let series = library.series(study.id).unwrap();
        let series = series.iter().find(|s| s.frame_count > 0).unwrap().id;
        let entry = library.frame_entries(series).unwrap()[1].clone();
        let set = library.set_key_image(entry.image, entry.source.frame, true);
        set.unwrap();
    };
    [now, before, other].into_iter().for_each(key);
    let drafts = Drafts::new(folder.path().join("drafts"));
    let wish = || Wish {
        study: now.id,
        measurements: true,
        key_images: true,
        names: true,
        template: None,
        replaces: Vec::new(),
        fonts: Default::default(),
    };
    let made = |wish| {
        let (draft, notes) = new_report(&library, &drafts, wish).unwrap();
        let text = text_of(&draft.document());
        (draft, text, notes)
    };
    let count = |text: &str, what: &str| text.matches(what).count();

    // Another patient alone.
    library.merge_studies(now.id, &[other.id]).unwrap();
    let (draft, text, notes) = made(wish());
    assert!(text.contains("Pictures/key-image-1.png"), "{text}");
    assert!(!text.contains("Pictures/key-image-2.png"), "{text}");
    assert_eq!(count(&text, "Diameter"), 1, "{text}");
    let said = "Left out, because they are of another patient: 1 key image and 3 ROIs.";
    assert!(notes.iter().any(|n| n.ends_with(said)), "{notes:?}");
    drop(draft);

    // And an earlier study of the same one.
    library.merge_studies(now.id, &[before.id]).unwrap();
    let (draft, text, notes) = made(wish());
    assert!(text.contains("Pictures/key-image-2.png"), "{text}");
    assert!(!text.contains("Pictures/key-image-3.png"), "{text}");
    assert_eq!(count(&text, "Diameter"), 2, "{text}");
    for (study, times) in [(now, true), (before, true), (other, false)] {
        let place = format!("Series 1 of {}, image 2", dates::of(&study.study_date));
        // In the table, and below the image.
        assert_eq!(count(&text, &place) >= 2, times, "{place}: {text}");
    }
    assert!(notes.iter().any(|n| n.ends_with(said)), "{notes:?}");

    // The finished one refers to no image of the other, and what happens there changes nothing.
    crate::roi::save_elsewhere(&library, other.id, |rois| rois.truncate(1));
    let watch = Watch::start(|_, _| {}).unwrap();
    let draft = watch.add(draft);
    let mine = folder.path().join("mine.pdf");
    fs::write(&mine, pdf("EX-A")).unwrap();
    let cancel = Default::default();
    let from = Origin::File(&mine);
    let Ok(Prepared::Ready(mut ready)) = prepare(&library, now.id, &draft, true, from, &cancel)
    else {
        panic!("no PDF");
    };
    assert_eq!(ready.changed, 0);
    let done = finish_report(
        &library,
        now.id,
        &draft,
        &mut ready,
        "Report",
        folder.path(),
    );
    assert_eq!(done, Ok(1));
    let files = library.study_files(now.id).unwrap();
    let report = files.iter().find(|f| work::is_report(f)).unwrap();
    let bytes = fs::read(&report.path).unwrap();
    let names = |study: &StudyRow| {
        let mut own = files.iter().filter(|f| f.study == study.id && f.has_pixels);
        own.any(|f| {
            let uid = f.sop_instance_uid.as_ref().unwrap().as_bytes();
            bytes.windows(uid.len()).any(|w| w == uid)
        })
    };
    assert_eq!([now, before, other].map(names), [true, true, false]);
}

/// The images of one study cannot be read, and another patient's study is merged into it.
#[test]
fn a_report_never_takes_the_patient_of_a_merged_study() {
    use super::work::{Origin, Prepared, Wish, finish_report, new_report, prepare};
    let folder = tempfile::tempdir().unwrap();
    let mut p = with_studies(folder.path());
    let library = app(&mut p).library().unwrap().clone();
    let of = |patient: &str| {
        let rows = (0..3).map(|i| app(&mut p).browser.row(i).unwrap().clone());
        let row = rows.collect::<Vec<_>>();
        row.into_iter().find(|r| r.patient_id == patient).unwrap()
    };
    let [shown, other] = ["EX-0001", "EX-0002"].map({
        let mut of = of;
        move |n| of(n)
    });
    let drafts = Drafts::new(folder.path().join("drafts"));
    let watch = Watch::start(|_, _| {}).unwrap();
    let wish = || Wish {
        study: shown.id,
        measurements: false,
        key_images: false,
        names: false,
        template: None,
        replaces: Vec::new(),
        fonts: Default::default(),
    };
    library.merge_studies(shown.id, &[other.id]).unwrap();
    let (draft, notes) = new_report(&library, &drafts, wish()).unwrap();
    assert_eq!(draft.subject().patient_id, "EX-0001");
    assert!(notes.iter().any(|n| n.contains("ANOTHER PATIENT")));
    let of_other = Subject {
        patient_id: "EX-0002".into(),
        study_instance_uid: other.study_instance_uid.clone().unwrap(),
    };
    let word = odt("x");
    let foreign = watch.add(drafts.create(of_other, &word).unwrap());
    let draft = watch.add(draft);

    let mine = folder.path().join("mine.pdf");
    fs::write(&mine, pdf("EX-0001")).unwrap();
    let cancel = Default::default();
    let ready = |draft: &Shared| {
        let from = Origin::File(&mine);
        match prepare(&library, shown.id, draft, true, from, &cancel)? {
            Prepared::Ready(ready) => Ok(ready),
            Prepared::AskClosed => Err("asked".to_owned()),
        }
    };
    let error = ready(&foreign).err().unwrap();
    assert!(error.contains("another patient"), "{error}");
    let mut good = ready(&draft).unwrap();
    let mut finish = |draft: &Shared| {
        finish_report(
            &library,
            shown.id,
            draft,
            &mut good,
            "Report",
            folder.path(),
        )
    };
    let error = finish(&foreign).unwrap_err();
    assert!(error.contains("another patient"), "{error}");

    let files = library.study_files(shown.id).unwrap();
    let own = files.iter().filter(|f| f.study == shown.id && f.has_pixels);
    let lost: Vec<_> = own
        .map(|f| (f.path.clone(), fs::read(&f.path).unwrap()))
        .collect();
    for (path, _) in &lost {
        fs::remove_file(path).unwrap();
    }
    for error in [
        new_report(&library, &drafts, wish()).err().unwrap(),
        ready(&draft).err().unwrap(),
        finish(&draft).unwrap_err(),
    ] {
        assert!(
            error.starts_with("No image of the study can be read"),
            "{error}"
        );
    }
    for study in [shown.id, other.id] {
        assert!(!work::has_finished(&library, study));
    }

    // With its images it goes to its own study.
    for (path, bytes) in &lost {
        fs::write(path, bytes).unwrap();
    }
    assert_eq!(finish(&draft), Ok(1));
    let reports = |study| {
        let files = library.study_files(study).unwrap();
        files
            .iter()
            .filter(|f| f.study == study && work::is_report(f))
            .count()
    };
    assert_eq!((reports(shown.id), reports(other.id)), (1, 0));

    // A report of the other study is not replaced from here.
    let (versions, _) = work::versions(&library, shown.id).unwrap();
    let uid = versions[0].version.object.sop_instance_uid.clone();
    library.unmerge(&[other.id]).unwrap();
    library.merge_studies(other.id, &[shown.id]).unwrap();
    let wish = Wish {
        study: other.id,
        replaces: vec![uid],
        ..wish()
    };
    let error = new_report(&library, &drafts, wish).err().unwrap();
    assert!(error.contains("merged into this one"), "{error}");
}

/// Also when they were imported for a study that is merged into the one of the page. The
/// answer comes later, as the window does not wait for the database.
#[test]
fn a_page_is_read_again_after_an_import() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = with_studies(folder.path());
    quiet(&mut p);
    let library = app(&mut p).library().unwrap().clone();
    let shown = study(&mut p).id;
    let [other, stranger] = [1, 2].map(|i| app(&mut p).browser.row(i).unwrap().id);
    library.merge_studies(shown, &[other]).unwrap();
    app(&mut p).request(Request::To(Kind::Report, Command::Reports(shown)));
    until(&mut p, "tab", |a| {
        !a.features.report.pages.is_empty() && a.features.report.settled()
    });
    let imported = |p: &mut Program, study| {
        app(p).with_features(|f, cx| f.get_mut(Kind::Report).imported(&[study], cx));
    };
    library.set_study_comment(shown, "Later").unwrap();
    imported(&mut p, stranger);
    p.run_steps(20);
    assert_ne!(page(app(&mut p)).comment(), Some("Later"));
    imported(&mut p, other);
    until(&mut p, "the page", |a| page(a).comment() == Some("Later"));
}

/// Each batch of an import is told to all features. While it goes on, an answer of the database
/// can take seconds, and the window would stand still. An open study asks in the background.
#[test]
fn an_import_does_not_ask_the_database_on_the_windows_thread() {
    use viewer_library::questions_of_this_thread as asked;
    let folder = tempfile::tempdir().unwrap();
    let mut p = with_studies(folder.path());
    quiet(&mut p);
    let ids: Vec<StudyId> = (0..3)
        .map(|i| app(&mut p).browser.row(i).unwrap().id)
        .collect();
    let tell = |p: &mut Program| {
        let before = asked();
        app(p).with_features(|f, cx| {
            for kind in Kind::ALL {
                f.get_mut(*kind).imported(&ids, cx);
            }
        });
        asked() - before
    };
    assert_eq!(tell(&mut p), 0);
    // Nor for an open page of a report.
    show(&mut p);
    assert_eq!(tell(&mut p), 0);
    until(&mut p, "the page", |a| a.features.report.settled());
    // And neither does anything else while files are imported.
    app(&mut p).open(ids[0], None);
    until(&mut p, "the study", |a| a.pictures_ready());
    let more = folder.path().join("more");
    make_test_data::browser::make_some(&more, 40).unwrap();
    let before = asked();
    app(&mut p).import(vec![more]);
    until(&mut p, "import", |a| a.report.is_some());
    p.run_steps(20);
    assert_eq!(asked() - before, 0);
}
