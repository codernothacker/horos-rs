//! ROIs that Horos 4.0.1 wrote, against what was asked for and what Horos measured. The
//! files are on one computer only, see `common/session.rs`; without them the tests that need
//! them print `SKIPPED`. The numbers written out here are of an image that everybody can
//! get, `CT_small.dcm` of pydicom.

mod common;
#[path = "../../roi/tests/common/horos_rule.rs"]
#[allow(dead_code)]
mod horos_rule;
#[path = "common/session.rs"]
#[allow(dead_code)]
mod session;

use session::*;
use viewer_dicom_core::DicomFile;
use viewer_roi::horos::{ImportError, Place, decode_rois};
use viewer_roi::{Channel, Point, Roi, Shape, Spacing};
use viewer_roi_store::{Fidelity, Origin, SourceImage, read};

macro_rules! session {
    () => {
        match Session::from_env() {
            Some(session) => session,
            None => {
                println!("SKIPPED: VIEWER_HOROS_SESSION or VIEWER_CORPUS is not set");
                return;
            }
        }
    };
}

/// The shape that was asked for: half a pixel less than in Horos.
fn expected(noted: &Noted, session: &Session) -> Shape {
    let asked = &noted.json["requested"];
    let at = |x: f64, y: f64| Point::new(x - 0.5, y - 0.5);
    let points = || {
        pairs(&asked["points"])
            .iter()
            .map(|p| at(p[0], p[1]))
            .collect::<Vec<_>>()
    };
    let rect = || <[f64; 4]>::try_from(numbers(&asked["rect"])).unwrap();
    match asked["type"].as_str().unwrap() {
        "line" => Shape::Length {
            a: points()[0],
            b: points()[1],
        },
        "angle" => Shape::Angle {
            a: points()[0],
            vertex: points()[1],
            b: points()[2],
        },
        "dynamic_angle" => Shape::Cobb {
            first: [points()[0], points()[1]],
            second: [points()[2], points()[3]],
        },
        "axis" => Shape::Axis(points().try_into().unwrap()),
        // Horos makes all of it of one click.
        "tagt" => {
            let p = pairs(&noted.json["points_pixel"]);
            let p = p.iter().map(|p| at(p[0], p[1])).collect::<Vec<_>>();
            Shape::Perpendicular {
                line: [p[4], p[5]],
                ends: [p[1], p[3]],
                aspect: 1.0,
            }
        }
        "arrow" => Shape::Arrow {
            head: points()[0],
            tail: points()[1],
        },
        "point" => Shape::Point(points()[0]),
        "text" => Shape::Text {
            at: points()[0],
            text: asked["name"].as_str().unwrap().into(),
        },
        "closed_polygon" => Shape::ClosedPolygon(points()),
        "open_polygon" => Shape::OpenPolygon(points()),
        "pencil" => Shape::Pencil(points()),
        "rect" => {
            let [x, y, w, h] = rect();
            Shape::Rect {
                a: at(x, y),
                b: at(x + w, y + h),
            }
        }
        "oval" => {
            let [x, y, rx, ry] = rect();
            Shape::Oval {
                center: at(x, y),
                rx,
                ry,
            }
        }
        "brush" => {
            // Horos painted it; the file beside the archive has its bytes.
            let side = |k: &str| noted.json["brush_mask"][k].as_u64().unwrap() as u32;
            let bytes = session.file(&format!("{}.mask", noted.id));
            let mask = viewer_roi::Mask::new(
                side("left") as i32,
                side("top") as i32,
                side("width"),
                side("height"),
                bytes,
            );
            Shape::Brush(mask.unwrap())
        }
        // Horos made it of the rectangle and put it beside. Its picture is checked by itself.
        "layer" => {
            let theirs = decode_rois(&session.file(&format!("{}.roi", noted.id))).unwrap();
            let png = theirs[0].as_ref().unwrap().layer_image.clone().unwrap();
            let picture = viewer_roi::Picture::from_png(&png).unwrap();
            let corners = &noted.json["points_pixel"];
            let corners = pairs(corners)
                .iter()
                .map(|p| at(p[0], p[1]))
                .collect::<Vec<_>>();
            Shape::Layer(viewer_roi::Layer {
                corners: corners.try_into().unwrap(),
                picture: picture.into(),
            })
        }
        other => panic!("{other}"),
    }
}

