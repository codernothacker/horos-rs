//! Against the numbers of other programs, see `tests/make_data.py`.

use super::*;
use dicom_dictionary_std::tags;
use serde_json::Value;
use std::collections::HashMap;
use viewer_dicom_core::DicomFile;

fn data(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/data")
        .join(name)
}

fn expected(part: &str) -> serde_json::Map<String, Value> {
    let text = std::fs::read(data("expected.json")).unwrap();
    let all: Value = serde_json::from_slice(&text).unwrap();
    all[part].as_object().unwrap().clone()
}

fn numbers(v: &Value) -> Vec<f64> {
    let all = v.as_array().unwrap().iter();
    all.map(|v| v.as_f64().or(v.as_bool().map(f64::from)).unwrap())
        .collect()
}

fn no() -> AtomicBool {
    AtomicBool::new(false)
}

fn about() -> About {
    About {
        patient: Patient {
            name: "Example^Formats".into(),
            id: "F-1".into(),
            birth_date: "19700102".into(),
            sex: "F".into(),
            ..Patient::default()
        },
        study: Study {
            description: "Brought along".into(),
            date: "20240229".into(),
            ..Study::default()
        },
        description: "Head".into(),
        now: ["20250131".into(), "101500".into()],
        ..About::default()
    }
}

fn make(sources: &[(&Source, Option<PlaceFrom>)], about: &About) -> Result<Vec<DicomFile>> {
    let folder = tempfile::tempdir().unwrap();
    let mut n = 0;
    let mut uid = || {
        n += 1;
        Ok(format!("2.25.47{n}"))
    };
    let heard = std::cell::Cell::new(0);
    let made = write(sources, about, folder.path(), &mut uid, &no(), &|n| {
        heard.set(n)
    })?;
    let mut files: Vec<_> = folder
        .path()
        .read_dir()
        .unwrap()
        .map(|f| f.unwrap().path())
        .collect();
    files.sort();
    assert_eq!((made, heard.get()), (files.len() as u64, made));
    // From memory, as the folder goes.
    let read = |p: &PathBuf| DicomFile::from_bytes(std::fs::read(p).unwrap()).unwrap();
    Ok(files.iter().map(read).collect())
}

fn of(file: &DicomFile, tag: dicom_core::Tag) -> String {
    let value = file
        .data_set()
        .get(tag)
        .map(|e| e.to_str().unwrap().into_owned());
    value.unwrap_or_else(|| "none".into())
}

/// The values as the viewer gets them, by their place in the patient in hundredths of a mm.
fn voxels(files: &[DicomFile]) -> HashMap<[i64; 3], f64> {
    let mut out = HashMap::new();
    for file in files {
        let plane = file.frame_info(0).unwrap().geometry.unwrap();
        let image = file.image().unwrap();
        let frame = file.decode_frame(0).unwrap();
        let values: Vec<f64> = match frame.pixels {
            viewer_types::Pixels::Gray(v) => v.iter().map(|v| f64::from(*v)).collect(),
            viewer_types::Pixels::Rgba8(v) => {
                let all = v.as_chunks::<4>().0.iter();
                all.map(|p| f64::from(u32::from_be_bytes([0, p[0], p[1], p[2]])))
                    .collect()
            }
        };
        for (i, value) in values.into_iter().enumerate() {
            let x = (i % image.columns as usize) as f64 * plane.col_spacing;
            let y = (i / image.columns as usize) as f64 * plane.row_spacing;
            let at = std::array::from_fn(|k| {
                let at = plane.origin[k] + plane.row_dir[k] * x + plane.col_dir[k] * y;
                (at * 100.0).round() as i64
            });
            assert!(out.insert(at, value).is_none(), "two voxels at one place");
        }
    }
    out
}

/// Rounding may go to either side.
fn at(voxels: &HashMap<[i64; 3], f64>, place: &[f64]) -> Option<f64> {
    let near = place
        .iter()
        .map(|v| (v * 100.0).round() as i64)
        .collect::<Vec<_>>();
    (0..27).find_map(|n| {
        let at = [
            near[0] + n % 3 - 1,
            near[1] + n / 3 % 3 - 1,
            near[2] + n / 9 - 1,
        ];
        voxels.get(&at).copied()
    })
}

