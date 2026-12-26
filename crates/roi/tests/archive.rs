//! Fixtures are synthetic, see `fixtures/README.md`.

use viewer_roi::horos::{self, ArchivedRoi, ConvertError, ImportError, Kind, decode_rois};
use viewer_roi::typedstream::{self, Archive, Value};
use viewer_roi::{PictureError, Point, Shape, Spacing, area, length};

macro_rules! fixture {
    ($name:literal) => {
        include_bytes!(concat!("fixtures/", $name)).as_slice()
    };
}

const VERSIONS: [&[u8]; 15] = [
    fixture!("v01.bin"),
    fixture!("v02.bin"),
    fixture!("v03.bin"),
    fixture!("v04.bin"),
    fixture!("v05.bin"),
    fixture!("v06.bin"),
    fixture!("v07.bin"),
    fixture!("v08.bin"),
    fixture!("v09.bin"),
    fixture!("v10.bin"),
    fixture!("v11.bin"),
    fixture!("v12.bin"),
    fixture!("v13.bin"),
    fixture!("v14.bin"),
    fixture!("v15.bin"),
];
const ALL_TYPES: &[u8] = fixture!("all_types_v11.bin");
const RICH: &[u8] = fixture!("rich_v11.bin");
const SINGLE: &[u8] = fixture!("single_v11.bin");
const EMPTY: &[u8] = fixture!("empty.bin");
const LONG: &[u8] = fixture!("long_v11.bin");
const OSIRIX: &[u8] = fixture!("osirix_v15.bin");
const SCALARS: &[u8] = fixture!("scalars.bin");

fn rois(data: &[u8]) -> Vec<ArchivedRoi> {
    decode_rois(data)
        .unwrap()
        .into_iter()
        .map(Result::unwrap)
        .collect()
}

fn p(x: f64, y: f64) -> Point {
    Point::new(x, y)
}

#[test]
fn every_version_decodes() {
    for (data, version) in VERSIONS.into_iter().zip(1..) {
        let [r] = &rois(data)[..] else {
            panic!("one ROI expected")
        };
        assert_eq!((r.version, r.kind), (version, Kind::ClosedPolygon));
        assert_eq!(r.points, [p(10.0, 10.0), p(20.5, 10.0), p(10.0, 30.25)]);
        assert_eq!((r.thickness, r.fill, r.opacity), (2.0, false, 0.5));
        assert_eq!(r.color, [65535.0, 32639.0, 0.0]);
        assert_eq!(
            (r.name.as_deref(), r.comments.as_deref()),
            (Some("triangle"), Some(""))
        );
        assert_eq!(
            r.pixel_spacing,
            [0.5, if version >= 2 { 0.75 } else { 0.5 }]
        );
        assert_eq!(r.image_origin, p(-120.5, 33.25));
        assert_eq!(
            r.text_box_offset,
            if version >= 4 { [3.0, -4.0] } else { [0.0; 2] }
        );
        assert_eq!(r.calcium_threshold, if version >= 5 { 90 } else { 0 });
        assert_eq!(r.group_id, if version >= 6 { 12345.5 } else { 0.0 });
        // The number of the group has a meaning only beside others.
        let group = (version >= 6).then(|| 12345.5_f64.to_bits());
        assert_eq!(r.to_roi().unwrap().group, group);
        assert!(r.display_text && r.selectable && !r.aliased);
        assert_eq!(r.locked, version >= 9);
        assert_eq!(r.spline, None);
        assert_eq!(
            r.study_instance_uid.as_deref(),
            (version >= 12).then_some("1.2.3.4.5")
        );
        assert_eq!(r.z_location, (version >= 15).then_some(42.5));
        // What the archive does not say stays unknown.
        assert_eq!(r.to_roi().unwrap().smooth, None);
    }
}

