//! Planes that become images of the study.

use super::super::save::{Order, seen};
use super::*;
use dicom_dictionary_std::tags;
use viewer_engine::{
    CancelToken, DicomSource, FrameHeader, FrameSource, LoadedFrame, PixelUnit, SeriesGeometry,
    Slice, SpaceRules, reference_lines,
};
use viewer_types::{Pixels, dot};

/// Saves it, and gives the images of the newest series in their order.
fn save(p: &mut Program, tab: u32, order: Order) -> (SeriesId, Vec<LoadedFrame>) {
    let study = scene(p, tab).saving.study.unwrap();
    app(p).with_features(|features, cx| {
        let scene = features.mpr.window_mut(tab).unwrap().scene_mut().unwrap();
        scene.saving.start(order, cx.services);
    });
    until(p, "the images", |a| {
        let scene = a.features.mpr.window(tab).unwrap().scene().unwrap();
        !scene.saving.is_busy()
    });
    let said = scene(p, tab).saving.said.clone().unwrap();
    assert!(said.is_ok(), "{said:?}");
    let library = app(p).with_features(|_, cx| cx.services.library.clone());
    let library = library.unwrap();
    let all = library.series(study).unwrap();
    let new = all.iter().max_by_key(|s| s.id.0).unwrap();
    let safe = "(not for diagnostic use)";
    assert!(new.description.ends_with(safe), "{}", new.description);
    let frames = library.frames(new.id).unwrap().into_iter().map(|f| {
        let file = viewer_dicom_core::DicomFile::open(&f.path).unwrap();
        let text = |tag| file.data_set().get(tag).unwrap().to_str().unwrap();
        crate::volume3d::save::is_complete(&file);
        assert!(text(tags::IMAGE_TYPE).starts_with("DERIVED\\SECONDARY"));
        assert!(text(tags::IMAGE_COMMENTS).starts_with("Not for diagnostic use"));
        DicomSource::default()
            .decode(&f, &CancelToken::default())
            .unwrap()
    });
    assert!(
        !library.root().join("mpr-saving").join("1").exists(),
        "nothing is left beside the library"
    );
    (new.id, frames.collect())
}

/// What the last file of a series says about how it was made.
fn derivation(p: &mut Program, series: SeriesId) -> String {
    let library = app(p).library().unwrap().clone();
    let frames = library.frames(series).unwrap();
    let file = &frames.last().unwrap().path;
    let file = viewer_dicom_core::DicomFile::open(file).unwrap();
    let element = file.data_set().get(tags::DERIVATION_DESCRIPTION).unwrap();
    element.to_str().unwrap().into_owned()
}

/// Each pixel is what the volume holds at the place that the file says.
fn values_are_right(volume: &SeriesVolume, image: &LoadedFrame, within: f64) {
    let plane = image.frame.geometry.expect("a place in the patient");
    let Pixels::Gray(values) = &image.frame.pixels else {
        panic!("no values");
    };
    let (mut inside, width) = (0, image.frame.width);
    for (i, value) in values.iter().enumerate() {
        let (c, r) = (i as u32 % width, i as u32 / width);
        let at = plane.pixel_to_patient(c.into(), r.into());
        let Some(sample) = volume.sample(at) else {
            continue;
        };
        inside += 1;
        let there = sample.suv.unwrap_or(sample.value);
        let off = (f64::from(*value) - there).abs();
        // An edge of the volume can be on either side.
        assert!(off <= within, "{c} {r}: {value} for {there}");
    }
    assert!(inside * 3 > values.len(), "{inside} of {}", values.len());
}

fn volume(p: &mut Program, tab: u32) -> Arc<SeriesVolume> {
    Arc::clone(scene(p, tab).base.volume.as_ref().unwrap())
}

fn space(header: &FrameHeader) -> SeriesGeometry {
    SeriesGeometry {
        study_uid: header.file.study_uid.clone(),
        frame_of_reference_uid: header.file.frame_of_reference_uid.clone(),
        slices: vec![Some(Slice {
            plane: header.geometry.unwrap(),
            size: [header.width, header.height],
            thickness: header.slice_thickness,
        })],
    }
}

