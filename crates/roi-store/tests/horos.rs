//! Files of Horos. The archives are the emulated ones of `viewer-roi` and the DICOM file
//! around them is made here after `SRAnnotation.mm`: neither was written by Horos.
//! For files of Horos itself see `horos_session.rs`.

mod common;

use common::*;
use dicom_core::{PrimitiveValue, Tag, VR};
use dicom_dictionary_std::tags;
use dicom_object::{FileMetaTableBuilder, InMemDicomObject};
use viewer_dicom_core::DicomFile;
use viewer_roi::horos::{ConvertError, ImportError, Kind};
use viewer_roi::{Point, Shape};
use viewer_roi_store::{Fidelity, Origin, Problem, ReadError, Report, RoiError, read};

const BASIC_TEXT_SR: &str = "1.2.840.10008.5.1.4.1.1.88.11";

macro_rules! archive {
    ($name:literal) => {
        include_bytes!(concat!("../../roi/tests/fixtures/", $name)).to_vec()
    };
}

fn concept(value: &str, meaning: &str) -> InMemDicomObject {
    let mut code = InMemDicomObject::new_empty();
    put(&mut code, tags::CODE_VALUE, VR::SH, value);
    put(&mut code, tags::CODING_SCHEME_DESIGNATOR, VR::SH, "99HUG");
    put(&mut code, tags::CODE_MEANING, VR::LO, meaning);
    code
}

fn file(archive: Vec<u8>, tag: Tag, frame: &str) -> Vec<u8> {
    let mut o = InMemDicomObject::new_empty();
    put(&mut o, tags::SOP_CLASS_UID, VR::UI, BASIC_TEXT_SR);
    put(&mut o, tags::SOP_INSTANCE_UID, VR::UI, "2.25.5");
    put(&mut o, tags::MODALITY, VR::CS, "SR");
    put(&mut o, tags::MANUFACTURER, VR::LO, "Horos");
    put(&mut o, tags::SERIES_DESCRIPTION, VR::LO, "OsiriX ROI SR");
    put(&mut o, tags::STUDY_INSTANCE_UID, VR::UI, STUDY);
    put(&mut o, tags::SERIES_INSTANCE_UID, VR::UI, "2.25.4");
    put(&mut o, tags::SERIES_NUMBER, VR::IS, "5002");
    put(&mut o, tags::INSTANCE_NUMBER, VR::IS, frame);
    put(&mut o, tags::VALUE_TYPE, VR::CS, "CONTAINER");
    let title = concept("1", "ROI Annotations");
    put_items(&mut o, tags::CONCEPT_NAME_CODE_SEQUENCE, vec![title]);
    let mut target = InMemDicomObject::new_empty();
    put(&mut target, tags::REFERENCED_SOP_CLASS_UID, VR::UI, CT);
    put(
        &mut target,
        tags::REFERENCED_SOP_INSTANCE_UID,
        VR::UI,
        "2.25.77.3",
    );
    put(&mut target, tags::REFERENCED_FRAME_NUMBER, VR::IS, frame);
    let mut image = InMemDicomObject::new_empty();
    put(&mut image, tags::RELATIONSHIP_TYPE, VR::CS, "CONTAINS");
    put(&mut image, tags::VALUE_TYPE, VR::CS, "IMAGE");
    let name = concept("IHE.10", "Image Reference");
    put_items(&mut image, tags::CONCEPT_NAME_CODE_SEQUENCE, vec![name]);
    put_items(&mut image, tags::REFERENCED_SOP_SEQUENCE, vec![target]);
    put_items(&mut o, tags::CONTENT_SEQUENCE, vec![image]);
    let mut archive = archive;
    if archive.len() % 2 == 1 {
        archive.push(0);
    }
    put(&mut o, tag, VR::OB, PrimitiveValue::U8(archive.into()));
    encode(o, BASIC_TEXT_SR, "2.25.5")
}

fn open(archive: Vec<u8>) -> Result<Report, ReadError> {
    read(file(archive, tags::ENCAPSULATED_DOCUMENT, "0"), &mut |_| {
        None
    })
}

#[test]
fn rois_of_every_version() {
    for archive in [
        archive!("v01.bin"),
        archive!("v02.bin"),
        archive!("v03.bin"),
        archive!("v04.bin"),
        archive!("v05.bin"),
        archive!("v06.bin"),
        archive!("v07.bin"),
        archive!("v08.bin"),
        archive!("v09.bin"),
        archive!("v10.bin"),
        archive!("v11.bin"),
        archive!("v12.bin"),
        archive!("v13.bin"),
        archive!("v14.bin"),
        archive!("v15.bin"),
    ] {
        let report = open(archive).unwrap();
        assert_eq!((report.origin, report.problems.len()), (Origin::Horos, 0));
        assert!(!report.version.written_here);
        let [image] = report.images.as_slice() else {
            panic!()
        };
        assert_eq!(image.image.sop_instance_uid, "2.25.77.3");
        assert_eq!((image.image.frame, image.rois.len()), (0, 1));
        let loaded = &image.rois[0];
        assert_eq!((loaded.fidelity, &loaded.uid), (Fidelity::Imported, &None));
        assert_eq!(loaded.roi.name, "triangle");
        // Half a pixel less than in Horos.
        let points = [(9.5, 9.5), (20.0, 9.5), (9.5, 29.75)];
        let points = points.map(|(x, y)| Point::new(x, y)).to_vec();
        assert_eq!(loaded.roi.shape, Shape::ClosedPolygon(points));
    }
}

