//! Another series on top, in the program without a screen. The data are those of the MPR part:
//! a CT, a PET with larger pixels and other slices, and one in another frame of reference.

use super::fusion::{Adding, Over};
use super::gpu::Detail;
use super::tests::{click, close, compare, gfx, scene, screen, settled, window};
use super::*;
use crate::app::App;
use crate::movie::Format;
use crate::mpr::look::PET;
use crate::testing::{self, Program, app, choose, make_test_data, open_menu, tool, until};
use dicom_dictionary_std::tags;
use egui_kittest::kittest::Queryable;
use make_test_data::mpr as data;
use std::path::Path;
use viewer_dicom_core::DicomFile;
use viewer_render::{ViewFrom, memory};
use viewer_types::Window as Levels;

const CT_BYTES: u64 = 100 * 100 * 59 * 4;
const PET_BYTES: u64 = 40 * 40 * 36 * 4;

fn program(folder: &Path) -> Program {
    testing::with_data(folder, data::STUDIES, data::make)
}

fn series(p: &mut Program, study: u32, description: &str) -> SeriesId {
    let found = app(p).with_features(|_, cx| {
        let library = cx.services.library;
        let uid = format!("2.25.301794261948172.{study}");
        let study = library.studies_by_study_instance_uid(&uid).unwrap()[0].id;
        let all = library.series(study).unwrap();
        let found = all.iter().find(|s| s.description == description);
        found.map(|s| s.id)
    });
    found.flatten().expect("the series is in the library")
}

fn open(p: &mut Program, study: u32, description: &str) -> u32 {
    let command = Command::OpenSeries(series(p, study, description));
    app(p).request(Request::To(Kind::Volume3d, command));
    p.step();
    let tab = app(p).features.volume3d.last;
    until(p, "the 3D window", settled);
    p.step();
    tab
}

/// Without the widgets.
fn fuse(p: &mut Program, tab: u32, series: SeriesId) {
    app(p).with_features(|f, cx| f.volume3d.fuse(tab, series, cx));
    until(p, "the other series", settled);
    p.run_steps(2);
}

fn over(p: &mut Program, tab: u32) -> &mut Over {
    scene(p, tab).over.as_mut().expect("a series on top")
}

fn said(p: &mut Program, tab: u32) -> String {
    match &window(p, tab).adding {
        Adding::Nothing => String::new(),
        Adding::Failed(why, _) => why.clone(),
        Adding::Refused(_, refusal) => refusal.to_string(),
        Adding::NoRoom(_, error) => error.to_string(),
        _ => "loading".into(),
    }
}

/// Only HU say what is soft tissue.
#[test]
fn a_rendering_of_pet_takes_every_window_of_the_user() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let tab = open(&mut p, 3001, "PET");
    let s = scene(&mut p, tab);
    let window = Levels {
        center: 40.0,
        width: 400.0,
    };
    let mut images = crate::feature::Planes::of(viewer_library::SeriesId(0));
    images.window = Some(viewer_engine::Windowing {
        window,
        function: viewer_types::VoiFunction::Linear,
    });
    s.begin_with(&images);
    assert_ne!(s.curve.window(), window);
    images.set = true;
    s.begin_with(&images);
    assert_eq!(s.curve.window(), window);
}

