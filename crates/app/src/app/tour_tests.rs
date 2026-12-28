use super::App;
use crate::browser;
use crate::feature::{Command, FeatureTab, Kind, Planes, Request};
use crate::guide::chapters::{KEYS, LIST, MPR, PAGE, VIEWER, VOLUME};
use crate::guide::{CHAPTERS, Guide, card_place, marks_now, ring_place};
use crate::testing::make_test_data::compare;
use crate::testing::{Program, app, open, start, until, view, with_data, with_studies};
use crate::{arrange, pacs};
use eframe::egui::Key;
use egui_kittest::kittest::Queryable;
use std::cell::Cell;
use std::path::Path;
use viewer_library::{SeriesId, StudyId};
use viewer_roi_tools::Tool;

thread_local! {
    static STARTED: Cell<Option<bool>> = const { Cell::new(None) };
}

/// Instead of another program.
fn started(chapter: Option<&str>, _: &Path) -> Result<(), String> {
    STARTED.set(Some(chapter.is_some()));
    Ok(())
}

fn all_steps() -> impl Iterator<Item = (usize, usize)> {
    let chapters = CHAPTERS.iter().enumerate();
    chapters.flat_map(|(c, chapter)| (0..chapter.steps.len()).map(move |s| (c, s)))
}

/// The series with the most images, with its study and the place of that in the list.
fn longest(a: &App) -> (u32, StudyId, SeriesId) {
    let library = a.library().unwrap();
    let rows = (0..compare::STUDIES).filter_map(|i| Some((i, a.browser.row(i)?.id)));
    let all = rows.flat_map(|(i, study)| {
        let series = library.series(study).unwrap();
        series
            .into_iter()
            .map(move |s| (s.frame_count, (i, study, s.id)))
    });
    all.max_by_key(|s| s.0).unwrap().1
}

/// Whether what each step is about has its ring in the window as it is now. Else it is in the
/// menu of its toolbar, and that has the ring.
fn marked(p: &mut Program, bar: &str) {
    for (c, s) in all_steps() {
        let step = &CHAPTERS[c].steps[s];
        // These areas are in several windows, and a report is there after an import only.
        let Some(target) = step.target.filter(|t| t.bar == bar && t.key != "report") else {
            continue;
        };
        app(p).guide = Guide::at_step(c, s);
        // A step that is done already goes on by itself, so this looks at once.
        for _ in 0..4 {
            p.step();
            if ring_place().is_some() {
                break;
            }
        }
        let marks = marks_now();
        assert_eq!(marks.target, Some(target));
        let ring = ring_place().unwrap_or_else(|| panic!("no ring for {target:?}"));
        let card = card_place().expect("a card");
        assert!(
            !ring.intersect(card).is_positive(),
            "{target:?}: {ring:?}, {card:?}"
        );
    }
    app(p).guide = Guide::default();
    p.run_steps(4);
}

#[test]
fn every_step_finds_its_control() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = with_data(folder.path(), compare::STUDIES, compare::make);
    app(&mut p).report = None;
    marked(&mut p, LIST);
    app(&mut p).browser_request(browser::Request::Tour);
    p.get_by_label("Patients").click();
    until(&mut p, "patients", |a| a.browser.total().is_some());
    marked(&mut p, LIST);
    let (place, study, _) = longest(app(&mut p));
    app(&mut p).browser.select(place, study);
    // It comes after the rest of the page, and the button for it with it.
    until(&mut p, "earlier study", |a| a.browser.has_earlier(study));
    p.run_steps(20);
    marked(&mut p, PAGE);

    app(&mut p).open(study, None);
    until(&mut p, "study", |a| view(a).is_some_and(|v| v.settled()));
    marked(&mut p, VIEWER);
    // In a small window some of them are in the menu of the dock.
    p.set_size([620.0, 520.0].into());
    p.run_steps(6);
    marked(&mut p, VIEWER);
    p.set_size([1200.0, 800.0].into());

    let keys = Request::Show(FeatureTab(Kind::Arrange, arrange::KEYS));
    app(&mut p).request(keys);
    p.run_steps(6);
    marked(&mut p, KEYS);
}

#[test]
fn every_step_finds_its_control_in_the_windows_for_volumes() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = with_data(folder.path(), compare::STUDIES, compare::make);
    app(&mut p).report = None;
    let (_, _, series) = longest(app(&mut p));
    let planes = Planes::of(series);
    app(&mut p).request(Request::To(Kind::Mpr, Command::OpenPlanes(planes.clone())));
    until(&mut p, "MPR", |a| {
        let mpr = &a.features.mpr;
        mpr.window(mpr.last()).is_some_and(|w| w.scene().is_some())
    });
    p.run_steps(6);
    marked(&mut p, MPR);
    app(&mut p).request(Request::To(
        Kind::Volume3d,
        Command::OpenVolume(planes, true),
    ));
    until(&mut p, "3D", |a| {
        let volumes = &a.features.volume3d;
        volumes.newest().is_some_and(|w| w.scene().is_some())
    });
    p.run_steps(6);
    marked(&mut p, VOLUME);
}