#[test]
fn old_element_and_frame() {
    let bytes = file(archive!("v11.bin"), Tag(0x0071, 0x0011), "7");
    let report = read(bytes, &mut |_| None).unwrap();
    assert_eq!(report.images[0].image.frame, 7);
    assert_eq!(report.images[0].rois.len(), 1);
}

/// Implicit VR does not say that the private element holds bytes.
#[test]
fn old_element_in_implicit_vr() {
    let bytes = file(archive!("v11.bin"), Tag(0x0071, 0x0011), "0");
    let explicit = DicomFile::from_bytes(bytes).unwrap();
    let meta = FileMetaTableBuilder::new()
        .media_storage_sop_class_uid(BASIC_TEXT_SR)
        .media_storage_sop_instance_uid("2.25.5")
        .transfer_syntax("1.2.840.10008.1.2");
    let implicit = explicit.data_set().clone().with_meta(meta).unwrap();
    let mut bytes = Vec::new();
    implicit.write_all(&mut bytes).unwrap();
    let report = read(bytes, &mut |_| None).unwrap();
    assert_eq!(report.images[0].rois[0].roi.name, "triangle");
}

/// One ROI that has no counterpart does not take the others with it.
#[test]
fn a_bad_roi_does_not_lose_the_others() {
    let all = viewer_roi::horos::decode_rois(&archive!("all_types_v11.bin")).unwrap();
    let report = open(archive!("all_types_v11.bin")).unwrap();
    let read: usize = report.images.iter().map(|i| i.rois.len()).sum();
    let refused = |p: &&Problem| matches!(p, Problem::Roi { .. });
    let refused = report.problems.iter().filter(refused).count();
    assert!(read > 8 && refused > 0, "{read} {refused}");
    assert_eq!(read + refused, all.len());
    let convert = |kind| RoiError::Convert(ConvertError::UnsupportedKind(kind));
    let errors = report.problems.iter().filter_map(|p| match p {
        Problem::Roi { error, .. } => Some(*error),
        _ => None,
    });
    assert!(errors.clone().any(|e| e == convert(Kind::Tagt)));
}

#[test]
fn not_an_archive() {
    let error = open(b"bplist00 something else".to_vec()).unwrap_err();
    assert!(matches!(error, ReadError::Archive(ImportError::Archive(_))));
    let whole = file(archive!("v11.bin"), tags::ENCAPSULATED_DOCUMENT, "0");
    let without = edit(&whole, |obj| {
        obj.take(tags::ENCAPSULATED_DOCUMENT);
    });
    let error = read(without, &mut |_| None).unwrap_err();
    assert!(matches!(error, ReadError::NoArchive));
    let without = edit(&whole, |obj| {
        obj.take(tags::CONTENT_SEQUENCE);
    });
    let error = read(without, &mut |_| None).unwrap_err();
    assert!(matches!(error, ReadError::NoImage));
    // A report of Horos is kept in the same way, but has another title.
    let report = edit(&whole, |obj| {
        put(obj, tags::SERIES_DESCRIPTION, VR::LO, "OsiriX Report SR");
        let title = concept("1", "Study Report - pages File Format");
        put_items(obj, tags::CONCEPT_NAME_CODE_SEQUENCE, vec![title]);
    });
    let report = read(report, &mut |_| None).unwrap();
    assert_eq!((report.origin, report.images.len()), (Origin::Report, 0));
}

/// Imported ROIs can be saved in the new format.
#[test]
fn import_and_save() {
    let imported = open(archive!("all_types_v11.bin")).unwrap();
    let rois: Vec<_> = imported.images[0]
        .rois
        .iter()
        .map(|r| r.roi.clone())
        .collect();
    let image = ct(3, 512, 512);
    let set = set(vec![(
        &image,
        0,
        rois.iter().cloned().map(Into::into).collect(),
    )]);
    let report = load(&save(&set));
    let back: Vec<_> = report.images[0]
        .rois
        .iter()
        .map(|r| r.roi.clone())
        .collect();
    assert_eq!(back, rois);
}

#[test]
fn damage_gives_no_panic() {
    let mut random = Random(5);
    for archive in [archive!("rich_v11.bin"), archive!("osirix_v15.bin")] {
        let whole = file(archive, tags::ENCAPSULATED_DOCUMENT, "0");
        for n in (0..whole.len()).step_by(3) {
            let _ = read(whole[..n].to_vec(), &mut |_| None);
        }
        for _ in 0..4000 {
            let mut bytes = whole.clone();
            for _ in 0..1 + random.below(4) {
                let at = random.below(bytes.len());
                bytes[at] = random.pick(&[0, 1, 0x7F, 0x80, 0x84, 0x86, 0xFF, random.0 as u8]);
            }
            let _ = read(bytes, &mut |_| None);
        }
    }
}