#[test]
fn a_series_is_laid_over_and_taken_away() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let tab = open(&mut p, 3001, "CT");
    let used = |a: &mut App| a.features.volume3d.used;
    p.step();
    assert_eq!(used(app(&mut p)), CT_BYTES);
    tool(&mut p, "Fusion");
    open_menu(&mut p, "Lay a series over");
    for name in ["PT 2 PET", "PT 3 PET no weight", "PT 4 PET moved"] {
        assert!(p.query_by_label(name).is_some(), "{name}");
    }
    click(&mut p, "PT 2 PET");
    until(&mut p, "the PET", settled);
    p.run_steps(2);
    let s = scene(&mut p, tab);
    let top = s.over.as_ref().unwrap();
    assert_eq!((&*top.name, &*top.short), ("PT 2 PET", "PT 2"));
    // PET on CT begins as in MPR: its own colours, and what takes up nothing is clear.
    assert!(top.look.clut == PET && top.look.by_value && top.opacity == 1.0);
    assert!(s.marks().is_empty(), "{:?}", s.marks());
    p.step();
    assert_eq!(used(app(&mut p)), CT_BYTES + PET_BYTES);

    // What is set for it stands above the dock, and covers nothing of the volume.
    let id = crate::toolbar::floating::id(super::bar::NAME, tab).with("options");
    let bar = p.ctx.memory(|m| m.area_rect(id)).unwrap();
    let s = scene(&mut p, tab);
    let lowest = |s: &Scene| {
        let corners = s.volume.grid().corners();
        let low = corners.map(|c| super::tests::at(s, super::tests::pixel_of(s, c)).y);
        low.into_iter().fold(0.0, f32::max)
    };
    assert!(lowest(s) <= bar.top(), "{} {bar:?}", lowest(s));

    // A drag is for the one below, or for the one on top.
    let before = (s_window(&mut p, tab), over(&mut p, tab).look.window);
    scene(&mut p, tab).drag_window(30.0, 0.0);
    open_menu(&mut p, "Series on top");
    click(&mut p, "Dragging changes the window on top");
    assert!(over(&mut p, tab).own_window);
    let between = s_window(&mut p, tab);
    scene(&mut p, tab).drag_window(30.0, 0.0);
    assert!(between.width > before.0.width);
    assert_eq!(s_window(&mut p, tab), between);
    assert!(over(&mut p, tab).look.window.width > before.1.width);

    // A new start brings it back as it was. The saved state has no names in it.
    over(&mut p, tab).opacity = 0.4;
    let now = scene(&mut p, tab).save_over();
    let saved = app(&mut p).features.volume3d.save();
    assert!(!serde_json::to_string(&saved).unwrap().contains("Example"));
    app(&mut p).with_features(|f, cx| {
        f.volume3d.windows.clear();
        f.volume3d.restore(&saved, cx);
    });
    p.step();
    until(&mut p, "both series", settled);
    assert_eq!(scene(&mut p, tab).save_over(), now);

    choose(&mut p, "Lay a series over", "Remove series on top");
    assert!(scene(&mut p, tab).over.is_none());
    p.run_steps(3);
    assert_eq!(used(app(&mut p)), CT_BYTES);
}

fn s_window(p: &mut Program, tab: u32) -> Levels {
    scene(p, tab).look.window
}

#[test]
fn what_may_not_fit_is_asked_about_and_another_patient_never_comes() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let tab = open(&mut p, 3001, "CT");
    let moved = series(&mut p, 3001, "PET moved");
    // Another frame of reference.
    fuse(&mut p, tab, moved);
    assert!(scene(&mut p, tab).over.is_none());
    assert!(matches!(window(&mut p, tab).adding, Adding::Refused(..)));
    p.step();
    // It is in memory while the user thinks about it.
    assert_eq!(app(&mut p).features.volume3d.used, CT_BYTES + PET_BYTES);
    click(&mut p, "Leave it out");
    assert!(scene(&mut p, tab).over.is_none() && said(&mut p, tab).is_empty());
    fuse(&mut p, tab, moved);
    click(&mut p, "Fuse anyway");
    let marked = |p: &mut Program| {
        let s = scene(p, tab);
        let marks = s.marks();
        assert!(s.over.is_some());
        assert!(marks[0].starts_with("Fused by user choice"), "{marks:?}");
        assert!(s.notices().iter().any(|n| n.contains("user choice")));
    };
    marked(&mut p);
    let label = "MIP. From the front. Fused by user choice";
    p.step();
    assert!(p.query_by_label_contains(label).is_some());
    // It says so also after a new start.
    let saved = app(&mut p).features.volume3d.save();
    app(&mut p).with_features(|f, cx| {
        f.volume3d.windows.clear();
        f.volume3d.restore(&saved, cx);
    });
    p.step();
    until(&mut p, "both series", settled);
    marked(&mut p);

    // Whatever is asked for or written in the saved state: not one of another patient.
    let other = series(&mut p, 3000, "Straight");
    let names: Vec<_> = window(&mut p, tab).candidates();
    assert!(names.iter().all(|c| c.0 != other));
    fuse(&mut p, tab, other);
    assert!(scene(&mut p, tab).over.is_none());
    assert!(said(&mut p, tab).contains("another patient"));
    let mut wrong = saved.clone();
    wrong[0]["scene"]["over"]["series"] = other.0.into();
    app(&mut p).with_features(|f, cx| {
        f.volume3d.windows.clear();
        f.volume3d.restore(&wrong, cx);
    });
    p.step();
    until(&mut p, "the window", settled);
    p.run_steps(3);
    assert!(scene(&mut p, tab).over.is_none());
    assert!(said(&mut p, tab).contains("another patient"));
}

