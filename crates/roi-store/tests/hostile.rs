//! Damaged files, and files that lie. What could use up the stack or the memory runs in a
//! process of its own, on the stack of a thread.

mod common;
#[path = "../../dicom-core/tests/common/hostile.rs"]
mod lies;

use std::time::{Duration, Instant};

use common::*;
use dicom_core::{PrimitiveValue, Tag, VR};
use dicom_dictionary_std::tags;
use dicom_object::InMemDicomObject;
use lies::{Watch, each_case, enough, in_child, limited};
use viewer_roi::{Mask, Point, Roi, Shape};
use viewer_roi_store::{Fidelity, Problem, ReadError, Report, RoiEntry, Saved, read};

#[global_allocator]
static WATCH: Watch = Watch;

const SR: &str = "1.2.840.10008.5.1.4.1.1.88.33";
const SEG: &str = "1.2.840.10008.5.1.4.1.1.66.4";
const ARCHIVE: &[u8] = include_bytes!("../../roi/tests/fixtures/all_types_v11.bin");

fn sample() -> Saved {
    let mut random = Random(21);
    let file = ct(1, 40, 30);
    let rois = (0..14).map(|i| RoiEntry::from(random.roi(i, (40, 30), 1.0)));
    save(&set(vec![(&file, 0, rois.collect())]))
}

#[test]
fn damage_gives_no_panic() {
    let saved = sample();
    let report = &saved.report.bytes;
    let mask = &saved.segmentations[0].bytes;
    for n in (0..report.len()).step_by(37) {
        let _ = read(report[..n].to_vec(), &mut |_| Some(mask.clone()));
    }
    for n in (0..mask.len()).step_by(7) {
        let cut = mask[..n].to_vec();
        let _ = read(cut.clone(), &mut |_| None);
        load_or_not(report, cut);
    }
    let mut random = Random(77);
    let mut damage = |bytes: &[u8]| {
        let mut bytes = bytes.to_vec();
        for _ in 0..1 + random.below(3) {
            let at = random.below(bytes.len());
            bytes[at] = random.pick(&[0, 1, 0x7F, 0x80, 0xFF, b'9', b'\\', random.0 as u8]);
        }
        bytes
    };
    for _ in 0..3000 {
        load_or_not(&damage(report), mask.clone());
        let bad = damage(mask);
        load_or_not(report, bad.clone());
        let _ = read(bad, &mut |_| None);
    }
}

fn load_or_not(report: &[u8], mask: Vec<u8>) {
    let _ = read(report.to_vec(), &mut |_| Some(mask.clone()));
}

/// A small file that names one mask again and again must not fill the memory.
#[test]
fn the_same_mask_many_times() {
    let file = ct(1, 4096, 4096);
    let mask = Mask::new(0, 0, 1, 1, vec![1]).unwrap();
    let one = RoiEntry::from(Roi::new(Shape::Brush(mask)));
    let saved = save(&set(vec![(&file, 0, vec![one])]));
    let many = edit(&saved.report.bytes, |obj| {
        each_item(obj, &mut |item| {
            let children = item.get(tags::CONTENT_SEQUENCE).and_then(|e| e.items());
            let is_group =
                children.is_some_and(|c| c.iter().any(|c| text_of(c, tags::VALUE_TYPE) == "IMAGE"));
            if is_group {
                let children = vec![children.unwrap().to_vec(); 200].concat();
                put_items(item, tags::CONTENT_SEQUENCE, children);
            }
        });
        obj.retain(|e| e.header().tag.0 % 2 == 0);
    });
    let report = load_with(many, &saved);
    // 2^28 pixels of 2^24 each.
    assert_eq!(report.images[0].rois.len(), 16);
    assert_eq!(report.problems, [Problem::TooLarge]);
}

#[test]
fn frames_that_are_not_there() {
    let saved = sample();
    let mask = &saved.segmentations[0].bytes;
    for frames in ["4294967295", "2147483647", "0", "-1", "x"] {
        let lie = edit_pixels(mask, |obj| put(obj, tags::NUMBER_OF_FRAMES, VR::IS, frames));
        let _ = read(lie, &mut |_| None);
    }
}

/// `edit` drops the pixel data, so put some back.
fn edit_pixels(bytes: &[u8], change: impl FnOnce(&mut InMemDicomObject)) -> Vec<u8> {
    edit(bytes, |obj| {
        change(obj);
        let pixels = PrimitiveValue::U8(vec![0xFF; 1000].into());
        put(obj, tags::PIXEL_DATA, VR::OB, pixels);
    })
}

