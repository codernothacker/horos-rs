//! Checks files from the test corpus against values from other decoders.
//!
//! Set `VIEWER_CORPUS` to the folder that holds `manifest.json`. Without it
//! the test prints a notice and passes.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde_json::Value;
use sha2::{Digest, Sha256};
use viewer_dicom_core::{DicomError, DicomFile, build_volume, us_region_at};
use viewer_types::{Pixels, VoiFunction};

/// Files that must fail with exactly this message, after all other checks.
const EXPECTED_DIFFERENCES: &[(&str, &str)] = &[
    // The manifest repeats the 0\0 of the file. Zero means "not known".
    ("RG1_UNCR.dcm", "spacing is None, expected [0.0, 0.0]"),
    ("RG1_J2KR.dcm", "spacing is None, expected [0.0, 0.0]"),
    // Malformed on purpose: a stray byte comes before the first element.
    ("no_meta.dcm", "not a DICOM file"),
];

/// The files are divided over this many test functions.
const SHARDS: usize = 8;

fn sha(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn floats(v: &Value) -> Option<Vec<f64>> {
    v.as_array()?.iter().map(Value::as_f64).collect()
}

fn near(a: f64, b: f64, tolerance: f64) -> bool {
    (a - b).abs() <= tolerance
}

struct Stats {
    min: f64,
    max: f64,
    mean: f64,
}

fn stats(values: impl Iterator<Item = f64>) -> Stats {
    let (mut min, mut max, mut sum, mut n) = (f64::INFINITY, f64::NEG_INFINITY, 0.0, 0.0);
    for v in values.filter(|v| v.is_finite()) {
        (min, max, sum, n) = (min.min(v), max.max(v), sum + v, n + 1.0);
    }
    let mean = sum / n;
    Stats { min, max, mean }
}

fn compare_stats(found: &Stats, expected: &Value, tolerance: f64) -> Result<(), String> {
    for (name, found) in [("min", found.min), ("max", found.max), ("mean", found.mean)] {
        if let Some(e) = expected[name].as_f64()
            && !near(found, e, tolerance)
        {
            return Err(format!(
                "{name} is {found}, expected {e} within {tolerance}"
            ));
        }
    }
    Ok(())
}

/// Compare `decode_stored` with the stored values of the manifest.
fn check_stored(file: &DicomFile, e: &Value) -> Result<&'static str, String> {
    let expected = &e["pixels"];
    let dtype = expected["dtype"].as_str().unwrap_or_default();
    if dtype.contains('f') {
        return match file.decode_stored(0) {
            Err(DicomError::Unsupported(_)) => Ok("floating point"),
            _ => Err("floating point data did not give an error".into()),
        };
    }
    let exact = expected["hash_comparable"] == true;
    let mut hash = Sha256::new();
    let mut values = Vec::new();
    for i in 0..file.frame_count() {
        let stored = file
            .decode_stored(i)
            .map_err(|e| format!("stored frame {i}: {e}"))?;
        let image = stored.image;
        let size = (image.bits_allocated / 8) as usize;
        let pixels = image.pixels() as usize * image.samples_per_pixel as usize;
        let found = format!("{}{size}", if image.signed { 'i' } else { 'u' });
        if stored.data.len() != pixels * size
            || !dtype.ends_with(&found)
            || image.planar
            || image.high_bit + 1 != image.bits_stored
            || e["bits_stored"] != image.bits_stored
            || image.photometric.defined_term().is_none()
        {
            return Err(format!("stored frame is described as {image:?}"));
        }
        hash.update(&stored.data);
        if !exact {
            values.extend(stored.data.chunks_exact(size).map(|b| {
                let mut wide = [0; 4];
                wide[..size].copy_from_slice(b);
                let shift = 32 - 8 * size as u32;
                let v = u32::from_le_bytes(wide) << shift;
                if image.signed {
                    f64::from(v as i32 >> shift)
                } else {
                    f64::from(v >> shift)
                }
            }));
        }
    }
    if !exact {
        let tolerance = expected["tolerance_max_abs_diff"].as_f64().unwrap_or(2.0);
        compare_stats(&stats(values.into_iter()), expected, tolerance)
            .map_err(|e| format!("stored {e}"))?;
        return Ok("tolerance");
    }
    let found: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
    if expected["sha256"] == found {
        Ok("exact")
    } else {
        Err("stored hash differs".into())
    }
}

