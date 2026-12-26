//! What changes how studies and files are kept: with clicks, in the whole program.

use super::tests::{click, enabled, files, idle, key, library, select, small, study, total};
use crate::roi;
use crate::testing::*;
use eframe::egui::{self, Key, Modifiers};
use egui_kittest::kittest::Queryable;
use viewer_library::StudyId;

const NONE: Modifiers = Modifiers::NONE;

fn ask_merge(p: &mut Program) {
    app(p).browser.ask_merge();
    idle(p);
}

#[test]
fn studies_of_two_patients_are_merged_only_after_a_decision() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = small(folder.path(), 4);
    let before: Vec<StudyId> = (0..4).map(|i| study(&mut p, i)).collect();
    let names: Vec<String> = (0..2)
        .map(|i| app(&mut p).browser.row(i).unwrap().patient_name.clone())
        .collect();
    let kept = files(&folder.path().join("library"));
    select(&mut p, &[0, 1]);
    ask_merge(&mut p);
    p.get_by_label("These studies may be of different patients");
    // Both are seen beside each other.
    p.get_by_label("Not the same: name and ID. Compare them here.");
    let places: Vec<egui::Rect> = names
        .iter()
        .map(|n| {
            let shown = viewer_library::display_name(n);
            let all: Vec<_> = p.query_all_by_label(&shown).map(|n| n.rect()).collect();
            *all.last().unwrap()
        })
        .collect();
    assert!((places[0].center().y - places[1].center().y).abs() < 3.0);
    // Enter does not merge, and without the tick nobody can.
    assert!(p.get_by_label("Cancel").is_focused());
    assert!(!enabled(&p, "Merge in spite of the differences"));
    key(&mut p, NONE, Key::Enter);
    assert_eq!(total(&mut p), 4);
    ask_merge(&mut p);
    click(&mut p, "Study 2");
    click(
        &mut p,
        "I have compared the patients, and these studies belong together",
    );
    click(&mut p, "Merge in spite of the differences");
    assert_eq!(total(&mut p), 3);
    let lib = library(&mut p);
    // They stand there in the order in which they came into the library.
    let (first, second) = (before[0].min(before[1]), before[0].max(before[1]));
    assert_eq!(lib.shown_in(first), second);
    let row = lib.study(second).unwrap().unwrap();
    assert!(row.merged_patients && row.merged_count == 1);
    // Also where there is room for the first words only.
    let series = lib.series(second).unwrap();
    let titles: Vec<String> = series.iter().map(super::words::series).collect();
    let marked = titles.iter().filter(|t| t.starts_with("OTHER PATIENT "));
    assert_eq!((marked.count(), titles.len()), (1, 2), "{titles:?}");
    assert_eq!(files(&folder.path().join("library")), kept);

    // It is seen in the list, and can be taken apart.
    let index = (0..3)
        .find(|i| study(&mut p, *i) == second)
        .expect("in the list");
    select(&mut p, &[index]);
    app(&mut p).browser.show_merged();
    idle(&mut p);
    p.get_by_label("Merged Studies");
    p.get_by_label_contains("Another patient");
    click(&mut p, "Take out");
    assert_eq!(total(&mut p), 4);
    let after: Vec<StudyId> = (0..4).map(|i| study(&mut p, i)).collect();
    assert_eq!(after, before);
}

#[test]
fn a_question_about_studies_that_changed_merges_nothing() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = small(folder.path(), 3);
    let ids: Vec<StudyId> = (0..3).map(|i| study(&mut p, i)).collect();
    select(&mut p, &[0, 1]);
    ask_merge(&mut p);
    // Another window merges one of them meanwhile: it now has a third patient.
    library(&mut p).merge_studies(ids[1], &[ids[2]]).unwrap();
    click(
        &mut p,
        "I have compared the patients, and these studies belong together",
    );
    click(&mut p, "Merge in spite of the differences");
    idle(&mut p);
    let lib = library(&mut p);
    assert_eq!(lib.shown_in(ids[0]), ids[0]);
    assert!(
        p.query_by_label_contains("the studies have changed")
            .is_some()
    );
}