#[test]
fn coordinates_that_make_no_sense() {
    let file = ct(1, 40, 30);
    let line = Shape::Length {
        a: Point::new(1.0, 1.0),
        b: Point::new(5.0, 5.0),
    };
    let saved = save(&set(vec![(&file, 0, vec![Roi::new(line).into()])]));
    let with = |kind: &str, data: Vec<f32>| {
        let bytes = edit(&saved.report.bytes, |obj| {
            each_item(obj, &mut |item| {
                if text_of(item, tags::VALUE_TYPE) == "SCOORD" {
                    let data = PrimitiveValue::F32(data.clone().into());
                    put(item, tags::GRAPHIC_DATA, VR::FL, data);
                    put(item, tags::GRAPHIC_TYPE, VR::CS, kind);
                }
            });
        });
        load_with(bytes, &saved)
    };
    for (kind, data) in [
        ("POLYLINE", vec![1.0, 2.0, 3.0]),
        ("POLYLINE", vec![1.0, 2.0]),
        ("POLYLINE", vec![]),
        ("POLYLINE", vec![1.0, f32::NAN, 2.0, 2.0]),
        ("ELLIPSE", vec![1.0, 2.0, 3.0, 4.0]),
        ("CIRCLE", vec![f32::INFINITY, 2.0, 3.0, 4.0]),
        ("SPLINE", vec![1.0, 2.0, 3.0, 4.0]),
    ] {
        let report = with(kind, data);
        assert_eq!(
            report.problems,
            [Problem::Unsupported { group: 0 }],
            "{kind}"
        );
        assert!(report.images.is_empty());
    }
    // Large but valid. A leaning ellipse becomes a polygon with a limited number of points.
    let far = f32::MAX;
    for data in [
        vec![-far, -far, far, far, far, -far, -far, far],
        vec![0.0; 8],
    ] {
        let report = with("ELLIPSE", data);
        assert_eq!(report.images[0].rois.len(), 1);
    }
}

#[test]
fn other_objects() {
    let picture = Picture {
        class: CT,
        uid: "2.25.77.1",
        columns: 8,
        rows: 8,
        frames: 1,
    };
    let error = read(picture.bytes(), &mut |_| None).unwrap_err();
    assert!(matches!(error, ReadError::OtherObject));
    let error = read(b"hello".to_vec(), &mut |_| None).unwrap_err();
    assert!(matches!(error, ReadError::Dicom(_)));
}

/// The hostile files of `viewer-dicom-core` are images. Make them another object.
fn as_class(bytes: &[u8], class: &str) -> Vec<u8> {
    let old = b"1.2.840.10008.5.1.4.1.1.7\0";
    let mut new = class.as_bytes().to_vec();
    if new.len() % 2 == 1 {
        new.push(0);
    }
    let mut out = bytes.to_vec();
    let tag = [8, 0, 0x16, 0];
    let near = &bytes[..bytes.len().min(1000)];
    let Some(at) = near.windows(4).position(|w| w == tag) else {
        return out;
    };
    // The length is before the value, in both encodings.
    let len = match bytes[at + 4] {
        b'U' => at + 6,
        _ => at + 4,
    };
    out[len] = new.len() as u8;
    out.splice(at + 8..at + 8 + old.len(), new);
    out
}

#[test]
fn hostile_files() {
    in_child("hostile_files_child");
}

#[test]
#[ignore = "started by hostile_files"]
fn hostile_files_child() {
    let report = sample().report.bytes;
    let run = move || {
        each_case(|name, bytes| {
            let mut opened = 0;
            for class in [SR, SEG] {
                let bytes = as_class(bytes, class);
                let alone = read(bytes.clone(), &mut |_| None);
                assert!(!matches!(alone, Err(ReadError::OtherObject)), "{name}");
                opened += usize::from(alone.is_ok());
                load_or_not(&report, bytes);
            }
            let kind = name.split(':').next().unwrap();
            // That value stays as it is, unread.
            let unread = name == "deep: UN of known sequences";
            let refused = ["deep", "endless", "tiny"].contains(&kind) && !unread;
            assert!(opened == 0 || !refused, "{name}");
        });
    };
    std::thread::spawn(run).join().unwrap();
}

