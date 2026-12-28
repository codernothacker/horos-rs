//! The tab with made-up studies, a made-up printer, and files.

use super::page::{MANY, Report, Target};
use super::printer::{Output, PerSheet, per_sheet, sheet};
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
use viewer_film::{Band, Mark, Paper, Rect, Surface};
use viewer_library::StudyQuery;
use viewer_roi::{Point, Roi, Shape};

/// What it has got: finished pages, and jobs that were finished or not.
#[derive(Default)]
struct Got {
    pages: Vec<(Surface, Vec<u8>)>,
    finished: usize,
    dropped: usize,
}

#[derive(Default)]
pub struct MadeUp {
    got: Arc<Mutex<Got>>,
    /// Shrinks everything.
    percent: Option<i32>,
    per_sheet: Option<PerSheet>,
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
        per_sheet: PerSheet::Known(1),
        setup: Vec::new(),
        dicom: None,
    }
}

impl MadeUp {
    fn printer(&self, landscape: bool) -> Printer {
        let printer = made_up(landscape, self.percent);
        Printer {
            per_sheet: self.per_sheet.unwrap_or(printer.per_sheet),
            ..printer
        }
    }
}

impl Printing for MadeUp {
    fn usual(&self) -> Result<Option<Printer>, String> {
        Ok(Some(self.printer(false)))
    }

    fn choose(&self, _: Option<&Printer>) -> Result<Option<Printer>, String> {
        Ok(None)
    }

