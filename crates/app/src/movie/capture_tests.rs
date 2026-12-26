//! Pictures that become images of the study: what is in the new files, and who they belong to.

use super::capture::{self, Image, Order, Placed, Stored};
use super::page::MoviePage;
use super::work::Sizes;
use super::*;
use crate::app::App;
use crate::roi::derived::Patients;
use crate::testing::make_test_data::handout as data;
use crate::testing::*;
use crate::volume3d::save::is_complete;
use dicom_core::Tag;
use dicom_dictionary_std::tags;
use egui_kittest::kittest::Queryable;
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::Path;
use viewer_dicom_core::DicomFile;
use viewer_engine::{CancelToken, Command as Change, SlabKind, Zoom};
use viewer_library::{Library, StoredFile, StudyId, StudyQuery};

fn page(app: &App) -> &MoviePage {
    app.features.movie.pages.values().last().expect("a tab")
}

fn change<R>(p: &mut Program, work: impl FnOnce(&mut MoviePage, &mut FeatureContext) -> R) -> R {
    let done = app(p).with_features(|f, cx| {
        let page = f.movie.pages.values_mut().last().expect("a tab");
        work(page, cx)
    });
    done.expect("the library is open")
}

fn settle(p: &mut Program) {
    p.run_steps(3);
    until(p, "the pictures", |a| page(a).settled());
    p.run_steps(2);
}

fn program(folder: &Path) -> Program {
    let mut p = with_data(folder, data::STUDIES, data::make);
    app(&mut p).report = None;
    p
}

fn study_of(p: &mut Program, patient: &str) -> StudyId {
    let library = app(p).library().unwrap().clone();
    let rows = library.studies(&StudyQuery::default()).unwrap().rows;
    rows.iter().find(|r| r.patient_id == patient).unwrap().id
}

/// The study in a viewer, with the tilted slices.
fn viewed(folder: &Path) -> (Program, StudyId) {
    let mut p = program(folder);
    let study = study_of(&mut p, "EX-6200");
    open(&mut p, "EX-6200");
    let id = view(app(&mut p)).unwrap().id;
    let rows = view(app(&mut p)).unwrap().series_rows();
    let series = rows.iter().find(|r| r.frame_count > 1).unwrap().id;
    app(&mut p).with_view(id, |v, s| v.show_series(0, series, s));
    until(&mut p, "slices", |a| view(a).unwrap().settled());
    (p, study)
}

fn apply(p: &mut Program, command: Change) {
    let id = view(app(p)).unwrap().id;
    app(p).view_mut(id).unwrap().apply(command);
}

/// The tab, from the image that the viewer shows.
fn capture(p: &mut Program, mark: bool) {
    p.run_steps(2);
    let id = view(app(p)).unwrap().id;
    let command = app(p).view_mut(id).unwrap().capture(mark).unwrap();
    app(p).request(Request::To(Kind::Movie, command));
    settle(p);
}

fn save(p: &mut Program) -> Result<Stored, String> {
    change(p, |page, cx| page.save_in_study(cx));
    settle(p);
    let page = page(app(p));
    assert_eq!(page.wrong, None);
    page.stored.clone().expect("an answer")
}

fn files(library: &Library, study: StudyId) -> BTreeMap<String, StoredFile> {
    let files = library.study_files(study).unwrap();
    let named = |f: StoredFile| (f.path.to_string_lossy().into_owned(), f);
    files.into_iter().map(named).collect()
}

