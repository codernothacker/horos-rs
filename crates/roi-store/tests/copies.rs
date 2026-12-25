//! ROIs that go along with de-identified copies. All patients are made up.

mod common;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use common::*;
use dicom_dictionary_std::tags;
use viewer_deid::{Dates, Profile, Session};
use viewer_dicom_core::DicomFile;
use viewer_roi::{Channel, Mask, Point, Roi, Shape};
use viewer_roi_store::{
    Fidelity, ImageRef, Preview, Report, RoiCopies, RoiCopy, RoiEntry, RoiSet, Saved, StoredObject,
    Summary, lineages, read,
};

/// A study in a folder.
struct Study {
    folder: tempfile::TempDir,
    images: Vec<DicomFile>,
    objects: Vec<StoredObject>,
}

impl Study {
    /// Two slices, and an ultrasound sequence.
    fn new() -> Self {
        let mut out = Study {
            folder: tempfile::tempdir().unwrap(),
            images: Vec::new(),
            objects: Vec::new(),
        };
        let slice = |uid| Picture {
            class: CT,
            uid,
            columns: 40,
            rows: 30,
            frames: 1,
        };
        let us = Picture {
            class: US_MULTI,
            uid: "2.25.88.1",
            columns: 60,
            rows: 45,
            frames: 4,
        };
        for picture in [slice("2.25.77.3"), slice("2.25.77.5"), us] {
            out.add(picture.class, picture.uid, &picture.bytes());
            out.images.push(picture.file());
        }
        out
    }

    fn add(&mut self, class: &str, uid: &str, bytes: &[u8]) {
        let path = self.folder.path().join(format!("{uid}.dcm"));
        std::fs::write(&path, bytes).unwrap();
        self.objects.push(StoredObject {
            path,
            sop_class_uid: class.into(),
            sop_instance_uid: uid.into(),
        });
    }

    fn store(&mut self, saved: &Saved) {
        for file in saved.segmentations.iter().chain([&saved.report]) {
            self.add(&file.sop_class_uid, &file.sop_instance_uid, &file.bytes);
        }
    }

    fn find(&self) -> RoiCopies {
        RoiCopies::find(self.objects.iter().cloned())
    }

    /// What somebody would confirm: all of it, or nothing.
    fn texts(&self, texts: bool) -> HashSet<String> {
        let preview = self.find().preview(&self.sources());
        let texts = preview.texts.into_iter().filter(|_| texts);
        texts.collect()
    }

    fn sources(&self) -> HashMap<String, PathBuf> {
        let images = &self.objects[..self.images.len()];
        let source = |o: &StoredObject| (o.sop_instance_uid.clone(), o.path.clone());
        images.iter().map(source).collect()
    }
}

fn open(copies: &[RoiCopy], report: &RoiCopy) -> Report {
    read(report.bytes.clone(), &mut |uid| {
        let found = copies.iter().find(|c| c.sop_instance_uid == uid);
        found.map(|c| c.bytes.clone())
    })
    .unwrap()
}

fn has(bytes: &[u8], text: &str) -> bool {
    let (bytes, text) = (bytes.to_ascii_lowercase(), text.to_ascii_lowercase());
    bytes.windows(text.len()).any(|w| w == text.as_bytes())
}

/// Without the UIDs that are made of random numbers, as any digits can be in those. The ones
/// in the sources are short.
fn without_new_uids(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        let rest = &bytes[at..];
        let digits = rest
            .strip_prefix(b"2.25.")
            .map_or(0, |r| r.iter().take_while(|b| b.is_ascii_digit()).count());
        if digits >= 25 {
            out.push(b' ');
            at += 5 + digits;
        } else {
            out.push(rest[0]);
            at += 1;
        }
    }
    out
}

fn with_text(shape: Shape, name: &str, comments: &str) -> RoiEntry {
    Roi {
        name: name.into(),
        comments: comments.into(),
        ..Roi::new(shape)
    }
    .into()
}

fn text(text: &str) -> Shape {
    let at = Point::new(3.0, 4.0);
    Shape::Text {
        at,
        text: text.into(),
    }
}

fn layer() -> Shape {
    let picture = viewer_roi::Picture::new(3, 2, vec![90; 24]).unwrap();
    Shape::Layer(viewer_roi::Layer::on_pixels(picture.into(), 4, 4))
}

fn brush() -> Shape {
    Shape::Brush(Mask::new(4, 5, 3, 3, vec![1, 0, 1, 1, 1, 1, 0, 1, 0]).unwrap())
}

