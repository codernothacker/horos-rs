//! The tab with a DICOM printer that runs in the test.

#[path = "../../../dicom-print/tests/common/printer.rs"]
mod server;

use super::page::{Report, Target};
use super::tests::*;
use super::*;
use crate::testing::*;
use eframe::egui::Role;
use egui_kittest::kittest::Queryable;
use server::{Manner, TestPrinter, text};
use viewer_dicom_print::{Color, FilmSize, Medium, Printer as DicomPrinter};

const NAME: &str = "Film";

fn settings(server: &TestPrinter) -> DicomPrinter {
    DicomPrinter {
        name: NAME.into(),
        host: "127.0.0.1".into(),
        port: server.port(),
        ae_title: "PRINTER".into(),
        our_ae_title: "TEST".into(),
        film: FilmSize::In8x10,
        dpi: 60.0,
        ..DicomPrinter::default()
    }
}

/// A tab with the study of 24 images, 20 on a page, for this printer.
fn opened(folder: &std::path::Path, printer: DicomPrinter) -> Program {
    let mut p = program(folder, None);
    app(&mut p).settings_mut().print.dicom_printers = vec![printer];
    app(&mut p).settings_mut().print.dicom = Some(NAME.into());
    let study = study(&mut p, "EX-6000");
    ask(&mut p, study, None);
    p
}

fn start(p: &mut Program) {
    change(p, |page, cx| page.start(Target::Printer, cx));
}

#[test]
fn a_film_is_what_the_preview_shows() {
    let folder = tempfile::tempdir().unwrap();
    let server = TestPrinter::start(Manner::default());
    let mut p = opened(folder.path(), settings(&server));
    p.get_by_label("Film of the printer: 203 x 254 mm");
    p.get_by_label("Blue film, Grey");
    assert!(server.calls().is_empty(), "nothing without a click");
    let film = Arc::clone(page(app(&mut p)).film().unwrap());
    let surface = page(app(&mut p)).printer.as_ref().unwrap().surface;
    p.get_by_role_and_label(Role::Button, "Print 2 pages")
        .click();
    p.run_steps(2);
    let report = finished(&mut p);
    assert!(matches!(
        report,
        Report::Printed {
            pages: 2,
            missing: 0,
            ..
        }
    ));
    p.run_steps(2);
    p.get_by_label("The printer says that all of them are printed.");

    let films = server.films();
    assert_eq!(films.len(), 2);
    // 203.2 mm without 5 mm at each side, with 60 dots per inch: 456.4.
    assert_eq!(films[0].size(), [456, 576]);
    assert_eq!(text(&films[0].film, &[0x2010_0050]), "8INX10IN");
    assert_eq!(text(&films[0].film, &[0x2010_0040]), "PORTRAIT");
    let mut texts = typesetter(p.ctx.fonts(|f| f.definitions().clone()));
    for (i, sent) in films.iter().enumerate() {
        let mut dots = Vec::new();
        let (images, cancel) = (Images::default(), Default::default());
        film.render(i, &surface, &images, &mut texts, &cancel, 64, &mut |band| {
            dots.extend(
                band.rgb
                    .as_chunks::<3>()
                    .0
                    .iter()
                    .map(|c| match (c[0], c[1], c[2]) {
                        (r, g, b) if r == g && g == b => r,
                        (r, g, b) => {
                            let light =
                                f64::from(r) * 0.299 + f64::from(g) * 0.587 + f64::from(b) * 0.114;
                            light.round() as u8
                        }
                    }),
            );
            Ok(())
        })
        .unwrap();
        let sent = sent.dots();
        assert!(
            sent.iter().zip(&dots).all(|(a, b)| a.abs_diff(*b) <= 1) && sent.len() == dots.len(),
            "page {i}"
        );
        // Black around the images, and the name of the patient in white.
        assert_eq!(sent[0], 0);
        // Thin letters of few dots are not all white.
        let bright = sent[..456 * 40].iter().filter(|v| **v > 100).count();
        assert!(bright > 100, "{bright}");
    }
}

#[test]
fn a_film_without_the_name_is_not_printed() {
    let folder = tempfile::tempdir().unwrap();
    let server = TestPrinter::start(Manner::default());
    let mut p = opened(folder.path(), settings(&server));
    change(&mut p, |page, _| page.patient = false);
    settle(&mut p);
    assert!(!page(app(&mut p)).ready(Target::Printer));
    assert!(page(app(&mut p)).ready(Target::Pdf));
    start(&mut p);
    p.run_steps(3);
    assert!(server.calls().is_empty());
}

#[test]
fn what_goes_wrong_in_the_middle_is_said() {
    let folder = tempfile::tempdir().unwrap();
    let server = TestPrinter::start(Manner {
        refuses: Some(("print film", 2, 0xC602)),
        ..Manner::default()
    });
    let mut p = opened(folder.path(), settings(&server));
    start(&mut p);
    let Report::Failed(why) = finished(&mut p) else {
        panic!("it failed");
    };
    assert!(why.contains("its queue is full"), "{why}");
    assert!(why.contains("Page 1 was accepted before that"), "{why}");
    p.run_steps(2);
    p.get_by_label(&format!("Not printed completely: {why}"));
}

