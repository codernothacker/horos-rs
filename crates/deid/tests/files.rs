//! Whole files on disk. The sources are encoded here by hand, without the code
//! under test.

use std::path::Path;

use viewer_deid::{Dates, Error, Profile, Session, Warning};
use viewer_dicom_core::DicomFile;

const CT: &str = "1.2.840.10008.5.1.4.1.1.2";

/// Explicit VR little endian element.
fn el(group: u16, element: u16, vr: &str, value: &[u8]) -> Vec<u8> {
    let mut value = value.to_vec();
    if value.len() % 2 == 1 {
        value.push(if vr == "UI" { 0 } else { b' ' });
    }
    let mut out = [group.to_le_bytes(), element.to_le_bytes()].concat();
    out.extend(vr.bytes());
    if matches!(vr, "OB" | "OW" | "SQ" | "UN" | "UT") {
        out.extend([0, 0]);
        out.extend((value.len() as u32).to_le_bytes());
    } else {
        out.extend((value.len() as u16).to_le_bytes());
    }
    out.extend(value);
    out
}

fn item(elements: &[Vec<u8>]) -> Vec<u8> {
    let body = elements.concat();
    let mut out = vec![0xFE, 0xFF, 0x00, 0xE0];
    out.extend((body.len() as u32).to_le_bytes());
    out.extend(body);
    out
}

struct Image<'a> {
    class: &'a str,
    uid: &'a str,
    refers_to: &'a str,
    patient: &'a str,
    date: &'a str,
    extra: Vec<Vec<u8>>,
}

fn image<'a>(uid: &'a str, refers_to: &'a str) -> Image<'a> {
    Image {
        class: CT,
        uid,
        refers_to,
        patient: "Secret77",
        date: "20240301",
        extra: Vec::new(),
    }
}

impl Image<'_> {
    fn bytes(self) -> Vec<u8> {
        let reference = item(&[
            el(8, 0x1150, "UI", CT.as_bytes()),
            el(8, 0x1155, "UI", self.refers_to.as_bytes()),
        ]);
        let mut set = vec![
            el(8, 0x16, "UI", self.class.as_bytes()),
            el(8, 0x18, "UI", self.uid.as_bytes()),
            el(8, 0x20, "DA", self.date.as_bytes()),
            el(
                8,
                0x2A,
                "DT",
                format!("{}1530.5+0100", self.date).as_bytes(),
            ),
            el(8, 0x60, "CS", b"CT"),
            el(
                8,
                0x1115,
                "SQ",
                &item(&[
                    el(8, 0x1199, "SQ", &reference),
                    el(0x20, 0xE, "UI", b"1.2.3.10"),
                ]),
            ),
            el(8, 0x1140, "SQ", &reference),
            el(0x10, 0x10, "PN", b"Hidden^Harry"),
            el(0x10, 0x20, "LO", self.patient.as_bytes()),
            el(0x20, 0xD, "UI", b"1.2.3.1"),
            el(0x20, 0xE, "UI", b"1.2.3.10"),
            el(0x20, 0x52, "UI", b"1.2.3.20"),
            el(0x28, 2, "US", &[1, 0]),
            el(0x28, 4, "CS", b"MONOCHROME2"),
            el(0x28, 0x10, "US", &[2, 0]),
            el(0x28, 0x11, "US", &[2, 0]),
            el(0x28, 0x100, "US", &[16, 0]),
            el(0x28, 0x101, "US", &[16, 0]),
            el(0x28, 0x102, "US", &[15, 0]),
            el(0x28, 0x103, "US", &[0, 0]),
            el(0x7FE0, 0x10, "OW", &[1, 2, 3, 4, 5, 6, 7, 8]),
        ];
        set.extend(self.extra);
        set.sort_by_key(|e| {
            (
                u16::from_le_bytes([e[0], e[1]]),
                u16::from_le_bytes([e[2], e[3]]),
            )
        });
        let mut out = vec![0; 128];
        out.extend(b"DICM");
        out.extend(el(2, 0x10, "UI", b"1.2.840.10008.1.2.1"));
        out.extend(set.concat());
        out
    }
}

/// Reads with the viewer's own reader, which shares no code with the writer.
struct Seen {
    study: String,
    series: String,
    instance: String,
    image_reference: String,
    series_reference: String,
    referenced_series: String,
    patient: String,
    date: Option<String>,
    date_time: String,
}