fn check(roi: &Roi, noted: &Noted, session: &Session) {
    let (id, asked) = (&noted.id, &noted.json["requested"]);
    match (&roi.shape, expected(noted, session)) {
        // Horos stores a mask with a margin. What counts is which pixels are painted.
        (Shape::Brush(a), Shape::Brush(b)) => {
            assert!(a.count() > 0 && a.count() == b.count(), "{id}");
            let painted = |m: &viewer_roi::Mask| {
                let at = |i: i64| (i % 200, i / 200);
                (0..40_000)
                    .map(at)
                    .filter(|&(x, y)| m.contains(x, y))
                    .collect::<Vec<_>>()
            };
            assert!(painted(a) == painted(&b), "{id}");
        }
        (Shape::Layer(a), Shape::Layer(b)) => {
            assert_eq!(a.corners, b.corners, "{id}");
            // How much is seen through it depends on more than the picture.
            assert_eq!(a.picture.size(), b.picture.size(), "{id}");
            let [w, h] = a.picture.size().map(f64::from);
            let c = &a.corners;
            assert_eq!([c[2].x - c[0].x, c[2].y - c[0].y], [w, h], "{id}");
        }
        (a, b) => assert!(*a == b, "{id}: shape"),
    }
    assert!(roi.name == asked["name"].as_str().unwrap(), "{id}: name");
    assert!(
        roi.comments == asked["comment"].as_str().unwrap_or(""),
        "{id}: comment"
    );
    assert_eq!(
        roi.locked,
        asked["locked"].as_bool().unwrap_or(false),
        "{id}: locked"
    );
    // Horos stores it only for an ROI where it was set. For others its setting counts, which
    // the file does not have.
    assert_eq!(roi.smooth, asked["smooth"].as_bool(), "{id}: smooth");
    let noted_number = |k: &str| noted.json[k].as_f64().unwrap() as f32;
    assert_eq!(roi.opacity, noted_number("opacity"), "{id}: opacity");
    assert_eq!(roi.thickness, noted_number("thickness"), "{id}: thickness");
    // The colours in the notes are not used: `-[ROI NSColor]` divides whole numbers, and gives
    // 0 for each part that is not full. The archive has the colour that was asked for, or that
    // of the settings Horos starts with.
    let color = match (id.as_str(), asked["type"].as_str().unwrap()) {
        ("ct_styled", _) => numbers(&asked["color"]),
        (_, "brush") => vec![1.0, 0.0, 0.0],
        (_, "text") => vec![1.0, 1.0, 0.0],
        _ => vec![0.3, 1.0, 0.3],
    };
    for (ours, asked) in roi.color.iter().zip(color) {
        // Horos keeps whole numbers up to 65535, and cuts.
        assert!(
            (f64::from(*ours) - asked).abs() < 1.6e-5,
            "{id}: colour {:?}",
            roi.color
        );
    }
}

#[test]
fn archives_of_single_rois() {
    let session = session!();
    let mut count = 0;
    for (task, _) in TASKS {
        for noted in session.notes(task) {
            let rois = decode_rois(&session.file(&format!("{}.roi", noted.id))).unwrap();
            let [Ok(archived)] = rois.as_slice() else {
                panic!("{}", noted.id)
            };
            check(&archived.to_roi().unwrap(), &noted, &session);
            count += 1;
        }
    }
    assert_eq!(count, 31);
}

/// Horos has written these files. Ours for the same ROIs have the same content. Their bytes differ
/// only where Horos prints more digits of a number than it takes to read it again.
#[test]
fn files_are_written_as_horos_does_it() {
    use viewer_roi::horos::{ArchivedRoi, decode_series, encode_rois, encode_series};
    fn good(all: Vec<Result<ArchivedRoi, ImportError>>) -> Vec<ArchivedRoi> {
        all.into_iter().map(Result::unwrap).collect()
    }
    let session = session!();
    let (mut near, mut all) = (0, 0);
    for (task, _) in TASKS {
        for noted in session.notes(task) {
            let theirs = session.file(&format!("{}.roi", noted.id));
            let rois = good(decode_rois(&theirs).unwrap());
            let ours = encode_rois(&rois).unwrap();
            assert_eq!(good(decode_rois(&ours).unwrap()), rois, "{}", noted.id);
            // Through our own model, which has no place for some of it.
            if let Ok(roi) = rois[0].to_roi() {
                let place = Place {
                    spacing: rois[0].pixel_spacing,
                    origin: rois[0].image_origin,
                };
                let again = ArchivedRoi::from_roi(&roi, place).unwrap();
                assert_eq!(again.kind, rois[0].kind);
                let mut wanted = roi.clone();
                if let Shape::Brush(mask) = &mut wanted.shape {
                    // Only what is empty at its edges is left out.
                    *mask = mask.cropped();
                }
                assert!(again.to_roi().unwrap() == wanted, "{}", noted.id);
                assert_eq!(again.points, rois[0].points, "{}", noted.id);
            }
            all += 1;
            near += usize::from(ours.len().abs_diff(theirs.len()) < 200);
        }
        let theirs = session.file(&format!("{task}.rois_series"));
        let mut volumes = decode_series(&theirs).unwrap();
        assert_eq!(volumes.len(), 1);
        let images: Vec<_> = volumes.remove(0).into_iter().map(good).collect();
        let ours = encode_series(&images).unwrap();
        let back = decode_series(&ours).unwrap().remove(0);
        assert_eq!(back.into_iter().map(good).collect::<Vec<_>>(), images);
        println!("{task}: {} images", images.len());
    }
    assert_eq!((near, all), (31, 31));
}