/// The parts of a study go on saying whose files they are, also when the patients were joined.
#[test]
fn a_part_of_a_joined_patient_is_still_marked() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = small(folder.path(), 2);
    let ids: Vec<StudyId> = (0..2).map(|i| study(&mut p, i)).collect();
    let lib = library(&mut p);
    let patient = |s: &StudyId| lib.spellings(*s).unwrap()[0].patient;
    let patients: Vec<_> = ids.iter().map(patient).collect();
    lib.join_patients(&patients).unwrap();
    lib.merge_studies(ids[0], &[ids[1]]).unwrap();
    app(&mut p).request(crate::feature::Request::LibraryChanged);
    until(&mut p, "one study", |a| a.browser.total() == Some(1));
    select(&mut p, &[0]);
    app(&mut p).browser.show_merged();
    idle(&mut p);
    p.run_steps(3);
    let id = lib.separate_study(ids[1]).unwrap().unwrap().patient_id;
    p.get_by_label_contains(&format!("its files say otherwise: ID {id}"));
}

/// Regions on a merged study are kept with the study of their images, so they are still
/// there when it is taken apart.
#[test]
fn regions_stay_with_the_study_of_their_images() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = small(folder.path(), 2);
    let ids: Vec<StudyId> = (0..2).map(|i| study(&mut p, i)).collect();
    let lib = library(&mut p);
    lib.merge_studies(ids[0], &[ids[1]]).unwrap();
    let saved = roi::save_one_on_every_image(&lib, ids[0]);
    assert_eq!(saved, 2);
    assert_eq!(roi::saved_regions(&lib, ids[0]), 2);
    let own = |study| {
        let mut own = lib.study_files(study).unwrap();
        own.retain(|f| f.study == study && !f.has_pixels);
        own.len()
    };
    assert_eq!((own(ids[0]), own(ids[1])), (1, 1));
    lib.unmerge(&[ids[1]]).unwrap();
    assert_eq!(roi::saved_regions(&lib, ids[0]), 1);
    assert_eq!(roi::saved_regions(&lib, ids[1]), 1);
}

/// Until so many studies are there, and nothing goes on.
fn all_in(p: &mut Program, studies: u32) {
    until(p, "everything is imported", |a| {
        a.browser.idle() && a.importing().is_none() && a.browser.total() == Some(studies)
    });
}

fn incoming(folder: &std::path::Path) -> usize {
    let folder = folder.join("library").join(viewer_library::MADE);
    folder.read_dir().map_or(0, Iterator::count)
}

#[test]
fn compressed_and_back_with_clicks() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = small(folder.path(), 2);
    let id = study(&mut p, 0);
    let lib = library(&mut p);
    let syntax = || lib.study_files(id).unwrap()[0].transfer_syntax_uid.clone();
    let before = syntax();
    select(&mut p, &[0]);
    for how in [
        viewer_media::Recode::Compress,
        viewer_media::Recode::Decompress,
    ] {
        app(&mut p).browser.ask_pack(how);
        p.run_steps(3);
        assert!(p.get_by_label("Cancel").is_focused());
        let (button, done) = match how {
            viewer_media::Recode::Compress => ("Compress 1 study", "1 file was compressed"),
            viewer_media::Recode::Decompress => ("Decompress 1 study", "1 file was decompressed"),
        };
        click(&mut p, button);
        idle(&mut p);
        let said = app(&mut p).browser.packing_said().unwrap();
        assert!(said.starts_with(done), "{said}");
        match how {
            // JPEG 2000 without loss.
            viewer_media::Recode::Compress => assert_eq!(syntax(), "1.2.840.10008.1.2.4.90"),
            viewer_media::Recode::Decompress => assert_eq!(syntax(), before),
        }
        click(&mut p, "Close");
    }
}