#[test]
fn volumes_lie_where_another_program_puts_them() {
    let mut compared = 0;
    for (name, one) in expected("volumes") {
        let source = Source::open(&data(&name)).unwrap_or_else(|e| panic!("{name}: {e}"));
        let Content::Nifti(nifti) = &source.content else {
            panic!("{name}");
        };
        let size: Vec<u64> = numbers(&one["size"]).iter().map(|v| *v as u64).collect();
        let times = size.get(3).copied().unwrap_or(1);
        assert_eq!(source.images(), size[2] * times, "{name}");
        let values = numbers(&one["values"]);
        let one_volume = values.len() / times as usize;
        for (form, places) in one["places"].as_object().unwrap() {
            let from = match form.as_str() {
                "qform" => PlaceFrom::Qform,
                _ => PlaceFrom::Sform,
            };
            let made = make(&[(&source, Some(from))], &about());
            if name == "sheared.nii" {
                assert!(matches!(made, Err(Error::Place(_))));
                continue;
            }
            let files = made.unwrap_or_else(|e| panic!("{name}: {e}"));
            assert_eq!(files.len() as u64, source.images());
            for (time, files) in files.chunks(size[2] as usize).enumerate() {
                let found = voxels(files);
                assert_eq!(found.len(), one_volume, "{name}");
                let values = &values[time * one_volume..][..one_volume];
                for (place, value) in places.as_array().unwrap().iter().zip(values) {
                    let there = at(&found, &numbers(place));
                    let there =
                        there.unwrap_or_else(|| panic!("{name}, {form}: nothing at {place}"));
                    let room = value.abs().max(1e-3) * 2e-7;
                    assert!(
                        (there - value).abs() <= room,
                        "{name}, {form}: {there} for {value}"
                    );
                    compared += 1;
                }
                let first = files[0].frame_info(0).unwrap().geometry.unwrap();
                // Nobody stands on the head, and the left is on the right. The slices of one
                // file are cut with the front of the patient at the left.
                let upright = ["RLAP", "APHF", "RLHF", "APRL"];
                let letters: String = nifti.placed(from).grid.unwrap().letters().iter().collect();
                assert!(upright.contains(&&*letters), "{name}: {letters}");
                assert_eq!(first.row_dir, first.row_dir.map(|v| v + 0.0));
            }
        }
    }
    // 12 with one place or two of the same, and two with others; one has four volumes.
    assert!(compared > 60 * 20, "{compared}");
}

#[test]
fn what_a_volume_says_beside_its_values() {
    let nifti = |name: &str| match Source::open(&data(name)).unwrap().content {
        Content::Nifti(n) => *n,
        other => panic!("{other:?}"),
    };
    let times = nifti("times.nii.gz");
    assert_eq!((times.times, times.interval), (4, Some(2250.0)));
    let source = Source::open(&data("times.nii.gz")).unwrap();
    let files = make(&[(&source, None)], &about()).unwrap();
    let time = |i: usize| of(&files[i], tags::TEMPORAL_POSITION_IDENTIFIER);
    assert_eq!([time(0), time(2), time(3), time(11)], ["1", "1", "2", "4"]);
    assert_eq!(of(&files[0], tags::TEMPORAL_RESOLUTION), "2250");

    let two = nifti("two-places.nii");
    assert!(two.is_ambiguous());
    assert_eq!(
        (two.usual().from, two.usual().about),
        (PlaceFrom::Qform, "the scanner")
    );
    assert_eq!(two.placed(PlaceFrom::Sform).about, "the MNI 152 atlas");
    assert!(!nifti("axial.nii").is_ambiguous());

    let sheared = Source::open(&data("sheared.nii")).unwrap();
    assert!(sheared.notes[0].contains("right angle"));

    let nothing = Source::open(&data("nothing.nii")).unwrap();
    assert!(nothing.notes[0].contains("Millimetres are taken"));
    let files = make(&[(&nothing, None)], &about()).unwrap();
    assert!(viewer_dicom_core::sides_are_unknown(&files[0]));
    let name = "Head (from NIfTI, sides unknown)";
    assert_eq!(of(&files[0], tags::SERIES_DESCRIPTION), name);
    let info = files[0].frame_info(0).unwrap().geometry.unwrap();
    let spacing = [info.col_spacing, info.row_spacing].map(|s| (s * 1000.0).round());
    assert_eq!(spacing, [900.0, 1100.0]);
}

