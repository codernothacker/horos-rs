use std::cell::Cell;
use std::collections::{BTreeMap, HashMap};
use std::io::{self, Seek, SeekFrom, Write};
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use dicom_dictionary_std::tags;
use tempfile::{TempDir, tempdir};
use viewer_deid::{Profile, Session};
use viewer_dicom_core::DicomFile;
use viewer_library::{ImportOptions, Library};

use crate::disk::{Disk, Output, RealDisk};
use crate::export::export_with;
use crate::*;

#[path = "../tests/common/mod.rs"]
mod common;
use common::*;

const PDF: &str = "1.2.840.10008.5.1.4.1.1.104.1";
const SR: &str = "1.2.840.10008.5.1.4.1.1.88.11";

fn go(request: &Request) -> Result<Report> {
    export(request, None, &mut |_| ControlFlow::Continue(()))
}

fn request(sources: &[PathBuf], target: PathBuf) -> Request {
    Request {
        sources: sources.to_vec(),
        target,
        ..Request::default()
    }
}

fn zip(password: Option<&str>) -> Container {
    Container::Zip {
        password: password.map(str::to_owned),
    }
}

/// A folder with sources, and one for the target that holds a file already.
struct Setup {
    source: TempDir,
    target: TempDir,
}

impl Setup {
    fn new() -> Self {
        let target = tempdir().unwrap();
        std::fs::write(target.path().join("KEEP.TXT"), "mine").unwrap();
        Self {
            source: tempdir().unwrap(),
            target,
        }
    }

    fn add(&self, name: &str, file: &Dicom) -> PathBuf {
        file.write(self.source.path(), name)
    }

    fn out(&self) -> PathBuf {
        self.target.path().join("out")
    }

    /// Nothing is there but what was there before.
    #[track_caller]
    fn assert_clean(&self) {
        let names: Vec<_> = self.target.path().read_dir().unwrap().collect();
        assert_eq!(names.len(), 1);
        let kept = std::fs::read(self.target.path().join("KEEP.TXT")).unwrap();
        assert_eq!(kept, b"mine");
    }
}

fn reasons(report: &Report) -> Vec<LeftOut> {
    report.left_out.iter().map(|(_, r)| r.clone()).collect()
}

fn open(folder: &Path) -> Dicomdir {
    Dicomdir::open(&Dicomdir::find(folder).unwrap()).unwrap()
}

/// By SOP Instance UID.
fn contents(paths: &[PathBuf]) -> BTreeMap<String, Vec<u8>> {
    paths
        .iter()
        .map(|p| {
            let uid = DicomFile::open(p)
                .unwrap()
                .metadata()
                .sop_instance_uid
                .clone();
            (uid.unwrap(), std::fs::read(p).unwrap())
        })
        .collect()
}

#[test]
fn two_thousand_files() {
    let s = Setup::new();
    let many = many(s.source.path());
    assert_eq!(many.paths.len(), 2002);
    let report = go(&request(&many.paths, s.out())).unwrap();
    assert_eq!(report.files, many.unique);
    assert_eq!(report.patients, many.patients);
    assert_eq!(report.studies, many.studies);
    assert_eq!(report.series, many.series);
    let count = |reason| reasons(&report).iter().filter(|r| **r == reason).count() as u64;
    assert_eq!(count(LeftOut::Duplicate), many.duplicates);
    assert_eq!(count(LeftOut::Conflict), many.conflicts);
    assert_eq!(
        report.left_out.len() as u64,
        many.duplicates + many.conflicts
    );
    // Nothing beside it is left of the run.
    assert_eq!(s.target.path().read_dir().unwrap().count(), 2);

    // Only names that a medium can have, and none from the files.
    let names = listing(&s.out());
    assert_eq!(names.len() as u64, many.unique + 2);
    for name in &names {
        let parts: Vec<_> = name.split('/').collect();
        assert!(parts.len() <= 8);
        let ok = |p: &&str| {
            p.len() <= 8
                && p.bytes()
                    .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
        };
        assert!(name == "README.TXT" || parts.iter().all(ok), "{name}");
    }

    let read = open(&s.out());
    assert!(read.problems.is_empty(), "{read:?}");
    assert!(read.unlisted.is_empty() && read.others.is_empty());
    assert_eq!(read.not_found(), 0);
    assert_eq!(read.found().len() as u64, many.unique);
    let found: Vec<_> = read.patients.iter().map(|p| p.name.as_str()).collect();
    let expected: Vec<_> = common::names().iter().map(|n| n.2).collect();
    assert_eq!(found, expected);
    for (p, patient) in read.patients.iter().enumerate() {
        assert_eq!(patient.id, format!("ID{p}"));
        assert_eq!(patient.birth_date, "19700101");
        assert_eq!(patient.studies.len(), 4);
        for (s, study) in patient.studies.iter().enumerate() {
            assert_eq!(study.uid, format!("1.9.{p}.{}", s + 1));
            assert_eq!(study.series.len(), 5);
            for (r, series) in study.series.iter().enumerate() {
                assert_eq!(series.uid, format!("1.9.{p}.{}.{}", s + 1, r + 1));
                let numbers: Vec<_> = series.files.iter().map(|f| f.instance_number).collect();
                // These have none in their files.
                let numbered = !(s == 1 && r < 2);
                let expected = (1..=13).map(|n| numbered.then_some(n));
                assert_eq!(numbers, expected.collect::<Vec<_>>(), "{p} {s} {r}");
                let kind = if (s, r) == (2, 4) {
                    "SR DOCUMENT"
                } else {
                    "IMAGE"
                };
                assert!(series.files.iter().all(|f| f.record_type == kind));
                // The record and its file are the same object.
                for f in &series.files {
                    let Location::Found(path) = &f.location else {
                        panic!()
                    };
                    let file = DicomFile::open(path).unwrap();
                    assert_eq!(
                        file.metadata().sop_instance_uid.as_ref(),
                        Some(&f.sop_instance_uid)
                    );
                }
            }
        }
    }
    // Every copy has the bytes of its source. Later sources with a UID that
    // is there already were left out.
    let mut first = many.paths.clone();
    first.reverse();
    let sources = contents(&first);
    assert!(sources == contents(&read.found()));

    // The library finds as much on the medium as in the sources.
    let folder = tempdir().unwrap();
    let library = Library::open(folder.path()).unwrap();
    let job = library.import(vec![s.out()], ImportOptions::default());
    let summary = job.unwrap().wait().unwrap();
    assert_eq!(summary.imported, many.unique);
    assert_eq!(summary.studies.len() as u64, many.studies);
    // The text file; the library knows a DICOMDIR by its name.
    assert_eq!((summary.failed, summary.not_dicom), (0, 1));
}

