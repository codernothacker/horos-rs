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
    // Of one series: its images with the newest ROIs on them, and nothing of the others.
    let series = |uid: &str| {
        let file = side.library.files_by_sop_instance_uid(uid).unwrap();
        (study, file[0].series)
    };
    let of = |uid: &str, what: Content| {
        sink.uids.lock().unwrap().clear();
        let series = [series(uid)];
        let send = side
            .service
            .send_series(&series, what, node, Schedule::Now)?;
        assert!(side.finished(send).counts.is_complete());
        Ok::<_, Error>(sorted(sink.uids.lock().unwrap().clone()))
    };
    let with = [images.clone(), uids(&second)].concat();
    assert_eq!(of(&images[0], what(false, true)).unwrap(), sorted(with));
    let alone = of(&images[0], what(false, false)).unwrap();
    assert_eq!(alone, sorted(images.clone()));
    let key = of(&images[0], what(true, true)).unwrap();
    assert_eq!(key, [images[2].clone()]);
    let other = sop_uid(1, 7, 1);
    assert_eq!(
        of(&other, what(false, true)).unwrap(),
        std::slice::from_ref(&other)
    );
    assert!(of(&other, what(true, true)).is_err());
    let contents = Contents::of(&side.library, &[study, study]).unwrap();
    assert_eq!(contents.images(Content::default()).len(), 9);
    assert!(Contents::of(&side.library, &[StudyId(99)]).is_err());
}

/// A study with an ROI of each kind on image 1, which is a key image.
struct Drawn {
    side: Side,
    study: StudyId,
    report: String,
    mask: String,
    before: Version,
}

fn shapes(path: &Path) -> [(&Path, Shape); 2] {
    let (a, b) = (Point::new(1.0, 1.0), Point::new(4.0, 5.0));
    let brush = Mask::new(1, 1, 2, 2, vec![255; 4]).unwrap();
    [(path, Shape::Rect { a, b }), (path, Shape::Brush(brush))]
}

fn drawn(change: impl Fn(&mut InMemDicomObject)) -> Drawn {
    let (side, dir) = (Side::new(), tempfile::tempdir().unwrap());
    let mut paths = write_study(dir.path(), 1, 3);
    let one = paths[0].clone();
    let (files, before) = rois(&shapes(&one), &[], 1);
    let [mask, report] = files.as_slice() else {
        panic!("a mask and a report");
    };
    for file in [mask, report] {
        let path = dir.path().join(&file.sop_instance_uid);
        let mut object = dicom_object::from_reader(&file.bytes[..]).unwrap();
        change(&mut object);
        object.write_to_file(&path).unwrap();
        paths.push(path);
    }
    let study = side.import(&paths);
    let image = side.library.files_by_sop_instance_uid(&sop_uid(1, 1, 1));
    let image = image.unwrap()[0].image;
    side.library.set_key_image(image, 0, true).unwrap();
    Drawn {
        side,
        study,
        report: report.sop_instance_uid.clone(),
        mask: mask.sop_instance_uid.clone(),
        before,
    }
}

impl Drawn {
    fn path(&self, uid: &str) -> PathBuf {
        let files = self.side.library.files_by_sop_instance_uid(uid).unwrap();
        files[0].path.clone()
    }

