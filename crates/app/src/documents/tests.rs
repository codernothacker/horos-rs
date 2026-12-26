//! The page with made-up reports.

use super::*;
use crate::app::App;
use crate::testing::make_test_data::documents::{LETTER, PARAGRAPHS, STUDIES, make, pdf};
use crate::testing::*;
use eframe::egui::OutputCommand;
use egui_kittest::kittest::{NodeT, Queryable};
use std::sync::Mutex;
use viewer_dicom_core::is_report;
use viewer_library::{StudyQuery, StudyRow};

fn page(app: &App) -> &DocumentPage {
    app.features.documents.pages.values().last().expect("a tab")
}

fn change(p: &mut Program, work: impl FnOnce(&mut DocumentPage)) {
    let pages = &mut app(p).features.documents.pages;
    work(pages.values_mut().last().expect("a tab"));
}

fn settle(p: &mut Program) {
    p.run_steps(3);
    until(p, "the document", |a| {
        let pages = &a.features.documents.pages;
        !pages.is_empty() && pages.values().all(DocumentPage::settled)
    });
    p.run_steps(3);
}

/// By its date.
fn study(p: &mut Program, date: &str) -> StudyRow {
    let library = app(p).library().unwrap().clone();
    let all = library.studies(&StudyQuery::default()).unwrap().rows;
    let is_it = |s: &StudyRow| s.study_date == date && s.patient_id == "EX-9920";
    all.into_iter().find(is_it).expect("the study")
}

fn opened(folder: &std::path::Path) -> Program {
    let mut p = with_data(folder, STUDIES, make);
    let id = study(&mut p, "20260915").id;
    app(&mut p).request(ask(id, None));
    settle(&mut p);
    p
}

fn title(page: &DocumentPage) -> &str {
    assert!(matches!(page.read, Some(Ok(_))));
    page.title()
}

/// Shows the document with this title.
fn turn_to(p: &mut Program, name: &str) {
    for at in 0..page(app(p)).count() {
        change(p, |page| page.go_to(at));
        settle(p);
        if title(page(app(p))) == name {
            return;
        }
    }
    panic!("no document {name}");
}

fn words(a: &App, name: &str) -> String {
    let mut rows = page(a).rows().iter();
    rows.find(|r| r.name == name).expect(name).text.clone()
}

/// The number of the image and the day of the study in the viewer.
fn image(p: &mut Program, date: &str) -> usize {
    let id = study(p, date).id;
    until(p, "the study", |a| {
        view(a).is_some_and(|v| v.study == id && v.settled())
    });
    p.run_steps(3);
    shown(p).0
}

#[test]
fn a_report_is_read_and_leads_to_its_images() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = opened(folder.path());
    turn_to(&mut p, "Chest CT Report");
    // The day as this computer writes it.
    let day = crate::browser::date("20250310");
    let before = format!("Study {day}, CT 1  Thorax, image 3 of 12");
    let a = app(&mut p);
    // Two reports, the selection of key objects, and a PDF.
    assert_eq!(page(a).count(), 4);
    assert_eq!(words(a, "Long axis"), "8.4 mm");
    assert_eq!(words(a, "Side"), "Right");
    assert_eq!(words(a, "Person observer"), "Example, Reader");
    assert_eq!(words(a, "Measured on"), "CT 1  Thorax, image 7 of 12");
    assert_eq!(words(a, "Study before"), before);
    // The library has it, but no way leads from one patient to another.
    assert_eq!(words(a, "Not of this patient"), "Of another patient");
    assert_eq!(words(a, "Not here"), "Not in this library");
    let ways = page(a).rows().iter().filter(|r| r.way.is_some()).count();
    assert_eq!(ways, 3);

    p.get_by_label("Copy text").click();
    p.step();
    let commands = p.output().platform_output.commands.clone();
    let copied = commands.iter().find_map(|c| match c {
        OutputCommand::CopyText(text) => Some(text.clone()),
        _ => None,
    });
    let copied = copied.expect("text in the clipboard");
    assert!(copied.starts_with("Patient: Example, Document EX-9920, EX-9920, born 1960-01-01\n"));
    for line in [
        "Study of 2026-09-15\n",
        "Chest CT Report\n",
        "Findings\n",
        "Long axis: 8.4 mm\n",
    ] {
        assert!(copied.contains(line), "{copied}");
    }

    p.get_by_label("Show CT 1  Thorax, image 7 of 12").click();
    assert_eq!(image(&mut p, "20260915"), 7);
    // From where it is now, also to another study.
    let id = study(&mut p, "20260915").id;
    app(&mut p).request(ask(id, None));
    settle(&mut p);
    p.get_by_label(&format!("Show {before}")).click();
    assert_eq!(image(&mut p, "20250310"), 3);
}