fn see(path: &Path) -> Seen {
    use viewer_deid::Tag;
    use viewer_dicom_core::dicom_object::InMemDicomObject;
    let file = DicomFile::open(path).unwrap();
    let m = file.metadata().clone();
    let set = file.data_set();
    let first = |o: &InMemDicomObject, t: Tag| o.element(t).unwrap().items().unwrap()[0].clone();
    let text = |o: &InMemDicomObject, t: Tag| o.element(t).unwrap().to_str().unwrap().into_owned();
    let instance = Tag(8, 0x1155);
    let series = first(set, Tag(8, 0x1115));
    Seen {
        study: m.study_instance_uid.unwrap(),
        series: m.series_instance_uid.unwrap(),
        instance: m.sop_instance_uid.unwrap(),
        image_reference: text(&first(set, Tag(8, 0x1140)), instance),
        series_reference: text(&first(&series, Tag(8, 0x1199)), instance),
        referenced_series: text(&series, Tag(0x20, 0xE)),
        patient: m.patient_id.unwrap(),
        date: m.study_date,
        date_time: text(set, Tag(8, 0x2A)),
    }
}

fn run(session: &mut Session, folder: &Path, name: &str, source: &[u8]) -> Seen {
    let (from, to) = (folder.join("source.dcm"), folder.join(name));
    std::fs::write(&from, source).unwrap();
    session.deidentify_file(&from, &to).unwrap();
    assert_eq!(std::fs::read(&from).unwrap(), source, "the source changed");
    see(&to)
}

#[test]
fn a_study_keeps_its_links() {
    let folder = tempfile::tempdir().unwrap();
    let names = ["1.2.3.101", "1.2.3.102", "1.2.3.103"];
    let mut runs = Vec::new();
    for round in 0..2 {
        let mut session = Session::new(Profile::default());
        let copies: Vec<Seen> = (0..3)
            .map(|i| {
                // Each file refers to the next one, so also to later files.
                let source = image(names[i], names[(i + 1) % 3]).bytes();
                run(
                    &mut session,
                    folder.path(),
                    &format!("{round}-{i}"),
                    &source,
                )
            })
            .collect();
        for (i, c) in copies.iter().enumerate() {
            let next = &copies[(i + 1) % 3];
            assert_eq!(c.image_reference, next.instance);
            assert_eq!(c.series_reference, next.instance);
            assert_eq!(c.referenced_series, c.series);
            assert_eq!((&c.study, &c.series), (&next.study, &next.series));
            assert_eq!(c.patient, next.patient);
            assert_ne!(c.instance, next.instance);
            assert!(c.instance.starts_with("2.25.") && c.instance.len() <= 64);
            assert_eq!(c.date, None);
        }
        runs.push(copies);
    }
    let (a, b) = (&runs[0][0], &runs[1][0]);
    assert_ne!(a.study, b.study);
    assert_ne!(a.series, b.series);
    assert_ne!(a.instance, b.instance);
    assert_ne!(a.patient, b.patient);
}

fn day(date: &str) -> i64 {
    // Days since a fixed date by counting, to check the calendar code.
    let n = |r: std::ops::Range<usize>| date[r].parse::<i64>().unwrap();
    let (year, month, day) = (n(0..4), n(4..6), n(6..8));
    let leap = |y: i64| y % 4 == 0 && y % 100 != 0 || y % 400 == 0;
    let years: i64 = (1900..year).map(|y| 365 + i64::from(leap(y))).sum();
    let lengths = [
        31,
        28 + i64::from(leap(year)),
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    years + lengths[..month as usize - 1].iter().sum::<i64>() + day
}

#[test]
fn dates_shift_by_one_offset_per_patient() {
    let folder = tempfile::tempdir().unwrap();
    let mut profile = Profile::default();
    profile.dates = Dates::Shift;
    let mut session = Session::new(profile.clone());
    let shift = |session: &mut Session, name: &str, patient: &str, date: &str| {
        let mut source = image("1.2.3.101", "1.2.3.102");
        (source.patient, source.date) = (patient, date);
        let seen = run(session, folder.path(), name, &source.bytes());
        let new = seen.date.unwrap();
        assert_eq!(seen.date_time, format!("{new}1530.5+0100"));
        day(date) - day(&new)
    };
    let first = shift(&mut session, "a", "One", "20240301");
    assert!((1..=3650).contains(&first));
    assert_eq!(shift(&mut session, "b", "One ", "19991231"), first);
    let others: Vec<_> = (0..4)
        .map(|i| shift(&mut session, &format!("c{i}"), &format!("P{i}"), "20240301"))
        .collect();
    assert!(others.iter().any(|o| *o != first));

    // A saved mapping gives the same offset later.
    let path = folder.path().join("mapping");
    session.save_mapping(&path).unwrap();
    assert!(matches!(
        session.save_mapping(&path),
        Err(Error::TargetExists)
    ));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, 0o600);
    }
    let mut later = Session::with_mapping(profile, &path).unwrap();
    assert_eq!(shift(&mut later, "d", "One", "20100101"), first);
    assert_eq!(
        see(&folder.path().join("d")).study,
        see(&folder.path().join("a")).study
    );
    let text = std::fs::read_to_string(&path).unwrap();
    std::fs::write(&path, text + "uid\tzz\t2.25.1\n").unwrap();
    assert!(matches!(
        Session::with_mapping(Profile::default(), &path),
        Err(Error::Mapping { .. })
    ));
}