#[test]
fn albums_through_a_file() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = small(folder.path(), 3);
    let ids: Vec<StudyId> = (0..3).map(|i| study(&mut p, i)).collect();
    let file = folder.path().join("DatabaseAlbums.albums");
    app(&mut p)
        .browser
        .create_album("Teaching", ids[..2].to_vec());
    idle(&mut p);
    app(&mut p).browser.save_albums(file.clone());
    idle(&mut p);
    let said = app(&mut p).browser.said().unwrap().to_owned();
    assert!(said.contains("names of the patients"), "{said}");
    let album = app(&mut p).browser.album_named("Teaching").unwrap();
    app(&mut p).browser.delete_album(album);
    idle(&mut p);
    app(&mut p).browser.import_albums(file.clone());
    idle(&mut p);
    p.get_by_label("New album with 2 studies");
    // Nothing is added before the answer.
    assert_eq!(library(&mut p).albums().unwrap().len(), 0);
    click(&mut p, "Add 1 album");
    idle(&mut p);
    assert!(app(&mut p).browser.album_named("Teaching").is_some());
    app(&mut p).browser.import_albums(file.clone());
    idle(&mut p);
    p.get_by_label("Everything that can be added is there already.");
    click(&mut p, "Close");
    std::fs::write(&file, "no albums").unwrap();
    app(&mut p).browser.import_albums(file);
    idle(&mut p);
    p.get_by_label_contains("The file cannot be used");
}

#[test]
fn raw_data_with_a_look_at_it_first() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = small(folder.path(), 1);
    let file = folder.path().join("a.raw");
    // Three images of 40 by 30, one byte each, behind ten others.
    let bytes: Vec<u8> = (0..10 + 3 * 1200).map(|i| (i % 251) as u8).collect();
    std::fs::write(&file, &bytes).unwrap();
    app(&mut p).browser.open_raw(file.clone());
    idle(&mut p);
    p.get_by_label_contains("Something is too large");
    assert!(!enabled(&p, "Import 1 image"));
    p.get_by_label_contains("lengths and areas are given in pixels");
    let dialog = app(&mut p).browser.raw_dialog().unwrap();
    (dialog.format.width, dialog.format.height) = (40, 30);
    dialog.format.kind = viewer_dicom_core::RawKind::U8;
    dialog.name = "Example^Raw".into();
    idle(&mut p);
    click(&mut p, "Use 3 images");
    click(&mut p, "Skip 10 bytes at the beginning");
    p.get_by_label_contains("fit the 3610 bytes of the file exactly");
    p.get_by_label("Preview");
    click(&mut p, "Import 3 images");
    all_in(&mut p, 2);
    let row = (0..2).map(|i| app(&mut p).browser.row(i).unwrap().clone());
    let row = row.into_iter().find(|r| r.patient_name == "Example^Raw");
    let row = row.unwrap();
    assert_eq!((row.image_count, row.patient_id.as_str()), (3, "RD0001"));
    until(&mut p, "nothing is left", |_| incoming(folder.path()) == 0);
    assert_eq!(std::fs::read(&file).unwrap(), bytes);
    // Nobody has typed a size, so there is none.
    let first = |p: &mut Program, id: StudyId| {
        let files = library(p).study_files(id).unwrap();
        viewer_dicom_core::DicomFile::open(&files[0].path).unwrap()
    };
    let info = first(&mut p, row.id).frame_info(0).unwrap();
    assert!(info.spacing.is_none() && info.geometry.is_err() && info.sides.is_none());

    app(&mut p).browser.open_raw(file);
    idle(&mut p);
    let dialog = app(&mut p).browser.raw_dialog().unwrap();
    (dialog.format.width, dialog.format.height) = (40, 30);
    (dialog.format.kind, dialog.format.frames) = (viewer_dicom_core::RawKind::U8, 3);
    dialog.name = "Example^Typed".into();
    dialog.sizes = ["0,5", "", ""].map(Into::into);
    idle(&mut p);
    p.get_by_label_contains("Type both the width and the height");
    assert!(!enabled(&p, "Import 3 images"));
    let dialog = app(&mut p).browser.raw_dialog().unwrap();
    dialog.sizes = ["0,5", "0.25", "2"].map(Into::into);
    idle(&mut p);
    click(&mut p, "Import 3 images");
    all_in(&mut p, 3);
    let row = (0..3).map(|i| app(&mut p).browser.row(i).unwrap().clone());
    let row = row.into_iter().find(|r| r.patient_name == "Example^Typed");
    let made = first(&mut p, row.unwrap().id);
    let spacing = made.frame_info(0).unwrap().spacing.unwrap();
    assert_eq!([spacing.column, spacing.row], [0.5, 0.25]);
    // What is made of it says it too.
    let words = crate::volume3d::save::Words {
        series: "2.25.1",
        series_number: "1",
        description: "",
        number: 1,
        image_type: "DERIVED\\SECONDARY",
        modality: "OT",
        photometric: "RGB",
        derivation: "",
        named: false,
    };
    let (derived, _) = crate::volume3d::save::begin(&made, &words).unwrap();
    let said = derived.element_by_name("PositionReferenceIndicator");
    let said = said.unwrap().to_str().unwrap();
    assert_eq!(said, viewer_dicom_core::SIDES_UNKNOWN);
}