#[test]
fn missing_values_are_replaced_and_listed() {
    let s = Setup::new();
    let bare = Dicom::new(1, 1, 1, 1)
        .without(0x0008_0020)
        .without(0x0008_0030)
        .without(0x0008_0060)
        .without(0x0010_0020)
        .without(0x0020_000D)
        .without(0x0020_000E)
        .without(0x0020_0010)
        .without(0x0020_0011)
        .without(0x0020_0013);
    let other = bare
        .clone()
        .set(0x0008_0018, "UI", "1.9.9.9")
        .set(0x0008_0022, "DA", "20200229")
        .set(0x0010_0010, "PN", "Someone^Else")
        .set(0x0010_0020, "LO", "")
        .set(0x0020_0013, "IS", "x");
    let long = Dicom::new(3, 1, 1, 1)
        .set(0x0008_0020, "DA", "2024.02.03")
        .set(0x0008_0030, "TM", "25:00")
        .set(0x0008_1030, "LO", &"d".repeat(70))
        .set(0x0008_0060, "CS", "ct/1");
    let paths = [s.add("a", &bare), s.add("b", &other), s.add("c", &long)];
    let report = go(&request(&paths, s.out())).unwrap();
    assert_eq!((report.files, report.patients), (3, 3));
    let notes = |path: &PathBuf| {
        let of = report.notes.iter().filter(move |(p, _)| p == path);
        of.map(|(_, n)| *n).collect::<Vec<_>>()
    };
    let replaced = |tag| Note::Value(tag, Change::Replaced);
    for tag in [
        tags::STUDY_DATE,
        tags::STUDY_TIME,
        tags::MODALITY,
        tags::PATIENT_ID,
        tags::STUDY_INSTANCE_UID,
        tags::SERIES_INSTANCE_UID,
        tags::STUDY_ID,
        tags::SERIES_NUMBER,
        tags::INSTANCE_NUMBER,
    ] {
        assert!(notes(&paths[0]).contains(&replaced(tag)), "{tag}");
        assert!(notes(&paths[1]).contains(&replaced(tag)), "{tag}");
    }
    let expected = [
        replaced(tags::STUDY_TIME),
        Note::Value(tags::STUDY_DESCRIPTION, Change::Adjusted),
        Note::Value(tags::MODALITY, Change::Adjusted),
    ];
    assert_eq!(notes(&paths[2]), expected);
    let read = open(&s.out());
    let [a, b, c] = &read.patients[..] else {
        panic!()
    };
    // What was made up is in the DICOMDIR, and is not read back as a value.
    let raw = std::fs::read(s.out().join("DICOMDIR")).unwrap();
    for value in ["NO-ID-1", "NO-ID-2", "19000101", "20200229", "000000"] {
        let mut parts = raw.windows(value.len());
        assert!(parts.any(|w| w == value.as_bytes()), "{value}");
    }
    assert_eq!((&*a.id, &*b.id, &*c.id), ("", "", "ID3"));
    for made_up in [&a.studies[0].date, &a.studies[0].time, &b.studies[0].date] {
        assert_eq!(made_up, "");
    }
    assert_eq!(c.studies[0].date, "20240203");
    assert_eq!(c.studies[0].description, "d".repeat(64));
    assert_eq!(c.studies[0].series[0].modality, "CT_1");
    assert_eq!(a.studies[0].series[0].modality, "");
    assert_eq!(a.studies[0].series[0].files[0].instance_number, None);
    assert!(a.studies[0].uid.starts_with("2.25."));
    // The files themselves are as they were.
    assert!(contents(&paths) == contents(&read.found()));
}

/// The profile wants every patient record to have an ID of its own.
#[test]
fn one_id_for_two_names() {
    let s = Setup::new();
    let named = |n, name: &str| Dicom::new(1, n, 1, 1).set(0x0010_0010, "PN", name);
    let paths = [
        s.add("1", &named(1, "Doe^Jane")),
        s.add("2", &named(2, "DOE^JANE^^")),
        s.add("3", &named(3, "Roe^Richard")),
    ];
    let report = go(&request(&paths, s.out())).unwrap();
    let read = open(&s.out());
    let ids: Vec<_> = read.patients.iter().map(|p| p.id.as_str()).collect();
    assert_eq!(ids, ["ID1", "ID1#2"]);
    assert_eq!(read.patients[0].studies.len(), 2);
    let note = Note::Value(tags::PATIENT_ID, Change::Replaced);
    assert_eq!(report.notes, [(paths[2].clone(), note)]);
}

/// A value that only a later file has is better than a replacement.
#[test]
fn later_files_complete_the_records() {
    let s = Setup::new();
    let d = |n| Dicom::new(1, 1, 1, n);
    let bare = d(1)
        .without(0x0008_0020)
        .without(0x0008_0060)
        .without(0x0010_0010)
        .without(0x0010_0030)
        .without(0x0020_0010)
        .without(0x0020_0011);
    let paths = [
        s.add("1", &bare),
        s.add("2", &d(2).set(0x0020_0011, "IS", "7")),
        // Names again, and then another one.
        s.add("3", &d(3).without(0x0010_0010).set(0x0020_0011, "IS", "9")),
        s.add("4", &d(4).set(0x0010_0010, "PN", "Other")),
    ];
    go(&request(&paths, s.out())).unwrap();
    let read = open(&s.out());
    assert_eq!(shape(&read), [vec![3], vec![1]]);
    let patient = &read.patients[0];
    assert_eq!(patient.name, "Test^Patient1");
    assert_eq!((&*patient.id, &*patient.birth_date), ("ID1", "19700101"));
    let study = &patient.studies[0];
    assert_eq!((&*study.date, &*study.id), ("20240115", "S1"));
    let series = &study.series[0];
    assert_eq!((&*series.modality, series.number), ("CT", Some(7)));
}

/// The types are those that pydicom 3.0.2 and DCMTK have for these classes.
#[test]
fn record_types() {
    let types = [
        ("2", "IMAGE"),
        ("4", "IMAGE"),
        ("4.1", "IMAGE"),
        ("4.2", "SPECTROSCOPY"),
        ("7", "IMAGE"),
        ("7.2", "IMAGE"),
        ("9.1.1", "WAVEFORM"),
        ("9.4.1", "WAVEFORM"),
        ("11.1", "PRESENTATION"),
        ("11.8", "PRESENTATION"),
        ("66", "RAW DATA"),
        ("66.1", "REGISTRATION"),
        ("66.2", "FIDUCIAL"),
        ("66.3", "REGISTRATION"),
        ("66.4", "IMAGE"),
        ("66.5", "SURFACE"),
        ("66.6", "TRACT"),
        ("67", "VALUE MAP"),
        ("68.1", "SURFACE SCAN"),
        ("77.1.5.1", "IMAGE"),
        ("77.1.5.3", "STEREOMETRIC"),
        ("78.1", "MEASUREMENT"),
        ("78.6", "SR DOCUMENT"),
        ("78.7", "MEASUREMENT"),
        ("79.1", "SR DOCUMENT"),
        ("80.1", "MEASUREMENT"),
        ("88.11", "SR DOCUMENT"),
        ("88.34", "SR DOCUMENT"),
        ("88.59", "KEY OBJECT DOC"),
        ("90.1", "ASSESSMENT"),
        ("91.1", "ANNOTATION"),
        ("104.1", "ENCAP DOC"),
        ("128", "IMAGE"),
        ("131", "PRESENTATION"),
        ("481.1", "IMAGE"),
        ("481.2", "RT DOSE"),
        ("481.3", "RT STRUCTURE SET"),
        ("481.4", "RT TREAT RECORD"),
        ("481.5", "RT PLAN"),
        ("481.8", "RT PLAN"),
        ("481.9", "RT TREAT RECORD"),
        ("481.10", "RADIOTHERAPY"),
    ];
    for (class, expected) in types {
        let class = format!("1.2.840.10008.5.1.4.1.1.{class}");
        assert_eq!(record::kind(&class, true), Some(expected), "{class}");
    }
    // No image, and nothing else known: hanging protocol, private.
    for class in ["1.2.840.10008.5.1.4.38.1", "1.3.12.2.1107.5.9.1"] {
        assert_eq!(record::kind(class, false), None);
    }
    assert_eq!(record::kind("1.3.12.2.1107.5.9.1", true), Some("IMAGE"));
}

