//! Which files of a study are sent.

use viewer_dicom_core::DicomFile;
use viewer_roi::{Mask, Point, Roi, Shape};
use viewer_roi_store::{
    Header, ImageRois, NewFile, RoiEntry, RoiSet, Software, SourceImage, Timestamp, Version, save,
};

use super::*;

/// The files of a version, and the version for the next one.
fn rois(images: &[(&Path, Shape)], before: &[Version], minute: u8) -> (Vec<NewFile>, Version) {
    let file = |path: &Path| DicomFile::open(path).unwrap();
    let on = images.iter().map(|(path, shape)| ImageRois {
        image: SourceImage::of_file(&file(path), 0).unwrap(),
        rois: vec![RoiEntry::from(Roi::new(shape.clone()))],
    });
    let set = RoiSet {
        header: Header::of_file(&file(images[0].0)).unwrap(),
        images: on.collect(),
    };
    let software = Software {
        name: "Test".into(),
        manufacturer: "Nobody".into(),
        version: "1".into(),
    };
    let time = Timestamp::new(2026, 1, 2, 3, minute, 0).unwrap();
    let saved = save(&set, before, &software, time).unwrap();
    let bytes = saved.report.bytes.clone();
    let version = viewer_roi_store::read(bytes, &mut |_| None)
        .unwrap()
        .version;
    let files = saved.segmentations.into_iter().chain([saved.report]);
    (files.collect(), version)
}

#[test]
fn key_images_and_rois_are_sent_as_chosen() {
    let (side, sink) = (Side::new(), Sink::new());
    let dir = tempfile::tempdir().unwrap();
    let node = side.node("sink", sink.port, "SINK");
    let mut paths = write_study(dir.path(), 1, 4);
    let brush = Mask::new(1, 1, 2, 2, vec![255; 4]).unwrap();
    let (one, two) = (paths[0].clone(), paths[1].clone());
    let shapes = [
        (
            one.as_path(),
            Shape::Rect {
                a: Point::new(1.0, 1.0),
                b: Point::new(4.0, 5.0),
            },
        ),
        (two.as_path(), Shape::Brush(brush)),
    ];
    let (first, version) = rois(&shapes, &[], 1);
    let (second, _) = rois(&shapes, &[version], 2);
    assert_eq!((first.len(), second.len()), (2, 2));
    for file in first.iter().chain(&second) {
        let path = dir.path().join(&file.sop_instance_uid);
        std::fs::write(&path, &file.bytes).unwrap();
        paths.push(path);
    }
    // Written by somebody else: that is a document, and no ROI.
    paths.push(write(dir.path(), "sr", &report(1, 7, 1), EXPLICIT));
    let study = side.import(&paths);
    let key = |image: u32, on: bool| {
        let uid = sop_uid(1, 1, image);
        let file = side.library.files_by_sop_instance_uid(&uid).unwrap();
        side.library.set_key_image(file[0].image, 0, on).unwrap();
    };
    let sent = |what: Content| {
        sink.uids.lock().unwrap().clear();
        let send = side
            .service
            .send_studies(&[study], what, node, Schedule::Now);
        assert!(side.finished(send.unwrap()).counts.is_complete());
        let mut uids = sink.uids.lock().unwrap().clone();
        uids.sort();
        uids
    };
    let sorted = |mut uids: Vec<String>| {
        uids.sort();
        uids
    };
    let uids = |files: &[NewFile]| {
        let uids = files.iter().map(|f| f.sop_instance_uid.clone());
        uids.collect::<Vec<_>>()
    };
    let what = |key_images, rois| Content { key_images, rois };
    let images: Vec<_> = (1..=4).map(|n| sop_uid(1, 1, n)).collect();
    let rest = [images.clone(), vec![sop_uid(1, 7, 1)]].concat();
    let all = [rest.clone(), uids(&first), uids(&second)].concat();
    assert_eq!(sent(Content::default()), sorted(all));
    assert_eq!(sent(what(false, false)), sorted(rest));

    // Nothing is chosen instead of nothing.
    let none = side
        .service
        .send_studies(&[study], what(true, true), node, Schedule::Now);
    assert!(matches!(none, Err(Error::Invalid(_))));
    key(2, true);
    assert_eq!(sent(what(true, false)), [images[1].clone()]);
    let with = [vec![images[1].clone()], uids(&second)].concat();
    assert_eq!(sent(what(true, true)), sorted(with));
    // No ROI is on this one.
    key(2, false);
    key(3, true);
    assert_eq!(sent(what(true, true)), [images[2].clone()]);
    let contents = Contents::of(&side.library, &[study, study]).unwrap();
    assert_eq!(contents.images(Content::default()).len(), 9);
    assert!(Contents::of(&side.library, &[StudyId(99)]).is_err());
}