    fn turned(&self, _: &Printer, landscape: bool) -> Result<Printer, String> {
        Ok(self.printer(landscape))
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

    fn finish(mut self: Box<Self>) -> viewer_film::Result<Vec<printer::Note>> {
        self.finished = true;
        self.got.lock().unwrap().finished += 1;
        Ok(Vec::new())
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        self.got.lock().unwrap().dropped += usize::from(!self.finished);
    }
}

pub fn program(folder: &Path, printer: Option<MadeUp>) -> Program {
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

pub fn study(p: &mut Program, id: &str) -> StudyId {
    let library = app(p).library().unwrap();
    let rows = library.studies(&StudyQuery::default()).unwrap().rows;
    rows.iter().find(|r| r.patient_id == id).unwrap().id
}

pub fn ask(p: &mut Program, study: StudyId, shown: Option<SavedView>) {
    let shown = shown.map(Box::new);
    let command = Command::Print { study, shown };
    app(p).request(Request::To(Kind::Print, command));
    p.step();
    p.step();
    settle(p);
}

pub fn settle(p: &mut Program) {
    p.run_steps(3);
    until(p, "pages", |a| page(a).settled());
}

pub fn page(app: &App) -> &PrintPage {
    app.features.print.pages.values().last().expect("a tab")
}

pub fn change<R>(
    p: &mut Program,
    work: impl FnOnce(&mut PrintPage, &mut FeatureContext) -> R,
) -> R {
    let done = app(p).with_features(|f, cx| {
        let page = f.print.pages.values_mut().last().expect("a tab");
        work(page, cx)
    });
    done.expect("the library is open")
}

pub fn finished(p: &mut Program) -> Report {
    until(p, "report", |a| page(a).report.is_some());
    page(app(p)).report.clone().unwrap()
}

/// The button of the viewer.
fn click_print(p: &mut Program) {
    tool(p, "Print or save as PDF");
}

/// What the page says while it is drawn must not change the size of the page.
#[test]
fn the_preview_comes_in_a_narrow_window() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path(), None);
    for width in [560.0, 600.0, 640.0, 680.0] {
        p.set_size(eframe::egui::vec2(width, 560.0));
        let study = study(&mut p, "EX-6000");
        ask(&mut p, study, None);
        assert_eq!(page(app(&mut p)).trouble(), None, "{width}");
    }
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
    // By the button of the viewer.
    click_print(&mut p);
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

/// The longest white run in the rows through the image, in mm. It is mostly black.
fn longest(surface: &Surface, dots: &[u8]) -> f64 {
    let rows = dots.chunks_exact(surface.size[0] as usize * 3);
    let runs = rows.map(|row| {
        let pixels = row.as_chunks::<3>().0.iter();
        if pixels.clone().filter(|p| p[0] < 60).count() * 5 < pixels.len() {
            return 0;
        }
        // The paper is white, too.
        let first = pixels.clone().position(|p| p[0] < 60).unwrap_or(0);
        let last = pixels.clone().rposition(|p| p[0] < 60).unwrap_or(0);
        let inside = pixels.take(last).skip(first).map(|p| p[0] > 128);
        let (mut best, mut now) = (0, 0);
        for light in inside {
            now = if light { now + 1 } else { 0 };
            best = best.max(now);
        }
        best
    });
    f64::from(runs.max().unwrap()) * 25.4 / surface.dpi[0]
}

/// What was set by hand in the viewer comes out of the printer, and the page knows of it.
#[test]
fn sizes_and_values_by_hand_are_on_the_paper() {
    let folder = tempfile::tempdir().unwrap();
    let got = Arc::new(Mutex::new(Got::default()));
    let printer = MadeUp {
        got: Arc::clone(&got),
        ..MadeUp::default()
    };
    let mut p = program(folder.path(), Some(printer));
    open(&mut p, "EX-6001");
    let id = view(app(&mut p)).unwrap().id;
    fn by_hand(
        p: &mut Program,
        id: crate::viewer::ViewId,
        work: impl FnOnce(&mut crate::roi::Rois),
        says: &str,
    ) {
        // In front of the page.
        let study = app(p).view(id).unwrap().study;
        assert_eq!(app(p).open(study, None), Some(id));
        let v = app(p).view_mut(id).unwrap();
        v.rois_mut().set_tool(Some(viewer_roi_tools::Tool::Select));
        until(p, "description", |a| {
            view(a).is_some_and(|v| v.settled() && v.rois().is_described(0))
        });
        work(app(p).view_mut(id).unwrap().rois_mut());
        p.run_steps(3);
        until(p, "a text", |a| {
            let labels = view(a).unwrap().rois().labels();
            let mut lines = labels.iter().flat_map(|l| &l.lines);
            view(a).unwrap().settled() && lines.any(|l| l.contains(says))
        });
        let v = app(p).view_mut(id).unwrap();
        v.rois_mut().close_panels();
        v.rois_mut().set_tool(None);
        p.run_steps(2);
    }
    let print = |p: &mut Program| {
        let study = study(p, "EX-6001");
        let shown = app(p).view(id).unwrap().save();
        ask(p, study, Some(shown));
        change(p, |page, cx| {
            page.form.true_size = true;
            page.choose_printer(cx);
        });
        settle(p);
        until(p, "printer", |a| page(a).ready(Target::Printer));
        change(p, |page, cx| page.start(Target::Printer, cx));
        let report = finished(p);
        assert!(
            matches!(
                report,
                Report::Printed {
                    pages: 1,
                    missing: 0,
                    ..
                }
            ),
            "{report:?}"
        );
        let film = Arc::clone(page(app(p)).film().unwrap());
        let header = Arc::clone(&film.on_page(0).next().unwrap().0.header);
        let last = got.lock().unwrap().pages.pop().unwrap();
        (header, longest(&last.0, &last.1), last)
    };
    by_hand(
        &mut p,
        id,
        |r| {
            let area = [[140.5, 90.5], [220.5, 130.5]];
            r.draw(0, viewer_roi_tools::Tool::Rect, &area, false)
                .unwrap();
        },
        "Area 12.800 cm\u{b2}",
    );
    let (header, mm, before) = print(&mut p);
    assert!(!header.by_hand && !header.changed);
    // 200 columns of 0.5 mm, and two dots of 0.17 mm at the ends.
    assert!((mm - 100.0).abs() < 0.4, "{mm}");

    // 0.4 and 0.64 mm: 80 columns by 40 rows.
    by_hand(
        &mut p,
        id,
        |r| r.replace_true_size([0.4, 0.64]),
        "Area 8.192 cm\u{b2} calibrated by hand",
    );
    let (header, mm, _) = print(&mut p);
    assert!(header.by_hand && !header.changed);
    assert!((mm - 80.0).abs() < 0.4, "{mm}");

    by_hand(
        &mut p,
        id,
        |r| r.take_calibration_back(),
        "Area 12.800 cm\u{b2}",
    );
    by_hand(
        &mut p,
        id,
        |r| {
            r.select_on(0, 0);
            r.set_values_inside(1000.0).unwrap();
        },
        viewer_engine::CHANGED,
    );
    let (header, mm, after) = print(&mut p);
    assert!(!header.by_hand && header.changed);
    assert!((mm - 100.0).abs() < 0.4, "{mm}");
    // The area is white now, 40 by 32 mm of it, but for the texts and lines on it.
    let light = |(surface, dots): &(Surface, Vec<u8>)| {
        let light = dots
            .as_chunks::<3>()
            .0
            .iter()
            .filter(|p| p[0] > 200)
            .count();
        light as f64 * (25.4 / surface.dpi[0]) * (25.4 / surface.dpi[1])
    };
    let more = light(&after) - light(&before);
    assert!((1100.0..1290.0).contains(&more), "{more} mm\u{b2}");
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

fn marks(p: &mut Program) -> Vec<Mark> {
    let film = Arc::clone(page(app(p)).film().unwrap());
    let pictures = (0..film.pages()).flat_map(|i| film.on_page(i));
    pictures
        .flat_map(|(p, _)| p.marks.iter().flatten().cloned().collect::<Vec<_>>())
        .collect()
}

/// The texts beside ROIs, sorted.
fn texts(marks: &[Mark]) -> Vec<Vec<String>> {
    let text = |m: &Mark| match m {
        Mark::Label { lines, .. } => Some(lines.clone()),
        _ => None,
    };
    let mut texts: Vec<_> = marks.iter().filter_map(text).collect();
    texts.sort();
    texts
}

fn about(p: &mut Program) -> Vec<String> {
    let about = page(app(p)).about_rois();
    p.run_steps(2);
    for text in &about {
        p.get_by_label(text);
    }
    about
}

const NO_NAME: &str = "13 ROIs are printed without the name.";
const NO_TEXT: &str = "1 text ROI is not printed, because the text may name the patient.";

#[test]
fn rois_are_printed_with_the_texts_of_the_screen() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path(), None);
    open(&mut p, "EX-6001");
    let study = study(&mut p, "EX-6001");
    let id = view(app(&mut p)).unwrap().id;
    let v = app(&mut p).view_mut(id).unwrap();
    v.apply(Change::Rotate(0.4));
    v.apply(Change::FlipHorizontal);
    until(&mut p, "image", |a| view(a).unwrap().settled());
    let moved = [31.0, -17.0];
    let v = app(&mut p).view_mut(id).unwrap();
    v.rois_mut().put_moved(0, crate::roi::all_kinds(), moved);
    p.run_steps(3);
    until(&mut p, "values", |a| view(a).unwrap().settled());
    let v = view(app(&mut p)).unwrap();
    assert!(v.rois().is_unsaved(), "it is printed before it is saved");
    let on_screen: Vec<_> = v.rois().labels().iter().map(|l| l.lines.clone()).collect();
    let on_screen = {
        let mut sorted = on_screen;
        sorted.sort();
        sorted
    };
    assert_eq!(on_screen.len(), 14);
    click_print(&mut p);
    p.run_steps(3);
    settle(&mut p);
    let all = marks(&mut p);
    assert_eq!(texts(&all), on_screen);
    assert_eq!(about(&mut p), [""; 0]);
    // The place that the user gave to the values of the first one.
    let ways = all.iter().filter_map(|m| match m {
        Mark::Label { moved, .. } => *moved,
        _ => None,
    });
    let ways: Vec<_> = ways.collect();
    let tab = page(app(&mut p));
    let tile = tab.shown.as_ref().unwrap().pictures();
    let tile = tile[0].as_ref().unwrap();
    let film = Arc::clone(tab.film().unwrap());
    let (picture, _) = film.on_page(0).next().unwrap();
    let (size, points) = (tile.viewport.size(), tile.points.unwrap());
    let screen = picture.viewport.view().unwrap().pixel_to_screen(size);
    let back = screen.vector(ways[0]);
    for i in 0..2 {
        let way = back[i] * points[i] / size[i];
        assert!((way - f64::from(moved[i])).abs() < 1e-3, "{back:?}");
    }
    assert_eq!(ways.len(), 1);