/// Files of `viewer-formats`, made by other programs.
fn example(name: &str) -> std::path::PathBuf {
    let data = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    data.join("../formats/tests/data").join(name)
}

fn formats(p: &mut Program) -> &mut super::formats::FormatsDialog {
    app(p).browser.formats_dialog().unwrap()
}

fn formats_ready(p: &mut Program) {
    until(p, "the files are open", |a| a.browser.formats_settled());
    p.run_steps(3);
}

fn named(p: &mut Program, name: &str) -> viewer_library::StudyRow {
    let all = total(p);
    let mut rows = (0..all).filter_map(|i| app(p).browser.row(i).cloned());
    rows.find(|r| r.patient_name == name).unwrap()
}

#[test]
fn pictures_a_document_and_a_volume_after_a_person_said_whose_they_are() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = small(folder.path(), 1);
    let pdf = folder.path().join("letter.pdf");
    std::fs::write(&pdf, "%PDF-1.4\n%%EOF\n").unwrap();
    let text = folder.path().join("notes.png");
    std::fs::write(&text, "this is no picture at all").unwrap();
    // As if they were dropped on the window. The DICOM file among them goes its usual way.
    let dicom = folder.path().join("really.jpg");
    let known = library(&mut p).study_files(study(&mut p, 0));
    std::fs::copy(&known.unwrap()[0].path, &dicom).unwrap();
    let files = ["pages.tif", "way-6.jpg", "axial.nii"].map(example);
    let files = [&files[..], &[pdf.clone(), text, dicom]].concat();
    app(&mut p).import_at_start(files, false);
    formats_ready(&mut p);
    p.get_by_label("Import Pictures, PDF or NIfTI");
    p.get_by_label_contains("1 file cannot be used");
    p.get_by_label_contains("TIFF, 4 pages");
    p.get_by_label_contains("NIfTI, 5 × 4 × 3");
    // Neither the file nor its name says who the patient is.
    let dialog = formats(&mut p);
    let empty = [&dialog.name, &dialog.id, &dialog.birth_date, &dialog.date];
    assert!(empty.iter().all(|t| t.is_empty()));
    p.get_by_label("The name of the patient is missing.");
    assert!(!enabled(&p, "Import 4 files"));
    formats(&mut p).name = "Example^Formats".into();
    p.run_steps(2);
    p.get_by_label_contains("Without a patient ID");
    formats(&mut p).birth_date = "1970-02-31".into();
    p.run_steps(2);
    p.get_by_label_contains("The date of birth is not complete");
    assert!(!enabled(&p, "Import 4 files"));
    let dialog = formats(&mut p);
    (dialog.birth_date, dialog.id) = ("1970-02-28".into(), "F-1".into());
    assert!(dialog.show("axial.nii", 2));
    formats_ready(&mut p);
    p.get_by_label("Preview");
    p.get_by_label_contains("Position in the scanner");
    click(&mut p, "Import 4 files");
    all_in(&mut p, 2);
    let row = named(&mut p, "Example^Formats");
    // A document, a volume, and pictures of three sizes, which the library keeps apart.
    assert_eq!((row.image_count, row.series_count), (9, 5));
    assert_eq!(
        (row.patient_id.as_str(), row.study_date.as_str()),
        ("F-1", "")
    );
    until(&mut p, "nothing is left", |_| incoming(folder.path()) == 0);
    assert_eq!(std::fs::read(&pdf).unwrap(), b"%PDF-1.4\n%%EOF\n");
}

