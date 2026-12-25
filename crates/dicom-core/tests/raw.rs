//! Files with nothing but pixels. They are made here byte by byte, and the DICOM files are also
//! read by pydicom where it is.

use std::io::Cursor;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use dicom_dictionary_std::tags;
use viewer_dicom_core::*;
use viewer_types::Pixels;

fn format(kind: RawKind) -> RawFormat {
    RawFormat {
        width: 3,
        height: 2,
        frames: 2,
        kind,
        big_endian: false,
        offset: 5,
        spacing: Some([0.5, 0.75]),
        distance: Some(2.5),
    }
}

const ABOUT: RawAbout = RawAbout {
    patient_name: "Example^Jos\u{e9}",
    patient_id: "RD0001",
    study_description: "Raw Data Secondary Capture",
    date: "20250131",
    time: "123000",
    place: None,
};

/// Of two images of three by two.
fn values(kind: RawKind) -> Vec<f64> {
    let n = 12_u8;
    match kind {
        RawKind::U8 => (0..n).map(|i| f64::from(i) * 23.0).collect(),
        RawKind::I8 => (0..n).map(|i| f64::from(i) * 23.0 - 128.0).collect(),
        RawKind::U16 => (0..n).map(|i| f64::from(i) * 5957.0).collect(),
        RawKind::I16 => (0..n).map(|i| f64::from(i) * 5957.0 - 32768.0).collect(),
        // Few enough digits for the 32-bit floats of the viewer.
        RawKind::U32 => (0..n).map(|i| f64::from(i) * 268_435_456.0).collect(),
        RawKind::I32 => (0..n)
            .map(|i| f64::from(i) * 268_435_456.0 - 2_147_483_648.0)
            .collect(),
        RawKind::F32 | RawKind::F64 => (0..n).map(|i| f64::from(i) * 0.25 - 1.5).collect(),
        RawKind::Rgb8 => (0..n * 3).map(f64::from).collect(),
    }
}

fn file(kind: RawKind, big: bool) -> Vec<u8> {
    let mut out = b"HEAD!".to_vec();
    for v in values(kind) {
        let mut one = match kind {
            RawKind::U8 | RawKind::Rgb8 => vec![v as u8],
            RawKind::I8 => vec![v as i8 as u8],
            RawKind::U16 => (v as u16).to_be_bytes().to_vec(),
            RawKind::I16 => (v as i16).to_be_bytes().to_vec(),
            RawKind::U32 => (v as u32).to_be_bytes().to_vec(),
            RawKind::I32 => (v as i32).to_be_bytes().to_vec(),
            RawKind::F32 => (v as f32).to_be_bytes().to_vec(),
            RawKind::F64 => v.to_be_bytes().to_vec(),
        };
        if !big {
            one.reverse();
        }
        out.extend(one);
    }
    out
}

fn convert(format: &RawFormat, bytes: &[u8], folder: &Path) -> Result<u32, RawError> {
    let mut n = 0;
    let mut uid = || {
        n += 1;
        Ok(format!("2.25.77{n}"))
    };
    let no = AtomicBool::new(false);
    let mut file = Cursor::new(bytes);
    raw_to_dicom(format, &mut file, &ABOUT, folder, &mut uid, &no, &|_| {})
}

#[test]
fn every_type_in_both_orders() {
    for kind in RawKind::ALL {
        for big_endian in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let format = RawFormat {
                big_endian,
                ..format(kind)
            };
            let bytes = file(kind, big_endian);
            assert!(format.fit(bytes.len() as u64).unwrap().is_exact());
            assert_eq!(convert(&format, &bytes, dir.path()).unwrap(), 2);
            let files: Vec<_> = (0..2)
                .map(|i| DicomFile::open(dir.path().join(format!("{i:07}.dcm"))).unwrap())
                .collect();
            let expected = values(kind);
            for (file, expected) in files.iter().zip(expected.chunks(expected.len() / 2)) {
                let frame = file.decode_frame(0).unwrap();
                assert_eq!((frame.width, frame.height), (3, 2));
                let seen: Vec<f64> = match &frame.pixels {
                    Pixels::Gray(v) => v.iter().map(|v| f64::from(*v)).collect(),
                    Pixels::Rgba8(v) => v
                        .chunks(4)
                        .flat_map(|p| p[..3].iter().map(|v| f64::from(*v)))
                        .collect(),
                };
                assert_eq!(seen, expected, "{kind:?} {big_endian}");
                assert_eq!(frame.pixel_spacing, Some([0.5, 0.75]));
            }
            if kind != RawKind::Rgb8 {
                let volume = build_volume(&[(&files[0], 0), (&files[1], 0)]).unwrap();
                assert_eq!(volume.slice_step, [0.0, 0.0, 2.5]);
            }
            let name = files[0].data_set().get(tags::PATIENT_NAME).unwrap();
            assert_eq!(name.to_str().unwrap(), "Example^Jos\u{e9}");
        }
    }
}

#[test]
fn what_nobody_has_typed_is_not_in_the_files() {
    let all = [
        (None, None),
        (Some([0.5, 0.75]), None),
        (None, Some(2.5)),
        (Some([0.5, 0.75]), Some(2.5)),
    ];
    for kind in [RawKind::I16, RawKind::F32] {
        for (spacing, distance) in all {
            let dir = tempfile::tempdir().unwrap();
            let format = RawFormat {
                spacing,
                distance,
                ..format(kind)
            };
            convert(&format, &file(kind, false), dir.path()).unwrap();
            let made = DicomFile::open(dir.path().join("0000001.dcm")).unwrap();
            assert!(sides_are_unknown(&made));
            let info = made.frame_info(0).unwrap();
            assert_eq!(info.spacing.map(|s| [s.column, s.row]), spacing);
            assert_eq!(info.slice_thickness, distance);
            let whole = spacing.is_some() && distance.is_some();
            assert_eq!(
                (info.geometry.is_ok(), info.sides.is_some()),
                (whole, whole)
            );
            assert!(made.decode_frame(0).is_ok());
        }
    }
}