#[test]
fn the_command_search_knows_what_the_cards_name() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = with_studies(folder.path());
    open(&mut p, "EX-0003");
    let all = app(&mut p).functions();
    for step in CHAPTERS.iter().flat_map(|c| c.steps) {
        if let Some(find) = step.find {
            let is_it = |name: &String| name.contains(find);
            let known = all
                .iter()
                .any(|f| is_it(&f.name) || f.menus.iter().any(is_it));
            assert!(known, "{}: \"{find}\" is in no menu", step.title);
        }
    }
    // The tour itself is found, too.
    let tours = all.iter().filter(|f| f.name.starts_with("Tour: "));
    assert_eq!(tours.count(), CHAPTERS.len());
}

#[test]
fn it_is_offered_at_the_first_start_and_begins_from_the_menu() {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("viewer-tour.json");
    let mut p = with_studies(folder.path());
    let begin = |a: &mut App| {
        a.start_tour = started;
        a.guide = Guide::first_start(file.clone());
    };
    begin(app(&mut p));
    p.run_steps(4);
    // The report of the import comes first.
    assert!(p.query_by_label("Take the tour").is_none());
    app(&mut p).report = None;
    p.run_steps(4);
    p.get_by_label("Not now").click();
    p.run_steps(4);
    assert!(p.query_by_label("Take the tour").is_none());
    assert_eq!(STARTED.get(), None);
    begin(app(&mut p));
    p.run_steps(4);
    assert!(p.query_by_label("Take the tour").is_none());

    crate::testing::show_menu_bar(&mut p);
    p.get_by_label("Help").click();
    p.run_steps(4);
    p.get_by_label("Tour: MPR").click();
    p.run_steps(4);
    assert_eq!(STARTED.take(), Some(true));
    // It runs somewhere else, and nothing changes here.
    assert!(!app(&mut p).guide.is_at_a_step());

    std::fs::remove_file(&file).unwrap();
    begin(app(&mut p));
    p.run_steps(4);
    p.get_by_label("Take the tour").click();
    p.run_steps(4);
    assert_eq!(STARTED.take(), Some(false));
}

#[test]
fn the_practice_window_reaches_nothing_else() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = start(folder.path().join("library"), Vec::new());
    until(&mut p, "library", App::library_open);
    let studies = folder.path().join("studies");
    app(&mut p).guide = Guide::for_practice(studies.clone(), "all", true);

    let other = folder.path().join("other");
    compare::make(&other).unwrap();
    app(&mut p).import(vec![other.clone()]);
    app(&mut p).open_paths(vec![other.clone()]);
    p.run_steps(10);
    let a = app(&mut p);
    assert!(a.importing().is_none() && !a.is_opening() && a.report.is_none());
    assert!(a.notice.take().unwrap().contains("Only practice"));

    let refused = [
        Request::Show(FeatureTab(Kind::Pacs, pacs::SETTINGS)),
        Request::To(Kind::Web, Command::Open),
        Request::To(Kind::Control, Command::Open),
        Request::To(Kind::Mail, Command::Open),
        Request::To(Kind::Migrate, Command::Open),
        Request::To(Kind::Plugins, Command::Open),
    ];
    for request in refused {
        let text = format!("{request:?}");
        app(&mut p).request(request);
        p.run_steps(3);
        let a = app(&mut p);
        assert!(a.notice.take().is_some(), "{text}");
        assert_eq!(
            a.feature_window(FeatureTab(Kind::Pacs, pacs::SETTINGS)),
            None
        );
    }
    app(&mut p).browser_request(browser::Request::Databases(None));
    app(&mut p).browser_request(browser::Request::Databases(Some(other)));
    p.run_steps(3);
    assert!(!app(&mut p).databases.is_shown());
}

#[test]
fn esc_stops_the_tour_only_when_nobody_else_needs_it() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = with_studies(folder.path());
    app(&mut p).report = None;
    open(&mut p, "EX-0003");
    let measure = CHAPTERS.iter().position(|c| c.id == "measure").unwrap();
    app(&mut p).guide = Guide::at_step(measure, 1);
    let id = app(&mut p).open_views()[0];
    let view_mut = app(&mut p).view_mut(id).unwrap();
    view_mut.rois_mut().set_tool(Some(Tool::Length));
    p.run_steps(2);
    assert!(view(app(&mut p)).unwrap().rois().tool().is_some());
    p.key_press(Key::Escape);
    p.run_steps(3);
    // It has put the tool away.
    assert!(view(app(&mut p)).unwrap().rois().tool().is_none());
    assert!(!app(&mut p).guide.is_paused());
    p.key_press(Key::Escape);
    p.run_steps(3);
    assert!(app(&mut p).guide.is_paused());
    p.get_by_label("Go on").click();
    p.run_steps(3);
    assert!(app(&mut p).guide.is_at_a_step());
    p.get_by_label("Stop").click();
    p.run_steps(3);
    assert!(app(&mut p).guide.is_paused());
}
