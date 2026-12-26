//! Files for Horos. Where Apple's own writer has made the same ROIs, the bytes are compared
//! (see `fixtures/README.md`), which no reader of ours has a part in.

use std::sync::Arc;
use viewer_roi::horos::{
    ArchivedRoi, ConvertError, ImportError, Kind, Limits, Place, WriteError, decode_rois,
    decode_series, decode_series_with_limits, encode_rois, encode_series,
};
use viewer_roi::{Layer, Mask, Picture, PictureError, Point, Roi, Shape};

macro_rules! fixture {
    ($name:literal) => {
        include_bytes!(concat!("fixtures/", $name)).as_slice()
    };
}

fn good<T, E: std::fmt::Debug>(all: Vec<Result<T, E>>) -> Vec<T> {
    all.into_iter().map(Result::unwrap).collect()
}

fn p(x: f64, y: f64) -> Point {
    Point::new(x, y)
}

const PLACE: Place = Place {
    spacing: [0.5, 0.75],
    origin: Point::new(-120.5, 33.25),
};

#[test]
fn the_bytes_are_those_of_apples_writer() {
    // Horos has lists that can be changed (NSMutableArray) in each place.
    let file = fixture!("plain_v11.bin");
    let rois = good(decode_rois(file).unwrap());
    assert_eq!(encode_rois(&rois).unwrap(), file);
    let file = fixture!("series_v11.bin");
    let volumes = decode_series(file).unwrap();
    let [images] = <[_; 1]>::try_from(volumes).unwrap();
    let images: Vec<_> = images.into_iter().map(good).collect();
    let counts: Vec<_> = images.iter().map(Vec::len).collect();
    assert_eq!(counts, [2, 0, 1]);
    assert_eq!(encode_series(&images).unwrap(), file);
    assert!(decode_rois(&encode_rois(&[]).unwrap()).unwrap().is_empty());
}

fn picture() -> Arc<Picture> {
    let rgba = (0..6 * 4 * 4).map(|i| (i * 37 % 256) as u8).collect();
    Arc::new(Picture::new(6, 4, rgba).unwrap())
}

fn one_of_each() -> Vec<Roi> {
    let ring = vec![p(1.25, 2.5), p(20.0, 3.0), p(15.0, 30.5), p(4.0, 21.0)];
    let mut data = vec![255; 12];
    data[0] = 0;
    let shapes = [
        Shape::Length {
            a: p(1.0, 2.0),
            b: p(30.5, 40.25),
        },
        Shape::Angle {
            a: p(0.0, 0.0),
            vertex: p(10.0, 0.0),
            b: p(10.0, 10.0),
        },
        Shape::Cobb {
            first: [p(0.0, 1.0), p(2.0, 3.0)],
            second: [p(4.0, 5.0), p(6.0, 7.5)],
        },
        Shape::Axis([p(1.0, 1.5), p(9.0, 2.0), p(10.0, 40.0), p(2.0, 41.25)]),
        Shape::Perpendicular {
            line: [p(1.0, 2.0), p(31.0, 2.0)],
            ends: [p(7.5, 12.0), p(16.0, 22.5)],
            aspect: 1.0,
        },
        Shape::Rect {
            a: p(3.0, 4.0),
            b: p(13.5, 24.25),
        },
        Shape::Oval {
            center: p(40.0, 41.0),
            rx: 7.5,
            ry: 3.25,
        },
        Shape::ClosedPolygon(ring.clone()),
        Shape::OpenPolygon(ring.clone()),
        Shape::Pencil(ring),
        Shape::Point(p(12.0, 13.0)),
        Shape::Text {
            at: p(5.0, 6.0),
            text: "Gr\u{f6}\u{df}e\n\u{65e5}\u{672c}".into(),
        },
        Shape::Arrow {
            head: p(1.0, 2.0),
            tail: p(30.0, 4.0),
        },
        Shape::Brush(Mask::new(7, -2, 4, 3, data).unwrap()),
        Shape::Layer(Layer::on_pixels(picture(), 11, -10)),
    ];
    let name = |(i, shape): (usize, Shape)| {
        let curve = matches!(
            shape,
            Shape::ClosedPolygon(_) | Shape::OpenPolygon(_) | Shape::Pencil(_)
        );
        let text = match &shape {
            Shape::Text { text, .. } => Some(text.clone()),
            _ => None,
        };
        Roi {
            smooth: curve.then_some(i % 2 == 0),
            name: text.unwrap_or(format!("Number {i}")),
            comments: format!("made up {i}"),
            color: [1.0, 0.0, (i as f32 * 1000.0) / 65535.0],
            opacity: 0.75,
            thickness: 3.0,
            locked: i % 3 == 0,
            selectable: i % 4 != 0,
            group: (i > 8).then_some(700_000_000.25_f64.to_bits()),
            ..Roi::new(shape)
        }
    };
    shapes.into_iter().enumerate().map(name).collect()
}