#[test]
fn preview() {
    // Counted by hand: the second image of 16-bit values runs from 6*5957 to 11*5957.
    let mut raw = Cursor::new(file(RawKind::U16, true));
    let big = RawFormat {
        big_endian: true,
        ..format(RawKind::U16)
    };
    let seen = raw_preview(&big, &mut raw, 1).unwrap();
    assert_eq!(seen.size, [3, 2]);
    assert_eq!(seen.range, [35742.0, 65527.0]);
    assert_eq!(
        seen.rgb,
        [0, 51, 102, 153, 204, 255].map(|v| [v; 3]).concat()
    );
    // 1300 by 700: every third column and row.
    let large = RawFormat {
        width: 1300,
        height: 700,
        frames: 1,
        offset: 0,
        ..format(RawKind::U8)
    };
    let bytes: Vec<u8> = (0..1300 * 700).map(|i| ((i % 1300) / 6) as u8).collect();
    let seen = raw_preview(&large, &mut Cursor::new(bytes), 0).unwrap();
    assert_eq!(seen.size, [434, 234]);
    assert_eq!(seen.range, [0.0, 216.0]);
    // Not a number, and the largest ones: neither ends the program.
    let odd = [f32::NAN, f32::INFINITY, f32::MAX, f32::MIN, 0.0, 1.0];
    let bytes: Vec<u8> = odd.iter().flat_map(|v| v.to_le_bytes()).collect();
    let one = RawFormat {
        frames: 1,
        offset: 0,
        ..format(RawKind::F32)
    };
    let seen = raw_preview(&one, &mut Cursor::new(bytes), 0).unwrap();
    assert_eq!([seen.rgb[6], seen.rgb[9], seen.rgb[12]], [255, 0, 128]);
}

#[test]
fn sizes_that_nobody_can_use() {
    let good = format(RawKind::F64);
    let there = 5 + 96;
    let with = |change: &dyn Fn(&mut RawFormat)| {
        let mut format = good;
        change(&mut format);
        let mut raw = Cursor::new(vec![0; there]);
        let shown = raw_preview(&format, &mut raw, format.frames.wrapping_sub(1));
        let dir = tempfile::tempdir().unwrap();
        let made = convert(&format, &vec![0; there], dir.path());
        assert_eq!(dir.path().read_dir().unwrap().count(), 0);
        assert_eq!(shown.is_err(), made.is_err());
        made.unwrap_err().to_string()
    };
    let sides = "the width and the height have to be from 1 to 65535";
    assert_eq!(with(&|f| f.width = 0), sides);
    assert_eq!(with(&|f| f.height = u32::MAX), sides);
    assert_eq!(
        with(&|f| (f.width, f.height) = (65_535, 65_535)),
        "one image would be larger than 2048 MB"
    );
    assert!(with(&|f| (f.width, f.height) = (16_384, 16_000)).contains("too short"));
    assert!(with(&|f| f.frames = 0).contains("number of images"));
    assert!(with(&|f| f.frames = u32::MAX).contains("number of images"));
    assert!(with(&|f| f.frames = 3).contains("149 bytes would be needed, and it has 101"));
    assert!(with(&|f| f.offset = u64::MAX).contains("too short"));
    assert!(with(&|f| f.offset = 6).contains("too short"));
    for distance in [0.0, -1.0, f64::NAN, f64::INFINITY] {
        assert!(with(&|f| f.distance = Some(distance)).contains("distances"));
        assert!(with(&|f| f.spacing = Some([1.0, distance])).contains("distances"));
    }
    let fit = RawFormat { frames: 1, ..good }.fit(there as u64).unwrap();
    assert_eq!((fit.room, fit.needed, fit.is_exact()), (2, 53, false));
}

#[test]
fn cancelled() {
    let dir = tempfile::tempdir().unwrap();
    let stop = AtomicBool::new(false);
    let mut uid = || Ok("2.25.1".to_owned());
    let done = |_| stop.store(true, Ordering::Relaxed);
    let mut raw = Cursor::new(file(RawKind::U8, false));
    let made = raw_to_dicom(
        &format(RawKind::U8),
        &mut raw,
        &ABOUT,
        dir.path(),
        &mut uid,
        &stop,
        &done,
    );
    assert!(matches!(made, Err(RawError::Cancelled)));
}

/// What pydicom and numpy find in the files is compared with the formulas in `raw_expected.py`.
#[test]
#[ignore = "needs Python with pydicom"]
fn a_second_reader() {
    let dir = tempfile::tempdir().unwrap();
    for kind in RawKind::ALL {
        let folder = dir.path().join(format!("{kind:?}"));
        std::fs::create_dir(&folder).unwrap();
        let big = RawFormat {
            big_endian: true,
            ..format(kind)
        };
        convert(&big, &file(kind, true), &folder).unwrap();
    }
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/raw_expected.py");
    let done = std::process::Command::new("python3")
        .arg("-I")
        .arg(script)
        .arg(dir.path())
        .output()
        .unwrap();
    assert!(done.status.success(), "{done:?}");
}
