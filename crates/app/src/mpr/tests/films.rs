//! What follows each other in a view: planes, a plane that turns, and phases.

use super::super::film::Route;
use super::super::save::{Content, Order};
use super::*;
use crate::movie::Format;
use dicom_dictionary_std::tags;
use eframe::egui::FontDefinitions;
use viewer_engine::{CancelToken, DicomSource, FrameSource};
use viewer_types::{Pixels, dot};

fn idle(a: &App, tab: u32) -> bool {
    let scene = a.features.mpr.window(tab).unwrap().scene().unwrap();
    !scene.saving.is_busy()
}

fn movie(p: &mut Program, tab: u32, to: &Path) -> Vec<(Vec<u8>, usize)> {
    let made = app(p).with_features(|features, cx| {
        let scene = features.mpr.window_mut(tab).unwrap().scene_mut().unwrap();
        let order = scene.sequence(1 << 30)?;
        let fonts = FontDefinitions::default();
        let movie = scene.movie_to(to.into(), Format::Png, fonts, 1.0);
        scene.saving.start_movie(order, movie, cx.services);
        Ok::<_, String>(())
    });
    assert_eq!(made, Some(Ok(())));
    until(p, "the movie", |a| idle(a, tab));
    let said = scene(p, tab).saving.said.clone().unwrap();
    assert_eq!(said, Ok("The movie is saved.".into()));
    let folder = to.join("Movie");
    let count = std::fs::read_dir(&folder).unwrap().count();
    let read = |n| {
        let file = std::fs::File::open(folder.join(format!("{n:04}.png"))).unwrap();
        let mut reader = png::Decoder::new(std::io::BufReader::new(file))
            .read_info()
            .unwrap();
        let mut rgb = vec![0; reader.output_buffer_size().unwrap()];
        let info = reader.next_frame(&mut rgb).unwrap();
        (rgb, info.width as usize)
    };
    let all = (1..=count).map(read).collect();
    std::fs::remove_dir_all(folder).unwrap();
    all
}

/// Each plane contains the crosshair and the line it turns about, and is turned by as much as
/// the formula for a rotation says.
#[test]
fn a_plane_turns_about_the_line_of_another_view() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let tab = open(&mut p, 3000, "Straight");
    let s = scene(&mut p, tab);
    s.active = View::Axial;
    (s.filming.route, s.filming.count, s.filming.degrees) = (Route::Turn, 12, 180.0);
    // The coronal plane meets the axial one along x.
    s.filming.about = 0;
    let center = s.planes.get().crosshair();
    let first = s.planes.get().normal(View::Axial);
    let order = s.sequence(0).unwrap();
    let Content::Flat(all, None) = &order.content else {
        panic!("flat ones that are not parallel");
    };
    assert_eq!(all.len(), 12);
    for (i, flat) in all.iter().enumerate() {
        let normal = flat.plane.normal();
        let off: Vec3 = std::array::from_fn(|a| center[a] - flat.plane.origin[a]);
        assert!(dot(off, normal).abs() < 1e-9, "{i}");
        assert!(normal[0].abs() < 1e-9 && (flat.plane.row_dir[0].abs() - 1.0).abs() < 1e-9);
        let angle = (180.0 / 12.0 * i as f64).to_radians();
        assert!((dot(normal, first) - angle.cos()).abs() < 1e-9, "{i}");
        assert_eq!(flat.size, all[0].size);
    }
    // Always the same way round.
    let up = |i: usize| all[i].plane.normal()[1];
    assert!((up(3) - up(9)).abs() < 1e-9 && up(3).abs() > 0.7);
    let marks = order.marks.join(" ");
    assert!(marks.contains("turned by 15.00 degrees"), "{marks}");
    s.filming.count = 1;
    assert!(s.sequence(0).is_err());
}

#[test]
fn a_movie_has_all_planes_and_nothing_stays_behind() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let tab = open(&mut p, 3000, "Straight");
    let s = scene(&mut p, tab);
    let mut range = s.range(View::Axial);
    range.to = range.from + 4.0 * range.every;
    s.saving.range = Some(range);
    let to = folder.path().join("films");
    std::fs::create_dir(&to).unwrap();
    let pictures = movie(&mut p, tab, &to);
    assert_eq!(pictures.len(), 5);
    for pair in pictures.windows(2) {
        assert!(pair[0].0 != pair[1].0, "planes at two places look the same");
    }
    let library = app(&mut p).library().unwrap().root().to_owned();
    let left = std::fs::read_dir(library.join("mpr-saving"));
    assert_eq!(left.map_or(0, |d| d.count()), 0);
    // Nothing came into the study by that.
    let study = scene(&mut p, tab).saving.study.unwrap();
    let all = app(&mut p).library().unwrap().series(study).unwrap();
    assert!(all.iter().all(|s| !s.description.contains("MPR")));

    // With colours it has colours.
    scene(&mut p, tab).base.look.clut = 1;
    let coloured = movie(&mut p, tab, &to);
    let (rgb, _) = &coloured[2];
    let coloured_pixels = |rgb: &[u8]| rgb.chunks(3).filter(|c| c[0] != c[2]).count();
    assert!(coloured_pixels(rgb) > 1000, "{}", coloured_pixels(rgb));
    assert_eq!(coloured_pixels(&pictures[2].0), 0);
}