fn archived(rois: &[Roi]) -> Vec<ArchivedRoi> {
    let one = |r| ArchivedRoi::from_roi(r, PLACE).unwrap();
    rois.iter().map(one).collect()
}

#[test]
fn every_kind_comes_back() {
    let rois = one_of_each();
    let there = archived(&rois);
    let file = encode_rois(&there).unwrap();
    let back = good(decode_rois(&file).unwrap());
    assert_eq!(back, there);
    for (back, roi) in back.iter().zip(&rois) {
        assert_eq!(&back.to_roi().unwrap(), roi);
        assert_eq!(back.pixel_spacing, [0.5, 0.75]);
        assert_eq!(back.image_origin, p(-120.5, 33.25));
        assert_eq!(back.version, 11);
    }
    // An integer is the corner of a pixel there, and its centre here.
    assert_eq!(back[0].points, [p(1.5, 2.5), p(31.0, 40.75)]);
    assert_eq!(back[5].rect, [3.5, 4.5, 10.5, 20.25]);
    assert_eq!(back[6].rect, [40.5, 41.5, 7.5, 3.25]);
    assert_eq!(back[13].brush.as_ref().unwrap().bounds(), (7, -2, 4, 3));
    assert_eq!(back[14].kind, Kind::Layer);
    let corners = [p(11.0, -10.0), p(17.0, -10.0), p(17.0, -6.0), p(11.0, -6.0)];
    assert_eq!(back[14].points, corners);
}

#[test]
fn a_series_comes_back() {
    let all = archived(&one_of_each());
    let images = [Vec::new(), all.clone(), Vec::new(), all[..2].to_vec()];
    let file = encode_series(&images).unwrap();
    let volumes = decode_series(&file).unwrap();
    let back: Vec<Vec<_>> = volumes.into_iter().flatten().map(good).collect();
    assert_eq!(back, images);
    // Each kind of file is not taken for the other one.
    let inner = decode_rois(&file).unwrap();
    assert_eq!(inner, [Err(ImportError::NotRois)]);
    let other = encode_rois(&all).unwrap();
    assert_eq!(decode_series(&other), Err(ImportError::NotRois));
}

/// By hand: a sagittal image has its rows along y and its columns along -z.
#[test]
fn the_origin_is_measured_along_the_image() {
    let directions = [[0.0, 1.0, 0.0], [0.0, 0.0, -1.0]];
    let place = Place::new(Some([0.5, 2.0]), Some(([7.0, -100.0, 250.0], directions)));
    assert_eq!(place.origin, p(-100.0, -250.0));
    assert_eq!(place.spacing, [0.5, 2.0]);
    let unknown = Place::new(None, None);
    assert_eq!((unknown.spacing, unknown.origin), ([0.0; 2], p(0.0, 0.0)));
}

#[test]
fn what_cannot_be_written_is_said() {
    let try_it = |shape| {
        let roi = ArchivedRoi::from_roi(&Roi::new(shape), PLACE)?;
        encode_rois(&[roi]).map(|_| ())
    };
    let empty = Mask::new(0, 0, 2, 2, vec![0; 4]).unwrap();
    assert_eq!(try_it(Shape::Brush(empty)), Err(WriteError::Empty));
    let none = Shape::ClosedPolygon(Vec::new());
    assert_eq!(try_it(none), Err(WriteError::Empty));
    for bad in [f64::NAN, f64::INFINITY, 1e300] {
        let shape = Shape::Point(p(bad, 0.0));
        assert_eq!(try_it(shape), Err(WriteError::BadNumber));
    }
    let mut roi = archived(&one_of_each()).remove(0);
    roi.kind = Kind::Ball;
    let wrong = Err(WriteError::Unsupported(Kind::Ball));
    assert_eq!(encode_rois(std::slice::from_ref(&roi)), wrong);
    assert_eq!(encode_series(&[vec![], vec![roi]]), wrong);
}