/// All images of a volume get the same window, also when the first ones are empty.
#[test]
fn a_volume_has_one_window() {
    let window = |source: &Source| {
        let files = make(&[(source, None)], &about()).unwrap();
        let all = files
            .iter()
            .map(|f| f.frame_info(0).unwrap().window.unwrap());
        let all: Vec<_> = all.map(|w| [w.center, w.width]).collect();
        assert!(all.iter().all(|w| *w == all[0]));
        [all[0][0] - all[0][1] / 2.0, all[0][0] + all[0][1] / 2.0]
    };
    let near = |a: [f64; 2], b: [f64; 2]| (0..2).all(|i| (a[i] - b[i]).abs() < 1e-5);
    let folder = tempfile::tempdir().unwrap();
    // 60 values, from -20 in steps of 3, and from 1 in steps of 0.37.
    let scaled = |n: f64| (n * 3.0 - 20.0) * 0.0123_f32 as f64 - 7.5;
    let axial = Source::open(&data("axial.nii")).unwrap();
    assert!(
        near(window(&axial), [scaled(0.0), scaled(59.0)]),
        "{:?}",
        window(&axial)
    );
    let floats = Source::open(&data("oblique.nii.gz")).unwrap();
    assert!(
        near(window(&floats), [1.0, 1.0 + 59.0 * 0.37]),
        "{:?}",
        window(&floats)
    );
    // What the file says goes before.
    let mut bytes = std::fs::read(data("axial.nii")).unwrap();
    bytes[124..128].copy_from_slice(&50_f32.to_le_bytes());
    bytes[128..132].copy_from_slice(&(-10_f32).to_le_bytes());
    let path = folder.path().join("a.nii");
    std::fs::write(&path, bytes).unwrap();
    assert!(near(window(&Source::open(&path).unwrap()), [-10.0, 50.0]));
}

#[test]
fn pictures_have_the_values_that_another_program_reads() {
    for (name, pages) in expected("pictures") {
        let source = Source::open(&data(&name)).unwrap_or_else(|e| panic!("{name}: {e}"));
        let pages = pages.as_array().unwrap();
        assert_eq!(source.images(), pages.len() as u64, "{name}");
        let files = make(&[(&source, None)], &about()).unwrap_or_else(|e| panic!("{name}: {e}"));
        for (i, (page, file)) in pages.iter().zip(&files).enumerate() {
            let shape = numbers(&page["shape"]);
            let image = file.image().unwrap();
            assert_eq!(
                [image.rows, image.columns].map(f64::from)[..],
                shape[..2],
                "{name}"
            );
            let picture = source.picture(i as u64, None, &no()).unwrap();
            assert_eq!(
                [picture.height, picture.width].map(f64::from)[..],
                shape[..2],
                "{name}"
            );
            let Content::Pictures(said) = &source.content else {
                panic!();
            };
            assert_eq!(
                [said[i].height, said[i].width].map(f64::from)[..],
                shape[..2],
                "{name}"
            );
            let values: Vec<f64> = match file.decode_frame(0).unwrap().pixels {
                viewer_types::Pixels::Gray(v) => v.iter().map(|v| f64::from(*v)).collect(),
                viewer_types::Pixels::Rgba8(v) => {
                    let all = v.as_chunks::<4>().0.iter();
                    all.flat_map(|p| [p[0], p[1], p[2]].map(f64::from))
                        .collect()
                }
            };
            let wanted = numbers(&page["values"]);
            assert_eq!(values.len(), wanted.len(), "{name}");
            let near = page["near"].as_f64().unwrap();
            for (value, wanted) in values.iter().zip(&wanted) {
                let room = near + wanted.abs() * 1e-6;
                assert!(
                    (value - wanted).abs() <= room,
                    "{name}, page {i}: {value}, {wanted}"
                );
            }
            // Dots per inch are those of paper.
            assert!(file.frame_info(0).unwrap().spacing.is_none(), "{name}");
            let lossy = name.ends_with(".jpg") || name == "jpeg.tif";
            let said = of(file, tags::LOSSY_IMAGE_COMPRESSION);
            assert_eq!(said == "01", lossy, "{name}");
        }
    }
}