/// Returns how the pixels were checked.
fn check_pixels(file: &DicomFile, e: &Value) -> Result<&'static str, String> {
    let frames = e["frames"].as_u64().ok_or("no frame count")? as u32;
    if file.frame_count() != frames {
        let why = file.image().err().map(|e| e.to_string());
        return Err(format!(
            "{} frames, expected {frames}: {why:?}",
            file.frame_count()
        ));
    }
    let mut gray: Vec<f32> = Vec::new();
    let mut rgb: Vec<u8> = Vec::new();
    for i in 0..frames {
        let frame = file
            .decode_frame(i)
            .map_err(|e| format!("frame {i}: {e}"))?;
        if frame.inverted != (e["photometric"] == "MONOCHROME1") {
            return Err("wrong inversion flag".into());
        }
        match frame.pixels {
            Pixels::Gray(v) => gray.extend_from_slice(&v),
            Pixels::Rgba8(v) => rgb.extend(v.as_chunks::<4>().0.iter().flat_map(|p| &p[..3])),
        }
    }
    let exact = e["pixels"]["hash_comparable"] == true;
    let tolerance = e["pixels"]["tolerance_max_abs_diff"]
        .as_f64()
        .unwrap_or(2.0);
    if !gray.is_empty() {
        let expected = &e["rescaled"];
        let found = stats(gray.iter().map(|v| f64::from(*v)));
        if exact {
            let bytes: Vec<u8> = gray.iter().flat_map(|v| v.to_le_bytes()).collect();
            if expected["float32_sha256"] == sha(&bytes) {
                return Ok("exact");
            }
            compare_stats(&found, expected, 1e-3)?;
            return Err("pixel hash differs, statistics agree".into());
        }
        let slope = expected["slope_intercept"][0][0].as_f64().unwrap_or(1.0);
        compare_stats(&found, expected, tolerance * slope.abs())?;
        return Ok("tolerance");
    }
    let expected = &e["rgb"];
    if expected.is_null() {
        // More than 8 bits per sample: the high byte is kept.
        let scale = 2f64.powi(e["bits_stored"].as_i64().ok_or("no bits")? as i32 - 8);
        let found = stats(rgb.iter().map(|v| f64::from(*v)));
        for (name, found) in [("min", found.min), ("max", found.max), ("mean", found.mean)] {
            let e = e["pixels"][name].as_f64().ok_or("no statistics")? / scale;
            if !near(found, e, 1.0) {
                return Err(format!("high byte {name} is {found}, expected {e}"));
            }
        }
        return Ok("high byte");
    }
    if exact {
        let hash = &expected["rgb8_sha256"];
        return if *hash == sha(&rgb) {
            Ok("exact")
        } else {
            let found = stats(rgb.iter().map(|v| f64::from(*v)));
            Err(format!(
                "RGB hash differs, mean {} expected {}",
                found.mean, expected["mean"]
            ))
        };
    }
    let found = stats(rgb.iter().map(|v| f64::from(*v)));
    // The tolerance is for stored values; YBR to RGB can enlarge a difference.
    let gain = if expected["conversion"] == "none" {
        1.0
    } else {
        2.772
    };
    compare_stats(&found, expected, tolerance * gain)?;
    let mean = expected["mean"].as_f64().ok_or("no mean")?;
    if !near(found.mean, mean, tolerance) {
        return Err(format!("mean is {}, expected {mean}", found.mean));
    }
    Ok("tolerance")
}

fn check_overlays(file: &DicomFile, e: &Value) -> Result<(), String> {
    for expected in e["overlays"].as_array().into_iter().flatten() {
        let group = expected["group"].as_str().unwrap_or_default();
        let mut mask = Vec::new();
        for frame in 0..expected["frames"].as_u64().unwrap_or(1) as u32 {
            let overlays = file.overlays(frame).map_err(|e| e.to_string())?;
            let found = overlays
                .iter()
                .find(|o| format!("{:04X}", o.group) == group)
                .ok_or(format!("overlay {group} is missing"))?;
            let origin = [found.origin_row + 1, found.origin_column + 1].map(f64::from);
            if floats(&expected["origin"]).as_deref() != Some(&origin) {
                return Err(format!("overlay {group} origin {origin:?}"));
            }
            mask.extend_from_slice(&found.mask);
        }
        if expected["sha256"] != sha(&mask) {
            return Err(format!("overlay {group} differs"));
        }
    }
    Ok(())
}