#[test]
fn other_objects() {
    let s = Setup::new();
    let code = Dicom::empty()
        .set(0x0008_0100, "SH", "18748-4")
        .set(0x0008_0102, "SH", "LN")
        .set(0x0008_0104, "LO", "Bericht für Ärzte");
    let modifier = Dicom::empty().set(0x0040_A010, "CS", "HAS CONCEPT MOD");
    let text = Dicom::empty().set(0x0040_A010, "CS", "CONTAINS").set(
        0x0040_A160,
        "UT",
        "text of the report",
    );
    let d = |n| Dicom::new(1, 1, n, 1);
    let paths = [
        s.add(
            "sr",
            &d(1)
                .object(SR, "SR")
                .set(0x0008_0005, "CS", "ISO_IR 192")
                .set(0x0040_A493, "CS", "VERIFIED")
                .items(0x0040_A043, &[code])
                .items(
                    0x0040_A073,
                    &[Dicom::empty().set(0x0040_A030, "DT", "20240102")],
                )
                .items(0x0040_A730, &[modifier, text]),
        ),
        s.add(
            "pdf",
            &d(2)
                .object(PDF, "DOC")
                .set(0x0042_0010, "ST", "Title")
                .raw(0x0042_0011, "OB", b"%PDF-1.4")
                .set(0x0042_0012, "LO", "application/pdf"),
        ),
        s.add(
            "seg",
            &d(3).set(0x0008_0016, "UI", "1.2.840.10008.5.1.4.1.1.66.4"),
        ),
        s.add("hang", &d(4).object("1.2.840.10008.5.1.4.38.1", "")),
        s.add(
            "plan",
            &d(5).object("1.2.840.10008.5.1.4.1.1.481.5", "RTPLAN"),
        ),
    ];
    let report = go(&request(&paths, s.out())).unwrap();
    assert_eq!(report.left_out, [(paths[3].clone(), LeftOut::NoRecordType)]);
    let read = open(&s.out());
    let kinds: Vec<_> = read.files().map(|f| f.record_type.as_str()).collect();
    assert_eq!(kinds, ["SR DOCUMENT", "ENCAP DOC", "IMAGE", "RT PLAN"]);
    let raw = DicomFile::open(s.out().join("DICOMDIR")).unwrap();
    let records = raw.data_set().get(tags::DIRECTORY_RECORD_SEQUENCE).unwrap();
    let find = |kind: &str| {
        let mut all = records.items().unwrap().iter();
        all.find(|r| record::text(r, tags::DIRECTORY_RECORD_TYPE) == kind)
            .unwrap()
    };
    let sr = find("SR DOCUMENT");
    assert_eq!(record::text(sr, tags::SPECIFIC_CHARACTER_SET), "ISO_IR 100");
    assert_eq!(record::text(sr, tags::VERIFICATION_DATE_TIME), "20240102");
    let title = sr.get(tags::CONCEPT_NAME_CODE_SEQUENCE).unwrap();
    let title = &title.items().unwrap()[0];
    assert_eq!(record::text(title, tags::CODE_MEANING), "Bericht für Ärzte");
    // The modifier of the title, and not the text.
    let content = sr.get(tags::CONTENT_SEQUENCE).unwrap();
    assert_eq!(content.items().unwrap().len(), 1);
    let pdf = find("ENCAP DOC");
    let mime = tags::MIME_TYPE_OF_ENCAPSULATED_DOCUMENT;
    assert_eq!(record::text(pdf, mime), "application/pdf");
    assert_eq!(record::text(pdf, tags::DOCUMENT_TITLE), "Title");
    assert_eq!(
        record::text(find("RT PLAN"), tags::RT_PLAN_LABEL),
        "UNKNOWN"
    );
}

#[test]
fn files_that_cannot_be_exported() {
    let s = Setup::new();
    let good = s.add("good", &Dicom::new(1, 1, 1, 1));
    go(&request(
        std::slice::from_ref(&good),
        s.target.path().join("first"),
    ))
    .unwrap();
    let sources = [
        s.source.path().to_owned(),
        s.source.path().join("missing"),
        write(s.source.path(), "text", b"not DICOM"),
        write(s.source.path(), "empty", b""),
        s.target.path().join("first/DICOMDIR"),
        s.add("nameless", &Dicom::new(1, 1, 1, 2).without(0x0008_0018)),
        good.clone(),
        good,
    ];
    let report = go(&request(&sources, s.out())).unwrap();
    assert_eq!(report.files, 1);
    let expected = [
        LeftOut::NotReadable,
        LeftOut::Io(io::ErrorKind::NotFound),
        LeftOut::NotReadable,
        LeftOut::NotReadable,
        LeftOut::Dicomdir,
        LeftOut::NoIdentity,
        LeftOut::Duplicate,
    ];
    assert_eq!(reasons(&report), expected);

    let s = Setup::new();
    for sources in [&sources[1..5], &[]] {
        let failed = go(&request(sources, s.out()));
        assert!(matches!(failed, Err(Error::NothingToExport(_))));
        s.assert_clean();
    }
}

/// Such files are read by the library, but on a medium they would be useless.
#[test]
fn headers_are_repaired() {
    let s = Setup::new();
    let whole = Dicom::new(1, 1, 1, 1);
    let without_preamble = whole.bytes()[132..].to_vec();
    let body_only = Dicom::new(1, 1, 1, 2).body(IMPLICIT);
    let mut other_uid = Dicom::new(1, 1, 1, 3).bytes();
    let at = other_uid
        .windows(9)
        .position(|w| w == b"1.9.1.1.1")
        .unwrap();
    other_uid[at] = b'2';
    let paths = [
        write(s.source.path(), "1", &without_preamble),
        write(s.source.path(), "2", &body_only),
        write(s.source.path(), "3", &other_uid),
    ];
    let report = go(&request(&paths, s.out())).unwrap();
    assert_eq!(report.files, 3);
    let notes: Vec<_> = report.notes.iter().map(|(_, n)| *n).collect();
    assert_eq!(notes, [Note::NewHeader; 3]);
    for (path, source) in open(&s.out()).found().iter().zip(&paths) {
        let bytes = std::fs::read(path).unwrap();
        assert_eq!(&bytes[128..132], b"DICM");
        let head = wire::head(io::Cursor::new(&bytes), bytes.len() as u64).unwrap();
        let (new, old) = (
            DicomFile::open(path).unwrap(),
            DicomFile::open(source).unwrap(),
        );
        assert_eq!(head.instance, new.metadata().sop_instance_uid);
        assert_eq!(head.class.as_deref(), Some(CT));
        assert_eq!(new.data_set(), old.data_set());
        let pixels = |f: &DicomFile| f.decode_stored(0).unwrap().data;
        assert_eq!(pixels(&new), pixels(&old));
    }
}