#[test]
fn more_files_for_a_study_that_is_there() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = small(folder.path(), 3);
    select(&mut p, &[1]);
    let before = app(&mut p).browser.row(1).unwrap().clone();
    let there = files(&folder.path().join("library"));
    app(&mut p)
        .browser
        .open_formats(vec![example("two-places.nii")]);
    formats_ready(&mut p);
    // A new study is the start, so that nothing gets to a patient by chance.
    assert!(!enabled(&p, "Import 1 file"));
    click(&mut p, "The selected study");
    p.get_by_label(&super::words::study(&before));
    p.get_by_label("The file has two positions. Choose one:");
    click(&mut p, "In the MNI 152 atlas (sform)");
    formats_ready(&mut p);
    click(&mut p, "Import 1 file");
    let all = u64::from(before.image_count) + 3;
    let lib = library(&mut p);
    until(&mut p, "the images are there", |_| {
        let row = lib.study(before.id).unwrap().unwrap();
        u64::from(row.image_count) == all
    });
    idle(&mut p);
    assert_eq!(total(&mut p), 3);
    let after = library(&mut p).study(before.id).unwrap().unwrap();
    let who = |r: &viewer_library::StudyRow| {
        [
            &r.patient_name,
            &r.patient_id,
            &r.patient_birth_date,
            &r.study_date,
        ]
        .map(Clone::clone)
    };
    assert_eq!((who(&after), after.patient), (who(&before), before.patient));
    assert_eq!(
        (after.series_count, after.conflict_count),
        (before.series_count + 1, 0)
    );
    // Its own files are the same as before.
    let now = files(&folder.path().join("library"));
    assert!(there.iter().all(|f| now.contains(f)));
}

/// A folder with other things than images: they are named, and nothing is made of them until
/// somebody has filled in the form.
#[test]
fn what_a_folder_has_besides_dicom_files() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = small(folder.path(), 1);
    app(&mut p).report = None;
    let more = folder.path().join("more/inside");
    std::fs::create_dir_all(&more).unwrap();
    for (name, bytes) in [
        ("a.JPG", &b"a"[..]),
        ("b.png", b"b"),
        ("c.pdf", b"%PDF-1.4\n%%EOF\n"),
        ("notes.txt", b"d"),
    ] {
        std::fs::write(more.join(name), bytes).unwrap();
    }
    std::fs::copy(example("two-places.nii"), more.join("e.nii")).unwrap();
    let before = files(&folder.path().join("library"));
    app(&mut p).import(vec![folder.path().join("more")]);
    until(&mut p, "report", |a| a.report.is_some());
    let report = app(&mut p).report.as_ref().unwrap();
    assert_eq!(report.summary.not_dicom, 5);
    let text = report.others.text().unwrap();
    assert_eq!(text, "2 pictures, 1 PDF, 1 NIfTI volume");
    p.get_by_label_contains("Left out: 2 pictures, 1 PDF, 1 NIfTI volume.");
    assert!(!app(&mut p).browser.asks());
    click(&mut p, "Say whose they are\u{2026}");
    formats_ready(&mut p);
    assert!(app(&mut p).report.is_none());
    for name in ["a.JPG", "b.png", "c.pdf", "e.nii"] {
        assert!(
            p.query_all_by_label_contains(name).next().is_some(),
            "{name}"
        );
    }
    assert!(p.query_by_label_contains("notes.txt").is_none());
    click(&mut p, "Cancel");
    idle(&mut p);
    assert_eq!(total(&mut p), 1);
    assert_eq!(files(&folder.path().join("library")), before);
}