#[test]
fn an_oblique_plane_is_an_image_at_its_place() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let tab = open(&mut p, 3000, "Straight");
    for (view, radians) in [(View::Axial, 0.5), (View::Coronal, -0.35)] {
        scene(&mut p, tab).apply(Move::RotateLines {
            view,
            radians,
            only: None,
        });
    }
    let volume = volume(&mut p, tab);
    let s = scene(&mut p, tab);
    let out = s.planes.output(View::Axial);
    let order = s.one_plane(View::Axial).unwrap();
    let study = s.saving.study.unwrap();
    let (first, images) = save(&mut p, tab, order);
    let [image] = images.as_slice() else {
        panic!("{} images", images.len());
    };
    values_are_right(&volume, image, 0.051);
    let header = &image.header;
    assert_eq!(header.unit, PixelUnit::Hounsfield);
    let plane = header.geometry.unwrap();
    assert!(dot(plane.normal(), out.plane.normal()) > 1.0 - 1e-12);
    let middle = plane.pixel_to_patient(0.0, 0.0);
    assert!(out.plane.patient_to_pixel(middle).2.abs() < 1e-6);
    // Pixels of the volume and not of the screen, over what is in sight of it.
    let flat = seen(volume.grid(), &out.plane, out.size).unwrap();
    assert_eq!([image.frame.width, image.frame.height], flat.size);
    assert!((plane.col_spacing - 1.25).abs() < 1e-9);

    // The viewer draws its line in the other images where the window had it.
    let library = app(&mut p)
        .with_features(|_, cx| cx.services.library.clone())
        .unwrap();
    let series = series(&mut p, 3000, "Straight");
    let frames = library.frames(series).unwrap();
    let there = DicomSource::default().header(&frames[29]).unwrap();
    let rules = SpaceRules::default();
    let lines = reference_lines(&space(&there), 0, &space(header), 0, &rules).unwrap();
    let line = lines.current.expect("a line");
    let on = there.geometry.unwrap();
    for end in [line.from, line.to] {
        let point = on.pixel_to_patient(end[0], end[1]);
        let off = out.plane.patient_to_pixel(point).2;
        assert!(off.abs() < 1e-6, "{off} mm beside the plane");
    }

    // Another one of the same window goes into the same series. The library shows them apart,
    // because they are not parallel.
    let order = scene(&mut p, tab).one_plane(View::Coronal).unwrap();
    let (second, images) = save(&mut p, tab, order);
    assert_eq!(images.len(), 1);
    let all = library.series(study).unwrap();
    let uids = |id| {
        let row = all.iter().find(|s| s.id == id).unwrap();
        row.series_instance_uids.clone()
    };
    assert_eq!(uids(second), uids(first));
}