#[test]
fn profiles() {
    let s = Setup::new();
    let d = |n| Dicom::new(1, 1, 1, n);
    let file = |name: &str, d: &Dicom, syntax| write(s.source.path(), name, &d.encoded(syntax));
    let private = d(2)
        .set(0x0009_0010, "LO", "CREATOR")
        .raw(0x0009_1001, "UN", &[1, 2, 3, 4]);
    let paths = [
        file("explicit", &d(1), EXPLICIT),
        file("implicit", &private, IMPLICIT),
        file("deflated", &d(3), DEFLATED),
        file("rle", &d(4), RLE),
        file("big", &d(5), BIG),
        file("jpeg", &d(6), "1.2.840.10008.1.2.4.70"),
        file("video", &d(7), H264),
    ];
    let mut request = request(&paths, s.out());
    let report = go(&request).unwrap();
    assert_eq!((report.files, report.left_out.len()), (7, 0));
    let beyond: Vec<_> = report.beyond_profiles.keys().map(String::as_str).collect();
    assert_eq!(beyond, [IMPLICIT, DEFLATED, BIG, H264, RLE]);
    assert!(report.notes.is_empty());

    request.profile = MediaProfile::GeneralPurposeCd;
    request.target = s.target.path().join("cd");
    let report = go(&request).unwrap();
    assert!(report.beyond_profiles.is_empty());
    let not = LeftOut::NotConvertible;
    assert_eq!(reasons(&report), [not.clone(), not, LeftOut::Video]);
    let converted: Vec<_> = report.notes.iter().map(|(p, n)| (p, *n)).collect();
    let expected: Vec<_> = paths[1..4].iter().map(|p| (p, Note::Converted)).collect();
    assert_eq!(converted, expected);
    let read = open(&request.target);
    assert!(read.files().all(|f| f.transfer_syntax_uid == EXPLICIT));
    for (n, path) in read.found().iter().enumerate() {
        let (new, old) = (
            DicomFile::open(path).unwrap(),
            DicomFile::open(&paths[n]).unwrap(),
        );
        assert_eq!(new.metadata().transfer_syntax_uid, EXPLICIT);
        // Byte for byte what the generator writes in that transfer syntax.
        let own = if n == 1 {
            private.clone()
        } else {
            d(n as u32 + 1)
        };
        let bytes = std::fs::read(path).unwrap();
        assert!(bytes.ends_with(&own.body(EXPLICIT)), "{n}");
        assert_eq!(
            new.decode_stored(0).unwrap().data,
            old.decode_stored(0).unwrap().data
        );
    }

    request.profile = MediaProfile::GeneralPurposeJpeg;
    request.forbidden = Forbidden::LeaveOut;
    request.target = s.target.path().join("jpeg");
    let report = go(&request).unwrap();
    assert_eq!(report.files, 2);
    assert_eq!(reasons(&report), vec![LeftOut::TransferSyntax; 5]);
}

/// Sequences, unknown elements and the sign of a value in Implicit VR.
#[test]
fn implicit_values_get_their_vr() {
    fn element(tag: u32, value: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend(((tag >> 16) as u16).to_le_bytes());
        out.extend((tag as u16).to_le_bytes());
        out.extend((value.len() as u32).to_le_bytes());
        out.extend(value);
        out
    }
    let item = element(0xFFFE_E000, &element(0x0008_1150, b"1.2\0"));
    let set = [
        element(0x0008_0000, &[1, 0, 0, 0]),
        element(0x0008_0016, b"1.2.840.10008.5.1.4.1.1.66\0\0"),
        element(0x0008_0018, b"1.2.3\0"),
        element(0x0008_1140, &item),
        element(0x0009_0010, b"ME"),
        element(0x0009_1001, &[7, 7]),
        element(0x0028_0103, &[1, 0]),
        element(0x0028_0106, &[0xFE, 0xFF]),
    ]
    .concat();
    let bytes = [wire::new_head("1.2.3", "1.2.3", IMPLICIT), set.clone()].concat();
    let file = DicomFile::from_bytes(bytes).unwrap();
    let out = convert::to_explicit(&set, &file).unwrap();
    let mut expected = Vec::new();
    let mut put = |tag, vr: &[u8; 2], value: &[u8]| wire::put(&mut expected, tag, *vr, value);
    put(Tag(8, 0x16), b"UI", b"1.2.840.10008.5.1.4.1.1.66\0\0");
    put(Tag(8, 0x18), b"UI", b"1.2.3\0");
    wire::put_header(&mut expected, Tag(8, 0x1140), *b"SQ", u32::MAX);
    expected.extend([0xFE, 0xFF, 0x00, 0xE0, 0xFF, 0xFF, 0xFF, 0xFF]);
    let mut put = |tag, vr: &[u8; 2], value: &[u8]| wire::put(&mut expected, tag, *vr, value);
    put(Tag(8, 0x1150), b"UI", b"1.2\0");
    expected.extend([0xFE, 0xFF, 0x0D, 0xE0, 0, 0, 0, 0]);
    expected.extend([0xFE, 0xFF, 0xDD, 0xE0, 0, 0, 0, 0]);
    let mut put = |tag, vr: &[u8; 2], value: &[u8]| wire::put(&mut expected, tag, *vr, value);
    put(Tag(9, 0x10), b"LO", b"ME");
    put(Tag(9, 0x1001), b"UN", &[7, 7]);
    put(Tag(0x28, 0x103), b"US", &[1, 0]);
    put(Tag(0x28, 0x106), b"SS", &[0xFE, 0xFF]);
    assert_eq!(out, expected);
}

fn small(s: &Setup) -> Vec<PathBuf> {
    vec![
        s.add("1", &Dicom::new(1, 1, 1, 1)),
        s.add("2", &Dicom::new(1, 1, 1, 2)),
        s.add("3", &Dicom::new(2, 1, 1, 1)),
        s.add("4", &Dicom::new(1, 1, 1, 1)),
    ]
}

fn containers() -> [Container; 4] {
    [
        Container::Folder,
        Container::Iso,
        zip(None),
        zip(Some("geheim")),
    ]
}

#[test]
fn never_over_something_that_exists() {
    let s = Setup::new();
    let sources = small(&s);
    let folder = s.target.path().join("folder");
    std::fs::create_dir(&folder).unwrap();
    for container in containers() {
        for target in [s.target.path().join("KEEP.TXT"), folder.clone()] {
            let mut request = request(&sources, target);
            request.container = container.clone();
            assert!(matches!(go(&request), Err(Error::TargetExists)));
        }
        // It appears while the export runs.
        let mut request = request(&sources, s.target.path().join("late"));
        request.container = container;
        let late = request.target.clone();
        let failed = export(&request, None, &mut |_| {
            let _ = std::fs::write(&late, "someone else's");
            ControlFlow::Continue(())
        });
        assert!(matches!(failed, Err(Error::TargetExists)));
        assert_eq!(std::fs::read(&late).unwrap(), b"someone else's");
        std::fs::remove_file(late).unwrap();
    }
    assert_eq!(folder.read_dir().unwrap().count(), 0);
    std::fs::remove_dir(folder).unwrap();
    s.assert_clean();
    for target in ["", "/", "no/such/folder/out"] {
        let failed = go(&request(&sources, target.into()));
        assert!(matches!(failed, Err(Error::BadTarget)), "{target:?}");
    }
}

#[test]
fn cancel_at_each_step() {
    let s = Setup::new();
    let sources = small(&s);
    let before = contents(&sources);
    for container in containers() {
        let mut request = request(&sources, s.out());
        request.container = container;
        let mut stages = Vec::new();
        let mut steps = 0;
        loop {
            let mut count = 0;
            let result = export(&request, None, &mut |p| {
                stages.push(p.stage);
                count += 1;
                match count > steps {
                    true => ControlFlow::Break(()),
                    false => ControlFlow::Continue(()),
                }
            });
            match result {
                Err(Error::Cancelled) => s.assert_clean(),
                Ok(_) => break,
                Err(e) => panic!("{e}"),
            }
            steps += 1;
        }
        assert!(steps > 15, "{steps}");
        assert!(stages.contains(&Stage::Preparing) && stages.contains(&Stage::Copying));
        let packs = !matches!(request.container, Container::Folder);
        assert_eq!(stages.contains(&Stage::Packing), packs);
        assert_eq!(stages.contains(&Stage::Checking), packs);
        match packs {
            true => std::fs::remove_file(s.out()).unwrap(),
            false => std::fs::remove_dir_all(s.out()).unwrap(),
        }
    }
    assert!(before == contents(&sources));
}