/// The middle of the picture of the key objects.
fn picture(p: &Program) -> eframe::egui::Pos2 {
    let is_it =
        |n: &egui_kittest::Node| n.accesskit_node().role() == eframe::egui::accesskit::Role::Button;
    let mut all = p.query_all_by_label_contains("Key objects").filter(is_it);
    all.next().expect("the picture").rect().center()
}

#[test]
fn a_document_is_opened_from_the_pictures_of_the_series() {
    use crate::browser::View;
    let folder = tempfile::tempdir().unwrap();
    let mut p = with_data(folder.path(), STUDIES, make);
    let row = study(&mut p, "20260915");
    for view in [View::Patients, View::Table] {
        let settings = crate::browser::Settings {
            view,
            ..Default::default()
        };
        app(&mut p).browser.use_settings(&settings);
        until(&mut p, "the list", |a| a.browser.settled());
        p.run_steps(3);
        let browser = &app(&mut p).browser;
        let is_it = |i: &u32| browser.row(*i).is_some_and(|r| r.id == row.id);
        let index = (0..STUDIES).find(is_it).expect("its row");
        app(&mut p).browser.select(index, row.id);
        until(&mut p, "the series", |a| {
            a.browser.settled() && a.browser.preview().is_some_and(|s| s.len() == 4)
        });
        p.run_steps(3);
        let at = picture(&p);
        p.hover_at(at);
        p.step();
        for pressed in [true, false, true, false] {
            // In one frame, because the time between frames here is too long.
            let events = &mut p.input_mut().events;
            events.push(eframe::egui::Event::PointerButton {
                pos: at,
                button: eframe::egui::PointerButton::Primary,
                pressed,
                modifiers: Default::default(),
            });
        }
        settle(&mut p);
        assert_eq!(title(page(app(&mut p))), "For Referring Provider");
        app(&mut p).features.documents.pages.clear();
        p.get_by_label("Local Database").click();
        // Otherwise the next one would be the third click in a row.
        p.run_steps(40);
    }
    // And beside the images.
    app(&mut p).open(row.id, None);
    image(&mut p, "20260915");
    let at = picture(&p);
    p.drag_at(at);
    p.drop_at(at);
    settle(&mut p);
    assert_eq!(title(page(app(&mut p))), "For Referring Provider");
}

#[test]
fn a_long_report_is_scrolled_and_only_drawn_where_it_is_seen() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = opened(folder.path());
    turn_to(&mut p, "Long Report");
    assert_eq!(page(app(&mut p)).rows().len(), PARAGRAPHS);
    let seen = |p: &Program| -> Vec<usize> {
        let of = p.query_all_by_label_contains("Paragraph ");
        let text = of.filter_map(|n| n.accesskit_node().value().or(n.accesskit_node().label()));
        let number = |t: String| {
            let digits = t.strip_prefix("Paragraph ")?.split_whitespace().next()?;
            Some(digits.parse().expect(digits))
        };
        text.filter_map(number).collect()
    };
    let top = seen(&p);
    assert!(top.contains(&1) && top.len() < 80, "{top:?}");
    let end = page(app(&mut p)).height();
    change(&mut p, |page| page.scroll_to(end));
    // At once, and not after an empty screen.
    p.step();
    let bottom = seen(&p);
    assert!(
        bottom.contains(&PARAGRAPHS) && bottom.len() < 80,
        "{bottom:?}"
    );
}

