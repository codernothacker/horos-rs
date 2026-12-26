//! Series in time in the 3D window, against the place that a ball has in each phase.

use super::gpu::Pace;
use super::tests::{click, close, gfx, pixel_of, scene, screen, series, settled, window};
use super::*;
use crate::app::App;
use crate::movie::Format;
use crate::testing::{self, Program, app, make_test_data, tool, until};
use eframe::egui::Key;
use egui_kittest::kittest::Queryable;
use make_test_data::space as data;
use std::collections::BTreeSet;
use std::path::Path;
use viewer_dicom_core::DicomFile;
use viewer_render::ViewFrom;

const PHASES: usize = data::PHASES as usize;

fn program(folder: &Path) -> Program {
    testing::with_data(folder, data::STUDIES, data::make)
}

fn ask(p: &mut Program, mode: fn(SeriesId) -> Command) -> u32 {
    let series = series(p, 4601, "Beat");
    app(p).request(Request::To(Kind::Volume3d, mode(series)));
    p.step();
    until(p, "the question", settled);
    p.step();
    app(p).features.volume3d.last
}

fn open_all(p: &mut Program, mode: fn(SeriesId) -> Command) -> u32 {
    let tab = ask(p, mode);
    click(p, "All phases in time");
    until(p, "the first phase", settled);
    p.run_steps(2);
    tab
}

fn go(p: &mut Program, tab: u32, phase: usize) {
    scene(p, tab).phases.as_mut().unwrap().go(phase);
    p.step();
    until(p, "the phase", settled);
    p.run_steps(2);
}

/// The value at the middle of the ball of each phase, in the volume that is shown.
fn balls(p: &mut Program, tab: u32) -> Vec<bool> {
    let volume = scene(p, tab).volume.clone();
    let value = |phase| volume.sample(data::ball(phase)).unwrap().value;
    (0..data::PHASES).map(|n| value(n) > 300.0).collect()
}

fn only(phase: usize) -> Vec<bool> {
    (0..PHASES).map(|p| p == phase).collect()
}

#[test]
fn phases_are_seen_one_after_the_other() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let tab = open_all(&mut p, Command::OpenSeries);
    assert_eq!(balls(&mut p, tab), only(0));
    let title = scene(&mut p, tab).title();
    assert!(title.contains("Phase 1 of 5: 0 ms"), "{title}");
    // What is saved here belongs to the phase.
    assert_eq!(scene(&mut p, tab).measures.phase, Some(0));
    go(&mut p, tab, 3);
    assert_eq!(balls(&mut p, tab), only(3));
    assert_eq!(scene(&mut p, tab).measures.phase, Some(3));
    let title = scene(&mut p, tab).title();
    assert!(title.contains("Phase 4 of 5: 450 ms"), "{title}");

    // Space plays them in a loop, and stops.
    p.key_press(Key::Space);
    p.step();
    let mut seen = BTreeSet::new();
    let mut wrong = 0;
    while seen.len() < PHASES {
        p.step();
        let s = scene(&mut p, tab);
        let shown = s.phases.as_ref().unwrap().shown();
        assert!(s.phases.as_ref().unwrap().playing);
        wrong += usize::from(balls(&mut p, tab) != only(shown));
        seen.insert(shown);
    }
    assert_eq!(wrong, 0);
    p.key_press(Key::Space);
    p.run_steps(3);
    until(&mut p, "the end", settled);
    let phases = scene(&mut p, tab).phases.as_ref().unwrap();
    assert!(!phases.playing);
    let shown = phases.shown();

    // The panel, and what one phase alone would have.
    tool(&mut p, "4D Player: the phases one after the other (space)");
    p.run_steps(3);
    let all = format!("All {PHASES} phases fit in memory.");
    assert!(p.query_by_label(&all).is_some());
    p.key_press(Key::V);
    p.run_steps(3);
    let why = "ROIs belong to the images of one phase. Open that phase by itself.";
    assert!(p.query_by_label(why).is_some());
    assert!(!scene(&mut p, tab).bodies.wanted);

    // The same phase after a new start of the program.
    let saved = app(&mut p).features.volume3d.save();
    app(&mut p).with_features(|f, cx| {
        f.volume3d.windows.clear();
        f.volume3d.restore(&saved, cx);
    });
    until(&mut p, "the window", settled);
    assert_eq!(balls(&mut p, tab), only(shown));
}

/// From one phase that was picked to all of them, with the same view.
#[test]
fn one_phase_becomes_all_of_them() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let tab = ask(&mut p, Command::OpenRendering);
    let label = match &window(&mut p, tab).stage {
        Stage::Parts(parts) => parts.label(2),
        _ => panic!("nobody was asked"),
    };
    click(&mut p, &label);
    until(&mut p, "the volume", settled);
    p.run_steps(2);
    assert_eq!(balls(&mut p, tab), only(2));
    assert!(scene(&mut p, tab).phases.is_none());
    scene(&mut p, tab).look_from(ViewFrom::Left);
    let eye = scene(&mut p, tab).eye;
    tool(
        &mut p,
        "4D Player: load all phases of this series, to play them",
    );
    until(&mut p, "all phases", settled);
    assert_eq!(balls(&mut p, tab), only(2));
    let s = scene(&mut p, tab);
    assert_eq!((s.eye, s.mode), (eye, Mode::Volume));
    assert_eq!(s.phases.as_ref().unwrap().shown(), 2);
    assert!(s.note.is_none(), "{:?}", s.note);
    close(&mut p, tab);
}