#[test]
fn planes_of_a_range_are_a_series_that_opens_again() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let tab = open(&mut p, 3000, "Straight");
    scene(&mut p, tab).apply(Move::RotateLines {
        view: View::Axial,
        radians: 0.4,
        only: None,
    });
    scene(&mut p, tab).active = View::Coronal;
    p.step();
    let volume = volume(&mut p, tab);
    open_menu(&mut p, "DICOM File");
    let range = scene(&mut p, tab).saving.range.expect("in the menu");
    // Every slice through the volume, and the one on the screen is among them.
    let s = scene(&mut p, tab);
    let here = (s.depth(&range) - range.from) / range.every;
    assert!((here - here.round()).abs() < 1e-6, "{here}");
    assert!((range.every - 1.25).abs() < 1e-9);
    let count = range.count();
    assert!((90..140).contains(&count), "{count}");
    let normal = s.planes.get().normal(View::Coronal);
    p.get_by_label(&format!("Add {count} planes to the study"))
        .click();
    p.run_steps(2);
    until(&mut p, "the images", |a| {
        let scene = a.features.mpr.window(tab).unwrap().scene().unwrap();
        !scene.saving.is_busy()
    });
    p.run_steps(3);
    let said = format!("{count} derived images are in the study");
    assert!(p.query_by_label_contains(&said).is_some());

    // As a volume of its own it has the values of the first one.
    let name = "MPR oblique 23° coronal (not for diagnostic use)";
    let new = open(&mut p, 3000, name);
    let s = scene(&mut p, new);
    assert!(s.notices().is_empty(), "{:?}", s.notices());
    let again = s.base.volume.as_ref().unwrap();
    assert_eq!(again.source_order().len(), count);
    assert!((dot(again.grid().first_slice().normal(), normal).abs() - 1.0).abs() < 1e-9);
    let shift = |by: f64| std::array::from_fn(|i| volume.grid().center()[i] + normal[i] * by);
    for i in -20..20 {
        // On the planes, where nothing is interpolated between them.
        let to: Vec3 = shift(f64::from(i) * range.every);
        let depth = (dot(to, normal) - range.from) / range.every;
        let to: Vec3 = shift((f64::from(i) + depth.round() - depth) * range.every);
        // And on a pixel.
        let first = again.grid().first_slice();
        let (c, r, _) = first.patient_to_pixel(to);
        let (_, _, along) = first.patient_to_pixel(to);
        let on = first.pixel_to_patient(c.round(), r.round());
        let n = first.normal();
        let to: Vec3 = std::array::from_fn(|i| on[i] + n[i] * along);
        let [old, new] = [&*volume, &**again].map(|v| v.sample(to).unwrap());
        assert_eq!(new.unit, PixelUnit::Hounsfield);
        assert!((old.value - new.value).abs() < 0.06, "{old:?} {new:?}");
    }

    // With a slab, whose kind and thickness are in the file.
    let s = scene(&mut p, tab);
    s.set_slab(8.0, SlabMode::Max);
    s.saving.range = None;
    let range = s.range(View::Coronal);
    assert_eq!(range.every, 8.0);
    let order = s.several_planes(View::Coronal, &range).unwrap();
    let (saved, images) = save(&mut p, tab, order);
    assert_eq!(images.len(), range.count());
    // Kind, thickness and samples are told in the file.
    let about = derivation(&mut p, saved);
    let samples = viewer_mpr::slab_samples(volume.grid(), normal, 8.0);
    let viewer_mpr::Samples::Even(count) = samples else {
        panic!("not straight");
    };
    let told = format!("Slab: MIP, 8.0 mm, {count} even samples for each pixel.");
    assert!(about.contains(&told), "{about}");
    let image = &images[images.len() / 2];
    assert_eq!(image.header.slice_thickness, Some(8.0));
    let plane = image.frame.geometry.unwrap();
    let Pixels::Gray(values) = &image.frame.pixels else {
        panic!("no values");
    };
    let n = plane.normal();
    let mut edges = 0;
    for i in (0..values.len()).step_by(37) {
        let (c, r) = (i as u32 % image.frame.width, i as u32 / image.frame.width);
        let at = plane.pixel_to_patient(c.into(), r.into());
        let steps = (-64..=64).filter_map(|k| {
            let by = 4.0 * f64::from(k) / 64.0;
            volume.sample(std::array::from_fn(|i| at[i] + n[i] * by))
        });
        // Finer steps can only find a little more.
        let all: Vec<f64> = steps.map(|s| s.value).collect();
        if all.is_empty() {
            continue;
        }
        let most = all.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        let mean = all.iter().sum::<f64>() / all.len() as f64;
        let value = f64::from(values[i]);
        assert!(value <= most + 0.06, "{value} {most}");
        if all.len() == 129 {
            assert!(value >= mean - 0.06, "{value} {mean}");
            // Where the slab is not even, it is the highest value and not the mean.
            if most - mean > 100.0 {
                edges += 1;
                assert!(most - value < (most - mean) / 2.0, "{value} {mean} {most}");
            }
        }
    }
    assert!(edges > 10, "{edges} places tell a maximum from a mean");
}

#[test]
fn suv_and_colours_are_kept() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let tab = open(&mut p, 3001, "PET");
    scene(&mut p, tab).apply(Move::MoveCrosshair { to: data::HOT });
    let volume = volume(&mut p, tab);
    let order = scene(&mut p, tab).one_plane(View::Axial).unwrap();
    let (_, images) = save(&mut p, tab, order);
    let image = &images[0];
    assert_eq!(image.header.unit, PixelUnit::SuvBodyWeight);
    values_are_right(&volume, image, 0.001);
    let [_, high] = image.range.unwrap();
    assert!((f64::from(high) - data::HOT_SUV).abs() < 0.01, "{high}");
    let window = scene(&mut p, tab).base.look.window;
    let preset = image.header.presets[0].window();
    let factor = volume.suv_factor().unwrap();
    assert!((preset.width - window.width * factor).abs() < 1e-6);

    // Two series over each other: a picture in colour, with its place.
    let tab = fuse(&mut p, "PET");
    let s = scene(&mut p, tab);
    let out = s.planes.output(View::Sagittal);
    let order = s.one_plane(View::Sagittal).unwrap();
    let (_, images) = save(&mut p, tab, order);
    let image = &images[0];
    let Pixels::Rgba8(rgba) = &image.frame.pixels else {
        panic!("no colours");
    };
    assert!(rgba.chunks(4).any(|v| v[0] > v[2]));
    let origin = image.header.geometry.unwrap().origin;
    assert!(out.plane.patient_to_pixel(origin).2.abs() < 1e-6);
    // A slab names the samples of both.
    let s = scene(&mut p, tab);
    s.set_slab(6.0, SlabMode::Max);
    let order = s.one_plane(View::Sagittal).unwrap();
    let (saved, _) = save(&mut p, tab, order);
    let about = derivation(&mut p, saved);
    let (below, on_top) = about.split_once(", of the series on top, ").unwrap();
    assert!(below.contains("Slab: MIP, 6.0 mm, at most ") && on_top.starts_with("at most "));
    // The one on top alone has values again.
    let s = scene(&mut p, tab);
    s.set_slab(0.0, SlabMode::Max);
    s.show = Show::Over;
    let over = Arc::clone(s.over.as_ref().unwrap().fusion.overlay());
    let order = s.one_plane(View::Sagittal).unwrap();
    let (_, images) = save(&mut p, tab, order);
    values_are_right(&over, images.last().unwrap(), 0.001);
}