fn check_attributes(file: &DicomFile, e: &Value) -> Result<(), String> {
    if let Some(name) = e["patient_name_utf8"].as_str() {
        let found = file.metadata().patient_name.as_deref().unwrap_or_default();
        if found != name.trim() {
            return Err(format!("patient name is {found:?}, expected {name:?}"));
        }
    }
    if e["pixels"].is_null() {
        return Ok(());
    }
    let info = file.frame_info(0).map_err(|e| e.to_string())?;
    let g = &e["geometry"];
    let position = floats(&g["position"]).or_else(|| floats(&g["frame_positions"][0]));
    if let (Some(p), Some(o), true) = (position, floats(&g["orientation"]), info.spacing.is_some())
    {
        let found = info.geometry.map_err(|e| e.to_string())?;
        let found = [found.origin, found.row_dir, found.col_dir].concat();
        if !found
            .iter()
            .zip(p.iter().chain(&o))
            .all(|(a, b)| near(*a, *b, 1e-3))
        {
            return Err(format!("geometry is {found:?}"));
        }
    }
    if let Some(w) = floats(&e["window"]["center_width"][0]) {
        let found = info.window.map(|w| vec![w.center, w.width]);
        if found.as_ref() != Some(&w) {
            return Err(format!("window is {found:?}, expected {w:?}"));
        }
    }
    if !e["suv"].is_null() {
        let found = file.suv_factor();
        match (e["suv"]["suvbw_factor"].as_f64(), &found) {
            (Some(a), Ok(b)) if near(b.factor / a, 1.0, 1e-9) => {}
            (None, Err(_)) => {}
            (expected, _) => return Err(format!("SUV is {found:?}, expected {expected:?}")),
        }
    }
    if let Some(s) = floats(&g["pixel_spacing_row_col_mm"]) {
        let found = info.spacing.map(|s| vec![s.row, s.column]);
        if found.as_ref() != Some(&s) {
            return Err(format!("spacing is {found:?}, expected {s:?}"));
        }
    }
    Ok(())
}

fn corpus() -> Option<(PathBuf, Value)> {
    let Some(root) = std::env::var_os("VIEWER_CORPUS") else {
        eprintln!("SKIPPED: set VIEWER_CORPUS to the corpus folder to run this test");
        return None;
    };
    let root = PathBuf::from(root);
    let manifest = std::fs::read(root.join("manifest.json")).expect("manifest.json");
    let manifest = serde_json::from_slice(&manifest).expect("manifest.json");
    Some((root, manifest))
}

fn report(table: &BTreeMap<(String, &str), u32>, failures: &[String]) {
    for ((what, how), count) in table {
        eprintln!("{what} | {how} | {count}");
    }
    let (count, list) = (failures.len(), failures.join("\n"));
    assert!(failures.is_empty(), "{count} failures:\n{list}");
}