/// What the study has now and did not have before.
fn new_files(
    library: &Library,
    study: StudyId,
    before: &BTreeMap<String, StoredFile>,
) -> Vec<(StoredFile, DicomFile)> {
    if let Ok(to) = std::env::var("KEEP_CAPTURES") {
        // For a look at them, and at what they were made of, with another program.
        let test = std::thread::current().name().unwrap().replace("::", "-");
        let to = Path::new(&to).join(test);
        fs::create_dir_all(&to).unwrap();
        for (i, file) in files(library, study).values().enumerate() {
            // One of them has lost its file.
            let _ = fs::copy(&file.path, to.join(format!("{i:03}.dcm")));
        }
    }
    let now = files(library, study).into_iter();
    let new = now.filter(|(path, _)| !before.contains_key(path));
    let mut new: Vec<_> = new
        .map(|(_, f)| {
            let file = DicomFile::open(&f.path).unwrap();
            (f, file)
        })
        .collect();
    new.sort_by_key(|(_, f)| text(f, tags::INSTANCE_NUMBER).parse::<u32>().unwrap());
    new
}

fn text(file: &DicomFile, tag: Tag) -> String {
    let element = file.data_set().get(tag);
    let text = element.map_or_else(String::new, |e| e.to_str().unwrap().into_owned());
    text.trim_matches(['\0', ' ']).to_owned()
}

fn numbers(file: &DicomFile, tag: Tag) -> Vec<f64> {
    let text = text(file, tag);
    let all = text.split('\\').filter(|t| !t.is_empty());
    all.map(|t| t.parse().unwrap()).collect()
}

/// The images that the file says it was made of.
fn sources(file: &DicomFile) -> Vec<String> {
    let element = file.data_set().get(tags::SOURCE_IMAGE_SEQUENCE).unwrap();
    let uid = |item: &dicom_object::InMemDicomObject| {
        let uid = item.element(tags::REFERENCED_SOP_INSTANCE_UID).unwrap();
        uid.to_str().unwrap().trim_matches(['\0', ' ']).to_owned()
    };
    element.items().unwrap().iter().map(uid).collect()
}

fn uid(image: u32) -> String {
    format!("2.25.301794261948172.6200.1.{image}")
}

/// Red, green and blue, as they are in the file.
fn pixels(file: &DicomFile) -> Vec<[u8; 3]> {
    let viewer_types::Pixels::Rgba8(rgba) = file.decode_frame(0).unwrap().pixels else {
        panic!("no colours");
    };
    let all = rgba.as_chunks::<4>().0.iter();
    all.map(|[r, g, b, _]| [*r, *g, *b]).collect()
}

/// The middle of the largest white area, column and row: letters are smaller.
fn middle(file: &DicomFile) -> [f64; 2] {
    let columns = numbers(file, tags::COLUMNS)[0] as usize;
    let bright = |[r, g, b]: [u8; 3]| r == g && g == b && r > 250;
    let mut left: Vec<_> = pixels(file).into_iter().map(bright).collect();
    let mut best: Vec<usize> = Vec::new();
    for start in 0..left.len() {
        let (mut area, mut open) = (Vec::new(), vec![start]);
        while let Some(i) = open.pop() {
            if left.get(i) != Some(&true) {
                continue;
            }
            left[i] = false;
            area.push(i);
            open.extend([i + 1, i + columns]);
            open.extend(
                [i.checked_sub(1), i.checked_sub(columns)]
                    .into_iter()
                    .flatten(),
            );
        }
        if area.len() > best.len() {
            best = area;
        }
    }
    assert!(best.len() > 100, "the mark is not in the picture");
    let mean = |of: fn(usize, usize) -> usize| {
        let sum: usize = best.iter().map(|i| of(*i, columns)).sum();
        sum as f64 / best.len() as f64
    };
    [
        mean(|i, columns| i % columns),
        mean(|i, columns| i / columns),
    ]
}

/// Where the file says that a pixel is, by the formula of the standard (PS3.3 C.7.6.2.1.1).
fn in_patient(file: &DicomFile, [column, row]: [f64; 2]) -> [f64; 3] {
    let origin = numbers(file, tags::IMAGE_POSITION_PATIENT);
    let ways = numbers(file, tags::IMAGE_ORIENTATION_PATIENT);
    let spacing = numbers(file, tags::PIXEL_SPACING);
    std::array::from_fn(|i| {
        origin[i] + ways[i] * spacing[1] * column + ways[i + 3] * spacing[0] * row
    })
}