/// Everything in the originals that must not be in a copy.
const SECRETS: [&str; 15] = [
    "M\u{fc}ller",
    "J\u{fc}rgen",
    "\u{5c71}\u{7530}",
    "\u{592a}\u{90ce}",
    "=1+1",
    "19700102",
    "20200304",
    "20261224",
    "101112",
    "2.25.1000",
    "2.25.1001",
    "2.25.77.3",
    "2.25.88.1",
    "Test viewer",
    "Nobody",
];

#[test]
fn a_hidden_name_does_not_survive() {
    let mut study = Study::new();
    let length = |x| Shape::Length {
        a: Point::new(x, 1.0),
        b: Point::new(x, 9.0),
    };
    let rois = vec![
        with_text(length(1.0), "M\u{fc}ller, left", ""),
        with_text(length(2.0), "Lesion", "seen by J\u{dc}RGEN"),
        with_text(text("\u{5c71}\u{7530}"), "", ""),
        with_text(text("born 02.01.1970"), "", ""),
        with_text(text("calcified"), "Maximum", "to check"),
        with_text(brush(), "m\u{dc}LLER", "Lesion 2"),
        // A name could be written in it.
        with_text(layer(), "", ""),
    ];
    let set = set(vec![(&study.images[0], 0, rois)]);
    let saved = save(&set);
    for file in saved.segmentations.iter().chain([&saved.report]) {
        // Also in their headers.
        assert!(has(&file.bytes, "J\u{fc}rgen") && has(&file.bytes, "Test viewer"));
    }
    let old: Vec<String> = load(&saved).images[0]
        .rois
        .iter()
        .map(|r| r.uid.clone().unwrap())
        .collect();
    study.store(&saved);
    let copies = study.find();
    assert!(
        study.objects[3..]
            .iter()
            .all(|o| copies.replaces(&o.sop_instance_uid))
    );

    let texts = |all: &[&str]| all.iter().map(|t| (*t).to_owned()).collect::<Vec<_>>();
    assert_eq!(
        copies.preview(&study.sources()),
        Preview {
            rois: 7,
            texts: texts(&["Lesion", "Maximum", "to check", "calcified", "Lesion 2"]),
            named: 5,
            unreadable: 0,
        }
    );

    for texts in [false, true] {
        let mut session = Session::new(Profile::default());
        let (files, summary) = copies.make(&mut session, &study.sources(), &study.texts(texts));
        let expected = Summary {
            rois: if texts { 4 } else { 3 },
            texts: if texts { 5 } else { 0 },
            texts_left_out: if texts { 3 } else { 5 },
            text_rois_left_out: if texts { 2 } else { 3 },
            layers_left_out: 1,
            ..Summary::default()
        };
        assert_eq!(summary, expected);
        assert_eq!(files.len(), 2);
        for file in &files {
            // The tracking UIDs of the sources are random, too, so they are looked for as they are.
            assert!(old.iter().all(|uid| !has(&file.bytes, uid)));
            let searched = without_new_uids(&file.bytes);
            for secret in SECRETS {
                assert!(!has(&searched, secret), "{secret} {}", file.sop_class_uid);
            }
            let said = has(&file.bytes, "Lesion");
            assert_eq!(said, texts && file.sop_class_uid.ends_with(".88.33"));
            assert!(has(
                &file.bytes,
                "Basic Application Confidentiality Profile"
            ));
            assert!(has(&file.bytes, "DEID-"));
            let header = DicomFile::from_bytes(file.bytes.clone()).unwrap();
            for tag in [tags::ACCESSION_NUMBER, tags::STUDY_ID, tags::PATIENT_SEX] {
                assert_eq!(text_of(header.data_set(), tag), "");
            }
        }
        let report = open(&files, &files[1]);
        assert!(report.problems.is_empty(), "{:?}", report.problems);
        let of = |r: &viewer_roi_store::LoadedRoi| (r.roi.name.clone(), r.roi.comments.clone());
        let left: Vec<_> = report.images[0].rois.iter().map(of).collect();
        let left: Vec<_> = left.iter().map(|(n, c)| (n.as_str(), c.as_str())).collect();
        if texts {
            let texts = [
                ("", ""),
                ("Lesion", ""),
                ("Maximum", "to check"),
                ("", "Lesion 2"),
            ];
            assert_eq!(left, texts);
        } else {
            assert_eq!(left, [("", ""); 3]);
        }
    }
}