/// A disk with little space, that may also give back other data.
struct SmallDisk {
    says: u64,
    left: Rc<Cell<usize>>,
    /// Number of the written byte that is changed.
    spoils: Option<usize>,
}

struct SmallFile {
    out: Box<dyn Output>,
    left: Rc<Cell<usize>>,
    spoils: Option<usize>,
}

impl Write for SmallFile {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let left = self.left.get();
        if left == 0 && !bytes.is_empty() {
            return Err(io::ErrorKind::StorageFull.into());
        }
        let mut part = bytes[..bytes.len().min(left)].to_vec();
        if let Some(at) = self.spoils.and_then(|s| s.checked_sub(usize::MAX - left))
            && let Some(byte) = part.get_mut(at)
        {
            *byte ^= 1;
        }
        self.out.write_all(&part)?;
        self.left.set(left - part.len());
        Ok(part.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.out.flush()
    }
}

impl Seek for SmallFile {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        self.out.seek(to)
    }
}

impl Output for SmallFile {
    fn sync(&mut self) -> io::Result<()> {
        self.out.sync()
    }
}

impl Disk for SmallDisk {
    fn available(&self, _: &Path) -> io::Result<u64> {
        Ok(self.says)
    }

    fn create(&self, path: &Path) -> io::Result<Box<dyn Output>> {
        Ok(Box::new(SmallFile {
            out: RealDisk.create(path)?,
            left: self.left.clone(),
            spoils: self.spoils,
        }))
    }
}

#[test]
fn full_and_broken_disks() {
    let s = Setup::new();
    let sources = small(&s);
    for container in containers() {
        let mut request = request(&sources, s.out());
        request.container = container;
        let run = |says, left, spoils| {
            let left = Rc::new(Cell::new(left));
            let disk = SmallDisk {
                says,
                left: left.clone(),
                spoils,
            };
            let mut called = false;
            let out = export_with(&disk, &request, None, None, &mut |p| {
                called |= p.stage != Stage::Preparing;
                ControlFlow::Continue(())
            });
            (out, called, left.get())
        };
        // Refused before anything is written.
        let (failed, called, _) = run(1000, usize::MAX, None);
        assert!(matches!(
            failed,
            Err(Error::DiskFull {
                available: 1000,
                ..
            })
        ));
        assert!(!called);
        s.assert_clean();
        // Full on the way, at every kilobyte. The size varies a little with the
        // new UID of the DICOMDIR.
        let remove = || match s.out().is_dir() {
            true => std::fs::remove_dir_all(s.out()).unwrap(),
            false => std::fs::remove_file(s.out()).unwrap(),
        };
        let (done, _, left) = run(u64::MAX, usize::MAX, None);
        done.unwrap();
        remove();
        let needed = usize::MAX - left;
        for limit in (0..needed - 500).step_by(1000) {
            let (failed, ..) = run(u64::MAX, limit, None);
            let full = io::ErrorKind::StorageFull;
            assert!(
                matches!(failed, Err(Error::Io { kind, .. }) if kind == full),
                "{limit} of {needed}: {failed:?}"
            );
            s.assert_clean();
        }
        run(u64::MAX, needed + 500, None).0.unwrap();
        remove();
        // One wrong bit in a copy.
        for at in [0, 200, 900, 1500] {
            let (failed, ..) = run(u64::MAX, usize::MAX, Some(at));
            assert!(matches!(failed, Err(Error::Damaged)), "{at}");
            s.assert_clean();
        }
    }
}

#[test]
fn de_identified() {
    let s = Setup::new();
    let d = |n| {
        Dicom::new(1, 1, 1, n)
            .set(0x0010_0010, "PN", "Geheimrat^Karla")
            .set(0x0010_0020, "LO", "GEHEIM-77")
            .set(0x0008_0080, "LO", "Klinik Geheim")
    };
    let sources = [
        s.add("Geheimrat-1", &d(1)),
        s.add("Geheimrat-2", &d(2).set(0x0028_0301, "CS", "YES")),
        s.add("Geheimrat-3", &d(3).object(SR, "SR")),
    ];
    for container in containers() {
        let mut request = request(&sources, s.out());
        request.container = container;
        request.profile = MediaProfile::GeneralPurposeCd;
        let mut session = Session::new(Profile::default());
        let mut go_on = |_| ControlFlow::Continue(());
        let report = export(&request, Some(&mut session), &mut go_on).unwrap();
        assert_eq!((report.files, report.studies), (2, 1));
        assert!(matches!(reasons(&report)[..], [LeftOut::Deidentify(_)]));
        let burnt = Note::Warning(viewer_deid::Warning::BurnedInAnnotation);
        assert!(report.notes.contains(&(sources[1].clone(), burnt)));
        // The message for the log does not name the sources either.
        assert!(!format!("{report:?} {request:?}").contains("eheim"));
        let whole = match s.out().is_dir() {
            true => {
                let read = open(&s.out());
                assert_ne!(read.patients[0].id, "GEHEIM-77");
                assert!(!read.patients[0].studies[0].uid.starts_with("1.9."));
                let names = listing(&s.out());
                let bytes = names
                    .iter()
                    .map(|n| std::fs::read(s.out().join(n)).unwrap());
                let bytes = bytes.collect::<Vec<_>>().concat();
                std::fs::remove_dir_all(s.out()).unwrap();
                bytes
            }
            false => {
                let bytes = std::fs::read(s.out()).unwrap();
                std::fs::remove_file(s.out()).unwrap();
                bytes
            }
        };
        let lower = whole.to_ascii_lowercase();
        for word in ["geheim", "karla", "klinik"] {
            let found = lower.windows(word.len()).any(|w| w == word.as_bytes());
            assert!(!found, "{word}");
        }
    }
}

#[test]
fn files_that_are_made_for_the_copies() {
    let s = Setup::new();
    let d = |n| Dicom::new(1, 1, 1, n).set(0x0010_0010, "PN", "Geheimrat^Karla");
    let sources = [
        s.add("1", &d(1)),
        s.add("2", &d(2).object(SR, "SR")),
        s.add("3", &d(3)),
    ];
    let request = Request {
        added: 5000,
        container: Container::Iso,
        ..request(&sources, s.out())
    };
    let room = |added| {
        let request = Request {
            added,
            ..request.clone()
        };
        let room = space(&request, &mut |_| ControlFlow::Continue(()));
        room.unwrap().needed
    };
    assert_eq!(room(5000) - room(0), 10_000);
    let made = std::fs::read(s.add("made", &Dicom::new(1, 1, 1, 9))).unwrap();
    let mut copied = Vec::new();
    let mut add = |session: &mut Session, sources: &[&Path]| {
        copied = sources.iter().map(|p| p.to_path_buf()).collect();
        assert_ne!(session.uid("1.2.3").unwrap(), "1.2.3");
        let file = |source: &str, bytes: &[u8]| Added {
            source: source.into(),
            bytes: bytes.to_vec(),
        };
        vec![file("new", &made), file("again", &made), file("bad", b"no")]
    };
    let mut session = Session::new(Profile::default());
    let mut go_on = |_| ControlFlow::Continue(());
    let report = export_and_add(&request, &mut session, &mut add, &mut go_on).unwrap();
    assert_eq!(copied, [sources[0].clone(), sources[2].clone()]);
    assert_eq!(report.files, 3);
    let left: Vec<_> = report.left_out.iter().map(|l| l.0.clone()).collect();
    assert_eq!(left, [sources[1].clone(), "again".into(), "bad".into()]);
    assert_eq!(report.left_out[1].1, LeftOut::Duplicate);
}