/// Where the mark is in the data, `slice` counted from 1 and perhaps between two.
fn mark(slice: f64) -> [f64; 3] {
    let [column, row] = data::MARK.map(|m| m as f64);
    let first = data::origin(1);
    std::array::from_fn(|i| {
        first[i]
            + data::NORMAL[i] * data::STEP * (slice - 1.0)
            + data::ROW[i] * data::SPACING[1] * column
            + data::COLUMN[i] * data::SPACING[0] * row
    })
}

fn far(a: [f64; 3], b: [f64; 3]) -> f64 {
    let off = std::array::from_fn::<_, 3, _>(|i| (a[i] - b[i]).powi(2));
    off.iter().sum::<f64>().sqrt()
}

#[test]
fn a_turned_and_enlarged_image_keeps_its_place_in_the_patient() {
    let folder = tempfile::tempdir().unwrap();
    let (mut p, study) = viewed(folder.path());
    let library = app(&mut p).library().unwrap().clone();
    apply(&mut p, Change::GoTo(2));
    apply(&mut p, Change::FlipHorizontal);
    apply(&mut p, Change::SetRotation(30.0));
    apply(&mut p, Change::SetZoom(Zoom::Scale(3.0)));
    capture(&mut p, false);
    assert_eq!(page(app(&mut p)).count(), 1);
    // Letters and numbers would be white, too.
    change(&mut p, |page, _| page.form.text = false);
    let before = files(&library, study);
    let bytes: Vec<_> = before
        .values()
        .map(|f| fs::read(&f.path).unwrap())
        .collect();

    let mut own = HashSet::new();
    let mut known = before.clone();
    for height in [Height::View, Height::File] {
        change(&mut p, |page, _| page.form.height = height);
        settle(&mut p);
        let stored = Stored {
            images: 1,
            series: 1,
            missing: 0,
        };
        assert_eq!(save(&mut p), Ok(stored));
        let new = new_files(&library, study, &known);
        assert_eq!(new.len(), 1);
        let file = &new[0].1;
        is_complete(file);
        assert_eq!(text(file, tags::IMAGE_TYPE), "DERIVED\\SECONDARY");
        assert_eq!(text(file, tags::SOP_CLASS_UID), "1.2.840.10008.5.1.4.1.1.7");
        assert_eq!(
            text(file, tags::STUDY_INSTANCE_UID),
            "2.25.301794261948172.6200"
        );
        assert_eq!(text(file, tags::PATIENT_ID), "EX-6200");
        assert_eq!(sources(file), [uid(3)]);
        let derivation = text(file, tags::DERIVATION_DESCRIPTION);
        assert!(derivation.starts_with("Not for diagnostic use"));
        let name = text(file, tags::SERIES_DESCRIPTION);
        assert_eq!(name, "Picture: Tilted slices (not for diagnostic use)");
        assert!(own.insert(text(file, tags::SOP_INSTANCE_UID)));
        assert!(own.insert(text(file, tags::SERIES_INSTANCE_UID)));

        // Half a pixel of the picture is less than a fifth of a millimetre.
        let found = in_patient(file, middle(file));
        assert!(far(found, mark(3.0)) < 0.2, "{found:?} {:?}", mark(3.0));
        assert_eq!(numbers(file, tags::SLICE_THICKNESS), [data::STEP]);
        known = files(&library, study);
    }
    // What was there is as it was.
    for (f, old) in before.values().zip(bytes) {
        assert_eq!(fs::read(&f.path).unwrap(), old);
    }
    let left = library.root().join(crate::mpr::save::FOLDER);
    assert_eq!(fs::read_dir(left).map_or(0, Iterator::count), 0);
}