#[test]
fn the_memory_for_volumes_is_for_both() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let tab = open(&mut p, 3001, "CT");
    // 2.25 MB for the CT, and what is left is not enough for the PET.
    app(&mut p).with_features(|_, cx| cx.settings.mpr.memory_mb = 2);
    let pet = series(&mut p, 3001, "PET");
    fuse(&mut p, tab, pet);
    assert!(matches!(window(&mut p, tab).adding, Adding::Failed(_, Some(s)) if s == pet));
    assert!(p.query_by_label("Memory for all volumes").is_some());
    app(&mut p).with_features(|_, cx| cx.settings.mpr.memory_mb = 64);
    click(&mut p, "Try again");
    until(&mut p, "the second try", settled);
    let volume = Arc::clone(over(&mut p, tab).volume());
    // A second window shares both.
    let second = open(&mut p, 3001, "PET");
    p.step();
    let used = app(&mut p).features.volume3d.used;
    assert!(used <= CT_BYTES + 2 * PET_BYTES);
    close(&mut p, second);
    close(&mut p, tab);
    assert_eq!(Arc::strong_count(&volume), 1);
}

/// From 0 to SUV 10.
fn warm(s: &mut Scene) {
    let over = s.over.as_mut().unwrap();
    over.look.window = Levels {
        center: 5.0 / data::SUV_FACTOR,
        width: 10.0 / data::SUV_FACTOR,
    };
}

/// The middle of what only the PET can have coloured, in mm from the middle of the picture, to
/// the right and up.
fn hot(p: &mut Program, tab: u32) -> [f64; 2] {
    let (pixels, [w, h]) = screen(p, tab);
    let (mut sum, mut n) = ([0.0; 2], 0.0);
    for (i, c) in pixels.as_chunks::<4>().0.iter().enumerate() {
        if c[0] > 150 && c[1] > 110 && c[2] < 90 {
            let i = i as u32;
            sum = [sum[0] + f64::from(i % w), sum[1] + f64::from(i / w)];
            n += 1.0;
        }
    }
    assert!(n > 50.0, "nothing is hot: {n}");
    let mm = scene(p, tab).pixel_mm().unwrap();
    [
        (sum[0] / n + 0.5 - f64::from(w) / 2.0) * mm,
        (f64::from(h) / 2.0 - sum[1] / n - 0.5) * mm,
    ]
}