#[test]
fn passwords() {
    let s = Setup::new();
    let sources = small(&s);
    let mut request = request(&sources, s.out());
    request.container = zip(Some(""));
    assert!(matches!(go(&request), Err(Error::EmptyPassword)));
    s.assert_clean();
    request.container = zip(Some("geheim"));
    assert_eq!(format!("{:?}", request.container), "Zip with a password");
    go(&request).unwrap();
    let file = || std::fs::File::open(s.out()).unwrap();
    let mut archive = ::zip::ZipArchive::new(file()).unwrap();
    assert_eq!(archive.len(), 5);
    for i in 0..archive.len() {
        assert!(archive.by_index(i).is_err());
        assert!(archive.by_index_decrypt(i, b"falsch").is_err());
        let entry = archive.by_index_decrypt(i, b"geheim").unwrap();
        assert!(entry.encrypted());
    }
    let whole = std::fs::read(s.out()).unwrap();
    assert!(!whole.windows(7).any(|w| w == b"Patient"));
}

/// `tar` of macOS and Windows is libarchive, which reads ISO 9660 and zip.
#[cfg(any(target_os = "macos", windows))]
#[test]
fn a_second_program_reads_the_containers() {
    let tar = match std::env::var_os("SystemRoot") {
        Some(root) if cfg!(windows) => Path::new(&root).join("System32").join("tar.exe"),
        _ => "/usr/bin/tar".into(),
    };
    let s = Setup::new();
    // More files than one sector of a folder has room for.
    let mut sources: Vec<_> = (1..=120)
        .map(|n| s.add(&n.to_string(), &Dicom::new(1, 1, 1, n)))
        .collect();
    sources.extend((2..=60).map(|p| s.add(&format!("p{p}"), &Dicom::new(p, 1, 1, 1))));
    let wanted = contents(&sources);
    for container in [Container::Iso, zip(None)] {
        let mut request = request(&sources, s.out());
        request.container = container;
        go(&request).unwrap();
        let into = tempdir().unwrap();
        let done = std::process::Command::new(&tar)
            .arg("-xf")
            .arg(s.out())
            .arg("-C")
            .arg(into.path())
            .output()
            .unwrap();
        assert!(done.status.success(), "{:?}", done);
        std::fs::remove_file(s.out()).unwrap();
        let read = open(into.path());
        assert!(read.problems.is_empty() && read.unlisted.is_empty());
        assert_eq!(read.not_found(), 0);
        assert!(contents(&read.found()) == wanted);
        let text = std::fs::read_to_string(into.path().join("README.TXT")).unwrap();
        assert!(text.contains("Patients: 60\r\n") && text.is_ascii());
    }
}

// ------------------------------------------------------------- reading

/// Two patients with a study and series each, and two images in the first.
fn medium() -> (Setup, PathBuf) {
    let s = Setup::new();
    let sources = small(&s);
    go(&request(&sources, s.out())).unwrap();
    let out = s.out();
    (s, out)
}

fn with_dicomdir(folder: &Path, change: impl FnOnce(&mut Vec<u8>)) -> Dicomdir {
    let path = folder.join("DICOMDIR");
    let mut bytes = std::fs::read(&path).unwrap();
    change(&mut bytes);
    std::fs::write(&path, bytes).unwrap();
    open(folder)
}

/// Where the value of an element starts, for each time it occurs.
fn values(bytes: &[u8], element: u16) -> Vec<usize> {
    let [a, b] = element.to_le_bytes();
    let found = bytes.windows(4).enumerate();
    let found = found.filter(|(_, w)| **w == [4, 0, a, b]);
    found.map(|(at, _)| at + 8).collect()
}

fn set(bytes: &mut [u8], at: usize, value: u32) {
    bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
}

fn shape(d: &Dicomdir) -> Vec<Vec<usize>> {
    let studies = |p: &Patient| {
        let series = p.studies.iter().flat_map(|s| &s.series);
        series.map(|s| s.files.len()).collect()
    };
    d.patients.iter().map(studies).collect()
}

fn problems(d: &Dicomdir) -> HashMap<Problem, u64> {
    d.problems.iter().copied().collect()
}

#[test]
fn offsets_that_are_wrong() {
    // Of the first record, then patient 1, study, series, image, image, and
    // the same for patient 2.
    let (_s, folder) = medium();
    let good = std::fs::read(folder.join("DICOMDIR")).unwrap();
    let whole = [vec![2], vec![1]];
    assert_eq!(shape(&open(&folder)), whole);
    let next = values(&good, 0x1400);
    let lower = values(&good, 0x1420);
    let first = values(&good, 0x1200)[0];
    assert_eq!((next.len(), lower.len()), (9, 9));
    let run = |change: &dyn Fn(&mut Vec<u8>)| {
        with_dicomdir(&folder, |b| {
            b.clone_from(&good);
            change(b);
        })
    };
    // All of them, as from a writer that counts from somewhere else.
    let d = run(&|b| {
        for at in next.iter().chain(&lower).chain([&first]) {
            let value = u32::from_le_bytes(b[*at..at + 4].try_into().unwrap());
            if value != 0 {
                set(b, *at, value + 2);
            }
        }
    });
    assert_eq!(shape(&d), whole);
    assert_eq!(
        problems(&d),
        [(Problem::BadOffset, 1), (Problem::Unlinked, 9)].into()
    );
    assert_eq!(d.not_found(), 0);
    assert!(d.unlisted.is_empty());
    // One of them.
    let d = run(&|b| set(b, lower[2], 77));
    assert_eq!(shape(&d), whole);
    assert_eq!(
        problems(&d),
        [(Problem::BadOffset, 1), (Problem::Unlinked, 2)].into()
    );
    // Loops: to itself, back to the start, and the root down to itself.
    let root = u32::from_le_bytes(good[first..first + 4].try_into().unwrap());
    for at in [next[4], next[8], lower[4], lower[3], next[0]] {
        let d = run(&|b| set(b, at, root));
        assert_eq!(d.files().count(), 3);
        assert!(problems(&d)[&Problem::Loop] >= 1);
    }
    // No offsets at all.
    let d = run(&|b| {
        for at in next.iter().chain(&lower).chain([&first]) {
            set(b, *at, 0);
        }
    });
    assert_eq!(shape(&d), whole);
    // A study that was removed: its files are offered as not listed.
    let used = values(&good, 0x1410);
    let d = run(&|b| b[used[1]..used[1] + 2].fill(0));
    assert_eq!(shape(&d), [vec![], vec![1]]);
    assert_eq!(d.unlisted.len(), 2);
    // A length of the sequence that is too short or too long, and something
    // after the sequence.
    let sequence = values(&good, 0x1220)[0];
    for length in [0, 100, 1 << 30] {
        let d = run(&|b| set(b, sequence, length));
        assert_eq!(shape(&d), whole);
        assert!(d.problems.is_empty());
    }
    let d = run(&|b| b.extend(b"\xFC\xFF\xFC\xFFOB\0\0\x02\0\0\0\0\0"));
    assert_eq!(shape(&d), whole);
    assert!(d.problems.is_empty());
    // The last record claims more than there is.
    let last = good.windows(4).rposition(|w| w == [0xFE, 0xFF, 0, 0xE0]);
    let d = run(&|b| set(b, last.unwrap() + 4, 5000));
    assert_eq!(shape(&d), whole);
    assert_eq!(problems(&d), [(Problem::Damaged, 1)].into());
    // Cut off in the last record: after the name of its file, and before.
    let d = run(&|b| b.truncate(b.len() - 10));
    assert_eq!(shape(&d), whole);
    assert_eq!(problems(&d), [(Problem::Damaged, 1)].into());
    let d = run(&|b| b.truncate(last.unwrap() + 8 + 40));
    assert_eq!(shape(&d), [vec![2], vec![0]]);
    assert_eq!(d.unlisted.len(), 1);
    assert_eq!(problems(&d)[&Problem::Damaged], 1);
}