    // Nothing that somebody has typed.
    change(&mut p, |page, _| page.patient = false);
    settle(&mut p);
    let without = marks(&mut p);
    // The letters at the lines of a bone axis and of perpendiculars are those of the program.
    let written = without.iter().filter_map(|m| match m {
        Mark::Text { text, .. } => Some(text.as_str()),
        _ => None,
    });
    assert_eq!(written.collect::<Vec<_>>(), ["1", "2", "A", "B", "C"]);
    let typed = |t: &Vec<String>| t.iter().any(|l| l.contains("Region") || l.contains("Seen"));
    let without = texts(&without);
    assert!(
        without.len() > 8 && !without.iter().any(typed),
        "{without:?}"
    );
    assert_eq!(about(&mut p), [NO_NAME, NO_TEXT]);
    let film = Arc::clone(page(app(&mut p)).film().unwrap());
    assert_eq!(film.on_page(0).next().unwrap().0.withheld, 14);

    change(&mut p, |page, _| page.rois = false);
    settle(&mut p);
    assert!(marks(&mut p).is_empty());
    let off = "14 ROIs are not printed, because that is switched off.";
    assert_eq!(about(&mut p), [off]);

    // From the library, without a view.
    until(&mut p, "saved", |a| !view(a).unwrap().rois().is_unsaved());
    app(&mut p).close_view(id);
    ask(&mut p, study, None);
    assert_eq!(texts(&marks(&mut p)), on_screen);
    let film = Arc::clone(page(app(&mut p)).film().unwrap());
    assert_eq!(film.on_page(0).count(), 1, "the saved ROIs are no image");
    // Twenty images on a page are too small for so much text.
    let small = about(&mut p);
    assert!(
        small.len() == 1 && small[0].starts_with("The text of "),
        "{small:?}"
    );
    change(&mut p, |page, _| {
        (page.form.rows, page.form.columns) = (1, 1);
    });
    settle(&mut p);
    assert_eq!(about(&mut p), [""; 0]);
}