/// Of a copy of every source.
fn copied_images(study: &Study, session: &mut Session) -> Vec<DicomFile> {
    let copy = |o: &StoredObject| {
        let bytes = std::fs::read(&o.path).unwrap();
        DicomFile::from_bytes(session.deidentify_bytes(&bytes).unwrap().0).unwrap()
    };
    study.objects[..study.images.len()]
        .iter()
        .map(copy)
        .collect()
}

/// Every kind twice on every image, on two frames of the sequence.
fn everything(study: &Study, seed: u64) -> RoiSet {
    let mut random = Random(seed);
    let on = [(0, 0), (1, 0), (2, 3), (2, 1)];
    let images = on.map(|(i, frame)| {
        let file = &study.images[i];
        let pixels = file.decode_frame(frame).unwrap();
        let size = (pixels.width as u16, pixels.height as u16);
        let rois = (0..24).map(|kind| {
            let mut entry = RoiEntry::from(random.roi(kind, size, 0.0));
            entry.stats = entry.roi.statistics(&pixels, Channel::Value).ok();
            entry
        });
        (file, frame, rois.collect())
    });
    set(images.into())
}

#[test]
fn outlines_are_equal_and_on_the_right_image() {
    let mut study = Study::new();
    let set = everything(&study, 0xD1C0);
    let saved = save(&set);
    // The older version stays behind, also its brushes.
    let first = load(&saved).version;
    let now = viewer_roi_store::save(&set, &[first], &software(), now(30)).unwrap();
    study.store(&saved);
    study.store(&now);
    let copies = study.find();
    assert!(!copies.is_empty() && copies.size() > 1000);
    assert!(
        study.objects[3..]
            .iter()
            .all(|o| copies.replaces(&o.sop_instance_uid))
    );
    assert!(
        study.objects[..3]
            .iter()
            .all(|o| !copies.replaces(&o.sop_instance_uid))
    );

    let mut session = Session::new(Profile::default());
    let images = copied_images(&study, &mut session);
    let (files, summary) = copies.make(&mut session, &study.sources(), &study.texts(true));
    assert_eq!(summary.rois, 96, "{summary:?}");
    let reports = files.iter().filter(|f| f.sop_class_uid.ends_with(".88.33"));
    let reports: Vec<_> = reports.map(|f| open(&files, f)).collect();
    let [report] = &reports[..] else {
        panic!("{}", reports.len())
    };
    assert!(report.problems.is_empty(), "{:?}", report.problems);
    assert!(report.version.written_here && report.version.predecessors.is_empty());
    assert_eq!(report.images.len(), 4);
    for (old, new) in set.images.iter().zip(&report.images) {
        let i = study.images.iter().position(|f| {
            f.metadata().sop_instance_uid.as_ref() == Some(&old.image.image.sop_instance_uid)
        });
        let copy = images[i.unwrap()].metadata();
        let expected = ImageRef {
            sop_class_uid: old.image.image.sop_class_uid.clone(),
            sop_instance_uid: copy.sop_instance_uid.clone().unwrap(),
            frame: old.image.image.frame,
        };
        assert_eq!(new.image, expected);
        assert_eq!(
            Some(&report.version.study_instance_uid),
            copy.study_instance_uid.as_ref()
        );
        assert_eq!(old.rois.len(), new.rois.len());
        for (old, new) in old.rois.iter().zip(&new.rois) {
            // To the last digit, with the look and the texts.
            assert_eq!((&old.roi, Fidelity::Exact), (&new.roi, new.fidelity));
        }
    }
    // The values as well.
    let values = |r: &Report| -> Vec<_> {
        let rois = r.images.iter().flat_map(|i| &i.rois);
        rois.map(|r| r.measurements.clone()).collect()
    };
    assert_eq!(values(report), values(&load(&now)));
    // The mask lies where its image does.
    let masks = files
        .iter()
        .filter(|f| !f.sop_class_uid.ends_with(".88.33"));
    let frame = |f: &DicomFile| f.metadata().frame_of_reference_uid.clone();
    let known: Vec<_> = images.iter().map(frame).collect();
    for mask in masks {
        assert!(known.contains(&frame(&DicomFile::from_bytes(mask.bytes.clone()).unwrap())));
    }
}

