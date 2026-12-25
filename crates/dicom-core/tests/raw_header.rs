//! The description beside raw data. `ITK_PYTHON` names a Python with SimpleITK that reads it
//! too, see the last test.

use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use viewer_dicom_core::*;
use viewer_types::{Pixels, PlaneGeometry};

/// Sagittal, with the feet at the top: along a row to the back, down a column to the head.
fn plane(x: f64) -> PlaneGeometry {
    PlaneGeometry {
        origin: [x, -20.0, 7.5],
        row_dir: [0.0, 1.0, 0.0],
        col_dir: [0.0, 0.0, 1.0],
        col_spacing: 0.5,
        row_spacing: 0.75,
    }
}

fn planes(at: &[f64]) -> Vec<Option<PlaneGeometry>> {
    at.iter().map(|x| Some(plane(*x))).collect()
}

fn description(order: RawOrder) -> RawDescription {
    RawDescription {
        format: RawFormat {
            width: 4,
            height: 3,
            frames: 2,
            kind: RawKind::I16,
            big_endian: false,
            offset: 0,
            spacing: Some([0.5, 0.75]),
            distance: match order {
                RawOrder::Regular(_, d) => Some(d),
                _ => None,
            },
        },
        order,
        file: "image.raw".into(),
        more: vec![("ValuesAre", "HU\nElementType = MET_FLOAT".into())],
    }
}

#[test]
fn the_order_of_images() {
    // The third axis is that of the row and the column: to the left. These go to the right.
    let RawOrder::Regular(place, distance) = RawOrder::of(&planes(&[9.0, 6.5, 4.0])) else {
        panic!("they are regular");
    };
    assert_eq!((place.origin, distance), ([9.0, -20.0, 7.5], 2.5));
    assert_eq!(place.step, [-1.0, 0.0, 0.0]);
    let uneven = RawOrder::of(&planes(&[0.0, 2.0, 5.0]));
    assert_eq!(uneven, RawOrder::Uneven([2.0, 3.0]));
    // Two at the same place, as in the phases of a heart.
    assert!(matches!(
        RawOrder::of(&planes(&[1.0, 1.0])),
        RawOrder::Uneven(_)
    ));
    assert!(matches!(RawOrder::of(&planes(&[1.0])), RawOrder::Single(_)));
    assert_eq!(RawOrder::of(&[Some(plane(0.0)), None]), RawOrder::Unknown);
    let mut tilted = planes(&[0.0, 1.0, 2.0]);
    for (i, p) in tilted.iter_mut().enumerate() {
        p.as_mut().unwrap().origin[1] += 0.3 * i as f64;
    }
    assert_eq!(RawOrder::of(&tilted), RawOrder::Sheared);
    let mut turned = planes(&[0.0, 1.0]);
    turned[1].as_mut().unwrap().row_dir = [1.0, 0.0, 0.0];
    assert_eq!(RawOrder::of(&turned), RawOrder::Mixed);
}

#[test]
fn values_are_kept_or_refused() {
    let values = |v: &[f32]| Pixels::Gray(Arc::from(v));
    let mut out = Vec::new();
    let ct = values(&[-1024.0, 32767.0, 0.0]);
    assert!(raw_values(RawKind::I16, &ct, &mut out));
    assert_eq!(out, [0x00, 0xFC, 0xFF, 0x7F, 0, 0]);
    assert!(!raw_values(RawKind::U16, &ct, &mut Vec::new()));
    let wide = values(&[65535.0, 0.0]);
    assert!(!raw_values(RawKind::I16, &wide, &mut Vec::new()));
    assert!(raw_values(RawKind::U16, &wide, &mut Vec::new()));
    for v in [0.5, f32::NAN, 65536.0, -32769.0] {
        let v = values(&[v]);
        assert!(!raw_values(RawKind::I16, &v, &mut Vec::new()));
        assert!(!raw_values(RawKind::U16, &v, &mut Vec::new()));
        assert!(raw_values(RawKind::F32, &v, &mut Vec::new()));
    }
    let color = Pixels::Rgba8(Arc::from([1, 2, 3, 255, 4, 5, 6, 255].as_slice()));
    let mut out = Vec::new();
    assert!(raw_values(RawKind::Rgb8, &color, &mut out));
    assert_eq!(out, [1, 2, 3, 4, 5, 6]);
}

#[test]
fn a_description_says_what_is_known_and_nothing_else() {
    let whole = description(RawOrder::of(&planes(&[9.0, 6.5])));
    let text = whole.write();
    for line in [
        "NDims = 3",
        "DimSize = 4 3 2",
        "ElementSpacing = 0.5 0.75 2.5",
        "Offset = 9 -20 7.5",
        "TransformMatrix = 0 1 0 0 0 1 -1 0 0",
        "BinaryDataByteOrderMSB = False",
        "PixelType = 16 bit integer, signed",
        "RescaleSlope = 1",
        "RescaleIntercept = 0",
        "ImageOrientationPatient = 0 1 0 0 0 1",
        // Nobody can put a line of his own into it.
        "ValuesAre = HUElementType = MET_FLOAT",
        "ElementType = MET_SHORT",
    ] {
        assert!(text.lines().any(|l| l == line), "{line} is not in\n{text}");
    }
    assert_eq!(text.lines().last(), Some("ElementDataFile = image.raw"));
    let read = RawDescription::read(&text).unwrap();
    assert_eq!((read.format, read.order), (whole.format, whole.order));

    // Nobody may take a distance for true that is none.
    let uneven = description(RawOrder::Uneven([2.0, 3.0]));
    let text = uneven.write();
    assert!(!text.contains("ElementSpacing"));
    assert!(text.contains("DistanceOfImagesInMm = not equal, from 2.000 to 3.000"));
    let read = RawDescription::read(&text).unwrap();
    assert_eq!(read.format, uneven.format);
    assert_eq!(read.order, RawOrder::Unknown);
}