#[test]
fn everything_says_what_it_was_made_of() {
    let open = |name: &str| Source::open(&data(name)).unwrap();
    let folder = tempfile::tempdir().unwrap();
    let pdf = folder.path().join("a.pdf");
    let bytes = b"%PDF-1.4\n1 0 obj<<>>endobj\ntrailer<<>>\n%%EOF\n ";
    std::fs::write(&pdf, bytes).unwrap();
    let pdf = Source::open(&pdf).unwrap();
    let all = [open("way-6.jpg"), pdf, open("pages.tif"), open("axial.nii")];
    let all: Vec<_> = all.iter().map(|s| (s, None)).collect();
    let files = make(&all, &about()).unwrap();
    // A document, five pictures, three slices.
    assert_eq!(files.len(), 9);
    let texts = |tag| files.iter().map(|f| of(f, tag)).collect::<Vec<_>>();
    let different = |tag| {
        texts(tag)
            .into_iter()
            .collect::<std::collections::HashSet<_>>()
            .len()
    };
    assert_eq!(different(tags::STUDY_INSTANCE_UID), 1);
    assert_eq!(different(tags::SERIES_INSTANCE_UID), 3);
    assert_eq!(different(tags::SOP_INSTANCE_UID), 9);
    assert_eq!(
        texts(tags::INSTANCE_NUMBER),
        ["1", "1", "2", "3", "4", "5", "1", "2", "3"]
    );
    let names = texts(tags::SERIES_DESCRIPTION);
    let wanted = [
        "Head (from PDF)",
        "Head (from JPEG, TIFF)",
        "Head (from NIfTI)",
    ];
    assert_eq!([&names[0], &names[1], &names[8]], wanted);
    assert!(
        texts(tags::DERIVATION_DESCRIPTION)
            .iter()
            .all(|t| t.starts_with("Made of a "))
    );
    assert!(of(&files[1], tags::DERIVATION_DESCRIPTION).ends_with(picture::TURNED));
    assert!(
        files[1..]
            .iter()
            .all(|f| of(f, tags::IMAGE_TYPE).starts_with("DERIVED"))
    );
    for (tag, value) in [
        (tags::PATIENT_NAME, "Example^Formats"),
        (tags::PATIENT_ID, "F-1"),
        (tags::PATIENT_BIRTH_DATE, "19700102"),
        (tags::STUDY_DATE, "20240229"),
        (tags::STUDY_DESCRIPTION, "Brought along"),
    ] {
        assert!(texts(tag).iter().all(|t| t == value));
    }
    // The document is the same to the last byte.
    let document = viewer_report::pdf_of(&files[0]).unwrap();
    assert_eq!(document, bytes);
    assert_eq!(of(&files[0], tags::MODALITY), "DOC");
    assert_eq!(of(&files[1], tags::MODALITY), "OT");
}

#[test]
fn nothing_is_made_without_a_patient() {
    let source = Source::open(&data("grey.png")).unwrap();
    let fails = |change: &dyn Fn(&mut About)| {
        let mut about = about();
        change(&mut about);
        make(&[(&source, None)], &about)
            .err()
            .map(|e| e.to_string())
    };
    let missing = "the name of the patient is missing";
    assert_eq!(fails(&|a| a.patient.name = " \\".into()).unwrap(), missing);
    for date in [
        "2024", "20230229", "20241301", "19000229", "2024-1-1", "00000101",
    ] {
        assert!(fails(&|a| a.study.date = date.into()).is_some(), "{date}");
        assert!(
            fails(&|a| a.patient.birth_date = date.into()).is_some(),
            "{date}"
        );
    }
    assert_eq!(fails(&|a| a.study.date = String::new()), None);
    // A study that is there already may have none, and strange dates.
    let known = |a: &mut About| {
        a.patient = Patient::default();
        (a.study.uid, a.study.date) = (Some("1.2.3".into()), "2024.02".into());
    };
    assert_eq!(fails(&known), None);
}