/// The reports in the database of Horos, and what we save of them.
#[test]
fn structured_reports() {
    let session = session!();
    let mut count = 0;
    for (task, path) in TASKS {
        let notes = session.notes(task);
        let images = session.images(path);
        let files = match task {
            "oblique" => vec!["oblique_image12_sr.dcm", "oblique_image5_sr.dcm"],
            "color" => vec!["color_image0_sr.dcm"],
            _ => vec!["ct_image0_sr.dcm"],
        };
        for file in files {
            let report = read(session.file(file), &mut |_| None).unwrap();
            assert_eq!(report.origin, Origin::Horos);
            let [image] = report.images.as_slice() else {
                panic!("{file}")
            };
            let (uid, frame) = (&image.image.sop_instance_uid, image.image.frame);
            assert_eq!(frame, 0, "{file}");
            assert!(images.contains_key(uid), "{file}: the image it belongs to");
            // Every ROI of this image once. Horos puts a new one before the others.
            let here = notes.iter().rev().filter(|n| n.uid == *uid);
            let good: Vec<_> = here.collect();
            assert_eq!(image.rois.len(), good.len(), "{file}");
            for (loaded, noted) in image.rois.iter().zip(&good) {
                assert_eq!(loaded.fidelity, Fidelity::Imported);
                check(&loaded.roi, noted, &session);
            }
            assert!(report.problems.is_empty(), "{file}");
            count += good.len();

            // Saved in the new format and read again, nothing is lost.
            let source = SourceImage::of_file(&images[uid], 0).unwrap();
            let rois: Vec<Roi> = image.rois.iter().map(|r| r.roi.clone()).collect();
            let entries = rois.iter().cloned().map(Into::into).collect();
            let set = viewer_roi_store::RoiSet {
                header: viewer_roi_store::Header::of_file(&images[uid]).unwrap(),
                images: vec![viewer_roi_store::ImageRois {
                    image: source,
                    rois: entries,
                }],
            };
            let again = common::load(&common::save(&set));
            let again: Vec<Roi> = again.images[0].rois.iter().map(|r| r.roi.clone()).collect();
            assert!(again == rois, "{file}: round trip");
        }
    }
    assert_eq!(count, 31);
}

/// `.rois_series` has lists of lists, by movie and by position of the image in the window
/// where it was saved, without a UID. Taking one for a list of ROIs would put all of them on
/// one image, so it must not look like one.
#[test]
fn series_files_are_refused() {
    let session = session!();
    for (task, _) in TASKS {
        let rois = decode_rois(&session.file(&format!("{task}.rois_series"))).unwrap();
        assert!(!rois.is_empty());
        assert!(
            rois.iter().all(|r| *r == Err(ImportError::NotRois)),
            "{task}"
        );
    }
}

fn near(ours: Option<f64>, horos: f64, relative: f64, what: &str) {
    let ours = ours.unwrap_or_else(|| panic!("{what}: none"));
    let difference = (ours - horos).abs();
    assert!(
        difference <= relative * horos.abs(),
        "{what}: {ours}, Horos {horos}"
    );
}