/// As much as each of these tests may need for one file.
#[track_caller]
fn quick(name: &str, bytes: Vec<u8>, mask: Option<Vec<u8>>) -> Result<Report, ReadError> {
    let size = bytes.len() + mask.as_ref().map_or(0, Vec::len);
    let start = Instant::now();
    // 100 000 ROIs of some 400 bytes, in a vector that doubles.
    let most = enough(size) + (100 << 20);
    let out = limited(name, most, || read(bytes, &mut |_| mask.clone()));
    let took = start.elapsed();
    println!("{name}, {size} bytes: {took:?}");
    assert!(took < Duration::from_secs(60), "{name}: {took:?}");
    out
}

fn count(report: &Report) -> usize {
    report.images.iter().map(|i| i.rois.len()).sum()
}

#[test]
fn small_files_with_large_results() {
    in_child("small_files_with_large_results_child");
}

#[test]
#[ignore = "started by small_files_with_large_results"]
fn small_files_with_large_results_child() {
    let run = || {
        coordinates_with_shared_text();
        ellipses();
        frames_named_again();
        archives();
        private_elements();
    };
    std::thread::spawn(run).join().unwrap();
}

/// Changes the coordinates of a report with one ROI, and repeats the item `times`.
fn redrawn(saved: &Saved, kind: &str, data: &[f32], times: usize, private: bool) -> Vec<u8> {
    edit_implicit(&saved.report.bytes, |obj| {
        each_item(obj, &mut |item| {
            let children = item.get(tags::CONTENT_SEQUENCE).and_then(|e| e.items());
            let Some(children) = children.map(<[_]>::to_vec) else {
                return;
            };
            let mut out = Vec::new();
            for mut child in children {
                if text_of(&child, tags::VALUE_TYPE) != "SCOORD" {
                    out.push(child);
                    continue;
                }
                put(&mut child, tags::GRAPHIC_TYPE, VR::CS, kind);
                for i in 0..times {
                    // Not the same, since repeated coordinates count once.
                    let mut data = data.to_vec();
                    data[0] += i as f32 / 64.0;
                    let data = PrimitiveValue::F32(data.into());
                    put(&mut child, tags::GRAPHIC_DATA, VR::FL, data);
                    out.push(child.clone());
                }
            }
            put_items(item, tags::CONTENT_SEQUENCE, out);
        });
        if !private {
            obj.retain(|e| e.header().tag.0 % 2 == 0);
        }
    })
}

/// Values can be longer than Explicit VR allows.
fn edit_implicit(bytes: &[u8], change: impl FnOnce(&mut InMemDicomObject)) -> Vec<u8> {
    let file = viewer_dicom_core::DicomFile::from_bytes(bytes.to_vec()).unwrap();
    let mut obj = file.data_set().clone();
    change(&mut obj);
    let class = file.metadata().sop_class_uid.clone().unwrap();
    let uid = file.metadata().sop_instance_uid.clone().unwrap();
    encode_as(obj, &class, &uid, lies::IMPLICIT)
}

fn coordinates_with_shared_text() {
    let file = ct(1, 40, 30);
    let mut roi = Roi::new(Shape::Point(Point::new(1.0, 1.0)));
    roi.comments = "x".repeat(1 << 20);
    let long = save(&set(vec![(&file, 0, vec![roi.clone().into()])]));
    let many = [1.0, 2.0].repeat(90_000);
    for private in [false, true] {
        let bytes = redrawn(&long, "MULTIPOINT", &many, 1, private);
        let report = quick("points with a long comment", bytes, None).unwrap();
        assert_eq!(report.problems, [Problem::TooLarge]);
        assert!((50..300).contains(&count(&report)), "{}", count(&report));
    }
    // A mask of 2^26 pixels takes few bytes in the private element, and must not be copied
    // for each point.
    let data = vec![1; 1 << 26];
    let mask = Mask::new(0, 0, 1 << 13, 1 << 13, data).unwrap();
    roi.comments.clear();
    let short = save(&set(vec![(&file, 0, vec![roi.into()])]));
    let bytes = redrawn(&short, "MULTIPOINT", &many, 1, true);
    let json = Tag(0x0079, 0x1001);
    let bytes = edit_implicit(&bytes, |obj| {
        let old = obj.get(json).unwrap().to_bytes().unwrap().into_owned();
        let old = String::from_utf8(old).unwrap();
        let brush = format!(
            "{{\"brush\":{{\"x\":0,\"y\":0,\"width\":8192,\"height\":8192,\
             \"runs\":[[{},1]]}}}}",
            mask.data().len()
        );
        let new = old.replace("{\"point\":[1.0,1.0]}", &brush);
        assert_ne!(old, new);
        let new = PrimitiveValue::U8(new.into_bytes().into());
        put(obj, json, VR::OB, new);
    });
    drop(mask);
    let report = quick("points with an old mask", bytes, None).unwrap();
    assert_eq!((count(&report), report.problems.len()), (90_000, 0));
    assert_eq!(report.images[0].rois[7].fidelity, Fidelity::Changed);

    let many = [1.0, 2.0].repeat(1_000_000);
    let bytes = redrawn(&short, "MULTIPOINT", &many, 1, false);
    let report = quick("a million points", bytes, None).unwrap();
    assert_eq!(
        (count(&report), report.problems),
        (0, vec![Problem::TooLarge])
    );
}