#[test]
fn a_thick_slab_is_in_its_middle_and_names_all_its_images() {
    let folder = tempfile::tempdir().unwrap();
    let (mut p, study) = viewed(folder.path());
    let library = app(&mut p).library().unwrap().clone();
    let id = view(app(&mut p)).unwrap().id;
    let slab = crate::viewer::slab::Slab {
        kind: SlabKind::Max,
        images: 4,
    };
    let view_of = app(&mut p).view_mut(id).unwrap();
    view_of.slab_in(0, Some(slab)).unwrap();
    apply(&mut p, Change::GoTo(1));
    until(&mut p, "slab", |a| view(a).unwrap().settled());
    capture(&mut p, false);
    change(&mut p, |page, _| page.form.text = false);
    settle(&mut p);
    let before = files(&library, study);
    save(&mut p).unwrap();
    let new = new_files(&library, study, &before);
    let file = &new[0].1;
    assert_eq!(sources(file), [2, 3, 4, 5].map(uid));
    let found = in_patient(file, middle(file));
    assert!(far(found, mark(3.5)) < 0.2, "{found:?}");
    let thick = numbers(file, tags::SLICE_THICKNESS);
    assert!((thick[0] - 4.0 * data::STEP).abs() < 1e-6, "{thick:?}");
    let derivation = text(file, tags::DERIVATION_DESCRIPTION);
    assert!(derivation.contains("4 images"), "{derivation}");
}

/// The study of the flattened fusion, from the data of the tools.
#[test]
fn a_fusion_names_the_images_of_both_series() {
    use crate::testing::make_test_data::tools;
    let folder = tempfile::tempdir().unwrap();
    let mut p = with_data(folder.path(), tools::STUDIES, tools::make);
    app(&mut p).report = None;
    open(&mut p, "EX-3001");
    let id = view(app(&mut p)).unwrap().id;
    let [ct, pet] = ["CT", "PET"].map(|n| view(app(&mut p)).unwrap().series_named(n).unwrap());
    app(&mut p).with_view(id, |v, s| v.show_series(0, ct, s));
    until(&mut p, "CT", |a| view(a).unwrap().settled());
    app(&mut p).with_view(id, |v, s| v.fuse(0, pet, s));
    until(&mut p, "fusion", |a| view(a).unwrap().settled());
    apply(&mut p, Change::GoTo(30));
    capture(&mut p, false);
    // Two pictures over each other have two windows; the user makes one of them first.
    let why = page(app(&mut p)).trouble().unwrap().to_owned();
    assert!(why.contains("Flatten Fused Image"), "{why}");

    let study = view(app(&mut p)).unwrap().study;
    app(&mut p).request(Request::OpenStudy(study, None));
    p.run_steps(2);
    app(&mut p).with_view(id, |v, _| v.active_mut().unwrap().set_flat(true));
    until(&mut p, "one picture", |a| view(a).unwrap().settled());
    capture(&mut p, false);
    let library = app(&mut p).library().unwrap().clone();
    let before = files(&library, study);
    save(&mut p).unwrap();
    let new = new_files(&library, study, &before);
    let uids = |series| -> HashSet<String> {
        let files = library.series_files(series).unwrap();
        let read = files.iter().map(|f| DicomFile::open(&f.path).unwrap());
        read.map(|f| text(&f, tags::SOP_INSTANCE_UID)).collect()
    };
    let (ct, pet) = (uids(ct), uids(pet));
    let sources = sources(&new[0].1);
    assert!(ct.contains(&sources[0]), "the image itself comes first");
    // Between two images of the other series, or on one of them.
    let theirs = sources[1..].iter().filter(|s| pet.contains(*s)).count();
    assert!((1..=2).contains(&theirs) && theirs == sources.len() - 1);
}