/// The whole way: raw data, copies without the patient, and the letters on their images.
#[test]
fn copies_without_the_patient_still_say_that_the_sides_are_a_guess() {
    use viewer_deid::{Dates, Profile, Session};
    use viewer_engine::{DicomSource, FrameSource, ViewTransform, header_edge_labels};
    let folder = tempfile::tempdir().unwrap();
    let raw = folder.path().join("a.raw");
    std::fs::write(&raw, [7; 64]).unwrap();
    let format = viewer_dicom_core::RawFormat {
        width: 8,
        height: 8,
        frames: 1,
        kind: viewer_dicom_core::RawKind::U8,
        big_endian: false,
        offset: 0,
        spacing: Some([1.0, 1.0]),
        distance: Some(1.0),
    };
    let about = viewer_dicom_core::RawAbout {
        patient_name: "Sides^Unknown",
        patient_id: "SIDES UNKNOWN 1",
        study_description: "Raw",
        date: "20200101",
        time: "120000",
        place: None,
    };
    let mut n = 0;
    let mut uid = || {
        n += 1;
        Ok(format!("2.25.816{n}"))
    };
    let mut file = std::fs::File::open(&raw).unwrap();
    let (to, no) = (folder.path(), Default::default());
    viewer_dicom_core::raw_to_dicom(&format, &mut file, &about, to, &mut uid, &no, &|_| {})
        .unwrap();
    let source = folder.path().join("0000000.dcm");
    let letters = |path: &std::path::Path| {
        let frame = viewer_types::FrameRef {
            path: path.into(),
            frame: 0,
        };
        let header = DicomSource::new(false).header(&frame).unwrap();
        let view = ViewTransform {
            center: [4.0; 2],
            zoom: 1.0,
            rotation: 0.0,
            flip_h: false,
            flip_v: false,
            pixel_aspect: 1.0,
        };
        let l = header_edge_labels(&header, &view);
        [l.left, l.right, l.top, l.bottom]
    };
    let guess = ["R?", "L?", "A?", "P?"];
    assert_eq!(letters(&source), guess);
    for options in 0..32 {
        let on = |bit: u32| options & (1 << bit) != 0;
        for dates in [Dates::Remove, Dates::Shift, Dates::Keep] {
            let mut profile = Profile::default();
            profile.dates = dates;
            profile.retain_patient_characteristics = on(0);
            profile.retain_device_identity = on(1);
            profile.retain_uids = on(2);
            profile.clean_descriptors = on(3);
            profile.keep_overlays = on(4);
            let copy = folder.path().join("copy.dcm");
            let done = Session::new(profile).deidentify_file(&source, &copy);
            done.unwrap();
            let made = viewer_dicom_core::DicomFile::open(&copy).unwrap();
            assert!(viewer_dicom_core::sides_are_unknown(&made), "{options}");
            assert_eq!(letters(&copy), guess, "{options}");
            assert_ne!(
                made.metadata().patient_id.as_deref(),
                Some("SIDES UNKNOWN 1")
            );
            std::fs::remove_file(&copy).unwrap();
        }
    }
}

#[test]
fn a_raw_file_that_is_still_written_is_refused() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = small(folder.path(), 1);
    let file = folder.path().join("a.raw");
    std::fs::write(&file, vec![1; 64 << 20]).unwrap();
    app(&mut p).browser.open_raw(file.clone());
    idle(&mut p);
    let dialog = app(&mut p).browser.raw_dialog().unwrap();
    (dialog.format.width, dialog.format.height) = (1024, 1024);
    (dialog.format.kind, dialog.format.frames) = (viewer_dicom_core::RawKind::U8, 64);
    idle(&mut p);
    let written = std::sync::atomic::AtomicBool::new(false);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            use std::io::Write;
            let mut more = std::fs::File::options().append(true).open(&file).unwrap();
            while !written.load(std::sync::atomic::Ordering::Relaxed) {
                more.write_all(&[2]).unwrap();
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
        });
        click(&mut p, "Import 64 images");
        idle(&mut p);
        written.store(true, std::sync::atomic::Ordering::Relaxed);
    });
    p.get_by_label("Nothing was imported: the file changed while it was read");
    assert_eq!(incoming(folder.path()), 0);
}

/// The program ended after the files were made, and before they were imported, or while they
/// were made.
#[test]
fn what_was_made_is_imported_by_the_next_start() {
    let folder = tempfile::tempdir().unwrap();
    let place = folder.path().join("library").join(viewer_library::MADE);
    for name in ["2.25.1", "2.25.2.part"] {
        make_test_data::browser::make_some(&place.join(name), 2).unwrap();
    }
    let mut p = start(folder.path().join("library"), Vec::new());
    until(&mut p, "the library", |a| a.library().is_some());
    p.run_steps(3);
    all_in(&mut p, 2);
    until(&mut p, "nothing is left", |_| incoming(folder.path()) == 0);
}