macro_rules! shards {
    ($($name:ident $index:literal)*) => {
        $(#[test] fn $name() { check_files($index); })*
    };
}
shards!(files_0 0 files_1 1 files_2 2 files_3 3 files_4 4 files_5 5 files_6 6 files_7 7);

fn check_files(shard: usize) {
    let Some((root, manifest)) = corpus() else {
        return;
    };

    let mut table: BTreeMap<(String, &str), u32> = BTreeMap::new();
    let mut failures = Vec::new();
    for e in manifest["files"]
        .as_array()
        .expect("files")
        .iter()
        .skip(shard)
        .step_by(SHARDS)
    {
        let path = e["path"].as_str().expect("path");
        let result = DicomFile::open(root.join(path))
            .map_err(|e| e.to_string())
            .and_then(|file| {
                let how = if e["pixels"].is_null() {
                    "header only"
                } else {
                    let stored = check_stored(&file, e)?;
                    *table.entry(("decode_stored".into(), stored)).or_default() += 1;
                    check_pixels(&file, e)?
                };
                check_overlays(&file, e)?;
                check_attributes(&file, e)?;
                Ok(how)
            });
        let expected = EXPECTED_DIFFERENCES.iter().find(|d| path.ends_with(d.0));
        let how = match (result, expected) {
            (Ok(how), None) => how,
            (Err(why), Some(d)) if why == d.1 => "known difference",
            (Ok(_), Some(_)) => {
                failures.push(format!("{path}: listed as a difference, but it matches"));
                "FAILED"
            }
            (Err(why), _) => {
                failures.push(format!("{path}: {why}"));
                "FAILED"
            }
        };
        let syntax = e["transfer_syntax"].as_str().unwrap_or("?").to_owned();
        *table.entry((syntax, how)).or_default() += 1;
    }

    report(&table, &failures);
}

#[test]
fn series_become_volumes() {
    let Some((root, manifest)) = corpus() else {
        return;
    };
    let mut table: BTreeMap<(String, &str), u32> = BTreeMap::new();
    let mut failures = Vec::new();
    for s in manifest["series"].as_array().expect("series") {
        let paths: Vec<&str> = s["paths_along_normal"]
            .as_array()
            .expect("paths")
            .iter()
            .filter_map(Value::as_str)
            .collect();
        let files: Vec<_> = paths
            .iter()
            .rev() // so that sorting has something to do
            .map(|p| DicomFile::open(root.join(p)).expect("series file"))
            .collect();
        let slices: Vec<_> = files.iter().map(|f| (f, 0)).collect();
        let name = s["folder"].as_str().unwrap_or("?");
        let uniform = s["uniform"] == true;
        let how = match build_volume(&slices) {
            Ok(v) => {
                let step = v.slice_step.iter().map(|x| x * x).sum::<f64>().sqrt();
                let expected = s["origin_step_mm"].as_f64().unwrap_or(0.0);
                let first = files.last().and_then(|f| f.decode_frame(0).ok());
                let bottom = first.and_then(|f| f.geometry).map(|g| g.origin);
                if !uniform
                    || !near(step, expected, 0.01 * expected)
                    || bottom != Some(v.first_slice.origin)
                {
                    failures.push(format!(
                        "{name}: step {step}, expected {expected}, uniform {uniform}"
                    ));
                }
                "volume built"
            }
            Err(e) => {
                if uniform {
                    failures.push(format!("{name}: {e}"));
                }
                eprintln!("{name}: {e}");
                "volume rejected"
            }
        };
        *table.entry(("series".into(), how)).or_default() += 1;
    }

    report(&table, &failures);
}

/// Last pixel of an ultrasound region and its millimetres per pixel.
type Region = ([u32; 2], Option<f64>);

/// Expected values were read from the files with pydicom.
#[test]
fn ultrasound_regions() {
    const ALOKA: &[Region] = &[
        ([335, 415], Some(0.3826530650258064)),
        ([639, 415], Some(0.3826530650258064)),
        ([63, 103], None),
    ];
    const DOPPLER: &[Region] = &[([800, 518], Some(0.2622878766196998)), ([743, 576], None)];
    let expected: &[(&str, &[Region])] = &[
        (
            "pydicom-data/JPGLosslessP14SV1_1s_1f_8b.dcm",
            &[([1010, 758], Some(0.25476696592378157))],
        ),
        ("pydicom-data/OBXXXX1A_2frame.dcm", DOPPLER),
        ("pydicom-data/OBXXXX1A_expb.dcm", DOPPLER),
        ("pydicom-data/OBXXXX1A_rle_2frame.dcm", DOPPLER),
        ("pydicom-data/gdcm-US-ALOKA-16.dcm", ALOKA),
        ("pydicom-data/gdcm-US-ALOKA-16_big.dcm", ALOKA),
        ("pydicom/examples_palette.dcm", DOPPLER),
        (
            "pydicom/examples_ybr_color.dcm",
            &[([595, 414], Some(0.5104970559477806))],
        ),
    ];
    let Some((root, manifest)) = corpus() else {
        return;
    };
    let mut checked = 0;
    for e in manifest["files"].as_array().expect("files") {
        let path = e["path"].as_str().expect("path");
        let Ok(file) = DicomFile::open(root.join(path)) else {
            continue; // reported by the other tests
        };
        let regions = file.us_regions();
        let wanted = expected
            .iter()
            .find(|(name, _)| path == format!("data/{name}"))
            .map_or(&[][..], |e| e.1);
        assert_eq!(regions.len(), wanted.len(), "{path}");
        for (r, (last, mm)) in regions.iter().zip(wanted) {
            let b = r.bounds.expect("bounds");
            assert_eq!([b.max_column, b.max_row], *last, "{path}");
            // The gray bar of the ALOKA files lies in the first picture.
            let found = us_region_at(&regions, b.max_column, b.max_row);
            let (at, spacing) = found.expect("region");
            if at == r {
                assert_eq!(spacing.is_some(), mm.is_some(), "{path}");
            }
            let near_mm = match (r.mm_spacing(), mm) {
                (Some(found), Some(mm)) => found.iter().all(|v| near(*v, *mm, 1e-12)),
                (None, None) => true,
                _ => false,
            };
            assert!(near_mm, "{path}: {r:?}");
        }
        checked += usize::from(!wanted.is_empty());
    }
    assert_eq!(checked, expected.len());
    eprintln!("ultrasound | regions | {checked}");
}

/// Hashes made by voi_lut_expected.py with pydicom's `apply_voi_lut`: file,
/// item of the VOI LUT Sequence, output as 16-bit little-endian words.
const VOI_LUTS: &[(&str, usize, &str)] = &[
    (
        "data/synth/voi/voilut_s12_negative_first.dcm",
        0,
        "9709b6b67bbeb65087460a4b2f1fb7ca2b8dd8f633cbe67b792ef8ab92d76f1b",
    ),
    (
        "data/synth/voi/voilut_u12_gamma.dcm",
        0,
        "697b9a2ed06eea392e6d2847515290f64697a1593d7bfe0b0fd55a1079275f75",
    ),
    (
        "data/synth/voi/voilut_u12_gamma.dcm",
        1,
        "0c30f9b766f1529084b135879eed21b330df9bbbf752bff9f63ff55e7b3ceacc",
    ),
    (
        "data/pydicom-data/vlut_04.dcm",
        0,
        "a38b81c9af81a33858cdbfb48bb744b2f500dc450dc2d05f60a1e129e7377e86",
    ),
];

#[test]
fn voi_luts_match_pydicom() {
    let Some((root, manifest)) = corpus() else {
        return;
    };
    let mut in_manifest = 0;
    for e in manifest["files"].as_array().expect("files") {
        let luts = e["voi_luts"].as_array().map_or(&[][..], Vec::as_slice);
        in_manifest += luts.len();
        let name = e["path"].as_str().expect("path");
        for (i, expected) in luts.iter().enumerate() {
            let file = DicomFile::open(root.join(name)).expect("file");
            let info = file.frame_info(0).expect("frame info");
            assert_eq!(info.voi_lut_errors, [""; 0], "{name}");
            let lut = &info.voi_luts[i];
            let frame = file.decode_frame(0).expect("frame");
            assert_eq!(
                (frame.default_window, frame.voi_function),
                (None, VoiFunction::Lut)
            );
            let Pixels::Gray(values) = &frame.pixels else {
                panic!("{name} is in colour");
            };
            let full = f64::from((1u32 << lut.bits()) - 1);
            let shown = values.iter().map(|v| lut.fraction(f64::from(*v)));
            let words: Vec<u8> = shown
                .clone()
                .flat_map(|f| ((f * full).round() as u16).to_le_bytes())
                .collect();
            let wanted = VOI_LUTS.iter().find(|l| (l.0, l.1) == (name, i));
            assert_eq!(sha(&words), wanted.expect("listed").2, "{name} {i}");
            let bytes: Vec<u8> = shown.map(|f| (f * 255.0 + 0.5).floor() as u8).collect();
            assert_eq!(expected["u8_sha256"], sha(&bytes), "{name} {i}");
        }
    }
    assert_eq!(in_manifest, VOI_LUTS.len());
    eprintln!("VOI LUT | exact | {in_manifest}");
}

/// Every window in the corpus, with its own function, as 8-bit output.
#[test]
fn windows_match_the_manifest() {
    let Some((root, manifest)) = corpus() else {
        return;
    };
    let mut table: BTreeMap<(String, &str), u32> = BTreeMap::new();
    for e in manifest["files"].as_array().expect("files") {
        let w = &e["window"];
        let name = e["path"].as_str().expect("path");
        // Near a tie the f32 pixel value can round the other way.
        if w["hash_comparable"] != true || w["near_rounding_ties"] != 0 {
            continue;
        }
        let function = w["declared_function"].as_str().expect("function");
        let expected = match function {
            "LINEAR" => &w["linear_u8_sha256"],
            _ => &w["declared_function_u8_sha256"],
        };
        let file = DicomFile::open(root.join(name)).expect("file");
        let mut bytes = Vec::new();
        for i in 0..file.frame_count() {
            let frame = file.decode_frame(i).expect("frame");
            let window = frame.default_window.expect("window");
            let Pixels::Gray(values) = &frame.pixels else {
                panic!("{name} is in colour");
            };
            bytes.extend(values.iter().map(|v| {
                let shown = window.apply(frame.voi_function, f64::from(*v));
                (shown.expect("a window") * 255.0 + 0.5).floor() as u8
            }));
        }
        assert_eq!(*expected, sha(&bytes), "{name}");
        *table.entry((function.to_owned(), "exact")).or_default() += 1;
    }
    assert_eq!(table.get(&("SIGMOID".to_owned(), "exact")), Some(&1));
    report(&table, &[]);
}