/// The rays of the reference are another program than the shader, and where the hot sphere has to
/// be follows from the numbers in the files alone: the middle of the CT is at (0, 0, 60).
#[test]
fn both_series_equal_the_reference_and_are_in_their_places() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let Some(_guard) = gfx(&mut p, Pace::HARDWARE) else {
        return;
    };
    let tab = open(&mut p, 3001, "CT");
    let pet = series(&mut p, 3001, "PET");
    fuse(&mut p, tab, pet);
    // The dock would push the middle of the volume up.
    let hide = |_: &mut _, cx: &mut crate::feature::FeatureContext| {
        cx.settings.viewer.controls_hidden = true;
    };
    app(&mut p).with_features(hide).unwrap();
    warm(scene(&mut p, tab));
    let [x, y, z] = data::HOT;
    for mode in [Mode::Mip, Mode::Volume] {
        for (from, wanted) in [
            (ViewFrom::Anterior, [x, z - 60.0]),
            (ViewFrom::Left, [y, z - 60.0]),
            (ViewFrom::Head, [-x, -y]),
        ] {
            let s = scene(&mut p, tab);
            s.mode = mode;
            // Glass, so that the PET is seen in the body.
            if mode == Mode::Volume {
                // Without yellow, which is for the PET here.
                let bone = viewer_render::Preset::CtBone;
                s.curve = super::curve::Curve::of(bone, s.look.window).unwrap();
                s.curve.set_window(Levels {
                    center: 700.0,
                    width: 600.0,
                });
            }
            s.look_from(from);
            p.step();
            until(&mut p, "the picture", settled);
            let found = hot(&mut p, tab);
            let off = (found[0] - wanted[0]).hypot(found[1] - wanted[1]);
            assert!(off < 1.5, "{mode:?} {from:?}: {found:?}, not {wanted:?}");
        }
    }
    for mode in Mode::ALL {
        for perspective in [false, true] {
            let s = scene(&mut p, tab);
            s.mode = mode;
            s.look.invert = mode == Mode::MinIp;
            s.over.as_mut().unwrap().look.by_value = !perspective;
            s.set_perspective(perspective);
            s.turn([50.0, 35.0]);
            s.crop.on = perspective;
            let side = Side {
                axis: 1,
                high: false,
            };
            s.set_side(side, 0.2);
            p.step();
            until(&mut p, "the picture", settled);
            compare(&mut p, tab, &format!("PET on CT, {mode:?}, {perspective}"));
        }
    }
    // Without one on top it is the picture of before.
    let s = scene(&mut p, tab);
    s.remove_over();
    p.step();
    until(&mut p, "the picture", settled);
    compare(&mut p, tab, "CT alone");
}