#[test]
fn rois_that_changed_since_are_not_saved_as_they_were() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let study = study_of(&mut p, "EX-6201");
    let library = app(&mut p).library().unwrap().clone();
    crate::roi::save_one_on_every_image(&library, study);
    app(&mut p).request(ask_marked(study, None));
    p.run_steps(3);
    settle(&mut p);
    let before = files(&library, study);
    // Another window or program stores others.
    crate::roi::save_one_on_every_image(&library, study);
    let known = files(&library, study);
    assert_ne!(known, before);
    let refused = save(&mut p).unwrap_err();
    assert!(refused.contains("ROIs have changed"), "{refused}");
    assert_eq!(files(&library, study), known);
}

#[test]
fn a_radiograph_has_the_size_of_its_pixels_at_the_detector() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let study = study_of(&mut p, "EX-6200");
    let library = app(&mut p).library().unwrap().clone();
    let rows = library.series(study).unwrap();
    let series = rows.iter().find(|r| r.modality == "CR").unwrap().id;
    let command = Command::Capture {
        study,
        series: Some(series),
        shown: None,
        which: (Extent::Image, Pictures::Range),
        mark: false,
    };
    app(&mut p).request(Request::To(Kind::Movie, command));
    p.run_steps(3);
    settle(&mut p);
    let before = files(&library, study);
    save(&mut p).unwrap();
    let new = new_files(&library, study, &before);
    let file = &new[0].1;
    is_complete(file);
    assert!(file.data_set().get(tags::IMAGE_POSITION_PATIENT).is_none());
    assert!(file.data_set().get(tags::PIXEL_SPACING).is_none());
    assert_eq!(text(file, tags::PATIENT_ORIENTATION), "L\\F");
    // A square of 80 pixels of 0.4 mm.
    let spacing = numbers(file, tags::IMAGER_PIXEL_SPACING);
    let columns = numbers(file, tags::COLUMNS)[0] as usize;
    let pixels = pixels(file);
    let rows = numbers(file, tags::ROWS)[0] as usize;
    let line = &pixels[rows / 2 * columns..][..columns];
    let wide = line.iter().filter(|p| p[0] > 128).count();
    let long = wide as f64 * spacing[1];
    assert!((long - 32.0).abs() < 0.6, "{long}");
    assert!((spacing[0] - spacing[1]).abs() < 1e-9);
}

/// Which images have been chosen, by the number of the source.
fn made_of(new: &[(StoredFile, DicomFile)]) -> Vec<String> {
    new.iter().flat_map(|(_, f)| sources(f)).collect()
}

#[test]
fn key_images_and_images_with_rois_as_horos_offers_them() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let study = study_of(&mut p, "EX-6200");
    let library = app(&mut p).library().unwrap().clone();
    let rows = library.series(study).unwrap();
    let series = rows.iter().find(|r| r.modality == "CT").unwrap().id;
    app(&mut p).request(ask_marked(study, None));
    p.run_steps(3);
    settle(&mut p);
    let none = page(app(&mut p)).trouble().unwrap().to_owned();
    assert!(none.contains("no key images"), "{none}");

    // Key images: 2 and 5. ROIs: on every image of the other study, and on none of this.
    let entries = library.frame_entries(series).unwrap();
    let images = [1, 4].map(|i| (entries[i].image, 0));
    library.set_key_images(images, true).unwrap();
    app(&mut p).request(ask_marked(study, None));
    p.run_steps(3);
    settle(&mut p);
    let before = files(&library, study);
    assert_eq!(save(&mut p).unwrap().images, 2);
    let new = new_files(&library, study, &before);
    assert_eq!(made_of(&new), [uid(2), uid(5)]);
    let name = text(&new[0].1, tags::SERIES_DESCRIPTION);
    assert!(name.starts_with("ROIs and Key Images"), "{name}");
    let one = text(&new[0].1, tags::SERIES_INSTANCE_UID);
    assert_eq!(one, text(&new[1].1, tags::SERIES_INSTANCE_UID));
    // Not asked for, so they are no key images themselves.
    assert_eq!(library.key_images(study).unwrap().len(), 2);

    let other = study_of(&mut p, "EX-6201");
    let all = crate::roi::save_one_on_every_image(&library, other);
    let before = files(&library, other);
    app(&mut p).request(ask_marked(other, None));
    p.run_steps(3);
    settle(&mut p);
    for (which, images) in [
        (Pictures::WithRois, all),
        (Pictures::KeysAndRois, all),
        (Pictures::KeyImages, 0),
    ] {
        change(&mut p, |page, _| page.form.pictures = which);
        settle(&mut p);
        assert_eq!(page(app(&mut p)).count(), images, "{which:?}");
    }
    change(&mut p, |page, _| {
        page.form.pictures = Pictures::WithRois;
        page.mark = true;
    });
    settle(&mut p);
    assert_eq!(save(&mut p).unwrap().images, all);
    let new = new_files(&library, other, &before);
    let words = text(&new[0].1, tags::DERIVATION_DESCRIPTION);
    assert!(words.contains("One ROI is drawn"), "{words}");
    let keys = library.key_images(other).unwrap();
    let keys: HashSet<_> = keys.iter().map(|k| k.image).collect();
    assert_eq!(keys, new.iter().map(|(f, _)| f.image).collect());
}