#[test]
fn descriptions_of_others() {
    let text = "ObjectType = Image\nNDims = 3\nDimSize = 10 20 30\nElementType = MET_FLOAT\n\
                ElementSpacing = 1 2 3\nElementByteOrderMSB = True\nHeaderSize = 7\n\
                TransformMatrix = 1 0 0 0 1 0 0 0 1\nOffset = 4 5 6\nElementDataFile = a.raw\n";
    let d = RawDescription::read(text).unwrap();
    assert_eq!(d.format.spacing, Some([1.0, 2.0]));
    assert_eq!((d.format.distance, d.format.offset), (Some(3.0), 7));
    assert!(d.format.big_endian);
    assert_eq!(d.order.place().unwrap().origin, [4.0, 5.0, 6.0]);
    let with = |from: &str, to: &str| RawDescription::read(&text.replace(from, to));
    for (from, to) in [
        ("a.raw", "../a.raw"),
        ("a.raw", "C:\\a.raw"),
        ("a.raw", "LOCAL"),
        ("MET_FLOAT", "MET_OTHER"),
        ("10 20 30", "10 20 30 40"),
        ("10 20 30", "-1 2"),
        ("HeaderSize = 7", "HeaderSize = -1"),
        ("NDims = 3", "CompressedData = True"),
    ] {
        assert!(with(from, to).is_err(), "{to}");
    }
    // Axes that are none are no axes.
    let d = with("1 0 0 0 1 0 0 0 1", "1 0 0 1 0 0 0 0 1").unwrap();
    assert_eq!(d.order, RawOrder::Unknown);
    assert!(RawDescription::read("Hello").is_err());
}

#[test]
fn dicom_files_get_the_place_of_the_description() {
    let folder = tempfile::tempdir().unwrap();
    let whole = description(RawOrder::of(&planes(&[9.0, 6.5])));
    let about = RawAbout {
        patient_name: "A",
        patient_id: "B",
        study_description: "C",
        date: "20250131",
        time: "123000",
        place: whole.order.place(),
    };
    let mut n = 0;
    let mut uid = || {
        n += 1;
        Ok(format!("1.2.{n}"))
    };
    let mut file = std::io::Cursor::new(vec![0; 48]);
    let stop = AtomicBool::new(false);
    let to = folder.path();
    raw_to_dicom(
        &whole.format,
        &mut file,
        &about,
        to,
        &mut uid,
        &stop,
        &|_| {},
    )
    .unwrap();
    for (name, x) in [("0000000.dcm", 9.0), ("0000001.dcm", 6.5)] {
        let file = DicomFile::open(to.join(name)).unwrap();
        assert!(!sides_are_unknown(&file));
        let plane_of = file.decode_frame(0).unwrap().geometry.unwrap();
        assert_eq!(plane_of, plane(x));
    }
}

/// `ITK_PYTHON=… cargo test -p viewer-dicom-core --test raw_header -- --ignored`
#[test]
#[ignore = "needs a Python with SimpleITK"]
fn itk_reads_the_same() {
    let folder = tempfile::tempdir().unwrap();
    let whole = description(RawOrder::of(&planes(&[9.0, 6.5])));
    std::fs::write(folder.path().join("image.mhd"), whole.write()).unwrap();
    let values = (0..24_i16).flat_map(|i| (i * 100 - 1000).to_le_bytes());
    std::fs::write(folder.path().join("image.raw"), values.collect::<Vec<_>>()).unwrap();
    let script = "import SimpleITK as sitk, sys\n\
                  i = sitk.ReadImage(sys.argv[1])\n\
                  print(i.GetSize(), i.GetSpacing(), i.GetOrigin(), i.GetPixel(3, 2, 1), \
                  i.TransformIndexToPhysicalPoint((3, 2, 1)), i.GetPixelIDTypeAsString())";
    let python = std::env::var("ITK_PYTHON").unwrap();
    let out = std::process::Command::new(python)
        .args(["-I", "-c", script])
        .arg(folder.path().join("image.mhd"))
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&out.stdout);
    // The last pixel: 3 x 0.5 to the back, 2 x 0.75 to the head, on the second image.
    assert_eq!(
        said.trim(),
        "(4, 3, 2) (0.5, 0.75, 2.5) (9.0, -20.0, 7.5) 1300 (6.5, -18.5, 9.0) 16-bit signed integer",
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}
