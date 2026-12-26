//! From one library through a de-identified export into another one.

use super::copies::{Wanted, look};
use super::store::{Loaded, Store};
use crate::media::export as media;
use crate::pacs::export as folder;
use crate::testing::make_test_data;
use std::path::Path;
use viewer_deid::Profile;
use viewer_dicom_core::DicomFile;
use viewer_library::{ImportOptions, Library, StoredFile, StudyId, StudyQuery};
use viewer_media::{Forbidden, MediaProfile};
use viewer_roi::{Mask, Point, Roi, Shape};
use viewer_roi_store::{Header, ImageRois, RoiSet, Software, SourceImage, Timestamp, save};

fn import(folder: &Path, from: &Path) -> Library {
    let library = Library::open(folder).unwrap();
    let import = library.import(vec![from.to_owned()], ImportOptions::default());
    assert_eq!(import.unwrap().wait().unwrap().failed, 0);
    library
}

/// The study with the most images.
fn largest(library: &Library) -> (StudyId, Vec<StoredFile>) {
    let rows = library.studies(&StudyQuery::default()).unwrap().rows;
    let studies = rows
        .iter()
        .map(|r| (r.id, library.study_files(r.id).unwrap()));
    studies.max_by_key(|s| s.1.len()).unwrap()
}

/// On the second image: an outline with a name that is not allowed, a brush, and a text.
fn drawn() -> Vec<Roi> {
    let points = [(3.1, 4.7), (20.3, 5.9), (11.0 / 3.0, 18.2)];
    let points = points.map(|(x, y)| Point::new(x, y)).to_vec();
    let shapes = [
        Shape::ClosedPolygon(points),
        Shape::Brush(Mask::new(5, 6, 2, 2, vec![1, 1, 0, 1]).unwrap()),
        Shape::Text {
            at: Point::new(1.0, 2.0),
            text: "seen".into(),
        },
    ];
    let mut rois: Vec<Roi> = shapes.into_iter().map(Roi::new).collect();
    rois[0].name = "of Example".into();
    rois[1].name = "Lesion".into();
    rois
}

/// By which an image is known again with other UIDs.
fn number(path: &Path) -> i32 {
    let file = DicomFile::open(path).unwrap();
    file.metadata().instance_number.unwrap()
}

fn with_rois(dir: &Path) -> (Library, StudyId, i32) {
    let data = dir.join("data");
    make_test_data::pacs::make(&data).unwrap();
    let library = import(&dir.join("library"), &data);
    let (study, files) = largest(&library);
    let image = files.iter().filter(|f| f.has_pixels).nth(1).unwrap();
    let file = DicomFile::open(&image.path).unwrap();
    let set = RoiSet {
        header: Header::of_file(&file).unwrap(),
        images: vec![ImageRois {
            image: SourceImage::of_file(&file, 0).unwrap(),
            rois: drawn().into_iter().map(Into::into).collect(),
        }],
    };
    let software = Software {
        name: "Test".into(),
        manufacturer: String::new(),
        version: "1".into(),
    };
    let now = Timestamp::new(2026, 5, 2, 1, 2, 3).unwrap();
    let saved = save(&set, &[], &software, now).unwrap();
    for (n, file) in saved
        .segmentations
        .iter()
        .chain([&saved.report])
        .enumerate()
    {
        let path = dir.join(format!("{n}.dcm"));
        std::fs::write(&path, &file.bytes).unwrap();
        library.import_received(&path).unwrap();
    }
    (library, study, number(&image.path))
}

/// Opens the copies as the viewer does.
fn opened(dir: &Path, copies: &Path) -> Loaded {
    let library = import(dir, copies);
    let (study, _) = largest(&library);
    let loaded = Store { library, study }.load().unwrap();
    assert!(
        loaded.notes.is_empty() && loaded.choices.is_empty(),
        "{:?}",
        loaded.notes
    );
    loaded
}