#[test]
fn a_file_says_when_somebody_is_named_in_its_pixels() {
    let folder = tempfile::tempdir().unwrap();
    let (mut p, study) = viewed(folder.path());
    let library = app(&mut p).library().unwrap().clone();
    capture(&mut p, true);
    p.get_by_label("Mark the new images as key images");
    let mut said = |patient: bool, corners: bool| {
        change(&mut p, |page, _| {
            (page.form.patient, page.form.text) = (patient, corners);
        });
        settle(&mut p);
        let before = files(&library, study);
        save(&mut p).unwrap();
        let new = new_files(&library, study, &before);
        text(&new[0].1, tags::BURNED_IN_ANNOTATION)
    };
    // The files of the data say NO.
    assert_eq!(said(false, false), "NO");
    assert_eq!(said(true, false), "YES");
    // Nobody has looked at the texts in the corners.
    assert_eq!(said(false, true), "");
    assert_eq!(library.key_images(study).unwrap().len(), 3);
}

#[test]
fn studies_of_two_patients_never_come_into_one_series() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let library = app(&mut p).library().unwrap().clone();
    let [own, other] = ["EX-6200", "EX-6201"].map(|id| study_of(&mut p, id));
    let mut two = Patients::new(&library, own).unwrap();
    two.add(own);
    two.is_one().unwrap();
    two.add(other);
    assert!(two.is_one().unwrap_err().contains("two patients"));
    two.nobody().is_one().unwrap();

    library.merge_studies(own, &[other]).unwrap();
    let command = Command::Capture {
        study: own,
        series: None,
        shown: None,
        which: (Extent::Study, Pictures::Range),
        mark: false,
    };
    app(&mut p).request(Request::To(Kind::Movie, command));
    p.run_steps(3);
    settle(&mut p);
    let before = files(&library, own);
    let stored = save(&mut p).unwrap();
    assert_eq!((stored.images, stored.series), (17, 2));
    let mut series = BTreeMap::new();
    for (_, file) in new_files(&library, own, &before) {
        let of = text(&file, tags::PATIENT_ID);
        let source = &sources(&file)[0];
        assert!(source.contains(&format!(".{}.", of.trim_start_matches("EX-"))));
        let uid = text(&file, tags::SERIES_INSTANCE_UID);
        assert_eq!(*series.entry(uid).or_insert(of.clone()), of);
    }
    assert_eq!(series.len(), 2);

    // An image that claims to belong to the other one is not made at all.
    let film = page(app(&mut p)).film().unwrap().clone();
    let size = page(app(&mut p)).size();
    let images = vec![
        Image {
            study: Some(other),
            made: None,
            rois: 0,
            named: false,
            text: false,
            beside: Vec::new(),
        };
        film.pages()
    ];
    let order = Order {
        study: own,
        film,
        sizes: Sizes::Same(size),
        images,
        name: "Mixed".into(),
        key: false,
    };
    let before = files(&library, own).len();
    let mut texts = crate::print::typesetter(Default::default());
    let go = CancelToken::default();
    let refused = capture::store(&order, &library, &mut texts, &go, &mut |_| {});
    let (why, there) = refused.unwrap_err();
    assert!(why.contains("two patients"), "{why}");
    assert_eq!((there, files(&library, own).len()), (0, before));
}