fn of_class(class: &str) -> Image<'_> {
    Image {
        class,
        ..image("1.2.3.101", "1.2.3.102")
    }
}

#[test]
fn reports_and_documents_are_refused() {
    let with = |tag: Vec<u8>| {
        let mut i = image("1.2.3.101", "1.2.3.102");
        i.extra.push(tag);
        i
    };
    let refused = |i: Image| {
        Session::new(Profile::default())
            .deidentify_bytes(&i.bytes())
            .unwrap_err()
    };
    let sr = "1.2.840.10008.5.1.4.1.1.88.33";
    let pdf = "1.2.840.10008.5.1.4.1.1.104.1";
    assert!(matches!(refused(of_class(sr)), Error::StructuredReport));
    assert!(matches!(
        refused(of_class(pdf)),
        Error::EncapsulatedDocument
    ));
    assert!(matches!(
        refused(of_class("1.2.840.10008.1.3.10")),
        Error::Dicomdir
    ));
    let content = || {
        el(
            0x40,
            0xA730,
            "SQ",
            &item(&[el(0x40, 0xA160, "UT", b"Harry fell")]),
        )
    };
    let document = || {
        [
            el(0x42, 0x11, "OB", b"%PDF Harry"),
            el(0x42, 0x12, "LO", b"application/pdf"),
        ]
        .concat()
    };
    assert!(matches!(refused(with(content())), Error::StructuredReport));
    assert!(matches!(
        refused(with(document())),
        Error::EncapsulatedDocument
    ));

    let mut profile = Profile::default();
    profile.allow_structured_reports = true;
    profile.allow_encapsulated_documents = true;
    for (source, warning) in [
        (with(content()), Warning::StructuredReport),
        (with(document()), Warning::EncapsulatedDocument),
    ] {
        let (copy, report) = Session::new(profile.clone())
            .deidentify_bytes(&source.bytes())
            .unwrap();
        assert_eq!(report.warnings, [warning]);
        assert!(!copy.windows(5).any(|w| w == b"Harry"));
        let pdf = copy.windows(8).any(|w| w == b"%PDF-1.4");
        assert_eq!(pdf, warning == Warning::EncapsulatedDocument);
    }
}

/// The same file with another transfer syntax.
fn as_video(bytes: &[u8]) -> Vec<u8> {
    let old = el(2, 0x10, "UI", b"1.2.840.10008.1.2.1");
    let new = el(2, 0x10, "UI", b"1.2.840.10008.1.2.4.102");
    let at = bytes.windows(old.len()).position(|w| w == old).unwrap();
    [&bytes[..at], &new, &bytes[at + old.len()..]].concat()
}

#[test]
fn videos_only_when_the_user_wants_them() {
    let source = as_video(&image("1.2.3.101", "1.2.3.102").bytes());
    let refused = Session::new(Profile::default()).deidentify_bytes(&source);
    let refused = refused.unwrap_err();
    assert!(matches!(refused, Error::Video));
    assert!(refused.to_string().contains("cannot be found"));

    let mut profile = Profile::default();
    profile.allow_videos = true;
    let (copy, report) = Session::new(profile).deidentify_bytes(&source).unwrap();
    assert_eq!(report.warnings, [Warning::Video]);
    assert!(report.warnings[0].to_string().contains("play all of it"));
    assert!(!copy.windows(5).any(|w| w == b"Harry"));
}

#[test]
fn warns_about_text_in_the_image() {
    let warnings = |change: &dyn Fn(&mut Image)| {
        let mut i = image("1.2.3.101", "1.2.3.102");
        change(&mut i);
        let mut session = Session::new(Profile::default());
        session.deidentify_bytes(&i.bytes()).unwrap().1.warnings
    };
    assert_eq!(warnings(&|_| ()), []);
    assert_eq!(
        warnings(&|i| i.extra.push(el(0x28, 0x301, "CS", b"YES"))),
        [Warning::BurnedInAnnotation]
    );
    assert_eq!(
        warnings(&|i| i.class = "1.2.840.10008.5.1.4.1.1.7"),
        [Warning::SecondaryCapture]
    );
    assert_eq!(
        warnings(&|i| i.class = "1.2.840.10008.5.1.4.1.1.3.1"),
        [Warning::Ultrasound]
    );
    // Overlay in bit 12 of the pixel data.
    assert_eq!(
        warnings(&|i| i.extra.push(el(0x6000, 0x102, "US", &[12, 0]))),
        [Warning::OverlayInPixelData]
    );
}