#[test]
fn only_what_is_copied_goes_along() {
    let mut study = Study::new();
    study.store(&save(&everything(&study, 7)));
    let copies = study.find();
    let texts = study.texts(true);
    let make = |sources: &HashMap<_, _>| {
        copies.make(&mut Session::new(Profile::default()), sources, &texts)
    };
    let mut sources = study.sources();
    sources.remove("2.25.88.1");
    let (files, summary) = make(&sources);
    assert_eq!((summary.rois, summary.without_image), (48, 48));
    assert_eq!(open(&files, files.last().unwrap()).images.len(), 2);
    // An image that has gone, and none at all.
    sources.insert("2.25.77.5".into(), Path::new("nowhere").into());
    assert_eq!(make(&sources).1.rois, 24);
    let (files, summary) = make(&HashMap::new());
    assert_eq!((files.len(), summary.without_image), (0, 96));

    // A report that was damaged since.
    let report = study.objects.last().unwrap();
    std::fs::write(&report.path, b"nothing").unwrap();
    let (files, summary) = make(&study.sources());
    assert!(files.is_empty());
    let [(path, why)] = &summary.failed[..] else {
        panic!("{summary:?}")
    };
    assert_eq!((path, why.is_empty()), (&report.path, false));
}

#[test]
fn a_conflict_stays_one_and_foreign_reports_are_not_touched() {
    let mut study = Study::new();
    let roi = |x| {
        let shape = Shape::Point(Point::new(x, 2.0));
        vec![RoiEntry::from(Roi::new(shape))]
    };
    let one = |x| set(vec![(&study.images[0], 0, roi(x))]);
    let sets = [one(1.0), one(2.0), one(3.0), one(4.0)];
    let first = save(&sets[0]);
    let before = [load(&first).version];
    let after =
        |n: usize| viewer_roi_store::save(&sets[n], &before, &software(), now(n as u8)).unwrap();
    let all = [first, after(1), after(2), save(&sets[3])];
    all.iter().for_each(|s| study.store(s));
    let foreign = include_bytes!("fixtures/foreign_sr.dcm");
    let theirs = read(foreign.to_vec(), &mut |_| None).unwrap().version;
    study.add(&theirs.sop_class_uid, &theirs.sop_instance_uid, foreign);
    study.add(CT, "2.25.5", b"no file");
    study.add("1.2.840.10008.5.1.4.1.1.88.11", "2.25.6", b"no file");

    let copies = study.find();
    for uid in [
        theirs.sop_instance_uid.as_str(),
        "2.25.5",
        "2.25.6",
        "2.25.7",
    ] {
        assert!(!copies.replaces(uid));
    }
    let mut session = Session::new(Profile::default());
    let (files, summary) = copies.make(&mut session, &study.sources(), &HashSet::new());
    assert_eq!((summary.rois, files.len()), (3, 3));
    let versions: Vec<_> = files.iter().map(|f| open(&files, f).version).collect();
    let mut heads: Vec<_> = lineages(&versions).iter().map(|l| l.heads.len()).collect();
    heads.sort();
    assert_eq!(heads, [1, 2]);

    // Nothing of this program.
    let mut study = Study::new();
    study.add(&theirs.sop_class_uid, &theirs.sop_instance_uid, foreign);
    let copies = study.find();
    assert!(copies.is_empty() && copies.size() == 0);
}

#[test]
fn dates_and_uids_follow_the_profile() {
    let mut study = Study::new();
    study.store(&save(&everything(&study, 9)));
    let copies = study.find();
    let old = open_saved(&study);
    let make = |change: &dyn Fn(&mut Profile)| {
        let mut profile = Profile::default();
        change(&mut profile);
        let mut session = Session::new(profile);
        let (files, summary) = copies.make(&mut session, &study.sources(), &HashSet::new());
        assert!(summary.failed.is_empty(), "{:?}", summary.failed);
        let report = files.last().unwrap();
        (
            DicomFile::from_bytes(report.bytes.clone()).unwrap(),
            open(&files, report),
        )
    };
    let date = |f: &DicomFile, tag| text_of(f.data_set(), tag);
    let (file, report) = make(&|_| ());
    assert_eq!(report.version.created, "19000101000000");
    assert_eq!(date(&file, tags::STUDY_DATE), "");
    for tag in [
        tags::SERIES_DATE,
        tags::INSTANCE_CREATION_DATE,
        tags::DEVICE_SERIAL_NUMBER,
    ] {
        assert!(file.data_set().get(tag).is_none());
    }
    let (file, report) = make(&|p| p.dates = Dates::Keep);
    assert_eq!(report.version.created, "20261224101100");
    assert_eq!(date(&file, tags::STUDY_DATE), "20200304");
    let (file, report) = make(&|p| p.dates = Dates::Shift);
    let (study_date, created) = (date(&file, tags::STUDY_DATE), report.version.created);
    assert!(study_date.as_str() < "20200304" && created.as_str() < "20261224");
    assert!(created[..8] > study_date[..] && created.ends_with("101100"));

    // The images keep their UIDs, but this is another file.
    let (file, report) = make(&|p| p.retain_uids = true);
    let uid = |r: &Report| r.images[0].rois[0].uid.clone();
    assert_eq!(
        (report.images[0].image.clone(), uid(&report)),
        (old.images[0].image.clone(), uid(&old))
    );
    assert_ne!(
        report.version.sop_instance_uid,
        old.version.sop_instance_uid
    );
    assert_eq!(
        date(&file, tags::SOP_INSTANCE_UID),
        report.version.sop_instance_uid
    );
    // A value that the user wants in every copy.
    let (file, _) = make(&|p| p.replace(tags::PATIENT_NAME, "Trial 7").unwrap());
    assert_eq!(date(&file, tags::PATIENT_NAME), "Trial 7");
}