#[test]
fn from_a_web_address() {
    use std::io::{Read, Write};
    let folder = tempfile::tempdir().unwrap();
    let mut p = small(folder.path(), 1);
    let more = folder.path().join("more");
    make_test_data::browser::make_some(&more, 3).unwrap();
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for file in files(&more) {
        let name = format!("../{}", file.file_name().unwrap().to_str().unwrap());
        zip.start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(&std::fs::read(file).unwrap()).unwrap();
    }
    let zip = zip.finish().unwrap().into_inner();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for answer in ["404 Not Found", "200 OK"] {
            let (mut tcp, _) = listener.accept().unwrap();
            let _ = tcp.read(&mut [0; 4096]);
            let head = format!("HTTP/1.1 {answer}\r\nContent-Length: {}\r\n\r\n", zip.len());
            let _ = tcp.write_all(head.as_bytes());
            let _ = tcp.write_all(&zip);
        }
    });
    app(&mut p).browser.ask_url();
    p.run_steps(3);
    assert!(!enabled(&p, "Fetch"));
    let dialog = app(&mut p).browser.url_dialog().unwrap();
    dialog.address = format!("http://127.0.0.1:{port}/study?patient=EX-SECRET");
    p.run_steps(2);
    // Enter at the question does not send anything.
    click(&mut p, "Fetch");
    p.get_by_label("Fetch without protection?");
    assert!(p.get_by_label("Cancel").is_focused());
    key(&mut p, NONE, Key::Enter);
    click(&mut p, "Fetch");
    click(&mut p, "Fetch without protection");
    idle(&mut p);
    p.get_by_label("Nothing was imported: the server answered with the error 404.");
    assert_eq!(incoming(folder.path()), 0);
    click(&mut p, "Fetch");
    click(&mut p, "Fetch without protection");
    all_in(&mut p, 3);
    // Neither here nor in the folder of the library is the address kept.
    let said = app(&mut p).browser.said().unwrap_or_default().to_owned();
    assert!(!said.contains("SECRET"));
}

#[test]
fn where_a_user_of_horos_looks() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = small(folder.path(), 2);
    select(&mut p, &[0, 1]);
    show_menu_bar(&mut p);
    open_menu(&mut p, "File");
    entry_with_menu(&mut p, "Import");
    p.run_steps(4);
    for name in [
        "Import Pictures, PDF or NIfTI…",
        "Import Raw Data…",
        "Import from URL…",
    ] {
        p.get_by_label(name);
    }
    entry_with_menu(&mut p, "Selected Exam");
    p.run_steps(4);
    p.get_by_label("Merge Selected Studies…");
    entry_with_menu(&mut p, "DICOM files");
    p.run_steps(4);
    for name in ["Compress DICOM files…", "Decompress DICOM files…"] {
        p.get_by_label(name);
    }
    // Last, because the entry there begins with "Import" too.
    entry_with_menu(&mut p, "Albums");
    p.run_steps(4);
    for name in ["Save Albums…", "Import Albums…"] {
        p.get_by_label(name);
    }
}

/// The patient has an older study, so the row stays. The merged study must not stay selected
/// with it.
#[test]
fn a_merged_study_does_not_stay_selected_on_the_page_of_patients() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = small(folder.path(), 3);
    app(&mut p).settings_mut().browser.view = super::View::Patients;
    p.run_steps(3);
    idle(&mut p);
    let raw = folder.path().join("a.raw");
    std::fs::write(&raw, [7; 64]).unwrap();
    let format = viewer_dicom_core::RawFormat {
        width: 8,
        height: 8,
        frames: 1,
        kind: viewer_dicom_core::RawKind::U8,
        big_endian: false,
        offset: 0,
        spacing: Some([1.0, 1.0]),
        distance: Some(1.0),
    };
    let mut n = 0;
    let mut uid = || {
        n += 1;
        Ok(format!("2.25.815{n}"))
    };
    let more = folder.path().join("more");
    for date in ["19990101", "20010101"] {
        let about = viewer_dicom_core::RawAbout {
            patient_name: "Example^Twice",
            patient_id: "TWICE",
            study_description: date,
            date,
            time: "120000",
            place: None,
        };
        let more = more.join(date);
        std::fs::create_dir_all(&more).unwrap();
        let mut file = std::fs::File::open(&raw).unwrap();
        let no = Default::default();
        viewer_dicom_core::raw_to_dicom(&format, &mut file, &about, &more, &mut uid, &no, &|_| {})
            .unwrap();
    }
    app(&mut p).import(vec![more]);
    until(&mut p, "import", |a| a.report.is_some());
    app(&mut p).report = None;
    idle(&mut p);
    assert_eq!(total(&mut p), 4, "patients");
    let lib = library(&mut p);
    let rows: Vec<_> = (0..4)
        .map(|i| app(&mut p).browser.row(i).unwrap().clone())
        .collect();
    let first = rows
        .iter()
        .find(|r| r.patient_id == "TWICE")
        .unwrap()
        .clone();
    assert_eq!(first.study_date, "20010101");
    assert_eq!(lib.studies_of_patient(first.id).unwrap().len(), 2);

    let place = (0..4).find(|i| study(&mut p, *i) == first.id).unwrap();
    let other = (place + 1) % 4;
    let into = study(&mut p, other);
    select(&mut p, &[place, other]);
    lib.merge_studies(into, &[first.id]).unwrap();
    app(&mut p).browser.refresh();
    idle(&mut p);
    assert_eq!(total(&mut p), 4, "patients");
    assert_eq!(app(&mut p).browser.selected(), [into]);
}