/// Groups of ours have any bits as their number, some of which are no number as a time.
#[test]
fn groups_stay_groups() {
    let numbers = [1, u64::MAX, 0x7ff0_0000_0000_0000, 700_u64];
    let mut found = std::collections::HashSet::new();
    for group in numbers {
        let mut roi = Roi::new(Shape::Point(p(1.0, 1.0)));
        roi.group = Some(group);
        let there = ArchivedRoi::from_roi(&roi, PLACE).unwrap();
        let file = encode_rois(&[there.clone(), there]).unwrap();
        let back = good(decode_rois(&file).unwrap());
        let groups: Vec<_> = back.iter().map(|r| r.to_roi().unwrap().group).collect();
        assert!(groups[0].is_some() && groups[0] == groups[1], "{group}");
        found.insert(groups[0]);
    }
    assert_eq!(found.len(), numbers.len());
}

#[test]
fn pictures_are_checked() {
    assert_eq!(Picture::new(2, 2, vec![0; 15]), None);
    assert_eq!(Picture::new(0, 2, Vec::new()), None);
    assert_eq!(Picture::new(1 << 20, 1 << 20, Vec::new()), None);
    let png = picture().to_png().unwrap();
    assert_eq!(Picture::from_png(&png).as_ref(), Ok(&*picture()));
    assert_eq!(
        Picture::from_png(b"\0\0\0\x0cjP  "),
        Err(PictureError::OtherFormat)
    );
    for end in 8..png.len() {
        let _ = Picture::from_png(&png[..end]);
    }
    assert!(Picture::from_png(&png[..40]).is_err());
    // A header that promises 60000 x 60000 pixels, with the right checksum.
    let mut large = png.clone();
    large[16..24].copy_from_slice(&[0, 0, 0xEA, 0x60, 0, 0, 0xEA, 0x60]);
    let sum = crc(&large[12..29]);
    large[29..33].copy_from_slice(&sum.to_be_bytes());
    assert_eq!(Picture::from_png(&large), Err(PictureError::TooLarge));
}

fn crc(bytes: &[u8]) -> u32 {
    let step = |mut c: u32, b: &u8| {
        c ^= u32::from(*b);
        for _ in 0..8 {
            c = if c & 1 == 1 {
                0xEDB8_8320 ^ (c >> 1)
            } else {
                c >> 1
            };
        }
        c
    };
    !bytes.iter().fold(u32::MAX, step)
}

/// Horos can take the brightness of a layer as its alpha.
#[test]
fn layers_of_other_kinds() {
    let roi = Roi::new(Shape::Layer(Layer::on_pixels(picture(), 0, 0)));
    let there = ArchivedRoi::from_roi(&roi, PLACE).unwrap();
    let mut bright = there.clone();
    bright.layer_alpha = false;
    let file = encode_rois(&[bright]).unwrap();
    let back = good(decode_rois(&file).unwrap())
        .remove(0)
        .to_roi()
        .unwrap();
    let Shape::Layer(layer) = back.shape else {
        panic!("a layer")
    };
    // The first pixel is 0, 37, 74.
    assert_eq!(layer.picture.rgba()[..4], [0, 37, 74, 37]);

    let mut tinted = there.clone();
    tinted.layer_tinted = true;
    assert_eq!(tinted.to_roi(), Err(ConvertError::Tinted));
    let mut none = there;
    none.layer_image = None;
    let e = ConvertError::Picture(PictureError::OtherFormat);
    assert_eq!(none.to_roi(), Err(e));
}

/// One list that is named a million times, in one that is named a thousand times.
#[test]
fn lists_that_repeat_do_not_fill_the_memory() {
    let mut images = vec![Vec::new(); 3];
    images[1] = archived(&one_of_each()[..1]);
    let file = encode_series(&images).unwrap();
    let limits = Limits {
        max_output: 60,
        ..Limits::default()
    };
    let small = decode_series_with_limits(&file, limits);
    assert_eq!(small, Err(ImportError::TooLarge));
    for end in 0..file.len() {
        let _ = decode_series(&file[..end]);
    }
    for i in 0..file.len() {
        let mut bad = file.clone();
        bad[i] = bad[i].wrapping_add(1);
        let _ = decode_series(&bad);
    }
}
