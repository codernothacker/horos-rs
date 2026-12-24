//! PDFs in DICOM objects. Everything is made up.

mod common;

use std::slice::from_ref;

use common::{dicom, keep, study};
use viewer_dicom_core::DicomFile;
use viewer_report::*;
use viewer_roi_store::Software;

/// One page with a word on it.
fn pdf(word: &str) -> Vec<u8> {
    let drawn = format!("BT /F 24 Tf 40 80 Td ({word}) Tj ET");
    let objects = [
        "<</Type/Catalog/Pages 2 0 R>>".to_owned(),
        "<</Type/Pages/Kids[3 0 R]/Count 1>>".to_owned(),
        "<</Type/Page/Parent 2 0 R/MediaBox[0 0 300 150]/Contents 4 0 R/Resources<</Font<</F \
         <</Type/Font/Subtype/Type1/BaseFont/Helvetica>>>>>>>>"
            .to_owned(),
        format!("<</Length {}>>stream\n{drawn}\nendstream", drawn.len()),
    ];
    let mut out = "%PDF-1.4\n".to_owned();
    let mut places = String::new();
    for (i, object) in objects.iter().enumerate() {
        places += &format!("{:010} 00000 n \n", out.len());
        out += &format!("{} 0 obj{object}endobj\n", i + 1);
    }
    let start = out.len();
    out += &format!("xref\n0 5\n0000000000 65535 f \n{places}");
    out += &format!("trailer<</Size 5/Root 1 0 R>>\nstartxref\n{start}\n%%EOF");
    out.into_bytes()
}

fn software() -> Software {
    Software {
        name: "Viewer".into(),
        manufacturer: "Example\\ Maker".into(),
        version: "1".into(),
    }
}

fn source() -> Reference {
    Reference {
        sop_class_uid: "1.2.840.10008.5.1.4.1.1.7".into(),
        sop_instance_uid: "1.2.3".into(),
        series_instance_uid: "1.2.3.5".into(),
    }
}

fn make(
    image: &DicomFile,
    pdf: &[u8],
    before: &[Version],
) -> Result<(Reference, Vec<u8>), ObjectError> {
    finish(&NewReport {
        image,
        pdf,
        title: "Chest, first report",
        sources: &[source()],
        before,
        software: &software(),
        now: (Day::new(2026, 12, 24).unwrap(), [9, 5, 7]),
    })
}

fn version(bytes: &[u8]) -> Version {
    Version::of(&DicomFile::from_bytes(bytes).unwrap()).unwrap()
}

#[test]
fn the_same_pdf_comes_back() {
    let image = study();
    let mut long = pdf("Findings");
    // One of the two has an odd length.
    for _ in 0..2 {
        long.push(b'\n');
        let (object, bytes) = make(&image, &long, &[]).unwrap();
        let file = DicomFile::from_bytes(bytes.as_slice()).unwrap();
        assert!(pdf_of(&file).unwrap() == long);
        let (new, old) = (file.metadata(), image.metadata());
        assert_eq!(new.sop_class_uid.as_deref(), Some(ENCAPSULATED_PDF));
        assert_eq!(new.modality.as_deref(), Some("DOC"));
        assert_eq!(new.study_instance_uid, old.study_instance_uid);
        assert_eq!(new.patient_name, old.patient_name);
        assert_eq!(new.patient_id, old.patient_id);
        assert_eq!(new.study_date, old.study_date);
        let v = version(&bytes);
        assert_eq!(v.object, object);
        assert_eq!((v.number, v.ours, v.before.len()), (Some(1), true, 0));
        assert_eq!(v.title, "Chest, first report");
        assert_eq!(v.made, ["20261224", "090507"]);
        assert!(!format!("{v:?}").contains("Chest"));
        keep("report.pdf", &long);
        keep("report.dcm", &bytes);
    }
}

#[test]
fn a_later_version_names_the_ones_before() {
    let image = study();
    let first = version(&make(&image, &pdf("One"), &[]).unwrap().1);
    let second = version(&make(&image, &pdf("Two"), from_ref(&first)).unwrap().1);
    assert_ne!(
        first.object.sop_instance_uid,
        second.object.sop_instance_uid
    );
    assert_eq!(
        first.object.series_instance_uid,
        second.object.series_instance_uid
    );
    assert_eq!(second.before, from_ref(&first.object.sop_instance_uid));
    assert_eq!(second.number, Some(2));

    // Two people made a second version. The third settles it and names both.
    let other = version(&make(&image, &pdf("Zwei"), from_ref(&first)).unwrap().1);
    let bytes = make(&image, &pdf("Three"), &[second.clone(), other.clone()])
        .unwrap()
        .1;
    keep("version-3.dcm", &bytes);
    let third = version(&bytes);
    assert_eq!(third.number, Some(3));
    let names = [second, other].map(|v| v.object.sop_instance_uid);
    assert_eq!(third.before, names);

    // The series of another program is left alone.
    let mut foreign = first;
    foreign.ours = false;
    let next = version(&make(&image, &pdf("Four"), from_ref(&foreign)).unwrap().1);
    assert_ne!(
        next.object.series_instance_uid,
        foreign.object.series_instance_uid
    );
}

#[test]
fn what_is_no_report_is_refused() {
    let image = study();
    let good = pdf("x");
    for bad in [
        &b""[..],
        b"%PDF-1.4",
        b"PK\x03\x04 %%EOF",
        &good[..good.len() - 5],
    ] {
        assert_eq!(make(&image, bad, &[]).unwrap_err(), ObjectError::NotPdf);
    }
    let mut other = version(&make(&image, &good, &[]).unwrap().1);
    other.study_instance_uid = "1.2.9".into();
    let refused = make(&image, &good, from_ref(&other)).unwrap_err();
    assert_eq!(refused, ObjectError::OtherStudy);
    let without = dicom(&[(8, 0x18, "UI", b"1.2.3")]);
    assert_eq!(
        make(&without, &good, &[]).unwrap_err(),
        ObjectError::NoStudy
    );
    // An image is no version, and has no PDF.
    assert!(Version::of(&image).is_none() && pdf_of(&image).is_none());
}