/// Reads quoted cells as a spreadsheet does.
fn cells(text: &str, separator: char) -> Vec<Vec<String>> {
    let mut rows = vec![vec![String::new()]];
    let (mut quoted, mut letters) = (false, text.chars().peekable());
    while let Some(c) = letters.next() {
        match c {
            '"' if quoted && letters.peek() == Some(&'"') => {
                rows.last_mut().unwrap().last_mut().unwrap().push('"');
                letters.next();
            }
            '"' => quoted = !quoted,
            c if !quoted && c == separator => rows.last_mut().unwrap().push(String::new()),
            '\r' if !quoted => {}
            '\n' if !quoted => rows.push(vec![String::new()]),
            c => rows.last_mut().unwrap().last_mut().unwrap().push(c),
        }
    }
    rows.pop();
    rows
}

#[test]
fn the_list_is_saved_without_formulas() {
    use super::super::testing::make_test_data::output;
    use viewer_library::Separator;
    let folder = tempfile::tempdir().unwrap();
    let mut p = with_data(folder.path(), 2, output::make);
    app(&mut p).browser.ask_save_list();
    idle(&mut p);
    p.get_by_label("Save Database List As");
    p.get_by_label("Save 2 studies…");
    let file = folder.path().join("list.csv");
    let dialog = app(&mut p).browser.list_dialog().unwrap();
    (dialog.all_columns, dialog.separator) = (true, Separator::Semicolon);
    app(&mut p).browser.save_list(file.clone());
    idle(&mut p);
    p.get_by_label_contains("The file has the names of the patients in it.");
    let text = std::fs::read_to_string(&file).unwrap();
    let rows = cells(text.strip_prefix('\u{feff}').unwrap(), ';');
    assert_eq!(rows.len(), 3);
    let at = |title: &str| rows[0].iter().position(|t| t == title).unwrap();
    assert!(!rows[0].iter().any(|t| t == "Report"));
    let of = |id: &str| rows.iter().find(|r| r[at("Patient ID")] == id).unwrap();
    let first = of(output::ID);
    assert_eq!(first[at("Patient name")], "Example, Output");
    assert_eq!(first[at("Date of Birth")], "1970-01-31");
    assert_eq!(first[at("Date Acquired")], "2025-03-14 10:15:00");
    assert_eq!(first[at("# im")], "16");
    assert_eq!(
        first[at("Study Description")],
        "Made-up volume; lines, and steps"
    );
    let other = of("'+49 30");
    assert_eq!(other[at("Study Description")], "'=2+5");
    assert_eq!(other[at("Patient name")], "Example, \"Quoted\"");

    // Only one of them, with the columns that are shown.
    select(&mut p, &[0]);
    app(&mut p).browser.ask_save_list();
    idle(&mut p);
    click(&mut p, "Only the selected: 1 study");
    app(&mut p).browser.save_list(file.clone());
    idle(&mut p);
    let text = std::fs::read_to_string(&file).unwrap();
    let rows = cells(text.trim_start_matches('\u{feff}'), ',');
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0][0], "Patient name");
}