#[test]
fn every_kind_decodes_and_converts() {
    let all = rois(ALL_TYPES);
    let shapes: Vec<_> = all.iter().map(|r| r.to_roi().map(|r| r.shape)).collect();
    let q = |x: f64, y: f64| p(x - 0.5, y - 0.5);
    let expected = [
        Ok(Shape::Length {
            a: q(1.5, 2.5),
            b: q(4.5, 6.5),
        }),
        Ok(Shape::Rect {
            a: q(10.0, 20.0),
            b: q(40.0, 60.0),
        }),
        Ok(Shape::Oval {
            center: q(50.0, 60.0),
            rx: 10.0,
            ry: 5.0,
        }),
        Ok(Shape::OpenPolygon(vec![
            q(0.0, 0.0),
            q(10.0, 0.0),
            q(10.0, 10.0),
            q(0.5, 0.5),
        ])),
        Ok(Shape::ClosedPolygon(vec![
            q(0.0, 0.0),
            q(10.0, 0.0),
            q(10.0, 10.0),
        ])),
        Ok(Shape::Angle {
            a: q(0.0, 0.0),
            vertex: q(10.0, 0.0),
            b: q(10.0, 10.0),
        }),
        Ok(Shape::Text {
            at: q(5.0, 6.0),
            text: "Gr\u{f6}\u{df}e \u{65e5}\u{672c}".into(),
        }),
        Ok(Shape::Arrow {
            head: q(1.0, 2.0),
            tail: q(3.0, 4.0),
        }),
        Ok(Shape::Pencil(vec![
            q(0.0, 0.0),
            q(5.0, 1.0),
            q(6.0, 6.0),
            q(1.0, 5.0),
        ])),
        Ok(Shape::Point(q(12.25, 13.75))),
    ];
    assert_eq!(shapes[..10], expected);
    let Ok(Shape::Brush(mask)) = &shapes[10] else {
        panic!("brush expected")
    };
    assert_eq!((mask.bounds(), mask.count()), ((7, 9, 16, 16), 128));
    assert!(!mask.contains(7, 9) && mask.contains(8, 9));
    let cobb = Shape::Cobb {
        first: [q(0.0, 0.0), q(10.0, 0.0)],
        second: [q(0.0, 5.0), q(10.0, 15.0)],
    };
    assert_eq!(shapes[11], Ok(cobb));
    assert_eq!(
        all[12].layer_image.as_deref(),
        Some(b"not a real png".as_slice())
    );
    // Its picture is made up.
    let no_picture = ConvertError::Picture(PictureError::OtherFormat);
    assert_eq!(shapes[12], Err(no_picture));
    let points = |i: usize| {
        all[i]
            .points
            .iter()
            .map(|p| q(p.x, p.y))
            .collect::<Vec<_>>()
    };
    let axis = points(13);
    assert_eq!(shapes[13], Ok(Shape::Axis(axis[..4].try_into().unwrap())));
    let tagt = points(14);
    let expected = Shape::Perpendicular {
        line: [tagt[4], tagt[5]],
        ends: [tagt[1], tagt[3]],
        aspect: 1.0,
    };
    assert_eq!(shapes[14], Ok(expected));
    assert_eq!(all.len(), 15);

    // Measured in real units: a 3-4-5 triangle with 0.5 x 0.75 mm pixels.
    let [col, row] = all[0].pixel_spacing;
    let mm = Spacing::millimetres(col, row).unwrap();
    let line = shapes[0].as_ref().unwrap();
    assert!((length(line, mm).unwrap() - 1.5f64.hypot(3.0)).abs() < 1e-12);
    assert_eq!(
        area(shapes[1].as_ref().unwrap(), mm),
        Some(30.0 * 40.0 * 0.375)
    );
}

#[test]
fn optional_fields_single_empty_and_padding() {
    let [r] = &rois(RICH)[..] else {
        panic!("one ROI expected")
    };
    assert_eq!(
        (r.name.as_deref(), r.comments.as_deref()),
        (None, Some("line one\nline two"))
    );
    assert_eq!(r.z_positions, [0.0, 300.0, 600.0]);
    assert_eq!(r.text_lines[4].as_deref(), Some("text 5"));
    assert_eq!(r.spline, Some(true));
    assert_eq!(r.to_roi().unwrap().smooth, Some(true));

    assert_eq!(rois(SINGLE), rois(VERSIONS[10]));
    assert_eq!(rois(EMPTY), []);
    // DICOM pads an odd-length value with a zero byte.
    assert_eq!(rois(&[EMPTY, &[0]].concat()), []);
    assert_eq!(rois(LONG)[0].brush.as_ref().unwrap().count(), 20_000);
}

