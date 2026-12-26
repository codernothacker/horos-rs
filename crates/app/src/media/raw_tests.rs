//! Raw data from studies whose pixels are known, and back into the library.

use super::raw::{Order, Outcome, collect, run};
use super::*;
use crate::testing::make_test_data::output::{DISTANCE, ID, SPACING, VOLUME, make, value};
use crate::testing::*;
use eframe::egui::Role;
use egui_kittest::kittest::Queryable;
use std::fs;
use viewer_dicom_core::DicomFile;
use viewer_library::StudyQuery;
use viewer_types::Pixels;

fn program(folder: &Path) -> Program {
    let mut p = with_data(folder, 2, make);
    app(&mut p).report = None;
    fs::create_dir(folder.join("out")).unwrap();
    p
}

fn study(p: &mut Program, id: &str) -> StudyId {
    let library = app(p).library().unwrap();
    let rows = library.studies(&StudyQuery::default()).unwrap().rows;
    rows.iter().find(|r| r.patient_id == id).unwrap().id
}

fn export(p: &mut Program, folder: &Path, name: &str, patient: bool) -> Outcome {
    export_of(p, folder, name, patient, ID)
}

fn export_of(p: &mut Program, folder: &Path, name: &str, patient: bool, id: &str) -> Outcome {
    let study = study(p, id);
    let library = app(p).library().unwrap();
    let series = collect(library, &What::Studies(vec![study])).unwrap();
    let order = Order {
        series: series.iter().map(|s| s.id).collect(),
        folder: folder.join("out"),
        name: name.into(),
        patient,
    };
    run(library, &order, &Default::default(), |_, _| {})
}

fn lines(path: &Path) -> Vec<String> {
    let text = fs::read_to_string(path).unwrap();
    text.lines().map(Into::into).collect()
}

/// The description that has this line, and the pixels beside it.
fn with_line(folder: &Path, line: &str) -> (Vec<String>, Vec<u8>) {
    for entry in fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|e| e == "mhd") {
            let all = lines(&path);
            if all.iter().any(|l| l == line) {
                return (all, fs::read(path.with_extension("raw")).unwrap());
            }
        }
    }
    panic!("no description with {line}");
}

fn has(lines: &[String], line: &str) {
    assert!(lines.iter().any(|l| l == line), "{line}: {lines:#?}");
}

