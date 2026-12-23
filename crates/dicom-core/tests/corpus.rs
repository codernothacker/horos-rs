//! Checks files from the test corpus against values from other decoders.
//!
//! Set `VIEWER_CORPUS` to the folder that holds `manifest.json`. Without it
//! the test prints a notice and passes.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde_json::Value;
use sha2::{Digest, Sha256};
use viewer_dicom_core::{DicomFile, build_volume};
use viewer_types::Pixels;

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

/// Undo the rescale and compare the hash of the stored values.
fn check_stored(gray: &[f32], e: &Value) -> Result<&'static str, String> {
    let bits = e["bits_stored"].as_u64().unwrap_or(0);
    if e["rescaled"]["modality_lut"] == true || bits > 24 || !e["pixels"]["dtype"].is_string() {
        return Ok("exact (rescaled only)");
    }
    let rescales = e["rescaled"]["slope_intercept"]
        .as_array()
        .ok_or("no slope")?;
    let bytes_each = match e["pixels"]["dtype"].as_str() {
        Some("|u1" | "|i1") => 1,
        Some("<u2" | "<i2") => 2,
        Some("<u4" | "<i4") => 4,
        other => return Err(format!("unknown type {other:?}")),
    };
    let frames = e["frames"].as_u64().unwrap_or(1) as usize;
    let mut bytes = Vec::with_capacity(gray.len() * bytes_each);
    for (i, frame) in gray.chunks(gray.len() / frames).enumerate() {
        let r = rescales.get(i).unwrap_or(&rescales[0]);
        let (slope, intercept) = (r[0].as_f64(), r[1].as_f64());
        let (slope, intercept) = slope.zip(intercept).ok_or("no slope")?;
        for v in frame {
            let stored = ((f64::from(*v) - intercept) / slope).round() as i64;
            bytes.extend_from_slice(&stored.to_le_bytes()[..bytes_each]);
        }
    }
    if e["pixels"]["sha256"] == sha(&bytes) {
        Ok("exact")
    } else {
        Err("rescaled hash agrees, stored hash differs".into())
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
                return check_stored(&gray, e);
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