#[test]
fn a_file_that_changes_meanwhile_is_refused() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("a.png");
    std::fs::copy(data("grey.png"), &path).unwrap();
    let source = Source::open(&path).unwrap();
    std::fs::copy(data("wide.png"), &path).unwrap();
    assert!(matches!(
        make(&[(&source, None)], &about()),
        Err(Error::Changed)
    ));
}

#[test]
fn what_is_no_file_for_this() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("a.nii");
    let of = |bytes: &[u8]| {
        std::fs::write(&path, bytes).unwrap();
        Source::open(&path).unwrap_err()
    };
    assert!(matches!(of(b""), Error::Unknown));
    assert!(matches!(
        of(b"a text that is long enough for a number"),
        Error::Unknown
    ));
    let good = std::fs::read(data("axial.nii")).unwrap();
    // The position is that of the format, the value one that it must not have.
    let with = |at: usize, value: &[u8]| {
        let mut bytes = good.clone();
        bytes[at..at + value.len()].copy_from_slice(value);
        bytes
    };
    assert!(matches!(of(&with(344, &[0; 4])), Error::Analyze));
    assert!(matches!(of(&with(344, b"ni1\0")), Error::NoValues));
    assert!(matches!(of(&good[..good.len() - 1]), Error::Damaged));
    assert!(matches!(
        of(&with(42, &(-1_i16).to_le_bytes())),
        Error::Damaged
    ));
    assert!(matches!(of(&with(42, &[0, 0])), Error::Damaged));
    assert!(matches!(of(&with(40, &[9, 0])), Error::Damaged));
    assert!(matches!(of(&with(72, &[8, 0])), Error::Damaged));
    assert!(matches!(of(&with(70, &[32, 0])), Error::Unsupported(_)));
    assert!(matches!(
        of(&with(108, &f32::NAN.to_le_bytes())),
        Error::Damaged
    ));
    let most = i16::MAX.to_le_bytes();
    let huge = [most, most, most, most].concat();
    let mut four = with(42, &huge);
    four[40] = 4;
    assert!(matches!(of(&four), Error::TooLarge(_)));
    // Compressed, so only reading shows that it is cut off.
    let packed = std::fs::read(data("oblique.nii.gz")).unwrap();
    std::fs::write(&path, &packed[..packed.len() - 40]).unwrap();
    if let Ok(source) = Source::open(&path) {
        assert!(matches!(
            source.picture(2, None, &no()),
            Err(Error::Damaged)
        ));
        assert!(matches!(
            make(&[(&source, None)], &about()),
            Err(Error::Damaged)
        ));
    }
    let pdf = b"%PDF-1.4\nsomething without an end";
    assert!(matches!(of(pdf), Error::Damaged));
}

/// Every file cut off at many places, and with every byte of its first part changed.
#[test]
fn damaged_files_end_in_errors() {
    let folder = tempfile::tempdir().unwrap();
    let names = expected("pictures").into_iter().chain(expected("volumes"));
    for (name, _) in names {
        let path = folder.path().join(&name);
        let good = std::fs::read(data(&name)).unwrap();
        let try_it = |bytes: &[u8]| {
            std::fs::write(&path, bytes).unwrap();
            if let Ok(source) = Source::open(&path) {
                assert!(source.images() <= MAX_IMAGES);
                let _ = source.picture(source.images().saturating_sub(1), None, &no());
            }
        };
        for end in (0..good.len()).step_by(good.len() / 23 + 1) {
            try_it(&good[..end]);
        }
        for at in (0..good.len().min(560)).step_by(3) {
            for flip in [0xFF, 0x80, 1] {
                let mut bytes = good.clone();
                bytes[at] ^= flip;
                try_it(&bytes);
            }
        }
    }
}