#[test]
fn osirix_rotation_is_never_dropped() {
    let all = rois(OSIRIX);
    assert_eq!(
        (all[0].kind, all[0].oval_angles),
        (Kind::OvalAngle, Some([0.25, 1.5]))
    );
    assert_eq!(all[1].kind, Kind::Ball);
    assert_eq!(all[2].rotation, 30.0);
    assert_eq!(all[2].to_roi(), Err(ConvertError::Rotated));
}

#[test]
fn scalar_encodings() {
    let a = Archive::parse(SCALARS).unwrap();
    let [Value::Object(root)] = a.roots() else {
        panic!("one root expected")
    };
    let last: Vec<_> = a.values(*root)[1..]
        .iter()
        .map(|v| match v {
            Value::Object(id) => a.values(*id).last().unwrap().clone(),
            _ => panic!("object expected"),
        })
        .collect();
    let ints = [0x1122334455667788, -110, -111, 70000, 4_000_000_000, 200];
    assert_eq!(last[..6], ints.map(Value::Int));
    assert_eq!(last[6], Value::Real(0.1));
    let pair = |a, b| Value::List(vec![Value::Real(a), Value::Real(b)]);
    assert_eq!(last[7], Value::List(vec![pair(1.0, 2.5), pair(3.0, 4.0)]));
    assert_eq!(decode_rois(SCALARS).unwrap()[0], Err(ImportError::NotRois));
}

/// `@` group holding an NSArray of one NSNumber, hand-written as a PowerPC Mac would.
#[test]
fn big_endian() {
    let data = b"\x04\x0btypedstream\x81\x03\xe8\x84\x01@\x84\x84\x84\x08NSNumber\x00\x85\
        \x84\x01*\x84\x84\x01d\x95\x83\x3f\xf8\0\0\0\0\0\0\x86";
    let a = Archive::parse(data).unwrap();
    let [Value::Object(id)] = a.roots() else {
        panic!("one root expected")
    };
    assert!(a.is_kind_of(*id, "NSNumber"));
    assert_eq!(a.values(*id), [Value::Bytes(b"d"), Value::Real(1.5)]);
}

#[test]
fn wrong_formats() {
    let bad = |d: &[u8]| decode_rois(d).unwrap_err();
    let signature = ImportError::Archive(typedstream::Error::BadSignature);
    assert_eq!(bad(b""), signature);
    assert_eq!(
        bad(b"bplist00\xd4\x01\x02\x03\x04\x05\x06\x07\x08"),
        signature
    );
    assert_eq!(
        bad(b"\x04\x0bstreamtyped\x81\xe8\x03"),
        ImportError::NotRois
    );

    // One damaged ROI does not hide the others: spoil one coordinate.
    let mut data = ALL_TYPES.to_vec();
    let at = data.windows(10).position(|w| w == b"{1.5, 2.5}").unwrap();
    data[at + 1] = b'x';
    let result = decode_rois(&data).unwrap();
    assert!(matches!(result[0], Err(ImportError::BadField(_))));
    assert_eq!(result.iter().filter(|r| r.is_ok()).count(), 14);

    // Class version 16.
    let mut data = SINGLE.to_vec();
    let at = data.windows(4).position(|w| w == b"ROI\x0b").unwrap();
    data[at + 3] = 16;
    assert_eq!(
        decode_rois(&data).unwrap()[0],
        Err(ImportError::UnsupportedVersion(16))
    );
}

/// Decodes everything reachable; the point is that nothing panics or hangs.
fn exercise(data: &[u8]) {
    let mut limits = horos::Limits::default();
    limits.archive.max_nodes = 100_000;
    limits.max_output = 1 << 20;
    if let Ok(list) = horos::decode_rois_with_limits(data, limits) {
        for r in list.into_iter().flatten() {
            let _ = r
                .to_roi()
                .map(|r| (r.area(Spacing::PIXELS), r.shape.handles()));
        }
    }
}