#[test]
fn rois_beside_the_enlarged_part_and_hidden_ones_are_announced() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path(), None);
    app(&mut p).settings_mut().viewer.rois.values = false;
    open(&mut p, "EX-6000");
    let id = view(app(&mut p)).unwrap().id;
    app(&mut p).view_mut(id).unwrap().apply(Change::GoTo(11));
    until(&mut p, "image", |a| view(a).unwrap().settled());
    let at = |x, y| Roi::new(Shape::Point(Point::new(x, y)));
    let v = app(&mut p).view_mut(id).unwrap();
    let size = v.active().unwrap().viewport.image().unwrap().size;
    let middle = size.map(|n| f64::from(n) / 2.0);
    let rois = vec![at(1.0, 1.0), at(middle[0], middle[1]), at(3.0, 1.0)];
    v.rois_mut().put_moved(0, rois, [0.0; 2]);
    v.apply(Change::SetZoom(Zoom::Scale(40.0)));
    p.run_steps(3);
    until(&mut p, "image", |a| view(a).unwrap().settled());
    click_print(&mut p);
    p.run_steps(3);
    settle(&mut p);
    let outside = "2 ROIs are outside the part of the image that is printed.";
    let values = "3 ROIs are printed without values, which are switched off in the viewer.";
    assert_eq!(about(&mut p), [values, outside]);
    change(&mut p, |page, _| page.same_part = false);
    settle(&mut p);
    assert_eq!(about(&mut p), [values]);
    // Images 1, 6, 11 and so on. The ROIs are on the twelfth.
    change(&mut p, |page, cx| {
        page.choose(What::AllSeries, cx);
        page.every = 5;
    });
    settle(&mut p);
    let elsewhere = "3 ROIs are on images that are not printed.";
    assert_eq!(about(&mut p), [elsewhere]);
}

/// The pages are locked, say so with the number, and one button makes them again.
fn locked(p: &mut Program, changed: usize) {
    until(p, "change", |a| page(a).changed() == changed);
    let ready = |p: &mut Program| [Target::Printer, Target::Pdf].map(|to| page(app(p)).ready(to));
    assert_eq!(ready(p), [false; 2]);
    p.run_steps(2);
    p.get_by_label(&match changed {
        1 => "1 ROI has changed since these pages were made. They cannot be printed.".into(),
        n => format!("{n} ROIs have changed since these pages were made. They cannot be printed."),
    });
    // Not by a file that was asked for before either.
    change(p, |page, cx| {
        page.save_to("not-written.pdf".into(), cx);
        assert!(page.wrong.take().is_some() && !page.is_running());
        page.start(Target::Printer, cx);
        assert!(!page.is_running() && page.asking.is_none());
    });
    p.get_by_label("Take the present ROIs").click();
    p.run_steps(3);
    settle(p);
    assert_eq!((page(app(p)).changed(), ready(p)), (0, [true; 2]));
}