#[test]
fn a_cancelled_range_leaves_nothing() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let tab = open(&mut p, 3000, "Straight");
    let s = scene(&mut p, tab);
    let mut range = s.range(View::Axial);
    range.every = 0.1;
    let order = s.several_planes(View::Axial, &range).unwrap();
    let before = window_series(&mut p, tab);
    app(&mut p).with_features(|features, cx| {
        let scene = features.mpr.window_mut(tab).unwrap().scene_mut().unwrap();
        scene.saving.start(order, cx.services);
    });
    p.run_steps(2);
    p.get_by_label("Cancel saving").click();
    p.step();
    until(&mut p, "the end", |a| {
        let scene = a.features.mpr.window(tab).unwrap().scene().unwrap();
        !scene.saving.is_busy()
    });
    let said = scene(&mut p, tab).saving.said.clone().unwrap();
    let wanted = "Nothing was added to the study: it was cancelled.";
    assert_eq!(said, Err(wanted.into()));
    assert_eq!(window_series(&mut p, tab), before);
}

fn window_series(p: &mut Program, tab: u32) -> usize {
    let study = scene(p, tab).saving.study.unwrap();
    app(p)
        .with_features(|_, cx| cx.services.library.series(study).unwrap().len())
        .unwrap()
}

/// A series whose images are numbered from the head to the feet runs against its volume. What
/// is measured and what is added is the same as with one that runs along it.
#[test]
fn a_series_that_is_turned_round_has_everything_at_its_place() {
    let folder = tempfile::tempdir().unwrap();
    let made = crate::viewer::tests::opposite;
    let mut p = testing::with_data(folder.path(), 1, made);
    let point: Vec3 = [3.0, -5.0, 90.0];
    let mut planes = Vec::new();
    for description in ["To the feet", "To the head"] {
        let tab = open(&mut p, 190, description);
        scene(&mut p, tab).apply(Move::MoveCrosshair { to: point });
        p.step();
        // Each pixel of the images has its height as the value.
        let volume = volume(&mut p, tab);
        assert!((volume.sample(point).unwrap().value - 90.0).abs() < 1e-3);

        let known = scene(&mut p, tab).measured();
        if known.is_empty() {
            let [c, r] = scene(&mut p, tab).planes.output(View::Axial).crosshair;
            let from = at(scene(&mut p, tab), View::Axial, [c - 40.0, r - 40.0]);
            p.key_press(Key::L);
            p.step();
            drag(&mut p, PointerButton::Primary, from, vec2(80.0, 60.0));
            p.key_press(Key::Escape);
            p.run_steps(2);
        }
        let known = scene(&mut p, tab).measured();
        assert_eq!(known.len(), 1);
        assert!(known[0].points.iter().all(|m| (m[2] - 90.0).abs() < 1e-6));
        scene(&mut p, tab).apply(Move::MoveCrosshair {
            to: [3.0, -5.0, 40.0],
        });
        scene(&mut p, tab).show_measure(&known[0]);
        assert!((crosshair(scene(&mut p, tab))[2] - 90.0).abs() < 1e-6);

        let s = scene(&mut p, tab);
        s.saving.range = None;
        let range = s.range(View::Axial);
        let order = s.several_planes(View::Axial, &range).unwrap();
        let (new, images) = save(&mut p, tab, order);
        assert_eq!(images.len(), 12);
        for image in &images {
            values_are_right(&volume, image, 0.01);
        }
        let library = app(&mut p).library().unwrap().clone();
        let entries = library.frame_entries(new).unwrap();
        let numbers: Vec<_> = entries.iter().map(|e| e.instance_number).collect();
        assert_eq!(numbers, (1..=12).map(Some).collect::<Vec<_>>());
        planes.push(images.iter().map(|i| i.frame.geometry).collect::<Vec<_>>());

        let order = scene(&mut p, tab).one_plane(View::Axial).unwrap();
        let (_, images) = save(&mut p, tab, order);
        let image = images.last().unwrap();
        values_are_right(&volume, image, 0.01);
        assert!((image.frame.geometry.unwrap().origin[2] - 90.0).abs() < 1e-6);
    }
    assert_eq!(planes[0], planes[1]);
}