/// What does not fit is said, and the volumes never take more than they were given.
#[test]
fn phases_that_do_not_fit() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    // A phase has 1.125 MB. In 2 MB there is no room for the next one beside it.
    app(&mut p).with_features(|_, cx| cx.settings.mpr.memory_mb = 2);
    let tab = ask(&mut p, Command::OpenSeries);
    click(&mut p, "All phases in time");
    p.run_steps(3);
    assert!(matches!(window(&mut p, tab).stage, Stage::Parts(_)));
    let why = "Phases can only follow each other when two of them fit in memory";
    assert!(p.query_by_label_contains(why).is_some());
    app(&mut p).with_features(|_, cx| cx.settings.mpr.memory_mb = 4);
    p.run_steps(2);
    click(&mut p, "All phases in time");
    until(&mut p, "the first phase", settled);
    for phase in [0, 4, 2, 1] {
        go(&mut p, tab, phase);
        assert_eq!(balls(&mut p, tab), only(phase));
        let phases = scene(&mut p, tab).phases.as_ref().unwrap();
        assert_eq!(phases.store.capacity(), 2);
        assert!(phases.bytes() <= 4 << 20, "{}", phases.bytes());
    }
    p.step();
    let used = app(&mut p).features.volume3d.used;
    assert!((3 << 20..=4 << 20).contains(&used), "{used}");
    scene(&mut p, tab).panel = Some(Panel::Phases);
    p.run_steps(3);
    let text = "2 of 5 phases fit in memory.";
    assert!(p.query_by_label_contains(text).is_some());
    close(&mut p, tab);

    // MPR holds the one on the screen among them.
    let series = series(&mut p, 4601, "Beat");
    app(&mut p).request(Request::To(Kind::Mpr, Command::OpenSeries(series)));
    p.step();
    until(&mut p, "the planes", |a| a.features.mpr.settled());
    p.run_steps(4);
    assert!(p.query_by_label("3 of 5 in memory").is_some());
}