fn ellipses() {
    let file = ct(1, 40, 30);
    let point = Roi::new(Shape::Point(Point::new(1.0, 1.0)));
    let saved = save(&set(vec![(&file, 0, vec![point.into()])]));
    let far = 1e30;
    let leaning = [-far, -far, far, far, far, -far, -far, far];
    let bytes = redrawn(&saved, "ELLIPSE", &leaning, 1, false);
    let one = quick("a large ellipse", bytes, None).unwrap();
    assert_eq!((count(&one), one.problems.len()), (1, 0));
    // Different coordinates, each with 65536 points.
    let leaning = [0.0, 0.0, 3e7, 3e7, 3e7, 0.0, 0.0, 3e7];
    let bytes = redrawn(&saved, "ELLIPSE", &leaning, 20_000, false);
    let report = quick("many large ellipses", bytes, None).unwrap();
    assert_eq!(report.problems, [Problem::TooLarge]);
}

fn frames_named_again() {
    let file = ct(1, 4, 4);
    let dot = || Roi::new(Shape::Brush(Mask::new(1, 1, 1, 1, vec![1]).unwrap()));
    let rois = (0..500).map(|_| dot().into()).collect();
    let saved = save(&set(vec![(&file, 0, rois)]));
    let mask = &saved.segmentations[0].bytes;
    let refer = |saved: &Saved, change: &dyn Fn(&mut InMemDicomObject), times: usize| {
        edit_implicit(&saved.report.bytes, |obj| {
            each_item(obj, &mut |item| {
                let children = item.get(tags::CONTENT_SEQUENCE).and_then(|e| e.items());
                let Some(mut children) = children.map(<[_]>::to_vec) else {
                    return;
                };
                let image = |c: &InMemDicomObject| text_of(c, tags::VALUE_TYPE) == "IMAGE";
                if !children.iter().any(image) {
                    return;
                }
                children.retain(image);
                children.truncate(1);
                let target = children[0].get(tags::REFERENCED_SOP_SEQUENCE).unwrap();
                let mut target = target.items().unwrap()[0].clone();
                change(&mut target);
                put_items(
                    &mut children[0],
                    tags::REFERENCED_SOP_SEQUENCE,
                    vec![target],
                );
                put_items(
                    item,
                    tags::CONTENT_SEQUENCE,
                    vec![children[0].clone(); times],
                );
            });
            obj.retain(|e| e.header().tag.0 % 2 == 0);
        })
    };
    // Each of these names all frames: 500 groups of 100 references to 500 frames.
    let all = |o: &mut InMemDicomObject| {
        o.take(tags::REFERENCED_SEGMENT_NUMBER);
        o.take(tags::REFERENCED_FRAME_NUMBER);
    };
    let bytes = refer(&saved, &all, 100);
    let report = quick("all frames again and again", bytes, Some(mask.clone())).unwrap();
    assert_eq!(
        (count(&report), report.problems),
        (100_000, vec![Problem::TooLarge])
    );
    // Lists of numbers, compared with each other.
    let one = save(&set(vec![(&file, 0, vec![dot().into()])]));
    let one_mask = &one.segmentations[0].bytes;
    for n in [100_000, 1_000_000] {
        let long = |o: &mut InMemDicomObject| {
            let numbers = PrimitiveValue::U16((1000..41_000).cycle().take(n).collect());
            put(o, tags::REFERENCED_SEGMENT_NUMBER, VR::US, numbers);
            let frames = PrimitiveValue::from("1".to_owned() + &"\\1".repeat(n));
            put(o, tags::REFERENCED_FRAME_NUMBER, VR::IS, frames);
        };
        let bytes = refer(&one, &long, 1);
        let report = quick("long lists of frames", bytes, Some(one_mask.clone())).unwrap();
        assert_eq!((count(&report), report.problems.len()), (0, 1));
    }

    // Counts of the segmentation itself.
    let us = |o: &mut InMemDicomObject, tag, v: u16| put(o, tag, VR::US, v);
    let huge = edit_pixels(mask, |o| {
        us(o, tags::ROWS, 65535);
        us(o, tags::COLUMNS, 65535);
        put(o, tags::NUMBER_OF_FRAMES, VR::IS, "2147483647");
    });
    let alone = quick("a huge segmentation", huge.clone(), None);
    assert!(alone.is_err() || alone.is_ok_and(|r| count(&r) == 0));
    let report = quick(
        "a huge one in a report",
        saved.report.bytes.clone(),
        Some(huge),
    );
    // The private element still has the pixels.
    assert!(report.is_ok());
    let short = edit_pixels(mask, |o| {
        us(o, tags::ROWS, 16384);
        us(o, tags::COLUMNS, 16384);
    });
    let alone = quick("pixels that are not there", short, None).unwrap();
    assert_eq!(
        (count(&alone), alone.problems),
        (0, vec![Problem::TooLarge])
    );
}