fn open_saved(study: &Study) -> Report {
    let report = study.objects.last().unwrap();
    let bytes = |path: &Path| std::fs::read(path).unwrap();
    read(bytes(&report.path), &mut |uid| {
        let found = study.objects.iter().find(|o| o.sop_instance_uid == uid);
        found.map(|o| bytes(&o.path))
    })
    .unwrap()
}

/// Names that are in the words of the format itself.
#[test]
fn a_patient_can_be_called_like_a_word_of_the_format() {
    for name in [
        "Max^Mean^Store",
        "ROI^Brush^Primary",
        "Region^Imaging^Label",
    ] {
        let mut study = Study::new();
        for (object, image) in study.objects.iter().zip(&mut study.images) {
            let mut bytes = std::fs::read(&object.path).unwrap();
            let old = "M\u{fc}ller^J\u{fc}rgen=\u{5c71}\u{7530}^\u{592a}\u{90ce}".as_bytes();
            let at = bytes.windows(old.len()).position(|w| w == old).unwrap();
            bytes[at..at + old.len()].copy_from_slice(format!("{name:<0$}", old.len()).as_bytes());
            std::fs::write(&object.path, &bytes).unwrap();
            *image = DicomFile::from_bytes(bytes).unwrap();
        }
        study.store(&save(&everything(&study, 11)));
        let mut session = Session::new(Profile::default());
        let (_, summary) = study
            .find()
            .make(&mut session, &study.sources(), &study.texts(true));
        assert!(summary.failed.is_empty(), "{:?}", summary.failed);
        assert_eq!(summary.rois, 96);
    }
}