/// The volume can be turned while another one comes, and the picture says what it has.
#[test]
fn a_picture_says_which_series_it_shows() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let Some(_guard) = gfx(&mut p, Pace::HARDWARE) else {
        return;
    };
    let tab = open(&mut p, 3001, "CT");
    let pet = series(&mut p, 3001, "PET");
    fuse(&mut p, tab, pet);
    let s = scene(&mut p, tab);
    warm(s);
    assert!(!s.over_is_missing() && s.over_in(&s.picture).is_some());
    let [both, top] = {
        let (text, top) = s.both().unwrap();
        assert_eq!(top.0, pet);
        [text, s.over.as_ref().unwrap().text(Mode::Mip)]
    };
    assert!(
        both.starts_with("Two series: CT 1, and PT 2 on top"),
        "{both}"
    );
    assert!(top.contains("PT 2: ") && top.contains("by value"), "{top}");

    // A cut is only for the volume below, and says so.
    s.cut(Action::Cut {
        seen: s.view(),
        outline: {
            let [w, h] = s.size().map(f64::from);
            vec![[0.0, 0.0], [w / 2.0, 0.0], [w / 2.0, h], [0.0, h]]
        },
        cut: Cut::RemoveInside,
        deepest: None,
    });
    p.step();
    until(&mut p, "the cut", settled);
    let marks = scene(&mut p, tab).marks();
    assert!(marks[0].contains("not of the series on top"), "{marks:?}");
    for mode in [Mode::Mip, Mode::Volume] {
        scene(&mut p, tab).mode = mode;
        p.step();
        until(&mut p, "the picture", settled);
        compare(&mut p, tab, &format!("PET on a CT that is cut, {mode:?}"));
    }

    // The file has both series in words and as references, and no name that somebody typed.
    let gfx = app(&mut p).features.volume3d.gfx.clone().unwrap();
    let saved = app(&mut p).with_features(|f, cx| {
        let scene = f.volume3d.window_mut(tab).unwrap().scene_mut().unwrap();
        let ids = scene.ids.unwrap();
        let drawing = scene.drawing(&gfx, 1.0, None).unwrap();
        scene.save_in_study(drawing, &gfx, &cx.services, ids)
    });
    assert_eq!(saved, Some(Ok(())));
    until(&mut p, "the picture in the study", settled);
    let made = series(&mut p, 3001, "3D pictures");
    let library = app(&mut p).library().unwrap().clone();
    let uid = |id| library.series_files(id).unwrap()[0].path.clone();
    let uid = |id| {
        let file = DicomFile::open(uid(id)).unwrap();
        file.metadata().series_instance_uid.clone().unwrap()
    };
    let ct = series(&mut p, 3001, "CT");
    let wanted = [uid(ct), uid(pet)];
    let file = DicomFile::open(&library.series_files(made).unwrap()[0].path).unwrap();
    super::save::is_complete(&file);
    let text = |tag| super::save::text_of(&file, tag).unwrap_or_default();
    assert_eq!(text(tags::IMAGE_TYPE), "DERIVED\\SECONDARY");
    let about = text(tags::DERIVATION_DESCRIPTION);
    assert!(about.contains("CT 1, and PT 2 on top"), "{about}");
    assert!(about.contains("Not for diagnostic use"), "{about}");
    let related = file.data_set().get(tags::RELATED_SERIES_SEQUENCE).unwrap();
    let related: Vec<String> = related
        .items()
        .unwrap()
        .iter()
        .map(|item| {
            let uid = item.get(tags::SERIES_INSTANCE_UID).unwrap();
            uid.to_str().unwrap().trim_end_matches('\0').to_owned()
        })
        .collect();
    assert_eq!(related, wanted);
    // Nobody has said that there are no names in the images.
    assert_eq!(text(tags::BURNED_IN_ANNOTATION), "");

    // The files are asked once more whom they name, whatever the window has let in: for paper
    // and e-mail, for the study, and for a movie.
    let other = series(&mut p, 3000, "Straight");
    over(&mut p, tab).series = other;
    let (made, saved) = app(&mut p)
        .with_features(|f, cx| {
            let scene = f.volume3d.window_mut(tab).unwrap().scene_mut().unwrap();
            let ids = scene.ids.unwrap();
            let [first, second] = [(); 2].map(|()| scene.drawing(&gfx, 1.0, None).unwrap());
            let made = crate::made::Made::of_volume(first, ids.0, ids.1);
            (made, scene.save_in_study(second, &gfx, &cx.services, ids))
        })
        .unwrap();
    assert_eq!(saved, Ok(()));
    let why = made.collect(&library, &viewer_engine::CancelToken::default());
    let why = why.unwrap_err();
    assert!(why.contains("the files name two patients"), "{why}");
    until(&mut p, "an answer", settled);
    let said = scene(&mut p, tab).saving.said.clone().unwrap().unwrap_err();
    assert!(said.contains(&why), "{said}");
    let to = folder.path().join("film");
    let begun = app(&mut p).with_features(|f, cx| {
        let scene = f.volume3d.window_mut(tab).unwrap().scene_mut().unwrap();
        scene.turning.count = 2;
        let goal = Goal::File(to.clone(), Format::Png);
        scene.film((goal, Route::Turn), 1.0, None, &gfx, &cx.services)
    });
    assert_eq!(begun, Some(Ok(())));
    until(&mut p, "an answer", |a| {
        let window = a.features.volume3d.window(tab).unwrap();
        window.scene().unwrap().turning.said.is_some()
    });
    let said = scene(&mut p, tab)
        .turning
        .said
        .clone()
        .unwrap()
        .unwrap_err();
    assert!(said.contains(&why), "{said}");
    assert!(!to.exists());
}

#[test]
fn without_room_on_the_adapter_the_volume_stays() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let Some(_guard) = gfx(&mut p, Pace::HARDWARE) else {
        return;
    };
    let tab = open(&mut p, 3001, "CT");
    memory::set_budget(Some(memory::used() + 100_000));
    let pet = series(&mut p, 3001, "PET");
    fuse(&mut p, tab, pet);
    assert!(matches!(window(&mut p, tab).adding, Adding::NoRoom(..)));
    assert!(scene(&mut p, tab).gpu_error().is_none());
    assert!(p.query_by_label_contains("cannot be sent").is_some());
    memory::set_budget(None);
    click(&mut p, "Use half the resolution");
    until(&mut p, "both with less detail", settled);
    let s = scene(&mut p, tab);
    assert!(s.over_in(&s.picture).is_some() && s.detail == Detail::Coarser);
    assert_eq!(s.marks(), ["Half resolution"]);
}