#[test]
fn numbers_fit_into_16_letters() {
    for n in [
        0.0,
        -0.0,
        1.0,
        0.1,
        1.0 / 3.0,
        -1.0 / 3.0,
        1.234_567_89e-7,
        -2.5e-7,
        1e-300,
        12_345.678_901_234_5,
    ] {
        let text = object::decimal(n);
        assert!(
            text.len() <= 16 && !text.starts_with("-0") || text.contains('.'),
            "{text}"
        );
        let back: f64 = text.parse().unwrap();
        assert!((back - n).abs() <= n.abs() * 1e-8, "{n}: {text}");
    }
    assert_eq!(object::decimal(-0.0), "0");
}

/// The other files of a study have their own words for it, also in another character set.
#[test]
fn files_are_added_to_a_study_with_its_own_words() {
    let source = Source::open(&data("grey.png")).unwrap();
    let mut first = about();
    first.patient.name = "Müller^Zoë".into();
    first.patient.issuer = "Here".into();
    first.study.accession = "A 7".into();
    first.study.time = "0815".into();
    let there = make(&[(&source, None)], &first).unwrap();
    let (patient, study) = known(&there[0]).unwrap();
    assert_eq!(patient, first.patient);
    let mut next = About {
        patient,
        study,
        ..about()
    };
    let uid = next.study.uid.take();
    assert_eq!(next.study, first.study);
    next.study.uid = uid.clone();
    let more = make(&[(&source, None)], &next).unwrap();
    assert_eq!(known(&more[0]), known(&there[0]));
    assert_eq!(of(&more[0], tags::STUDY_INSTANCE_UID), uid.unwrap());
}

#[test]
fn files_of_this_kind_are_known_by_their_names() {
    let folder = tempfile::tempdir().unwrap();
    let place = |name: &str| folder.path().join(name);
    for (name, kind) in [
        ("a.JPG", Some(Kind::Jpeg)),
        ("a.b.tiff", Some(Kind::Tiff)),
        ("a.nii.gz", Some(Kind::Nifti)),
        ("a.gz", None),
        ("a.dcm", None),
        ("a.img", None),
        ("nii", None),
    ] {
        assert_eq!(Kind::of_file(&place(name)), kind, "{name}");
    }
    std::fs::write(place("a.hdr"), "").unwrap();
    assert_eq!(Kind::of_file(&place("a.img")), Some(Kind::Nifti));
    let dicom = [&[0; 128][..], b"DICM", &[0; 9]].concat();
    std::fs::write(place("b.jpg"), dicom).unwrap();
    assert!(matches!(Source::open(&place("b.jpg")), Err(Error::IsDicom)));
}

/// Found by the fuzz target `pictures`: 26 x 4294967278 pixels in 207 bytes. The library counts
/// the strips in 32 bits, which ends in a panic or, without checks, in a wrong number.
#[test]
fn a_tiff_file_with_too_many_rows_is_an_error() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("a.tif");
    let found = include_bytes!("../../../fuzz/findings/07-pictures-tiff-count-of-strips");
    std::fs::write(&path, found).unwrap();
    let source = Source::open(&path);
    assert!(
        matches!(
            source,
            Err(Error::Damaged | Error::TooLarge(_) | Error::Page(..))
        ),
        "{source:?}"
    );
}

/// Found by the fuzz target `pictures`: the height of the second page is said to have 2^26 bytes,
/// for which the library took 2 GB of memory.
#[test]
fn a_tiff_file_with_a_long_field_is_an_error() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("a.tif");
    let found = include_bytes!("../../../fuzz/findings/08-pictures-tiff-long-value");
    std::fs::write(&path, found).unwrap();
    let source = Source::open(&path);
    // It is refused before the memory is taken: after that the end of the file is the reason.
    let Err(Error::Page(2, why)) = &source else {
        panic!("{source:?}");
    };
    assert!(matches!(**why, Error::TooLarge(_)), "{why:?}");
}