#[test]
fn damaged_input_never_panics() {
    // Every truncation, and every byte replaced by tags and odd values.
    for data in [ALL_TYPES, RICH, VERSIONS[14], OSIRIX, SCALARS] {
        for i in 0..data.len() {
            exercise(&data[..i]);
            let mut copy = data.to_vec();
            for b in [0, 0x7f, 0x82, 0x84, 0x86, 0x92] {
                copy[i] = b;
                exercise(&copy);
            }
        }
    }
    // Random damage in several places (xorshift, fixed seed).
    let mut seed = 0x9e37_79b9_7f4a_7c15u64;
    let mut random = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed as usize
    };
    for _ in 0..5_000 {
        let mut copy = [ALL_TYPES, RICH, OSIRIX, SCALARS][random() % 4].to_vec();
        for _ in 0..1 + random() % 8 {
            let size = copy.len();
            let (from, to, len) = (random() % size, random() % size, 1 + random() % 24);
            let end = (from + len).min(size);
            match random() % 3 {
                0 => copy[to] = random() as u8,
                1 => copy.copy_within(from..end, to.min(size - (end - from))),
                _ => drop(copy.drain(from..end)),
            }
        }
        exercise(&copy);
    }
}

#[test]
fn hostile_input_is_bounded() {
    use typedstream::Error;
    let header = b"\x04\x0bstreamtyped\x81\xe8\x03".as_slice();
    let parse = |body: &[u8]| Archive::parse(&[header, body].concat()).map(|_| ());

    // Lengths far beyond the input, negative, and an array of nothing.
    assert_eq!(
        parse(b"\x84\x01+\x82\xff\xff\xff\x7f"),
        Err(Error::UnexpectedEnd)
    );
    assert!(matches!(parse(b"\x84\x01+\xff"), Err(Error::Malformed(_))));
    assert_eq!(
        parse(b"\x84\x10[4000000000000c]"),
        Err(Error::UnexpectedEnd)
    );
    assert_eq!(
        parse(b"\x84\x12[999999999999{a=}]"),
        Err(Error::LimitExceeded)
    );
    // An unnamed struct is an error too, not a loop.
    assert!(matches!(
        parse(b"\x84\x0d[999999999{}]"),
        Err(Error::UnsupportedType(_))
    ));

    // Endless nesting, on a stack of the size of a Windows main thread or less.
    let nested = [header, b"\x84\x01@", &b"\x84\x85\x92".repeat(100_000)].concat();
    let result = std::thread::Builder::new()
        .stack_size(512 << 10)
        .spawn(move || Archive::parse(&nested).map(|_| ()))
        .unwrap()
        .join()
        .unwrap();
    assert_eq!(result, Err(Error::LimitExceeded));

    // A class that is its own superclass.
    let own = parse_kind(&[header, b"\x84\x01@\x84\x84\x84\x01A\x00\x93\x86"].concat());
    assert_eq!(own, Some(false));

    // Many references to one large ROI.
    let mut many = LONG[..LONG.len() - 1].to_vec();
    let count = many.windows(3).position(|w| w == b"\x01i\x01").unwrap() + 2;
    many.splice(count..=count, [0x82, 0x40, 0x42, 0x0f, 0x00]); // 1,000,000
    // Object 0 is the array, 3 the ROI (1 and 2 are classes); "@" is string 0.
    many.extend(b"\x92\x95".repeat(999_999));
    many.push(0x86);
    let limits = horos::Limits::default();
    assert_eq!(
        horos::decode_rois_with_limits(&many, limits),
        Err(ImportError::TooLarge)
    );
}

fn parse_kind(data: &[u8]) -> Option<bool> {
    let a = Archive::parse(data).ok()?;
    match a.roots() {
        [Value::Object(id)] => Some(a.is_kind_of(*id, "ROI")),
        _ => None,
    }
}