#[test]
fn a_printer_that_is_silent_can_be_stopped_and_the_window_goes_on() {
    let folder = tempfile::tempdir().unwrap();
    let server = TestPrinter::start(Manner {
        sleeps: Some(("set image", 1)),
        ..Manner::default()
    });
    let mut p = opened(folder.path(), settings(&server));
    start(&mut p);
    server.until("the page", |s| s.calls().iter().any(|c| c == "set image"));
    p.run_steps(5);
    p.get_by_role_and_label(Role::Button, "Cancel").click();
    p.run_steps(2);
    assert_eq!(finished(&mut p), Report::Stopped);
    assert!(server.films().is_empty());
}

#[test]
fn true_size_colour_and_paper() {
    let folder = tempfile::tempdir().unwrap();
    let server = TestPrinter::start(Manner::default());
    let printer = DicomPrinter {
        color: Color::Rgb,
        medium: Medium::Paper,
        copies: 2,
        ..settings(&server)
    };
    let mut p = opened(folder.path(), printer);
    change(&mut p, |page, _| {
        page.form.true_size = true;
        page.form.landscape = true;
        (page.form.rows, page.form.columns, page.every) = (1, 1, 24);
    });
    settle(&mut p);
    p.get_by_label("Paper, Colour, 2 copies");
    start(&mut p);
    finished(&mut p);
    let films = server.films();
    assert_eq!(films.len(), 1);
    let sent = &films[0];
    assert!(sent.color);
    // 244 mm with 60 dots per inch are 576.4, so 576 of them are 243.84 mm.
    assert_eq!(sent.size(), [576, 456]);
    assert_eq!(text(&sent.image, &[0x2020_0030]), "243.840");
    assert_eq!(text(&sent.film, &[0x2010_0040]), "LANDSCAPE");
    assert_eq!(text(&sent.session, &[0x2000_0010]), "2");
    assert_eq!(sent.dots()[..3], [255; 3]);
}

#[test]
fn a_printer_is_added_checked_changed_and_removed() {
    let folder = tempfile::tempdir().unwrap();
    let server = TestPrinter::start(Manner::default());
    let mut p = program(folder.path(), None);
    let id = study(&mut p, "EX-6000");
    ask(&mut p, id, None);
    assert!(p.query_by_label("Print 2 pages").is_none());
    p.get_by_label("Add DICOM printer…").click();
    p.run_steps(2);
    p.get_by_role_and_label(Role::Button, "Save").click();
    p.run_steps(2);
    p.get_by_label("Give the printer a name.");
    let wanted = settings(&server);
    change(&mut p, |page, _| {
        page.editor.as_mut().unwrap().printer = wanted.clone();
    });
    p.run_steps(2);
    p.get_by_label("Check connection").click();
    p.run_steps(2);
    settle(&mut p);
    p.run_steps(2);
    p.get_by_label("The printer answers: Test Printer.");
    p.get_by_role_and_label(Role::Button, "Save").click();
    p.run_steps(2);
    settle(&mut p);
    p.get_by_label("Print 2 pages");
    let print = &app(&mut p).settings_mut().print;
    assert_eq!(print.dicom_printers, std::slice::from_ref(&wanted));
    assert_eq!(print.dicom.as_deref(), Some(NAME));
    // It outlives the program.
    let stored = serde_json::to_value(print).unwrap();
    assert_eq!(serde_json::from_value::<Settings>(stored).unwrap(), *print);

    // The preview follows a change that another tab makes.
    app(&mut p).settings_mut().print.dicom_printers[0].film = FilmSize::A4;
    p.run_steps(2);
    settle(&mut p);
    p.run_steps(2);
    p.get_by_label("Film of the printer: 210 x 297 mm");

    p.get_by_label("Change…").click();
    p.run_steps(6);
    p.get_by_label("Remove…").click();
    // Until the lower part has its new height.
    p.run_steps(6);
    p.get_by_role_and_label(Role::Button, "Remove").click();
    p.run_steps(2);
    settle(&mut p);
    assert!(app(&mut p).settings_mut().print.dicom_printers.is_empty());
    assert!(p.query_by_label("Print 2 pages").is_none());
}

#[test]
fn the_settings_lead_to_the_film_printers() {
    let folder = tempfile::tempdir().unwrap();
    let server = TestPrinter::start(Manner::default());
    let mut p = program(folder.path(), None);
    app(&mut p).settings_mut().print.dicom_printers = vec![settings(&server)];
    app(&mut p).settings_mut().print.dicom = Some(NAME.into());
    let page = FeatureTab(Kind::Print, crate::print::PRINTERS);
    app(&mut p).request(Request::Show(page));
    p.run_steps(3);
    assert!(
        app(&mut p).features.print.pages.is_empty(),
        "without a study"
    );
    p.get_by_role_and_label(Role::Button, NAME).click();
    p.run_steps(2);
    let edited = app(&mut p).features.print.printers.editor.as_mut();
    edited.expect("its fields").printer.name = "Second floor".into();
    p.get_by_role_and_label(Role::Button, "Save").click();
    p.run_steps(2);
    let print = &app(&mut p).settings_mut().print;
    assert_eq!(print.dicom_printers[0].name, "Second floor");
    assert_eq!(print.dicom.as_deref(), Some("Second floor"));
}