#[test]
fn failures_leave_no_file_and_name_nobody() {
    let folder = tempfile::tempdir().unwrap();
    let mut session = Session::new(Profile::default());
    let source = folder.path().join("Hidden_Harry.dcm");
    let target = folder.path().join("copy.dcm");
    let quiet = |e: Error| {
        for text in [e.to_string(), format!("{e:?}")] {
            assert!(
                !text.contains("Harry") && !text.contains("Secret"),
                "{text}"
            );
        }
    };
    quiet(session.deidentify_file(&source, &target).unwrap_err());

    let good = image("1.2.3.101", "1.2.3.102").bytes();
    // Cut inside the pixel data.
    std::fs::write(&source, &good[..good.len() - 3]).unwrap();
    quiet(session.deidentify_file(&source, &target).unwrap_err());
    assert!(!target.exists());

    std::fs::write(&source, &good).unwrap();
    // Never over an existing file, so never over the source.
    let same = session.deidentify_file(&source, &source).unwrap_err();
    assert!(matches!(same, Error::TargetExists));
    assert_eq!(std::fs::read(&source).unwrap(), good);
    // A folder that does not exist, and a file in place of a folder.
    for bad in [folder.path().join("no/Harry"), source.join("Harry")] {
        quiet(session.deidentify_file(&source, &bad).unwrap_err());
    }
    assert_eq!(folder.path().read_dir().unwrap().count(), 1);
    assert!(!format!("{session:?}").contains("Secret"));
}

/// Windows ignores the read-only flag of folders.
#[cfg(unix)]
#[test]
fn read_only_folder_stays_empty() {
    use std::os::unix::fs::PermissionsExt;
    let folder = tempfile::tempdir().unwrap();
    let locked = folder.path().join("locked");
    std::fs::create_dir(&locked).unwrap();
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o555)).unwrap();
    let source = folder.path().join("source");
    std::fs::write(&source, image("1.2.3.101", "1.2.3.102").bytes()).unwrap();
    let result = Session::new(Profile::default()).deidentify_file(&source, &locked.join("copy"));
    if locked.join("probe").metadata().is_err() && std::fs::write(locked.join("probe"), "").is_ok()
    {
        println!("SKIPPED: running as root, which ignores permissions");
        return;
    }
    assert!(matches!(result, Err(Error::Io { .. })));
    assert_eq!(locked.read_dir().unwrap().count(), 0);
}

#[test]
fn a_new_name_is_used_and_must_not_tell_who_it_is() {
    use viewer_deid::NewPatient;
    let folder = tempfile::tempdir().unwrap();
    let source = folder.path().join("source");
    std::fs::write(&source, image("1.2.3.101", "1.2.3.102").bytes()).unwrap();
    let mut session = Session::new(Profile::default());
    let mut copy = |to: &str, name: &str, id: &str| {
        let new = NewPatient::new(name, id).unwrap();
        session.deidentify_file_as(&source, &folder.path().join(to), Some(&new))
    };
    copy("a", "Größe^Zwölf", "Case 12").unwrap();
    let seen = DicomFile::open(folder.path().join("a")).unwrap();
    assert_eq!(seen.metadata().patient_id.as_deref(), Some("Case 12"));
    assert_eq!(seen.metadata().patient_name.as_deref(), Some("Größe^Zwölf"));
    for (name, id) in [
        ("Case", "secret77"),
        ("Case", "X-Secret77-1"),
        ("Harry", "Case 1"),
        ("Hidden, H.", "Case 1"),
    ] {
        assert!(
            matches!(copy("b", name, id), Err(Error::NewNameTells)),
            "{name} {id}"
        );
        assert!(!folder.path().join("b").exists());
    }
    // Later copies with the saved link are of the same patient.
    let link = folder.path().join("link");
    session.save_mapping(&link).unwrap();
    let mut later = Session::with_mapping(Profile::default(), &link).unwrap();
    later
        .deidentify_file(&source, &folder.path().join("c"))
        .unwrap();
    let (a, c) = (see(&folder.path().join("a")), see(&folder.path().join("c")));
    assert_eq!((a.patient, a.study), (c.patient, c.study));
    for (name, id) in [
        ("x", ""),
        ("x", "a\\b"),
        ("a=b", "x"),
        ("x", "é"),
        ("x", &"1".repeat(65)),
    ] {
        assert!(NewPatient::new(name, id).is_err());
    }
}