/// Each phase has its number in all slices, so each image must be the slice of its own phase.
#[test]
fn a_place_in_all_phases_is_a_series_in_time_again() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let tab = open(&mut p, 3002, "Cine");
    let s = scene(&mut p, tab);
    s.active = View::Axial;
    s.filming.route = Route::Phases;
    let count = s.time.as_ref().unwrap().len();
    // Only what is in memory needs none.
    let there = (0..count).filter(|n| {
        let store = &s.time.as_ref().unwrap().store;
        matches!(store.get(*n), viewer_mpr::PhaseStatus::Ready(_))
    });
    if there.count() < count {
        let refused = s.sequence(0).err().unwrap();
        assert!(refused.contains("not all phases fit"), "{refused}");
    }
    let order: Order = s.sequence(1 << 30).unwrap();
    let plan = s.time.as_ref().unwrap().store.shared_plan();
    let study = s.saving.study.unwrap();
    app(&mut p).with_features(|features, cx| {
        let scene = features.mpr.window_mut(tab).unwrap().scene_mut().unwrap();
        scene.saving.start(order, cx.services);
    });
    until(&mut p, "the images", |a| idle(a, tab));
    let said = scene(&mut p, tab).saving.said.clone().unwrap();
    assert!(said.is_ok(), "{said:?}");
    let library = app(&mut p).library().unwrap().clone();
    let all = library.series(study).unwrap();
    let new = all.iter().max_by_key(|s| s.id.0).unwrap();
    assert!(
        new.description.contains("all phases"),
        "{}",
        new.description
    );
    let frames = library.frames(new.id).unwrap();
    assert_eq!(frames.len(), count);
    let mut phases = Vec::new();
    for frame in &frames {
        let file = viewer_dicom_core::DicomFile::open(&frame.path).unwrap();
        let text = |tag| file.data_set().get(tag).unwrap().to_str().unwrap();
        let number = text(tags::TEMPORAL_POSITION_IDENTIFIER);
        let phase: usize = number.trim().parse().unwrap();
        phases.push(phase);
        let said = text(tags::DERIVATION_DESCRIPTION);
        assert!(
            said.contains(&format!("Phase {phase} of {count}: ")),
            "{said}"
        );
        let cancel = CancelToken::default();
        let volume = plan.load(phase - 1, &cancel, &mut |_| {}).unwrap();
        let image = DicomSource::default().decode(frame, &cancel).unwrap();
        let plane = image.frame.geometry.unwrap();
        let Pixels::Gray(values) = &image.frame.pixels else {
            panic!("no values");
        };
        let mut inside = 0;
        for (i, value) in values.iter().enumerate() {
            let (c, r) = (i as u32 % image.frame.width, i as u32 / image.frame.width);
            let at = plane.pixel_to_patient(c.into(), r.into());
            if let Some(sample) = volume.sample(at) {
                inside += 1;
                let off = (f64::from(*value) - sample.value).abs();
                assert!(off < 0.06, "phase {phase}, {c} {r}: {value}");
            }
        }
        assert!(inside * 3 > values.len());
    }
    phases.sort_unstable();
    assert_eq!(phases, (1..=count).collect::<Vec<_>>());
    // The program itself takes them for phases, and not for one image many times.
    let headers: Vec<_> = frames
        .iter()
        .map(|f| Arc::new(DicomSource::default().header(f).unwrap()))
        .collect();
    let split = viewer_engine::split_repeated(&headers).unwrap();
    assert!(split.dimension.is_time());
    assert_eq!(split.stacks.len(), count);
}

/// The menu offers what the series has, and puts the images into the study.
#[test]
fn the_menu_makes_a_rotation() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let tab = open(&mut p, 3000, "Straight");
    open_menu(&mut p, "Movie Export");
    assert!(p.query_by_label("Phases").is_none());
    p.get_by_label("Rotation").click();
    p.run_steps(3);
    assert!(p.query_by_label("Save 36 images as movie…").is_some());
    scene(&mut p, tab).filming.count = 4;
    p.run_steps(3);
    let window = p.ctx.content_rect();
    let button = p.get_by_label("Add 4 images to the study");
    assert!(window.contains_rect(button.rect()));
    button.click();
    p.run_steps(3);
    until(&mut p, "the images", |a| idle(a, tab));
    let study = scene(&mut p, tab).saving.study.unwrap();
    let library = app(&mut p).library().unwrap().clone();
    let all = library.series(study).unwrap();
    let new = all.iter().max_by_key(|s| s.id.0).unwrap();
    assert!(new.description.contains("turning"), "{}", new.description);
    assert_eq!(library.frames(new.id).unwrap().len(), 4);
}

/// All phases are one series of one patient, as every other picture.
#[test]
fn phases_of_two_patients_are_refused() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let tab = open(&mut p, 3002, "Cine");
    let other = series(&mut p, 3000, "Straight");
    let to = folder.path().join("films");
    std::fs::create_dir(&to).unwrap();
    for file in [false, true] {
        app(&mut p).with_features(|features, cx| {
            let scene = features.mpr.window_mut(tab).unwrap().scene_mut().unwrap();
            scene.filming.route = Route::Phases;
            let mut order = scene.sequence(1 << 30).unwrap();
            order.on_top = Some(other);
            match file {
                false => scene.saving.start(order, cx.services),
                true => {
                    let fonts = FontDefinitions::default();
                    let movie = scene.movie_to(to.clone(), Format::Png, fonts, 1.0);
                    scene.saving.start_movie(order, movie, cx.services);
                }
            }
        });
        until(&mut p, "an answer", |a| idle(a, tab));
        let said = scene(&mut p, tab).saving.said.take().unwrap();
        let said = said.unwrap_err();
        assert!(said.contains("the files name two patients"), "{said}");
    }
    assert_eq!(std::fs::read_dir(&to).unwrap().count(), 0);
}