/// The picture is the one of the phase that it names, also while they are played.
#[test]
fn each_picture_is_of_its_phase() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let Some(_guard) = gfx(&mut p, Pace::HARDWARE) else {
        return;
    };
    let tab = open_all(&mut p, Command::OpenSeries);
    // In a projection from the front the ball is brighter than all the rest.
    let bright = |p: &mut Program| -> Vec<bool> {
        let (pixels, [width, _]) = screen(p, tab);
        let s = scene(p, tab);
        let value = |phase| {
            let [x, y] = pixel_of(s, data::ball(phase)).map(|v| v.round() as usize);
            pixels[4 * (y * width as usize + x)]
        };
        let all: Vec<u8> = (0..data::PHASES).map(value).collect();
        let most = *all.iter().max().unwrap();
        all.iter().map(|v| *v > most / 2 + 20).collect()
    };
    // The body is dark and each ball is bright.
    scene(&mut p, tab).look.window = viewer_types::Window {
        center: 400.0,
        width: 800.0,
    };
    p.step();
    until(&mut p, "the picture", settled);
    for phase in [0, 4, 1] {
        go(&mut p, tab, phase);
        assert_eq!(bright(&mut p), only(phase));
        assert_eq!(scene(&mut p, tab).seen_phase(), Some(phase));
    }
    // What is hidden stays hidden in every phase.
    let crop = scene(&mut p, tab).crop;
    scene(&mut p, tab).play_phases(true);
    let mut seen = BTreeSet::new();
    while seen.len() < PHASES {
        p.step();
        let Some(phase) = scene(&mut p, tab).seen_phase() else {
            panic!("a picture without a phase");
        };
        if seen.insert(phase) {
            assert_eq!(bright(&mut p), only(phase));
        }
    }
    scene(&mut p, tab).play_phases(false);
    until(&mut p, "the end", settled);
    assert_eq!(scene(&mut p, tab).crop, crop);

    // As a film and as a series, each phase once, and back where it was.
    go(&mut p, tab, 3);
    let gfx = app(&mut p).features.volume3d.gfx.clone().unwrap();
    let to = folder.path().join("films");
    std::fs::create_dir(&to).unwrap();
    let ids = scene(&mut p, tab).ids.unwrap();
    let begin = |p: &mut Program, goal: Goal| {
        let done = app(p).with_features(|f, cx| {
            let scene = f.volume3d.window_mut(tab).unwrap().scene_mut().unwrap();
            scene.turning.slow = std::time::Duration::from_millis(500);
            scene.film((goal, Route::Phases), 1.0, None, &gfx, &cx.services)
        });
        assert_eq!(done, Some(Ok(())));
    };
    let idle = |a: &App| {
        let window = a.features.volume3d.window(tab).unwrap();
        !window.scene().unwrap().turning.is_busy()
    };
    begin(&mut p, Goal::File(to.clone(), Format::Png));
    until(&mut p, "the movie", idle);
    let s = scene(&mut p, tab);
    assert_eq!(s.turning.said, Some(Ok("The movie is saved.".into())));
    let read = |n: usize| {
        let path = to.join("Movie").join(format!("{n:04}.png"));
        let file = std::io::BufReader::new(std::fs::File::open(path).unwrap());
        let mut reader = png::Decoder::new(file).read_info().unwrap();
        let mut rgb = vec![0; reader.output_buffer_size().unwrap()];
        let info = reader.next_frame(&mut rgb).unwrap();
        (rgb, info.width as usize)
    };
    assert_eq!(std::fs::read_dir(to.join("Movie")).unwrap().count(), PHASES);
    for n in 0..PHASES {
        let (rgb, width) = read(n + 1);
        let value = |phase| {
            let [x, y] = pixel_of(s, data::ball(phase)).map(|v| v.round() as usize);
            rgb[3 * (y * width + x)]
        };
        let all: Vec<u8> = (0..data::PHASES).map(value).collect();
        let most = *all.iter().max().unwrap();
        let bright: Vec<bool> = all.iter().map(|v| *v > most / 2 + 20).collect();
        assert_eq!(bright, only(n), "{all:?}");
    }
    until(&mut p, "the phase before", settled);
    assert_eq!(balls(&mut p, tab), only(3));

    begin(&mut p, Goal::Study(ids.0, ids.1));
    until(&mut p, "the series", idle);
    let files = app(&mut p).with_features(|_, cx| {
        let library = cx.services.library;
        let all = library.series(ids.0).unwrap();
        let ours = all.iter().find(|s| s.description == "3D phases").unwrap();
        library.series_files(ours.id).unwrap()
    });
    let said: Vec<String> = files
        .unwrap()
        .iter()
        .map(|f| {
            let file = DicomFile::open(&f.path).unwrap();
            crate::volume3d::save::is_complete(&file);
            let tag = dicom_dictionary_std::tags::DERIVATION_DESCRIPTION;
            file.data_set().get(tag).unwrap().to_str().unwrap().into()
        })
        .collect();
    for n in 1..=PHASES {
        let one = said
            .iter()
            .filter(|t| t.contains(&format!("Phase {n} of 5")));
        assert_eq!(one.count(), 1, "{said:?}");
    }

    // Another look in the middle of it: no film rather than a wrong one.
    until(&mut p, "the picture", settled);
    std::fs::remove_dir_all(to.join("Movie")).unwrap();
    begin(&mut p, Goal::File(to.clone(), Format::Png));
    until(&mut p, "a picture", |a| {
        let window = a.features.volume3d.window(tab).unwrap();
        let progress = window.scene().unwrap().turning.progress();
        progress.is_none_or(|p| p[0] >= 1)
    });
    scene(&mut p, tab).mode = Mode::Mean;
    until(&mut p, "the end", idle);
    let said = scene(&mut p, tab).turning.said.clone().unwrap();
    assert!(said.unwrap_err().contains("was changed"));
    assert!(!to.join("Movie").exists());
    close(&mut p, tab);
}

/// Paper, e-mail and a file say which phase the picture shows, and not which one is wanted.
#[test]
fn a_picture_of_a_phase_says_which_one() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let Some(_guard) = gfx(&mut p, Pace::HARDWARE) else {
        return;
    };
    let tab = open_all(&mut p, Command::OpenRendering);
    go(&mut p, tab, 2);
    let gfx = app(&mut p).features.volume3d.gfx.clone().unwrap();
    let library = app(&mut p).library().unwrap().clone();
    let text = "Phase 3 of 5: 300 ms";
    let s = scene(&mut p, tab);
    let (study, base) = s.ids.unwrap();
    let drawing = s.drawing(&gfx, 1.0, None).unwrap();
    assert!(drawing.about.kind.contains(text), "{}", drawing.about.kind);
    let made = crate::made::Made::of_volume(drawing, study, base);
    let all = made.collect(&library, &Default::default()).unwrap();
    let words = &all.pictures[0].header.joined.as_ref().unwrap().words;
    assert!(words.contains(text), "{words}");

    let drawing = scene(&mut p, tab).drawing(&gfx, 1.0, None).unwrap();
    app(&mut p).with_features(|f, cx| {
        let scene = f.volume3d.window_mut(tab).unwrap().scene_mut().unwrap();
        scene.save_in_study(drawing, &gfx, &cx.services, (study, base))
    });
    until(&mut p, "the file", settled);
    let all = library.series(study).unwrap();
    let new = all.iter().find(|s| s.description == "3D pictures").unwrap();
    let files = library.series_files(new.id).unwrap();
    let file = DicomFile::open(&files[0].path).unwrap();
    let tag = dicom_dictionary_std::tags::DERIVATION_DESCRIPTION;
    let said = file.data_set().element(tag).unwrap().to_str().unwrap();
    assert!(said.contains(text), "{said}");
}