/// Opens the study with its lines and puts all kinds of ROIs there.
fn with_rois(p: &mut Program) -> (StudyId, crate::viewer::ViewId) {
    open(p, "EX-6001");
    let study = study(p, "EX-6001");
    let id = view(app(p)).unwrap().id;
    until(p, "image", |a| view(a).unwrap().settled());
    let v = app(p).view_mut(id).unwrap();
    v.rois_mut().put_moved(0, crate::roi::all_kinds(), [0.0; 2]);
    p.run_steps(3);
    until(p, "values", |a| view(a).unwrap().settled());
    (study, id)
}

fn saved(p: &mut Program) {
    until(p, "saved", |a| !view(a).unwrap().rois().is_unsaved());
}

#[test]
fn rois_that_change_in_the_viewer_lock_the_pages() {
    let folder = tempfile::tempdir().unwrap();
    let printer = MadeUp::default();
    let got = Arc::clone(&printer.got);
    let mut p = program(folder.path(), Some(printer));
    let (study, id) = with_rois(&mut p);
    let shown = app(&mut p).view_mut(id).unwrap().save();
    ask(&mut p, study, Some(shown));
    let old = texts(&marks(&mut p));
    assert_eq!(old.len(), 14);

    let rois = |p: &mut Program, by| {
        let v = app(p).view_mut(id).unwrap();
        v.rois_mut().change_first(by);
    };
    // Moved, and in the next round deleted.
    for (by, count) in [(Some(7.0), 14), (None, 13)] {
        rois(&mut p, by);
        locked(&mut p, 1);
        assert_eq!(texts(&marks(&mut p)).len(), count);
    }
    // The same ROIs, but saved, and then read from the library.
    saved(&mut p);
    p.run_steps(3);
    assert_eq!(page(app(&mut p)).changed(), 0);
    app(&mut p).close_view(id);
    std::thread::sleep(Duration::from_millis(2100));
    p.run_steps(5);
    settle(&mut p);
    assert_eq!(page(app(&mut p)).changed(), 0);
    assert!(page(app(&mut p)).ready(Target::Printer));
    assert!(got.lock().unwrap().pages.is_empty());
}

#[test]
fn rois_that_change_in_the_library_lock_the_pages() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path(), Some(MadeUp::default()));
    let (study, id) = with_rois(&mut p);
    saved(&mut p);
    app(&mut p).close_view(id);
    ask(&mut p, study, None);
    assert_eq!(texts(&marks(&mut p)).len(), 14);
    let library = app(&mut p).library().unwrap().clone();
    // One is moved, one is deleted. The tab finds it by itself.
    crate::roi::save_elsewhere(&library, study, |rois| {
        rois[4].shape = rois[4].shape.translated(3.0, 0.0);
        rois.remove(7);
    });
    locked(&mut p, 2);
    assert_eq!(texts(&marks(&mut p)).len(), 13);

    // Changed right before the click.
    crate::roi::save_elsewhere(&library, study, |rois| rois.truncate(8));
    let out = folder.path().join("late.pdf");
    change(&mut p, |page, cx| page.save_to(out.clone(), cx));
    let Report::Failed(why) = finished(&mut p) else {
        panic!("an old state was saved")
    };
    assert!(why.contains("nothing was printed"), "{why}");
    assert!(!out.exists());
    locked(&mut p, 5);
    change(&mut p, |page, cx| page.save_to(out.clone(), cx));
    until(&mut p, "file", |a| {
        matches!(page(a).report, Some(Report::Printed { .. }))
    });
    assert!(out.exists());
}