#[test]
fn the_values_are_those_of_the_images() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let done = export(&mut p, folder.path(), "set", false);
    let made = folder.path().join("out/set");
    assert_eq!((done.made.as_deref(), done.missing), (Some(&*made), 0));
    assert_eq!(done.files.len(), 3, "{:?}", done.files);

    // All of the volume, by the formula it was made with.
    let (text, bytes) = with_line(&made, "DimSize = 192 160 12");
    has(&text, "ElementType = MET_SHORT");
    has(&text, "PixelUnit = HU");
    has(&text, "Modality = CT");
    has(&text, "ElementSpacing = 0.5 0.75 2.5");
    has(&text, "ImageOrientationPatient = 0 1 0 0 0 -1");
    let [width, height, images] = VOLUME;
    assert_eq!(bytes.len(), width * height * images * 2);
    // The library may show them from the other end.
    let first = &text.iter().find(|l| l.starts_with("FirstImagePosition"));
    let backward = !first.unwrap().contains("= -40 ");
    for (i, v) in bytes.as_chunks::<2>().0.iter().enumerate() {
        let (x, y, z) = (i % width, i / width % height, i / width / height);
        let z = if backward { images - 1 - z } else { z };
        assert_eq!(i16::from_le_bytes(*v), value(x, y, z), "{x} {y} {z}");
    }

    // Halves need floating point numbers, and nobody is told a distance that is none.
    let (text, bytes) = with_line(&made, "DimSize = 32 24 3");
    has(&text, "ElementType = MET_FLOAT");
    has(
        &text,
        "DistanceOfImagesInMm = not equal, from 2.000 to 3.000",
    );
    has(&text, "PixelWidthAndHeightInMm = 1 1");
    has(
        &text,
        "ImageOrientationPatient = in the file of PositionsOfImages, for each image",
    );
    assert!(!text.iter().any(|l| l.starts_with("ElementSpacing")));
    for (i, v) in bytes.as_chunks::<4>().0.iter().enumerate() {
        let (x, y) = (i % 32, i / 32 % 24);
        assert_eq!(f32::from_le_bytes(*v), x as f32 * 0.5 - y as f32);
    }
    let positions = text
        .iter()
        .find_map(|l| l.strip_prefix("PositionsOfImages = "));
    let positions = lines(&made.join(positions.unwrap()));
    let mut at: Vec<_> = positions[1..]
        .iter()
        .map(|l| l.split('\t').nth(1))
        .collect();
    at.sort();
    assert_eq!(at, [Some("0 0 0"), Some("0 0 2"), Some("0 0 5")]);

    let (text, bytes) = with_line(&made, "DimSize = 64 48");
    has(&text, "ElementNumberOfChannels = 3");
    has(&text, "PixelWidthAndHeightInMm = unknown");
    for (i, dot) in bytes.as_chunks::<3>().0.iter().enumerate() {
        assert_eq!(*dot, [4 * (i % 64) as u8, 5 * (i / 64) as u8, 128]);
    }

    // Nothing names the patient, unless somebody wants it.
    let all = |folder: &Path| -> String {
        let entries = fs::read_dir(folder).unwrap().map(|e| e.unwrap().path());
        let texts = entries.filter(|p| p.extension().is_some_and(|e| e != "raw"));
        texts.map(|p| fs::read_to_string(p).unwrap()).collect()
    };
    let text = all(&made);
    for word in ["Example", ID, "2025", "Made-up", "Volume"] {
        assert!(!text.contains(word), "{word}");
    }
    export(&mut p, folder.path(), "named", true);
    let text = all(&folder.path().join("out/named"));
    assert!(text.contains("PatientName = Example^Output"));
    assert!(text.contains(&format!("PatientID = {ID}")));
}

#[test]
fn nothing_is_replaced_and_nothing_is_left_behind() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    fs::create_dir(folder.path().join("out/set")).unwrap();
    let done = export(&mut p, folder.path(), "set", false);
    assert_eq!(
        done.stopped.as_deref(),
        Some("There is something with this name.")
    );

    let study = study(&mut p, ID);
    let library = app(&mut p).library().unwrap();
    let series = collect(library, &What::Studies(vec![study])).unwrap();
    let mut order = Order {
        series: series.iter().map(|s| s.id).collect(),
        folder: library.root().to_owned(),
        name: "a".into(),
        patient: false,
    };
    let done = run(library, &order, &Default::default(), |_, _| {});
    assert!(done.stopped.unwrap().starts_with("The library is no place"));

    // Stopped in the middle.
    order.folder = folder.path().join("out");
    let cancel = viewer_engine::CancelToken::default();
    let done = run(library, &order, &cancel, |done, _| {
        if done == 3 {
            cancel.cancel();
        }
    });
    assert_eq!(
        (done.made, done.stopped.as_deref()),
        (None, Some("Cancelled."))
    );
    let left = fs::read_dir(folder.path().join("out")).unwrap().count();
    assert_eq!(left, 1);

    // A file of the library that is gone. The others are written, and it is said.
    let gone = &library.series_files(order.series[0]).unwrap()[1].path;
    fs::remove_file(gone).unwrap();
    let done = run(library, &order, &Default::default(), |_, _| {});
    assert_eq!((done.missing, done.files.len()), (1, 3));
}

