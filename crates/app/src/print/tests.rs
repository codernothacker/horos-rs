//! The tab with made-up studies, a made-up printer, and files.

use super::page::{MANY, Report, Target};
use super::printer::{Output, sheet};
use super::*;
use crate::app::App;
use crate::testing::make_test_data::dicom::{CT_CLASS, Canvas, Dicom, EXPLICIT, Files};
use crate::testing::make_test_data::print::make;
use crate::testing::*;
use eframe::egui::Role;
use egui_kittest::kittest::Queryable;
use std::fs;
use std::path::Path;
use std::sync::Mutex;
use std::time::Duration;
use viewer_engine::{Command as Change, Zoom};
use viewer_film::{Band, Paper, Rect, Surface};
use viewer_library::StudyQuery;

/// What it has got: finished pages, and jobs that were finished or not.
#[derive(Default)]
struct Got {
    pages: Vec<(Surface, Vec<u8>)>,
    finished: usize,
    dropped: usize,
}

#[derive(Default)]
struct MadeUp {
    got: Arc<Mutex<Got>>,
    /// Shrinks everything.
    percent: Option<i32>,
    /// Has other paper once the job begins.
    changed: bool,
    /// Has no more after so many pages.
    pages: Option<usize>,
    slow: bool,
}

fn made_up(landscape: bool, percent: Option<i32>) -> Printer {
    let mut paper: Paper = sheet("A4", landscape);
    let [width, height] = paper.size;
    // Reaches 4 mm from the left and right, and 7 mm from the top and bottom.
    paper.printable = Rect {
        x: 4.0,
        y: 7.0,
        width: width - 8.0,
        height: height - 14.0,
    };
    let dpi = [60.0, 50.0];
    let surface = Surface {
        origin: [4.0, 7.0],
        dpi,
        size: [
            ((width - 8.0) / 25.4 * dpi[0]) as u32,
            ((height - 14.0) / 25.4 * dpi[1]) as u32,
        ],
    };
    Printer {
        name: "Made-up printer".into(),
        paper,
        surface,
        percent,
        setup: Vec::new(),
    }
}

impl Printing for MadeUp {
    fn usual(&self) -> Result<Option<Printer>, String> {
        Ok(Some(made_up(false, self.percent)))
    }

    fn choose(&self, _: Option<&Printer>) -> Result<Option<Printer>, String> {
        Ok(None)
    }

    fn turned(&self, _: &Printer, landscape: bool) -> Result<Printer, String> {
        Ok(made_up(landscape, self.percent))
    }

    fn open(&self, printer: &Printer) -> Result<Box<dyn Output>, String> {
        let mut surface = printer.surface;
        if self.changed {
            surface.size[0] -= 1;
        }
        Ok(Box::new(Job {
            surface,
            got: Arc::clone(&self.got),
            most: self.pages,
            slow: self.slow,
            finished: false,
        }))
    }
}

struct Job {
    surface: Surface,
    got: Arc<Mutex<Got>>,
    most: Option<usize>,
    slow: bool,
    finished: bool,
}

impl Output for Job {
    fn surface(&self) -> Surface {
        self.surface
    }

    fn begin_page(&mut self) -> viewer_film::Result<()> {
        let mut got = self.got.lock().unwrap();
        if self.most == Some(got.pages.len()) {
            return Err(std::io::Error::from(std::io::ErrorKind::BrokenPipe).into());
        }
        got.pages.push((self.surface, Vec::new()));
        Ok(())
    }

    fn band(&mut self, band: &Band) -> viewer_film::Result<()> {
        if self.slow {
            std::thread::sleep(Duration::from_millis(5));
        }
        let mut got = self.got.lock().unwrap();
        got.pages.last_mut().unwrap().1.extend_from_slice(band.rgb);
        Ok(())
    }

    fn end_page(&mut self) -> viewer_film::Result<()> {
        let got = self.got.lock().unwrap();
        let (surface, dots) = got.pages.last().unwrap();
        assert_eq!(dots.len(), (surface.size[0] * surface.size[1] * 3) as usize);
        Ok(())
    }

    fn finish(mut self: Box<Self>) -> viewer_film::Result<()> {
        self.finished = true;
        self.got.lock().unwrap().finished += 1;
        Ok(())
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        self.got.lock().unwrap().dropped += usize::from(!self.finished);
    }
}

fn program(folder: &Path, printer: Option<MadeUp>) -> Program {
    let mut p = with_data(folder, 2, make);
    prepare(&mut p, printer);
    p
}