/// Every value of Horos is explained: it is ours, or it comes from the rule described at
/// `viewer_roi`, which `horos_rule` imitates.
#[test]
fn measurements() {
    // Horos keeps these numbers with 24 bits.
    const FLOAT: f64 = 2e-7;
    let session = session!();
    for (task, path) in TASKS {
        let images = session.images(path);
        for noted in session.notes(task) {
            let archive = session.file(&format!("{}.roi", noted.id));
            let archived = decode_rois(&archive).unwrap().remove(0).unwrap();
            let (id, roi) = (&noted.id, archived.to_roi().unwrap());
            let file = &images[&noted.uid];
            let frame = file.decode_frame(0).unwrap();
            let (spacing, cm) = spacing(file, &frame);
            let data = &noted.json["dataString"];
            match &roi.shape {
                // Horos writes nothing beside it, and measures the outline.
                Shape::Axis(_) => continue,
                Shape::Perpendicular { .. } => {
                    let shown = |(name, mm): (&str, f64)| match mm {
                        v if v < 10.0 => format!("{name}: {v:.2} mm"),
                        v => format!("{name}: {:.2} cm", v / 10.0),
                    };
                    let parts = viewer_roi::parts(&roi.shape, spacing)
                        .into_iter()
                        .map(shown);
                    let horos = noted.json["text_on_screen"].as_array().unwrap();
                    let horos = horos[1..5].iter().map(|v| v.as_str().unwrap().to_owned());
                    assert_eq!(parts.collect::<Vec<_>>(), horos.collect::<Vec<_>>());
                    continue;
                }
                _ => {}
            }
            let curved = roi.outline().as_ref() != &roi.shape;
            let open = matches!(roi.shape, Shape::OpenPolygon(_));
            let brush = matches!(roi.shape, Shape::Brush(_));
            let cobb = matches!(roi.shape, Shape::Cobb { .. });

            let area = data["AreaCM2"].as_f64().or(data["AreaPIX2"].as_f64());
            if let Some(horos) = area.filter(|_| !(cobb || open && curved)) {
                // On a curve Horos takes straight pieces of 0.2 pixel.
                let part = if curved { 6e-5 } else { 5.0 * FLOAT };
                near(roi.area(spacing).map(|a| a * cm * cm), horos, part, id);
            }
            if let Some(horos) = data["Length"].as_f64().filter(|_| !(cobb || brush)) {
                // Through the control points, also where the ROI is a curve.
                let straight = Roi {
                    smooth: Some(false),
                    ..roi.clone()
                };
                let length = straight.length(spacing).or(straight.perimeter(spacing));
                // The 200 sides of an oval are shorter than the arc by (pi / 200)^2 / 6.
                let oval = matches!(roi.shape, Shape::Oval { .. });
                let part = if oval { 5e-5 } else { 5.0 * FLOAT };
                near(length.map(|l| l * cm), horos, part, id);
            }
            if let Some(horos) = data["Angle"].as_f64() {
                near(
                    viewer_roi::angle_degrees(&roi.shape, spacing),
                    horos,
                    5.0 * FLOAT,
                    id,
                );
            }

            let horos = &noted.json["computeROI"];
            if horos["mean"].is_null() || cobb {
                continue;
            }
            // One pixel has no deviation.
            let get = |k: &str| horos[k].as_f64().unwrap_or(0.0) as f32;
            let whole = match (&roi.shape, outline(&noted.json, &archived)) {
                (Shape::Brush(_) | Shape::Point(_), _) => {
                    let ours = roi.statistics(&frame, Channel::Value).unwrap();
                    let sd = ours.sd.unwrap_or(0.0) as f32;
                    (
                        ours.count as usize,
                        ours.mean as f32,
                        sd,
                        ours.min as f32,
                        ours.max as f32,
                    )
                }
                (_, Some(outline)) => horos_statistics(&outline, &frame),
                _ => continue,
            };
            let count = (get("total") / get("mean")).round() as usize;
            assert_eq!(whole.0, count, "{id}: pixels");
            near(Some(whole.1.into()), get("mean").into(), 5.0 * FLOAT, id);
            near(Some(whole.2.into()), get("dev").into(), 5.0 * FLOAT, id);
            assert_eq!((whole.3, whole.4), (get("min"), get("max")), "{id}");
        }
    }
}

fn polygon(points: &[(f64, f64)]) -> Vec<Point> {
    points
        .iter()
        .map(|&(x, y)| Point::new(x - 0.5, y - 0.5))
        .collect()
}