#[test]
fn what_cannot_be_read_is_left_out_and_a_stop_leaves_nothing() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let study = study_of(&mut p, "EX-6200");
    let library = app(&mut p).library().unwrap().clone();
    let rows = library.series(study).unwrap();
    let series = rows.iter().find(|r| r.modality == "CT").unwrap().id;
    let lost = library.frame_entries(series).unwrap().swap_remove(5);
    fs::remove_file(&lost.source.path).unwrap();
    let command = Command::Capture {
        study,
        series: Some(series),
        shown: None,
        which: (Extent::Series, Pictures::Range),
        mark: false,
    };
    app(&mut p).request(Request::To(Kind::Movie, command));
    p.run_steps(3);
    settle(&mut p);
    let before = files(&library, study);
    change(&mut p, |page, cx| {
        page.save_in_study(cx);
        page.cancel();
    });
    settle(&mut p);
    let stopped = page(app(&mut p)).stored.clone().unwrap().unwrap_err();
    assert!(stopped.contains("Nothing was added"), "{stopped}");
    assert_eq!(files(&library, study), before);

    let stored = save(&mut p).unwrap();
    assert_eq!((stored.images, stored.missing), (7, 1));
    let new = new_files(&library, study, &before);
    assert_eq!(made_of(&new), [1, 2, 3, 4, 5, 7, 8].map(uid));
}

#[test]
fn a_calibration_by_hand_is_told_and_no_size_is_written() {
    let folder = tempfile::tempdir().unwrap();
    let (mut p, _) = viewed(folder.path());
    capture(&mut p, false);
    let page = page(app(&mut p));
    let film = page.film().unwrap();
    let (picture, _) = film.on_page(0).next().unwrap();
    let mut header = (*picture.header).clone();
    let size = page.size();
    assert!(matches!(
        Placed::of(film, 0, size, &header),
        Placed::Plane(_)
    ));
    header.by_hand = true;
    match Placed::of(film, 0, size, &header) {
        Placed::Sides { spacing, .. } => assert_eq!(spacing, None),
        placed => panic!("{placed:?}"),
    }
}

#[test]
fn the_name_of_a_series_keeps_its_warning() {
    assert_eq!(
        capture::description(" Knee "),
        "Knee (not for diagnostic use)"
    );
    let long = capture::description(&"x".repeat(90));
    assert_eq!(long.chars().count(), 64);
    assert!(long.ends_with(capture::SAFETY));
}

#[test]
fn texts_in_the_corners_are_off_and_have_a_switch_of_their_own() {
    let folder = tempfile::tempdir().unwrap();
    let (mut p, _) = viewed(folder.path());
    let images = app(&mut p).settings_mut().images.clone();
    assert!(images.text);
    capture(&mut p, false);
    assert!(!page(app(&mut p)).form.text);
    p.get_by_label("Text in the corners").click();
    settle(&mut p);
    p.get_by_label("Save in the Study").click();
    settle(&mut p);
    assert!(page(app(&mut p)).stored.clone().unwrap().is_ok());
    let settings = app(&mut p).settings_mut();
    assert!(settings.captures.text);
    assert_eq!(settings.images, images);

    let id = app(&mut p).open_views()[0];
    let study = app(&mut p).view_mut(id).unwrap().study;
    app(&mut p).request(ask_marked(study, None));
    p.run_steps(3);
    settle(&mut p);
    assert!(page(app(&mut p)).form.text, "as it was chosen last");
}