#[test]
fn files_that_are_missing_or_not_listed() {
    let (s, folder) = medium();
    let first = open(&folder).found()[0].clone();
    std::fs::remove_file(&first).unwrap();
    let more = Dicom::new(9, 1, 1, 1).write(&folder, "MORE/x.dcm");
    write(&folder, "MORE/notes.txt", b"nothing");
    let d = open(&folder);
    assert_eq!(d.not_found(), 1);
    assert_eq!(d.files().next().unwrap().location, Location::Missing);
    assert_eq!(d.unlisted, [more]);
    // Other ways to write the names, as discs show them.
    std::fs::rename(folder.join("DICOM"), folder.join("dicom_")).unwrap();
    std::fs::rename(folder.join("dicom_"), folder.join("dicom")).unwrap();
    let rest = d.found();
    let odd = ["i0000002.", "I0000001.;1"];
    for (path, odd) in rest.iter().zip(odd) {
        if cfg!(windows) {
            break; // Windows cannot make a name that ends with a dot.
        }
        std::fs::rename(path, path.with_file_name(odd)).unwrap();
    }
    let listed = std::fs::rename(folder.join("DICOMDIR"), folder.join("dicomdir;1"));
    listed.unwrap();
    let d = open(&folder);
    assert_eq!((d.not_found(), d.found().len()), (1, 2));
    assert_eq!(d.unlisted.len(), 1);
    drop(s);
}

/// The File ID of every image in turn is replaced by one that leads to a file
/// outside, which exists.
#[test]
fn paths_never_lead_outside() {
    let (s, folder) = medium();
    let secret = s.target.path().join("SECRET");
    std::fs::write(&secret, Dicom::new(8, 8, 8, 8).bytes()).unwrap();
    // Names of the same length take the place of the old ones.
    let old = b"DICOM\\P0000001\\S0000001\\R0000001\\I0000001";
    let good = std::fs::read(folder.join("DICOMDIR")).unwrap();
    let absolute = secret.to_str().unwrap().to_owned();
    let mut ids = vec![
        "..\\SECRET".to_owned(),
        "../SECRET".into(),
        "DICOM\\..\\..\\SECRET".into(),
        ".. \\SECRET".into(),
        "..\\out\\DICOM\\P0000001".into(),
        "C:\\WINDOWS\\WIN.INI".into(),
        "\\\\localhost\\c$\\x".into(),
        "NUL".into(),
        "DICOM\\COM1".into(),
        "file:///etc/passwd".into(),
    ];
    for id in std::mem::take(&mut ids).into_iter().chain([absolute]) {
        let d = with_dicomdir(&folder, |b| {
            let at = good.windows(old.len()).position(|w| w == old).unwrap();
            b.clone_from(&good);
            // Another length changes everything after it, so the record is
            // made longer or shorter, with the lengths around it.
            let mut new = id.clone().into_bytes();
            new.resize(new.len().next_multiple_of(2), b' ');
            let grows = new.len() as i64 - (old.len() as i64 + 1);
            b.splice(at..at + old.len() + 1, new.iter().copied());
            b[at - 2..at].copy_from_slice(&(new.len() as u16).to_le_bytes());
            let start = good[..at]
                .windows(4)
                .rposition(|w| w == [0xFE, 0xFF, 0, 0xE0]);
            let size = start.unwrap() + 4;
            let grow = |b: &mut Vec<u8>, at: usize| {
                let len = u32::from_le_bytes(b[at..at + 4].try_into().unwrap());
                set(b, at, (i64::from(len) + grows) as u32);
            };
            grow(b, size);
            grow(b, values(&good, 0x1220)[0]);
        });
        let first = d.files().next().unwrap();
        assert_eq!(first.location, Location::Unsafe, "{id}");
        let inside = |p: &PathBuf| p.starts_with(&folder);
        assert!(d.found().iter().all(inside) && d.unlisted.iter().all(inside));
        // Its real file is still offered.
        assert_eq!((d.found().len(), d.unlisted.len()), (2, 1), "{id}");
    }
}

#[cfg(unix)]
#[test]
fn links_are_not_followed() {
    use std::os::unix::fs::symlink;
    let (s, folder) = medium();
    let outside = s.target.path().join("outside");
    let image = open(&folder).found()[0].clone();
    // A file, and a folder on the way to one.
    std::fs::create_dir(&outside).unwrap();
    std::fs::rename(&image, outside.join("image")).unwrap();
    symlink(outside.join("image"), &image).unwrap();
    let patient = folder.join("DICOM/P0000002");
    std::fs::rename(&patient, outside.join("P")).unwrap();
    symlink(outside.join("P"), &patient).unwrap();
    symlink(&folder, folder.join("AGAIN")).unwrap();
    let d = open(&folder);
    assert_eq!((d.found().len(), d.not_found()), (1, 2));
    assert!(d.unlisted.is_empty());
    // The DICOMDIR itself.
    let real = outside.join("DICOMDIR");
    std::fs::rename(folder.join("DICOMDIR"), &real).unwrap();
    symlink(&real, folder.join("DICOMDIR")).unwrap();
    assert_eq!(Dicomdir::find(&folder), None);
    let link = Dicomdir::open(&folder.join("DICOMDIR"));
    assert!(matches!(link, Err(Error::NotADicomdir)));
}

#[cfg(windows)]
#[test]
fn junctions_are_not_followed() {
    let (s, folder) = medium();
    let patient = folder.join("DICOM").join("P0000002");
    let outside = s.target.path().join("outside");
    std::fs::rename(&patient, &outside).unwrap();
    let made = std::process::Command::new("cmd")
        .args(["/c", "mklink", "/J"])
        .arg(&patient)
        .arg(&outside)
        .output()
        .unwrap();
    assert!(made.status.success(), "{made:?}");
    let d = open(&folder);
    assert_eq!((d.found().len(), d.not_found()), (2, 1));
    assert!(d.unlisted.is_empty());
}

#[test]
fn other_files_are_no_dicomdir() {
    let s = Setup::new();
    for (name, bytes) in [
        ("image", Dicom::new(1, 1, 1, 1).bytes()),
        ("text", b"DICOMDIR".to_vec()),
        ("empty", Vec::new()),
    ] {
        let path = write(s.source.path(), name, &bytes);
        assert!(Dicomdir::open(&path).is_err(), "{name}");
    }
    assert!(Dicomdir::open(s.source.path()).is_err());
    assert_eq!(Dicomdir::find(s.source.path()), None);
}