/// Through the tab, and with "Import Raw Data" back into the library: the same values at the
/// same places in the patient.
#[test]
fn what_was_exported_can_be_imported() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let of = study(&mut p, ID);
    let library = app(&mut p).library().unwrap().clone();
    let series = library.series(of).unwrap();
    let volume = series.iter().find(|s| s.image_count == 12).unwrap().id;
    let command = Command::ExportSeriesRaw(vec![volume]);
    app(&mut p).request(Request::To(Kind::Media, command));
    p.run_steps(3);
    until(&mut p, "the series", |a| a.features.media.settled());
    p.run_steps(2);
    p.get_by_label("Export to Raw Data");
    p.get_by_role_and_label(Role::Button, "Export raw data")
        .click();
    p.run_steps(2);
    p.get_by_label("Choose a folder.");
    app(&mut p).with_features(|f, cx| {
        let Some(Page::Raw(page)) = f.media.pages.values_mut().last() else {
            panic!("no tab");
        };
        page.picked(&folder.path().join("out"));
        page.name = "back".into();
        page.start(cx);
    });
    until(&mut p, "the export", |a| a.features.media.settled());
    p.run_steps(2);
    p.get_by_label("The export is finished.");
    p.get_by_label("Series 1.raw: 12 images of 192 x 160, 16 bit signed");

    let raw = folder.path().join("out/back/Series 1.raw");
    app(&mut p).show_studies();
    app(&mut p).browser.open_raw(raw);
    until(&mut p, "the picture", |a| a.browser.settled());
    p.run_steps(3);
    p.get_by_label("The sizes and the type are those of the description beside the file (.mhd).");
    p.get_by_label("Import 12 images").click();
    until(&mut p, "the import", |a| a.browser.total() == Some(3));
    let made = study(&mut p, "RD0001");
    let row = &library.series(made).unwrap()[0];
    let planes = |series| -> Vec<([f64; 3], Vec<f32>)> {
        let entries = library.frame_entries(series).unwrap();
        let mut all: Vec<_> = entries
            .iter()
            .map(|e| {
                let file = DicomFile::open(&e.source.path).unwrap();
                let frame = file.decode_frame(e.source.frame).unwrap();
                let g = frame.geometry.unwrap();
                assert_eq!((g.row_dir, g.col_dir), ([0.0, 1.0, 0.0], [0.0, 0.0, -1.0]));
                assert_eq!([g.row_spacing, g.col_spacing], SPACING);
                let Pixels::Gray(values) = &frame.pixels else {
                    panic!("grey");
                };
                (g.origin, values.to_vec())
            })
            .collect();
        all.sort_by(|a, b| a.0[0].total_cmp(&b.0[0]));
        all
    };
    let (before, after) = (planes(volume), planes(row.id));
    assert_eq!(before.len(), 12);
    assert!((before[1].0[0] - before[0].0[0] - DISTANCE).abs() < 1e-9);
    assert!(before == after);
}

/// Five series have one, each of another shape, and the last one has none.
#[test]
fn values_below_a_shutter_are_there_and_the_text_says_so() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = with_data(folder.path(), 1, make_test_data::shutter::make);
    fs::create_dir(folder.path().join("out")).unwrap();
    let done = export_of(&mut p, folder.path(), "set", false, "EX-9910");
    assert_eq!(done.files.len(), 6, "{:?}", done.files);
    let mut said = Vec::new();
    for name in fs::read_dir(folder.path().join("out/set")).unwrap() {
        let path = name.unwrap().path();
        if path.extension().is_some_and(|e| e == "mhd") {
            let text = lines(&path);
            let shutter = text.iter().find_map(|l| l.strip_prefix("Shutter = "));
            said.extend(shutter.map(ToOwned::to_owned));
            // The first pixel is covered by all of them.
            let bytes = fs::read(path.with_extension("raw")).unwrap();
            assert_eq!(bytes[..2], 400_i16.to_le_bytes());
        }
    }
    let line = "The file has a shutter. These are all values, also those below it.";
    assert_eq!(said, [line; 5]);
}