#[test]
fn all_windows_become_one_picture_which_can_be_sent_at_once() {
    let folder = tempfile::tempdir().unwrap();
    let (mut p, study) = viewed(folder.path());
    let library = app(&mut p).library().unwrap().clone();
    let id = view(app(&mut p)).unwrap().id;
    app(&mut p).set_layout(id, 1, 2);
    let rows = view(app(&mut p)).unwrap().series_rows();
    let series = rows.iter().find(|r| r.frame_count > 1).unwrap().id;
    for tile in [0, 1] {
        app(&mut p).with_view(id, |v, s| v.show_series(tile, series, s));
    }
    until(&mut p, "slices", |a| view(a).unwrap().settled());
    p.run_steps(3);
    capture(&mut p, false);
    let one = page(app(&mut p)).size().pixels;
    assert_eq!(page(app(&mut p)).windows(), Some([1, 2]));
    let before = files(&library, study);
    // Each choice in one line.
    for name in [
        "This image",
        "All windows",
        "This series",
        "The whole study",
    ] {
        assert!(p.get_by_label(name).rect().height() < 40.0, "{name}");
    }
    p.get_by_label("All windows").click();
    p.run_steps(2);
    settle(&mut p);
    let now = page(app(&mut p));
    assert_eq!((now.count(), now.images()), (1, 2));
    assert!(now.size().pixels[0] > one[0] * 3 / 2, "{:?}", now.size());
    change(&mut p, |page, _| page.then_send = true);
    assert_eq!(save(&mut p).unwrap().images, 1);
    let new = new_files(&library, study, &before);
    assert_eq!(new.len(), 1);
    let file = &new[0].1;
    // Nobody can measure in it, as the images have no place together.
    for tag in [tags::IMAGE_POSITION_PATIENT, tags::PIXEL_SPACING] {
        assert!(file.data_set().get(tag).is_none());
    }
    assert!(text(file, tags::DERIVATION_DESCRIPTION).contains("2 images side by side"));
    is_complete(file);
    // The dialog for sending has the new series and nothing else.
    p.run_steps(3);
    let new = page(app(&mut p)).new_series.clone();
    assert_eq!(new.len(), 1);
    let desk = app(&mut p).features.pacs.desk.as_ref();
    let send = desk.and_then(|d| d.send.as_ref()).expect("the dialog");
    assert_eq!(send.series, new);
}

#[test]
fn finished_pages_make_room_and_choices_are_kept() {
    let folder = tempfile::tempdir().unwrap();
    let (mut p, _) = viewed(folder.path());
    let tabs = |p: &mut Program| -> Vec<u32> {
        let pages = &app(p).features.movie.pages;
        pages.keys().copied().collect()
    };
    let ask = |p: &mut Program| {
        capture(p, false);
        p.run_steps(3);
    };
    ask(&mut p);
    let first = tabs(&mut p);
    let title = page(app(&mut p)).title.clone();
    assert!(title.starts_with("Save as DICOM  "), "{title}");
    // Nothing was chosen in it, so the next one takes its place.
    ask(&mut p);
    let second = tabs(&mut p);
    assert_eq!(second.len(), 1);
    assert_ne!(first, second);
    // Now something is.
    p.set_size(eframe::egui::vec2(1600.0, 1400.0));
    p.run_steps(3);
    p.get_by_label("Mark the new images as key images").click();
    p.run_steps(3);
    ask(&mut p);
    assert_eq!(
        tabs(&mut p),
        second,
        "the same images: the page with the choice"
    );
    assert!(page(app(&mut p)).mark);
    // Other images get their own page.
    apply(&mut p, Change::GoTo(1));
    ask(&mut p);
    assert_eq!(tabs(&mut p).len(), 2);
    assert!(app(&mut p).features.movie.pages[&second[0]].mark);
}