/// As other writers make them: Implicit VR and items without a length.
#[test]
fn implicit_dicomdir_without_lengths() {
    let folder = tempdir().unwrap();
    let image = Dicom::new(1, 1, 1, 1).write(folder.path(), "img/a.dcm");
    fn element(tag: u32, value: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend(((tag >> 16) as u16).to_le_bytes());
        out.extend((tag as u16).to_le_bytes());
        out.extend((value.len() as u32).to_le_bytes());
        out.extend(value);
        out
    }
    let zero = &[0; 4];
    let mut set = [
        element(0x0004_1130, b""),
        element(0x0004_1200, zero),
        element(0x0004_1202, zero),
        element(0x0004_1212, &[0, 0]),
        [0x04, 0, 0x20, 0x12, 0xFF, 0xFF, 0xFF, 0xFF].to_vec(),
    ]
    .concat();
    let records = [
        ("PATIENT ", element(0x0010_0010, b"M\xFCller")),
        ("STUDY ", element(0x0008_0020, b"20200101")),
        ("SERIES", element(0x0008_0060, b"CT")),
        ("IMAGE ", element(0x0004_1500, b"IMG\\A.DCM ")),
    ];
    for (kind, rest) in records {
        set.extend([0xFE, 0xFF, 0x00, 0xE0, 0xFF, 0xFF, 0xFF, 0xFF]);
        set.extend(element(0x0004_1400, zero));
        set.extend(element(0x0004_1410, &[0xFF, 0xFF]));
        set.extend(element(0x0004_1420, zero));
        set.extend(element(0x0004_1430, kind.as_bytes()));
        if kind == "IMAGE " {
            set.extend(rest);
        } else {
            set.extend(element(0x0008_0005, b"ISO_IR 100"));
            set.extend(rest);
        }
        set.extend([0xFE, 0xFF, 0x0D, 0xE0, 0, 0, 0, 0]);
    }
    set.extend([0xFE, 0xFF, 0xDD, 0xE0, 0, 0, 0, 0]);
    let file = [wire::new_head(wire::DICOMDIR_CLASS, "1.2", IMPLICIT), set].concat();
    write(folder.path(), "DICOMDIR", &file);
    let d = open(folder.path());
    assert_eq!(d.found(), [image]);
    assert_eq!(d.patients[0].name, "Müller");
    assert_eq!(d.patients[0].studies[0].date, "20200101");
    assert_eq!(d.patients[0].studies[0].series[0].modality, "CT");
}

#[test]
fn the_room_is_known_before_an_export() {
    let s = Setup::new();
    let one = s.add("1", &Dicom::new(1, 1, 1, 1));
    let size = one.metadata().unwrap().len();
    let mut request = request(&[one], s.out());
    let mut on = |_: Progress| ControlFlow::Continue(());
    let folder = space(&request, &mut on).unwrap();
    assert_eq!(folder.sources, size);
    assert!(folder.needed > size && folder.free > 0);
    // The content is there twice for a while.
    request.container = Container::Iso;
    assert!(space(&request, &mut on).unwrap().needed >= folder.needed + size);
    let stopped = space(&request, &mut |_| ControlFlow::Break(()));
    assert!(matches!(stopped, Err(Error::Cancelled)));
    request.target = s.target.path().join("missing/out");
    assert!(matches!(space(&request, &mut on), Err(Error::BadTarget)));
    // Looking has made nothing.
    s.assert_clean();
}

#[test]
fn notes_and_formats_have_names() {
    let text = |tag| Note::Value(tag, Change::Replaced).to_string();
    assert!(text(tags::PATIENT_ID).starts_with("Patient ID has no valid value"));
    assert!(text(tags::STUDY_DATE).starts_with("Study Date "));
    assert!(text(Tag(0x0009, 0x1001)).starts_with("(0009,1001) "));
    assert!(syntax_name("1.2.840.10008.1.2.4.90").contains("2000"));
    assert_eq!(syntax_name("1.2.3"), "1.2.3");
}

/// A made-up value must not look like one of the file, also when the file
/// that has none is gone.
#[test]
fn what_we_made_up_is_not_read_back() {
    let s = Setup::new();
    let bare = Dicom::new(1, 1, 1, 1)
        .without(0x0008_0020)
        .without(0x0008_0060)
        .set(0x0010_0020, "LO", "")
        .set(0x0008_0022, "DA", "20200229");
    let full = Dicom::new(2, 1, 1, 1);
    // The second file of the study has the date.
    let later = [
        Dicom::new(3, 1, 1, 1).without(0x0008_0020),
        Dicom::new(3, 1, 1, 2),
    ];
    let paths = [
        s.add("a", &bare),
        s.add("b", &full),
        s.add("c", &later[0]),
        s.add("d", &later[1]),
    ];
    go(&request(&paths, s.out())).unwrap();
    let check = || {
        let read = open(&s.out());
        let [a, b, c] = &read.patients[..] else {
            panic!()
        };
        assert_eq!((&*a.id, &*a.studies[0].date), ("", ""));
        assert_eq!(a.studies[0].series[0].modality, "");
        assert!(!b.id.is_empty() && !b.studies[0].date.is_empty());
        assert_eq!(b.studies[0].date, c.studies[0].date);
    };
    check();
    std::fs::remove_dir_all(s.out().join("DICOM")).unwrap();
    check();
}

/// Another program wrote it, with a date that its file does not have.
#[test]
fn a_date_that_only_a_foreign_dicomdir_has_is_none() {
    let s = Setup::new();
    let dated = Dicom::new(1, 1, 1, 1);
    let path = s.add("a", &dated);
    go(&request(&[path], s.out())).unwrap();
    let dicomdir = s.out().join("DICOMDIR");
    let mut bytes = std::fs::read(&dicomdir).unwrap();
    let ours = b"2.25.240720250127255522268537640506315126939";
    let at = bytes.windows(ours.len()).position(|w| w == ours).unwrap();
    bytes[at + 5] = b'9';
    std::fs::write(&dicomdir, bytes).unwrap();
    let date = |s: &Setup| open(&s.out()).patients[0].studies[0].date.clone();
    assert!(!date(&s).is_empty());
    let file = open(&s.out()).found()[0].clone();
    std::fs::write(&file, dated.without(0x0008_0020).bytes()).unwrap();
    assert_eq!(date(&s), "");
}

#[test]
fn reading_can_be_stopped_at_any_point() {
    let s = Setup::new();
    let paths = [1, 2, 3].map(|i| s.add(&i.to_string(), &Dicom::new(1, 1, 1, i)));
    go(&request(&paths, s.out())).unwrap();
    let path = s.out().join("DICOMDIR");
    let mut asked = 0;
    let whole = Dicomdir::open_while(&path, &mut || {
        asked += 1;
        true
    });
    assert_eq!(whole.unwrap().found().len(), 3);
    assert!(asked > 10);
    for stop in 0..asked {
        let mut left = stop;
        let read = Dicomdir::open_while(&path, &mut || {
            left -= 1;
            left >= 0
        });
        assert!(matches!(read, Err(Error::Cancelled)), "{stop}");
    }
    // From the folder above.
    let above = s.out().parent().unwrap().to_owned();
    assert_eq!(Dicomdir::find_below(&above, &mut || true).unwrap(), [path]);
    assert!(Dicomdir::find_below(&above, &mut || false).is_none());
}