#[test]
fn what_somebody_else_saves_reaches_an_open_study_and_its_pages() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path(), Some(MadeUp::default()));
    let (study, id) = with_rois(&mut p);
    saved(&mut p);
    let shown = app(&mut p).view_mut(id).unwrap().save();
    ask(&mut p, study, Some(shown));
    let library = app(&mut p).library().unwrap().clone();
    crate::roi::save_elsewhere(&library, study, |rois| rois.truncate(9));
    // Before anybody has looked.
    let out = folder.path().join("late.pdf");
    change(&mut p, |page, cx| page.save_to(out.clone(), cx));
    assert!(matches!(finished(&mut p), Report::Failed(_)));
    assert!(!out.exists());
    locked(&mut p, 5);
    crate::roi::save_elsewhere(&library, study, |rois| rois.truncate(8));
    locked(&mut p, 1);
    assert_eq!(texts(&marks(&mut p)).len(), 8);
}

#[test]
fn rois_that_change_while_the_preview_is_made_lock_it() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path(), Some(MadeUp::default()));
    let (study, id) = with_rois(&mut p);
    let shown = Some(Box::new(app(&mut p).view_mut(id).unwrap().save()));
    let command = Command::Print { study, shown };
    app(&mut p).request(Request::To(Kind::Print, command));
    // Nothing is collected or drawn yet.
    assert!(!page(app(&mut p)).settled());
    let v = app(&mut p).view_mut(id).unwrap();
    v.rois_mut().change_first(Some(7.0));
    p.step();
    p.step();
    settle(&mut p);
    locked(&mut p, 1);

    // The same while it is made again.
    change(&mut p, |page, _| page.renew());
    p.step();
    assert!(!page(app(&mut p)).settled());
    let v = app(&mut p).view_mut(id).unwrap();
    v.rois_mut().change_first(None);
    p.step();
    settle(&mut p);
    locked(&mut p, 1);
    assert_eq!(texts(&marks(&mut p)).len(), 13);
}

/// The printer may answer when the first pages are being checked, which makes new ones.
#[test]
fn a_late_check_of_older_pages_does_not_stop_the_new_ones() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path(), Some(MadeUp::default()));
    let study = study(&mut p, "EX-6001");
    ask(&mut p, study, None);
    change(&mut p, |page, cx| {
        assert!(page.ready(Target::Printer));
        page.receive(Step::Checked(0, viewer_film::Unseen::default()), cx);
        assert!(page.settled() && page.ready(Target::Printer));
    });
}

#[test]
fn several_pages_on_a_sheet_are_no_true_size() {
    let ticket = |n: &str| {
        format!(
            "<psf:Feature name=\"psk:JobNUpAllDocumentsContiguously\"><psf:Option>\
             <psf:ScoredProperty name=\"psk:PagesPerSheet\">\
             <psf:Value xsi:type=\"xsd:integer\">{n}</psf:Value></psf:ScoredProperty>\
             </psf:Option></psf:Feature>"
        )
    };
    assert_eq!(per_sheet(&ticket("1")), PerSheet::Known(1));
    assert_eq!(per_sheet(&ticket("16")), PerSheet::Known(16));
    assert_eq!(per_sheet(&ticket("")), PerSheet::Unknown);
    assert_eq!(per_sheet("<psf:PrintTicket/>"), PerSheet::Unknown);
    let booklet = "<psf:Option name=\"psk:Booklet\"/>";
    assert_eq!(per_sheet(booklet), PerSheet::Known(2));

    for (several, usable) in [(PerSheet::Known(4), false), (PerSheet::Unknown, true)] {
        let folder = tempfile::tempdir().unwrap();
        let printer = MadeUp {
            per_sheet: Some(several),
            ..MadeUp::default()
        };
        let mut p = program(folder.path(), Some(printer));
        let study = study(&mut p, "EX-6001");
        ask(&mut p, study, None);
        assert!(page(app(&mut p)).ready(Target::Printer));
        let doubt = "This printer does not say how many pages it puts on a sheet.";
        assert!(p.query_by_label_contains(doubt).is_none());
        change(&mut p, |page, _| page.form.true_size = true);
        settle(&mut p);
        assert_eq!(page(app(&mut p)).ready(Target::Printer), usable);
        assert!(page(app(&mut p)).ready(Target::Pdf));
        p.get_by_label_contains(match usable {
            true => doubt,
            false => "The printer puts 4 pages on each sheet",
        });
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
        page.rois = false;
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
    assert!(!page.rois);
    assert_eq!(page.pages(), 1);
}