fn prepare(p: &mut Program, printer: Option<MadeUp>) {
    app(p).report = None;
    app(p).with_features(|f, _| {
        // Never a real one.
        f.print.printing = printer.map(|p| Arc::new(p) as Arc<dyn Printing>);
        f.print.dialog = |_, _, _| Err("no dialogs in tests".into());
    });
}

fn study(p: &mut Program, id: &str) -> StudyId {
    let library = app(p).library().unwrap();
    let rows = library.studies(&StudyQuery::default()).unwrap().rows;
    rows.iter().find(|r| r.patient_id == id).unwrap().id
}

fn ask(p: &mut Program, study: StudyId, shown: Option<SavedView>) {
    let shown = shown.map(Box::new);
    let command = Command::Print { study, shown };
    app(p).request(Request::To(Kind::Print, command));
    p.step();
    p.step();
    settle(p);
}

fn settle(p: &mut Program) {
    p.run_steps(3);
    until(p, "pages", |a| page(a).settled());
}

fn page(app: &App) -> &PrintPage {
    app.features.print.pages.values().last().expect("a tab")
}

fn change<R>(p: &mut Program, work: impl FnOnce(&mut PrintPage, &mut FeatureContext) -> R) -> R {
    let done = app(p).with_features(|f, cx| {
        let page = f.print.pages.values_mut().last().expect("a tab");
        work(page, cx)
    });
    done.expect("the library is open")
}

fn finished(p: &mut Program) -> Report {
    until(p, "report", |a| page(a).report.is_some());
    page(app(p)).report.clone().unwrap()
}

#[test]
fn a_study_is_printed_as_the_preview_shows_it() {
    let folder = tempfile::tempdir().unwrap();
    let printer = MadeUp::default();
    let got = Arc::clone(&printer.got);
    let mut p = program(folder.path(), Some(printer));
    let study = study(&mut p, "EX-6000");
    ask(&mut p, study, None);
    p.get_by_label("Made-up printer");
    p.get_by_label("Paper of the printer: 210 x 297 mm");
    // 24 images, 20 on a page.
    assert_eq!(page(app(&mut p)).pages(), 2);
    p.get_by_label("Page 1 of 2");
    assert!(
        got.lock().unwrap().pages.is_empty(),
        "nothing without a click"
    );
    let film = Arc::clone(page(app(&mut p)).film().unwrap());
    p.get_by_role_and_label(Role::Button, "Print 2 pages")
        .click();
    p.run_steps(2);
    let report = finished(&mut p);
    assert_eq!(
        report,
        Report::Printed {
            pages: 2,
            missing: 0,
            file: None
        }
    );
    p.run_steps(2);
    p.get_by_label("Sent to the printer: 2 pages.");
    let got = got.lock().unwrap();
    assert_eq!((got.pages.len(), got.finished, got.dropped), (2, 1, 0));
    // Dot for dot the film of the preview, at the dots of the printer.
    let images = work::Images::default();
    for (i, (surface, dots)) in got.pages.iter().enumerate() {
        let mut texts = viewer_film::Typesetter::new(
            p.ctx.fonts(|f| f.definitions().clone()),
            vec![Arc::new(
                egui_system_font_provider::SystemFontProvider::new(),
            )],
        );
        let mut again = Vec::new();
        let cancel = Default::default();
        film.render(i, surface, &images, &mut texts, &cancel, 50, &mut |band| {
            again.extend_from_slice(band.rgb);
            Ok(())
        })
        .unwrap();
        assert!(again == *dots, "page {i}");
    }
}

#[test]
fn choices_change_the_pages() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path(), Some(MadeUp::default()));
    let id = study(&mut p, "EX-6000");
    ask(&mut p, id, None);
    change(&mut p, |page, _| {
        page.every = 5;
        page.form.rows = 2;
        page.form.columns = 2;
        page.form.landscape = true;
    });
    settle(&mut p);
    {
        let page = page(app(&mut p));
        // Images 1, 6, 11, 16 and 21.
        let film = page.film().unwrap();
        assert_eq!(film.pages(), 2);
        let shown = |i| film.on_page(i).map(|(p, _)| p.viewport.state().frame);
        let all: Vec<_> = shown(0).chain(shown(1)).collect();
        assert_eq!(all, [0, 5, 10, 15, 20]);
        let (first, _) = film.on_page(0).next().unwrap();
        assert_eq!(first.viewport.frame_count(), 24);
        assert!(film.paper().is_landscape());
        assert_eq!(film.paper().printable.x, 4.0);
    }

    // Only what somebody has marked.
    let library = app(&mut p).library().unwrap().clone();
    let series = library.series(id).unwrap()[0].id;
    let frame = &library.frame_entries(series).unwrap()[3];
    library.set_key_image(frame.image, 0, true).unwrap();
    change(&mut p, |page, cx| {
        (page.form.rows, page.form.columns) = (1, 1);
        page.every = 1;
        page.choose(What::KeyImages, cx);
    });
    settle(&mut p);
    let film = Arc::clone(page(app(&mut p)).film().unwrap());
    let (key, _) = film.on_page(0).next().unwrap();
    assert_eq!((film.pages(), key.viewport.state().frame), (1, 3));
}