    /// The end is missing, and most of what comes before it.
    fn damage(&self, uid: &str) {
        let path = self.path(uid);
        let bytes = std::fs::read(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        std::fs::write(&path, &bytes[..300]).unwrap();
    }

    /// What is sent, by its UIDs, and how many files are not certain.
    #[track_caller]
    fn check(&self, key_images: bool, with_rois: bool, uids: &[&str], unread: usize) {
        let contents = Contents::of(&self.side.library, &[self.study]).unwrap();
        let what = Content {
            key_images,
            rois: with_rois,
        };
        let all = self.side.library.files_by_study(self.study).unwrap();
        let all: Vec<_> = all.into_iter().flat_map(|f| f.1).collect();
        let uid = |image| {
            let file = all.iter().find(|f| f.image == image).unwrap();
            file.sop_instance_uid.clone().unwrap()
        };
        let mut sent: Vec<_> = contents.images(what).into_iter().map(uid).collect();
        let mut wanted: Vec<_> = uids.iter().map(|u| u.to_string()).collect();
        sent.sort();
        wanted.sort();
        assert_eq!((sent, contents.unread(what)), (wanted, unread));
    }
}

fn image(n: u32) -> String {
    sop_uid(1, 1, n)
}

#[test]
fn rois_that_cannot_be_read_are_rois_all_the_same() {
    let (one, two, three) = (image(1), image(2), image(3));
    let images = [one.as_str(), &two, &three];
    type Harm = fn(&Drawn);
    let damaged: Harm = |d| d.damage(&d.report);
    let missing: Harm = |d| std::fs::remove_file(d.path(&d.report)).unwrap();
    let everything: Harm = |d| {
        std::fs::remove_file(d.path(&d.report)).unwrap();
        d.damage(&d.mask);
    };
    for harm in [damaged, missing, everything] {
        let d = drawn(|_| {});
        d.check(false, false, &images, 0);
        d.check(true, true, &[&one, &d.mask, &d.report], 0);
        harm(&d);
        d.check(false, false, &images, 0);
        // It is not known that they are on this one.
        d.check(true, true, &[&one], 1);
        d.check(true, false, &[&one], 0);
        let all = [&images[..], &[&d.mask, &d.report]].concat();
        d.check(false, true, &all, 0);
    }
}

#[test]
fn rois_of_a_later_format_are_sent_as_rois() {
    let d = drawn(|object| {
        let version = Tag(0x0079, 0x1000);
        if object.get(version).is_some() {
            set(object, version, VR::LO, "99");
        }
    });
    let bytes = std::fs::read(d.path(&d.report)).unwrap();
    let object = dicom_object::from_reader(&bytes[..]).unwrap();
    assert_eq!(crate::values::text(&object, Tag(0x0079, 0x1000)), "99");
    d.check(false, false, &[&image(1), &image(2), &image(3)], 0);
    d.check(true, true, &[&image(1), &d.mask, &d.report], 0);
}

#[test]
fn a_later_version_makes_up_for_a_damaged_one() {
    let d = drawn(|_| {});
    let (files, _) = rois(
        &shapes(&d.path(&image(1))),
        std::slice::from_ref(&d.before),
        2,
    );
    let dir = tempfile::tempdir().unwrap();
    let paths: Vec<_> = files
        .iter()
        .map(|file| {
            let path = dir.path().join(&file.sop_instance_uid);
            std::fs::write(&path, &file.bytes).unwrap();
            path
        })
        .collect();
    d.side.import(&paths);
    d.damage(&d.report);
    d.check(false, false, &[&image(1), &image(2), &image(3)], 0);
    let uids: Vec<_> = files.iter().map(|f| f.sop_instance_uid.as_str()).collect();
    d.check(true, true, &[&[image(1).as_str()][..], &uids].concat(), 0);
}

#[test]
fn a_report_that_may_be_anything_is_told() {
    let d = drawn(|_| {});
    let dir = tempfile::tempdir().unwrap();
    let other = sop_uid(1, 7, 1);
    d.side
        .import(&[write(dir.path(), "sr", &report(1, 7, 1), EXPLICIT)]);
    let images = [image(1), image(2), image(3)];
    let sent = [&images[0], &images[1], &images[2], &other].map(String::as_str);
    d.check(false, false, &sent, 0);
    d.damage(&other);
    d.check(false, false, &sent, 1);
    d.check(true, true, &[&images[0], &d.mask, &d.report], 1);
    d.check(true, false, &[&images[0]], 0);
}