/// As they are in a library that was filled from a database of Horos.
#[test]
fn rois_of_horos_become_files_of_this_program() {
    let archive = |name: &str| {
        let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../roi/tests/fixtures");
        std::fs::read(folder.join(name)).unwrap()
    };
    let replace = |bytes: &mut Vec<u8>, old: &str, new: &str| {
        assert_eq!(old.len(), new.len());
        let at = bytes.windows(old.len()).position(|w| w == old.as_bytes());
        let at = at.unwrap();
        bytes[at..at + old.len()].copy_from_slice(new.as_bytes());
    };
    let mut named = archive("v11.bin");
    replace(&mut named, "triangle", "MUELLER1");
    let mut study = Study::new();
    let old = dicom_core::Tag(0x0071, 0x0011);
    let new = tags::ENCAPSULATED_DOCUMENT;
    for (uid, archive, tag, frame) in [
        ("2.25.6001", archive("v11.bin"), new, "0"),
        ("2.25.6002", named, old, "0"),
        ("2.25.6003", archive("all_types_v11.bin"), new, "0"),
        ("2.25.6004", b"damaged by MUELLER1".to_vec(), new, "0"),
    ] {
        let mut file = horos_file(uid, archive, tag, frame);
        // Horos copies the patient from the image.
        file = edit(&file, |o| {
            put(o, tags::PATIENT_NAME, dicom_core::VR::PN, "M?ller^J?rgen");
        });
        study.add(BASIC_TEXT_SR, uid, &file);
    }
    let copies = study.find();
    assert!((6001..=6004).all(|n| copies.replaces(&format!("2.25.{n}"))));

    let preview = copies.preview(&study.sources());
    assert!(preview.texts.contains(&"triangle".to_owned()));
    assert!(!preview.texts.iter().any(|t| t.contains("MUELLER")));
    assert_eq!((preview.named, preview.unreadable), (1, 1));

    for texts in [HashSet::new(), HashSet::from(["triangle".to_owned()])] {
        let mut session = Session::new(Profile::default());
        let (files, summary) = copies.make(&mut session, &study.sources(), &texts);
        assert_eq!(summary.texts, texts.len(), "{summary:?}");
        assert!(
            summary.texts_left_out >= 1 && summary.other_kind == 3,
            "{summary:?}"
        );
        assert_eq!(
            (summary.unreadable, summary.failed.len()),
            (0, 1),
            "{summary:?}"
        );
        assert!(summary.failed[0].0.ends_with("2.25.6004.dcm"));
        assert_eq!(summary.rois + summary.text_rois_left_out, preview.rois);
        let reports: Vec<_> = files
            .iter()
            .filter(|f| f.sop_class_uid.ends_with(".88.33"))
            .collect();
        assert_eq!(reports.len(), 3);
        for file in &files {
            for word in [
                "MUELLER1",
                "streamtyped",
                "Horos",
                "OsiriX",
                "2.25.77.3",
                "2.25.600",
            ] {
                assert!(!has(&without_new_uids(&file.bytes), word), "{word}");
            }
        }
        let said = files.iter().any(|f| has(&f.bytes, "triangle"));
        assert_eq!(said, !texts.is_empty());
        for file in reports {
            let report = open(&files, file);
            assert!(report.version.written_here && report.problems.is_empty());
            assert_eq!(report.images[0].rois[0].fidelity, Fidelity::Exact);
        }
    }

    // Without this option they are reports like others, which are left out or emptied.
    let mut all = Profile::default();
    all.allow_structured_reports = true;
    all.allow_encapsulated_documents = true;
    all.clean_descriptors = false;
    for object in &study.objects[study.images.len()..] {
        let source = std::fs::read(&object.path).unwrap();
        assert!(
            Session::new(Profile::default())
                .deidentify_bytes(&source)
                .is_err()
        );
        let (copy, _) = Session::new(all.clone()).deidentify_bytes(&source).unwrap();
        for word in ["MUELLER1", "streamtyped", "triangle"] {
            assert!(!has(&copy, word), "{word}");
        }
    }
}

/// A version of this program takes the place of the file of Horos, whether that can be read
/// or not.
#[test]
fn a_file_of_horos_that_was_changed_here_does_not_come_back() {
    for archive in [
        &include_bytes!("../../roi/tests/fixtures/v11.bin")[..],
        b"damaged",
    ] {
        let mut study = Study::new();
        let file = horos_file(
            "2.25.6001",
            archive.to_vec(),
            tags::ENCAPSULATED_DOCUMENT,
            "0",
        );
        study.add(BASIC_TEXT_SR, "2.25.6001", &file);
        let whole = include_bytes!("../../roi/tests/fixtures/v11.bin").to_vec();
        let whole = horos_file("2.25.6001", whole, tags::ENCAPSULATED_DOCUMENT, "0");
        let before = read(whole, &mut |_| None).unwrap().version;
        let rois = vec![with_text(brush(), "Lesion", "")];
        let set = set(vec![(&study.images[0], 0, rois)]);
        study.store(&viewer_roi_store::save(&set, &[before], &software(), now(1)).unwrap());
        let mut session = Session::new(Profile::default());
        let copies = study.find();
        let (_, summary) = copies.make(&mut session, &study.sources(), &HashSet::new());
        assert_eq!((summary.rois, summary.failed.len()), (1, 0), "{summary:?}");
        assert!(copies.replaces("2.25.6001"));
    }
}

/// Only what was confirmed, also when the files have changed since.
#[test]
fn a_text_that_nobody_has_seen_stays_out() {
    let mut study = Study::new();
    let point = |x| Shape::Point(Point::new(x, 2.0));
    let one = set(vec![(
        &study.images[0],
        0,
        vec![with_text(point(1.0), "Lesion", "")],
    )]);
    study.store(&save(&one));
    let seen = study.texts(true);
    assert_eq!(seen, HashSet::from(["Lesion".to_owned()]));
    let more = vec![
        with_text(point(1.0), "Lesion", ""),
        with_text(point(2.0), "Aunt", ""),
    ];
    study.store(&save(&set(vec![(&study.images[0], 0, more)])));
    let mut session = Session::new(Profile::default());
    let (files, summary) = study.find().make(&mut session, &study.sources(), &seen);
    assert_eq!((summary.texts, summary.texts_left_out), (2, 1));
    assert!(files.iter().all(|f| !has(&f.bytes, "Aunt")));
}