#[test]
fn many_pages_are_a_question_first() {
    let folder = tempfile::tempdir().unwrap();
    let printer = MadeUp::default();
    let got = Arc::clone(&printer.got);
    let mut p = with_data(folder.path(), 1, |folder| {
        let mut files = Files::new(folder);
        for i in 1..=MANY as u32 + 1 {
            let image = Dicom::new(6000, 1, i, CT_CLASS, "CT", "Volume")
                .patient("Example^Paper", "EX-6000", "19650101", "O")
                .signed(&Canvas::new(8, 8, i as f32), 0.0, 1.0);
            files.write(&format!("{i}.dcm"), image.bytes(EXPLICIT))?;
        }
        Ok(files.count)
    });
    prepare(&mut p, Some(printer));
    let study = study(&mut p, "EX-6000");
    ask(&mut p, study, None);
    change(&mut p, |page, _| {
        (page.form.rows, page.form.columns) = (1, 1);
    });
    settle(&mut p);
    let button = "Print 51 pages";
    p.get_by_role_and_label(Role::Button, button).click();
    p.run_steps(3);
    p.get_by_label("This makes 51 pages.");
    p.get_by_role_and_label(Role::Button, "Cancel").click();
    p.run_steps(3);
    assert!(got.lock().unwrap().pages.is_empty());
    assert!(page(app(&mut p)).report.is_none());
}

#[test]
fn what_a_view_shows_comes_out_with_its_window_and_part() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path(), None);
    open(&mut p, "EX-6000");
    let study = study(&mut p, "EX-6000");
    let id = view(app(&mut p)).unwrap().id;
    let v = app(&mut p).view_mut(id).unwrap();
    for change in [
        Change::GoTo(11),
        Change::DragWindow { dx: 33.0, dy: 8.0 },
        Change::FlipHorizontal,
        Change::SetZoom(Zoom::Scale(20.0)),
        Change::Pan { dx: 50.0, dy: 20.0 },
    ] {
        v.apply(change);
    }
    until(&mut p, "image", |a| view(a).unwrap().settled());
    let content = view(app(&mut p)).unwrap().active().unwrap();
    let on_screen = content.viewport.clone();
    // By the button of the viewer, which is in the menu at this width.
    p.get_by_label(crate::overflow::MORE).click();
    p.run_steps(4);
    p.get_by_label("Print or save as PDF").click();
    p.run_steps(3);
    settle(&mut p);
    let print = page(app(&mut p));
    assert_eq!(
        (print.study, print.what, print.pages()),
        (study, What::Shown, 1)
    );
    let film = Arc::clone(print.film().unwrap());
    let one = |film: &viewer_film::Film| film.on_page(0).next().unwrap().0.clone();
    let printed = one(&film).viewport;
    assert_eq!(printed.state(), on_screen.state());
    assert_eq!(printed.size(), on_screen.size());
    assert_eq!(printed.frame_count(), 24);

    // The whole series in the same way, with the window of the first image that was opened.
    let v = app(&mut p).view_mut(id).unwrap();
    v.apply(Change::Reset);
    let window = v.active().unwrap().viewport.windowing();
    let saved = v.save();
    ask(&mut p, study, Some(saved));
    change(&mut p, |page, cx| page.choose(What::AllSeries, cx));
    settle(&mut p);
    let film = Arc::clone(page(app(&mut p)).film().unwrap());
    let windows = film
        .on_page(0)
        .map(|(p, _)| match p.viewport.state().window {
            viewer_engine::WindowChoice::Fixed(w) => Some(w),
            _ => None,
        });
    let windows: Vec<_> = windows.collect();
    assert_eq!((window.is_some(), windows.len()), (true, 20));
    assert!(windows.into_iter().all(|w| w == window));
}