/// A report of Horos with this archive in the old element of an Implicit VR file.
fn horos(archive: Vec<u8>, before: &[u8]) -> Vec<u8> {
    let element = |tag: u32, value: &[u8]| {
        let mut value = value.to_vec();
        if value.len() % 2 == 1 {
            value.push(0);
        }
        [lies::plain(tag, value.len() as u32), value].concat()
    };
    let target = element(0x0008_1155, b"2.25.77.3");
    let target = [lies::plain(lies::ITEM, target.len() as u32), target].concat();
    let code = [
        element(0x0008_0100, b"IHE.10"),
        element(0x0008_0102, b"99HUG"),
        element(0x0008_0104, b"Image Reference"),
    ];
    let code = [
        lies::plain(lies::ITEM, code.concat().len() as u32),
        code.concat(),
    ]
    .concat();
    let image = [element(0x0008_1199, &target), element(0x0040_A043, &code)].concat();
    let image = [lies::plain(lies::ITEM, image.len() as u32), image].concat();
    let set = [
        element(0x0008_0016, SR.as_bytes()),
        element(0x0008_0018, b"2.25.5"),
        element(0x0008_103E, b"OsiriX ROI SR"),
        element(0x0040_A730, &image),
        before.to_vec(),
        element(0x0071_0011, &archive),
    ];
    lies::file(lies::IMPLICIT, &set.concat())
}

fn archives() {
    let good = quick("archive", horos(ARCHIVE.to_vec(), b""), None).unwrap();
    assert_eq!(count(&good), 14);
    // Behind nested data, where the same number is no top-level element.
    let mut start = lies::plain(0x0041_A730, u32::MAX);
    start.extend(lies::plain(lies::ITEM, u32::MAX));
    start.extend(lies::plain(0x0071_0011, 4));
    start.extend(b"none");
    start.extend(lies::plain(lies::ITEM_END, 0));
    start.extend(lies::plain(lies::SEQUENCE_END, 0));
    let behind = quick("archive behind", horos(ARCHIVE.to_vec(), &start), None).unwrap();
    assert_eq!(count(&behind), 14);
    let deep = lies::closed(&lies::plain(0x0041_A730, u32::MAX), 100_000);
    let error = quick(
        "archive behind deep data",
        horos(ARCHIVE.to_vec(), &deep),
        None,
    );
    assert!(matches!(error, Err(ReadError::Dicom(_))));
    let mut long = horos(ARCHIVE.to_vec(), b"");
    let at = long.len() - ARCHIVE.len().next_multiple_of(2) - 4;
    long[at..at + 4].copy_from_slice(&0xFFFF_FFF0u32.to_le_bytes());
    let error = quick("archive with a false length", long, None);
    assert!(matches!(error, Err(ReadError::Dicom(_))));

    // Small files with large pictures: only the first four, of 64 MB each, are taken.
    let picture = viewer_roi::Picture::new(4096, 4096, vec![0; 1 << 26]).unwrap();
    let layer = viewer_roi::Layer::on_pixels(picture.into(), 0, 0);
    let layer = viewer_roi::Roi::new(viewer_roi::Shape::Layer(layer));
    let place = viewer_roi::horos::Place::new(None, None);
    let layer = viewer_roi::horos::ArchivedRoi::from_roi(&layer, place).unwrap();
    let archive = viewer_roi::horos::encode_rois(&vec![layer; 6]).unwrap();
    assert!(archive.len() < 1 << 20);
    let large = quick("large layers", horos(archive, b""), None).unwrap();
    assert_eq!(
        (count(&large), large.problems),
        (4, vec![Problem::TooLarge])
    );

    // An array of entries that are nil, or all the same ROI.
    let count_at = ARCHIVE.windows(3).position(|w| w == b"\x01i\x0f").unwrap() + 2;
    let with = |entry: &[u8], n: u32| {
        let mut many = ARCHIVE[..ARCHIVE.len() - 1].to_vec();
        many.splice(
            count_at..=count_at,
            [&[0x82][..], &(n + 15).to_le_bytes()].concat(),
        );
        many.extend(entry.repeat(n as usize));
        many.push(0x86);
        many
    };
    let few = quick("some nil", horos(with(b"\x92\x85", 100), b""), None).unwrap();
    assert_eq!((count(&few), few.problems.len()), (14, 101));
    for entry in [b"\x92\x85", b"\x92\x96"] {
        let error = quick("many entries", horos(with(entry, 1_500_000), b""), None);
        assert!(matches!(error, Err(ReadError::Archive(_))));
    }
    let nested = b"\x04\x0bstreamtyped\x81\xe8\x03\x84\x01@".to_vec();
    let nested = [nested, b"\x84\x85\x92".repeat(100_000)].concat();
    let error = quick("nested archive", horos(nested, b""), None);
    assert!(matches!(error, Err(ReadError::Archive(_))));
}