#[test]
fn it_comes_from_the_list_and_after_a_restart() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = with_data(folder.path(), STUDIES, make);
    let id = study(&mut p, "20260915").id;
    let library = app(&mut p).library().unwrap().clone();
    let series = library.series(id).unwrap();
    let of = |name: &str| series.iter().find(|s| s.description == name).unwrap();
    for name in ["Reports", "Key objects", "Letters"] {
        assert!(may_have(of(name)), "{name}");
    }
    assert!(!may_have(of("Thorax")));
    app(&mut p).request(ask(id, Some(of("Key objects").id)));
    settle(&mut p);
    assert_eq!(title(page(app(&mut p))), "For Referring Provider");
    // The same tab.
    app(&mut p).request(ask(id, Some(of("Reports").id)));
    settle(&mut p);
    assert_ne!(title(page(app(&mut p))), "For Referring Provider");
    let saved = app(&mut p).features.documents.save();
    assert_eq!(app(&mut p).features.documents.pages.len(), 1);
    app(&mut p).with_features(|f, cx| {
        f.documents.pages.clear();
        f.documents.restore(&saved, cx);
    });
    settle(&mut p);
    let series = of("Reports").id;
    assert_eq!(page(app(&mut p)).series, Some(series));
}

/// Our own ROIs are files of the same kind.
#[test]
fn rois_are_no_documents() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = with_data(folder.path(), STUDIES, make);
    let id = study(&mut p, "20260915").id;
    let library = app(&mut p).library().unwrap().clone();
    let mut row = library.series(id).unwrap().remove(0);
    (row.modality, row.frame_count) = ("SR".into(), 0);
    row.description = "Findings".into();
    assert!(may_have(&row));
    for name in ["ROI measurements", viewer_roi::horos::SERIES_DESCRIPTION] {
        row.description = name.into();
        assert!(!may_have(&row), "{name}");
    }
    let all = library.studies(&StudyQuery::default()).unwrap().rows;
    let with_rois = all.iter().find(|s| s.patient_id == "EX-9921").unwrap();
    let files = library.study_files(with_rois.id).unwrap();
    let is_it = |f: &viewer_library::StoredFile| f.sop_class_uid.as_deref().is_some_and(is_report);
    assert_eq!(files.iter().filter(|f| is_it(f)).count(), 2);
    let papers = work::papers(&library, with_rois.id).unwrap();
    assert_eq!(papers.all.len(), 1);
    assert!(papers.all[0].name.contains("Reports"));
}

fn copied(p: &mut Program) -> String {
    p.get_by_label("Copy text").click();
    p.step();
    let commands = &p.output().platform_output.commands;
    let text = commands.iter().find_map(|c| match c {
        OutputCommand::CopyText(text) => Some(text.clone()),
        _ => None,
    });
    text.expect("text in the clipboard")
}