fn check(loaded: &Loaded, at: i32, texts: bool) {
    let mut expected = drawn();
    expected[0].name.clear();
    if !texts {
        expected[1].name.clear();
        expected.pop();
    }
    let rois: Vec<&Roi> = loaded.rois.iter().map(|r| &r.roi).collect();
    assert_eq!(rois, expected.iter().collect::<Vec<_>>());
    for roi in &loaded.rois {
        assert_eq!(number(&roi.place.source.path), at);
    }
}

#[test]
fn rois_go_along_into_a_folder() {
    let dir = tempfile::tempdir().unwrap();
    let (library, study, at) = with_rois(dir.path());
    let files = library.study_files(study).unwrap().len() as u32;
    let to = dir.path().join("out");
    std::fs::create_dir(&to).unwrap();
    let mut order = folder::Order {
        studies: vec![study],
        profile: Profile::default(),
        rois: Wanted::default(),
        folder: to,
        mapping: None,
        names: Default::default(),
    };
    for texts in [false, true] {
        let preview = look(&library, &[study], |_| true).unwrap();
        assert_eq!((preview.rois, preview.named), (3, 1));
        assert_eq!(preview.texts, ["Lesion", "seen"]);
        order.rois.texts = preview.texts.into_iter().filter(|_| texts).collect();
        let out = folder::run(&library, &order, |_, _| true);
        assert_eq!(
            (out.total, out.written, &out.stopped),
            (files, files, &None)
        );
        assert!(out.items.is_empty(), "{:?}", out.items);
        assert_eq!(out.rois.rois, if texts { 3 } else { 2 });
        assert_eq!(out.rois.texts_left_out, if texts { 1 } else { 2 });
        let copies = out.folder.unwrap();
        check(
            &opened(&dir.path().join(format!("{texts}")), &copies),
            at,
            texts,
        );
    }
    // As before: the report is left out, and the brush is copied.
    order.rois.along = false;
    let out = folder::run(&library, &order, |_, _| true);
    assert_eq!(
        (out.total, out.written, out.items.len()),
        (files, files - 1, 1)
    );
}

#[test]
fn rois_go_along_with_a_dicomdir() {
    let dir = tempfile::tempdir().unwrap();
    let (library, study, at) = with_rois(dir.path());
    let files = library.study_files(study).unwrap();
    let series = files.iter().find(|f| number_is(f, at)).unwrap().series;
    let to = dir.path().join("out");
    std::fs::create_dir(&to).unwrap();
    // The ROIs also come with the series alone.
    let all = [
        media::What::Studies(vec![study]),
        media::What::Series(vec![series]),
    ];
    for (n, what) in all.into_iter().enumerate() {
        let order = media::Order {
            what,
            kind: media::Kind::Folder,
            password: None,
            profile: MediaProfile::KeepAll,
            forbidden: Forbidden::Convert,
            deidentify: Some(Profile::default()),
            rois: Wanted::default(),
            folder: to.clone(),
            name: format!("copies {n}"),
            mapping: None,
        };
        let out = media::run(&library, &order, |_| true);
        let text = out.text();
        assert!(out.stopped.is_none(), "{text}");
        assert_eq!(out.report.files as usize, out.total, "{text}");
        assert_eq!((out.rois.rois, out.rois.texts_left_out), (2, 2), "{text}");
        assert!(text.contains("2 ROIs in the copies.") && text.contains("1 text ROI left out."));
        assert!(!out.to_look_at(), "{text}");
        let copies = out.made.unwrap();
        check(
            &opened(&dir.path().join(format!("{n}")), &copies),
            at,
            false,
        );
    }
}

fn number_is(file: &StoredFile, at: i32) -> bool {
    file.has_pixels
        && file.sop_class_uid.as_deref() != Some("1.2.840.10008.5.1.4.1.1.66.4")
        && number(&file.path) == at
}