fn private_elements() {
    let file = ct(1, 40, 30);
    let point = Roi::new(Shape::Point(Point::new(1.0, 1.0)));
    let saved = save(&set(vec![(&file, 0, vec![point.into()])]));
    let json = Tag(0x0079, 0x1001);
    let mut entry = String::new();
    edit(&saved.report.bytes, |obj| {
        let bytes = obj.get(json).unwrap().to_bytes().unwrap().into_owned();
        let text = String::from_utf8(bytes).unwrap();
        let end = text.rfind(']').unwrap();
        entry = text[text.find('[').unwrap() + 1..end].to_owned();
    });
    let runs = |runs: String| {
        let brush =
            format!("{{\"brush\":{{\"x\":0,\"y\":0,\"width\":0,\"height\":0,\"runs\":[{runs}]}}}}");
        let new = entry.replace("{\"point\":[1.0,1.0]}", &brush);
        assert_ne!(new, entry);
        format!("{{\"rois\":[{new}]}}")
    };
    for (name, text) in [
        ("nested", "[".repeat(1_000_000)),
        (
            "nested in a field",
            format!("{{\"rois\":[],\"x\":{}", "{\"a\":".repeat(1_000_000)),
        ),
        (
            "too many ROIs",
            format!("{{\"rois\":[{}]}}", vec![entry.as_str(); 100_001].join(",")),
        ),
        (
            "sum of runs overflows",
            runs(vec!["[4294967295,1]"; 1_000_000].join(",")),
        ),
    ] {
        let bytes = edit(&saved.report.bytes, |obj| {
            put(
                obj,
                json,
                VR::OB,
                PrimitiveValue::U8(text.into_bytes().into()),
            );
        });
        let report = quick(name, bytes, None).unwrap();
        assert_eq!(
            (count(&report), report.problems),
            (1, vec![Problem::PrivateDamaged])
        );
        assert_eq!(report.images[0].rois[0].fidelity, Fidelity::PublicOnly);
    }
}

#[test]
fn damaged_files() {
    in_child("damaged_files_child");
}

/// Lengths that are far too large, parts gone, repeated or taken from another file.
#[test]
#[ignore = "started by damaged_files"]
fn damaged_files_child() {
    let saved = sample();
    let report = saved.report.bytes.clone();
    let mask = saved.segmentations[0].bytes.clone();
    let implicit = edit_implicit(&report, |_| {});
    let files = [report.clone(), mask, implicit, horos(ARCHIVE.to_vec(), b"")];
    let mut opened = 0;
    lies::mutations(&files, 20_000, |n, bytes| {
        // A mask in the private element can state up to 2^28 pixels in a few bytes.
        let limit = enough(bytes.len()) + (1 << 28);
        opened += usize::from(limited(&n.to_string(), limit, || {
            load_or_not(&report, bytes.to_vec());
            read(bytes.to_vec(), &mut |_| Some(files[1].clone())).is_ok()
        }));
    });
    println!("{opened} of them could be opened");
    assert!(opened > 1000);
}