/// The list names one patient, and the files that were merged into it name others.
#[test]
fn a_document_of_a_merged_study_says_whose_it_is() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = with_data(folder.path(), STUDIES, make);
    let library = app(&mut p).library().unwrap().clone();
    let (first, before) = (study(&mut p, "20260915").id, study(&mut p, "20250310").id);
    let all = library.studies(&StudyQuery::default()).unwrap().rows;
    let other = all.iter().find(|s| s.patient_id == "EX-9921").unwrap().id;
    library.merge_studies(first, &[before, other]).unwrap();
    app(&mut p).request(ask(first, None));
    settle(&mut p);
    // Four of its own, and one of a part.
    assert_eq!(page(app(&mut p)).count(), 5);

    turn_to(&mut p, "Chest CT Report");
    p.get_by_label("Example, Document EX-9920, EX-9920, born 1960-01-01   Study of 2026-09-15");
    assert!(p.query_by_label_contains("The file names").is_none());
    // Still of another patient, although it is in the same study now.
    assert_eq!(
        words(app(&mut p), "Not of this patient"),
        "Of another patient"
    );

    turn_to(&mut p, "Report of Another");
    let own = "Example, Document EX-9921, EX-9921, born 1960-01-01";
    p.get_by_label(&format!("{own}   Study of 2026-09-15"));
    let listed = "Example, Document EX-9920, EX-9920";
    let warning = format!("The file names: {own}. The study in the list names: {listed}.");
    p.get_by_label(&warning);
    assert!(copied(&mut p).starts_with(&format!("Patient: {own}\n")));
    let a = app(&mut p);
    assert_eq!(words(a, "Of the first study"), "Of another patient");
    assert_eq!(words(a, "Of the same file"), "CT 1  Thorax, image 4 of 12");

    app(&mut p).with_features(|_, cx| cx.settings.viewer.hide_identity = true);
    p.run_steps(3);
    p.get_by_label("The file is of another patient than the study in the list");
    p.get_by_label_contains("Names inside the document are not.");
    assert!(p.query_by_label_contains("EX-992").is_none());
    let text = copied(&mut p);
    assert!(
        text.starts_with("The name is hidden.") && !text.contains("EX-992"),
        "{text}"
    );
    app(&mut p).with_features(|_, cx| cx.settings.viewer.hide_identity = false);

    // Both ways lead into the study that is shown.
    for (title, row, number) in [
        ("Report of Another", "Of the same file", 4),
        ("Chest CT Report", "Study before", 3),
    ] {
        app(&mut p).request(ask(first, None));
        settle(&mut p);
        turn_to(&mut p, title);
        let mut rows = page(app(&mut p)).rows().iter();
        let way = rows
            .find(|r| r.name == row)
            .and_then(|r| r.way.clone())
            .expect(row);
        assert_ne!(way.study, first);
        let label = format!("Show {}", words(app(&mut p), row));
        p.get_by_label(&label).click();
        until(&mut p, "the image", |a| {
            view(a).is_some_and(|v| {
                let shown = v.active().filter(|c| c.row.id == way.series);
                v.study == first && v.settled() && shown.is_some()
            })
        });
        p.run_steps(3);
        assert_eq!(shown(&mut p).0, number, "{title}");
    }
}

static PICKED: Mutex<Option<PathBuf>> = Mutex::new(None);
static OPENED: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

#[test]
fn a_pdf_is_shown_saved_and_only_opened_elsewhere_after_a_question() {
    let folder = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    let mut p = opened(folder.path());
    app(&mut p).features.documents.how = How {
        pick: || {
            let to = PICKED.lock().unwrap().clone();
            Box::pin(async { to })
        },
        open: |file, _| {
            OPENED.lock().unwrap().push(file.to_owned());
            Ok(())
        },
    };
    turn_to(&mut p, LETTER);
    // Windows has a reader for them, and it works in a program of its own.
    let refused = page(app(&mut p)).no_picture().map(str::to_owned);
    assert_eq!(refused.is_none(), cfg!(windows), "{refused:?}");
    if cfg!(windows) {
        assert_eq!(page(app(&mut p)).pages(), 2);
        p.get_by_label("Next page").click();
        settle(&mut p);
        p.get_by_label("Page 2 of the document");
    }

    let to = other.path().join("copy.pdf");
    *PICKED.lock().unwrap() = Some(to.clone());
    p.get_by_label("Save PDF\u{2026}").click();
    settle(&mut p);
    assert_eq!(std::fs::read(&to).unwrap(), pdf());
    // Nothing is written between the files of the library.
    let inside = app(&mut p).library().unwrap().root().join("copy.pdf");
    *PICKED.lock().unwrap() = Some(inside.clone());
    p.get_by_label("Save PDF\u{2026}").click();
    settle(&mut p);
    assert!(!inside.exists());
    p.get_by_label("Choose a folder outside of the library.");

    p.get_by_label("Open elsewhere\u{2026}").click();
    settle(&mut p);
    assert!(OPENED.lock().unwrap().is_empty(), "nobody has agreed yet");
    p.get_by_label("Cancel").click();
    settle(&mut p);
    assert!(p.query_by_label("Open a copy").is_none());
    p.get_by_label("Open elsewhere\u{2026}").click();
    p.run_steps(3);
    p.get_by_label("Open a copy").click();
    settle(&mut p);
    let opened = OPENED.lock().unwrap().clone();
    assert_eq!(opened.len(), 1);
    assert_eq!(std::fs::read(&opened[0]).unwrap(), pdf());
}