fn ct_shapes() -> [(Roi, f64, f64); 6] {
    let closed = [
        (30.0, 90.0),
        (55.0, 84.0),
        (62.0, 104.0),
        (44.0, 116.0),
        (28.0, 108.0),
    ];
    let open = [(70.0, 20.0), (85.0, 30.0), (80.0, 45.0), (100.0, 52.0)];
    let plain = |shape| Roi {
        smooth: Some(false),
        ..Roi::new(shape)
    };
    let rect = Shape::Rect {
        a: Point::new(13.5, 59.5),
        b: Point::new(43.5, 81.5),
    };
    let oval = Shape::Oval {
        center: Point::new(87.5, 39.5),
        rx: 14.0,
        ry: 9.0,
    };
    let line = Shape::Length {
        a: Point::new(19.5, 29.5),
        b: Point::new(89.5, 75.0),
    };
    [
        (Roi::new(line), f64::NAN, 5.522_466),
        (Roi::new(rect), 2.887_764, 6.879_267),
        (Roi::new(oval), 1.731_961, 4.835_984),
        (
            plain(Shape::ClosedPolygon(polygon(&closed))),
            3.242_171,
            6.914_468,
        ),
        (
            plain(Shape::OpenPolygon(polygon(&open))),
            0.339_093,
            3.639_977,
        ),
        // The length is the one that Horos shows beside the ROI, with three digits.
        (
            Roi::new(Shape::ClosedPolygon(polygon(&closed))),
            4.293_574,
            7.365,
        ),
    ]
}

/// Area in cm2 and length in cm of Horos 4.0.1 on `CT_small.dcm`.
#[test]
fn areas_and_lengths_of_horos() {
    let spacing = Spacing::millimetres(0.661_468, 0.661_468).unwrap();
    for (roi, area, length) in ct_shapes() {
        let ours = roi.length(spacing).or(roi.perimeter(spacing));
        near(ours.map(|l| l / 10.0), length, 7e-5, "length");
        if !area.is_nan() {
            near(roi.area(spacing).map(|a| a / 100.0), area, 4e-5, "area");
        }
    }
}

/// The exact values of two curves: a dense linear system and 200 000 steps for each piece in
/// numpy. Horos stops up to 0.2 pixel before the end of the open one (area 0.386401, length
/// 3.824), and has 4.293574 for the area of the closed one.
#[test]
fn curves_are_closer_to_the_exact_values_than_those_of_horos() {
    let spacing = Spacing::millimetres(0.661_468, 0.661_468).unwrap();
    let open = polygon(&[(70.0, 20.0), (85.0, 30.0), (80.0, 45.0), (100.0, 52.0)]);
    let open = Roi::new(Shape::OpenPolygon(open));
    let closed = &ct_shapes()[5].0;
    near(open.length(spacing), 38.329_41, 2e-6, "length, open");
    near(open.area(spacing), 39.793_2, 1e-5, "area, open");
    near(closed.perimeter(spacing), 73.647_41, 2e-6, "length, closed");
    near(closed.area(spacing), 429.368_3, 1e-5, "area, closed");
}

/// Mean, deviation, minimum and maximum of Horos on `CT_small.dcm`: by its own rule, which
/// takes a row and a column too many, and ours from the pixels counted by hand.
#[test]
fn statistics_of_a_rectangle_in_ct_small() {
    let Some(corpus) = std::env::var_os("VIEWER_CORPUS") else {
        println!("SKIPPED: VIEWER_CORPUS is not set");
        return;
    };
    let path = std::path::Path::new(&corpus).join("data/pydicom/CT_small.dcm");
    let frame = DicomFile::open(&path).unwrap().decode_frame(0).unwrap();
    let values = values(&frame);
    let block = |columns: usize, rows: usize| -> (f64, f64) {
        let row = |y: usize| {
            values[y * 128 + 14..][..columns]
                .iter()
                .map(|&v| f64::from(v))
        };
        let all: Vec<f64> = (60..60 + rows).flat_map(row).collect();
        let (n, sum) = (all.len() as f64, all.iter().sum::<f64>());
        let squares: f64 = all.iter().map(|v| (v - sum / n).powi(2)).sum();
        (sum / n, (squares / (n - 1.0)).sqrt())
    };
    // 30 x 22 was asked for.
    let (mean, sd) = block(31, 23);
    near(Some(mean), 133.009_81, 1e-6, "mean of Horos");
    near(Some(sd), 152.657_00, 1e-6, "deviation of Horos");
    let (mean, sd) = block(30, 22);
    let ours = ct_shapes()[1].0.statistics(&frame, Channel::Value).unwrap();
    assert_eq!(ours.count, 660);
    near(Some(ours.mean), mean, 1e-12, "mean");
    near(ours.sd, sd, 1e-9, "deviation");
}