#[test]
fn a_pdf_has_its_name_only_when_it_is_complete() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path(), None);
    let study = study(&mut p, "EX-6001");
    ask(&mut p, study, None);
    // Without a printer there is only the file.
    assert!(p.query_by_label("Choose printer and paper…").is_none());
    let out = folder.path().join("out");
    fs::create_dir(&out).unwrap();
    change(&mut p, |page, cx| page.save_to(out.join("ruler"), cx));
    let path = out.join("ruler.pdf");
    let report = finished(&mut p);
    let file = Some(path.clone());
    let done = Report::Printed {
        pages: 1,
        missing: 0,
        file,
    };
    assert_eq!(report, done);
    let bytes = fs::read(&path).unwrap();
    assert!(bytes.starts_with(b"%PDF") && bytes.trim_ascii_end().ends_with(b"%%EOF"));
    assert_eq!(fs::read_dir(&out).unwrap().count(), 1);
    // Nobody was asked whether it may be replaced.
    change(&mut p, |page, cx| {
        page.report = None;
        page.save_to(out.join("ruler"), cx);
        assert!(page.wrong.is_some() && !page.is_running());
    });
    // A folder that is not there.
    change(&mut p, |page, cx| {
        page.save_to(folder.path().join("none").join("a.pdf"), cx);
    });
    assert!(matches!(finished(&mut p), Report::Failed(_)));
    // Stopped in the middle: nothing is left.
    change(&mut p, |page, cx| {
        page.report = None;
        page.save_to(out.join("second.pdf"), cx);
        page.cancel();
    });
    assert_eq!(finished(&mut p), Report::Stopped);
    assert_eq!(fs::read_dir(&out).unwrap().count(), 1);
}

#[test]
fn a_printer_that_shrinks_changes_or_stops() {
    for (printer, pages) in [
        (
            MadeUp {
                percent: Some(90),
                ..MadeUp::default()
            },
            0,
        ),
        (
            MadeUp {
                changed: true,
                ..MadeUp::default()
            },
            0,
        ),
        (
            MadeUp {
                pages: Some(1),
                ..MadeUp::default()
            },
            1,
        ),
        (
            MadeUp {
                slow: true,
                ..MadeUp::default()
            },
            1,
        ),
    ] {
        let folder = tempfile::tempdir().unwrap();
        let got = Arc::clone(&printer.got);
        let (shrinks, slow) = (printer.percent.is_some(), printer.slow);
        let mut p = program(folder.path(), Some(printer));
        let study = study(&mut p, "EX-6000");
        ask(&mut p, study, None);
        if shrinks {
            // Without a promise about the size it does not matter.
            assert!(page(app(&mut p)).ready(Target::Printer));
            change(&mut p, |page, _| page.form.true_size = true);
            settle(&mut p);
            assert!(!page(app(&mut p)).ready(Target::Printer));
            p.get_by_label_contains("The printer is set to 90 %");
            assert!(page(app(&mut p)).ready(Target::Pdf));
            continue;
        }
        change(&mut p, |page, cx| page.start(Target::Printer, cx));
        if slow {
            until(&mut p, "first page", |_| {
                !got.lock().unwrap().pages.is_empty()
            });
            change(&mut p, |page, _| page.cancel());
            assert_eq!(finished(&mut p), Report::Stopped);
        } else {
            assert!(matches!(finished(&mut p), Report::Failed(_)));
            p.run_steps(2);
            p.get_by_label_contains("Not printed completely");
        }
        let got = got.lock().unwrap();
        assert_eq!((got.pages.len(), got.finished, got.dropped), (pages, 0, 1));
    }
}

#[test]
fn a_new_start_of_the_program_brings_the_tab_back() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path(), None);
    let id = study(&mut p, "EX-6000");
    ask(&mut p, id, None);
    change(&mut p, |page, _| {
        page.patient = false;
        page.every = 7;
    });
    settle(&mut p);
    let saved = app(&mut p).features.print.save();
    let text = saved.to_string();
    assert!(!text.contains("Example") && !text.contains("EX-"), "{text}");
    app(&mut p).with_features(|f, cx| {
        f.print.pages.clear();
        f.print.restore(&saved, cx);
    });
    settle(&mut p);
    let page = page(app(&mut p));
    assert_eq!((page.study, page.every, page.patient), (id, 7, false));
    assert_eq!(page.pages(), 1);
}
