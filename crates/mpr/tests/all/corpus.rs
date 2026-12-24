//! Public and made-up series on disk. Set `VIEWER_CORPUS` to the folder that holds
//! `manifest.json`; its numbers come from pydicom, not from this program.

use std::path::Path;
use std::sync::Arc;

use serde_json::Value;
use viewer_engine::*;
use viewer_mpr::*;
use viewer_types::{FrameRef, Vec3};

use crate::common::*;

/// The scalar field that `synth.py` puts into its series, before it is rounded to whole
/// numbers. `None` on the surface of a ball, where rounded positions decide.
fn synthetic(p: Vec3) -> Option<f64> {
    let balls = [
        ([0.0, 0.0, 0.0], 60.0, 300.0),
        ([20.0, -10.0, 8.0], 18.0, 500.0),
        ([-25.0, 15.0, -10.0], 12.0, -200.0),
        ([0.0, 30.0, 15.0], 9.0, 900.0),
    ];
    let mut sum = p[0] * 0.5 + p[2];
    for (center, radius, value) in balls {
        let r = dist(p, center);
        if (r - radius).abs() < 1e-3 {
            return None;
        }
        if r < radius {
            sum += value;
        }
    }
    Some(sum)
}

fn numbers(v: &Value) -> Vec<f64> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_f64)
        .collect()
}

struct Corpus {
    root: std::path::PathBuf,
    manifest: Value,
    loader: FrameLoader,
}

impl Corpus {
    fn file(&self, path: &str) -> &Value {
        self.manifest["files"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["path"] == path)
            .unwrap()
    }

    fn frames(&self, paths: &[&str]) -> SeriesFrames {
        let refs = paths.iter().map(|p| FrameRef {
            path: self.root.join(p),
            frame: 0,
        });
        SeriesFrames::new(self.loader.open(refs.collect()))
    }

    fn frames_of(&self, path: &str, count: u32) -> SeriesFrames {
        let refs = (0..count).map(|frame| FrameRef {
            path: self.root.join(path),
            frame,
        });
        SeriesFrames::new(self.loader.open(refs.collect()))
    }
}

fn build(frames: SeriesFrames) -> Result<SeriesVolume, BuildError> {
    Job::volume(Arc::new(frames), BuildOptions::default(), || {}).wait()
}

fn state(result: &Result<SeriesVolume, BuildError>) -> String {
    match result {
        Err(e) => format!("REFUSED: {e}"),
        Ok(v) => {
            let [x, y, z] = v.volume().dims;
            let mut text = match v.spacing() {
                Spacing::Even => "BUILT".to_owned(),
                Spacing::Resampled { interpolated, .. } => {
                    let at: Vec<String> = interpolated
                        .iter()
                        .map(|s| format!("{:.2}", s.height_mm))
                        .collect();
                    format!("RESAMPLED (interpolated at {} mm)", at.join(", "))
                }
            };
            let range = v.range();
            text += &format!(
                " {x} x {y} x {z}, {:.3} to {:.3} {}",
                range[0],
                range[1],
                v.unit().label()
            );
            for w in v.warnings() {
                text += &format!(" [{w}]");
            }
            text
        }
    }
}

#[test]
fn corpus() {
    let Some(root) = std::env::var_os("VIEWER_CORPUS") else {
        eprintln!("SKIPPED: set VIEWER_CORPUS to the corpus folder to run this test");
        return;
    };
    let root = Path::new(&root).to_owned();
    let manifest = std::fs::read(root.join("manifest.json")).unwrap();
    let config = LoaderConfig {
        cache_bytes: 16 << 20,
        ..LoaderConfig::default()
    };
    let corpus = Corpus {
        root,
        manifest: serde_json::from_slice(&manifest).unwrap(),
        loader: FrameLoader::new(Arc::new(DicomSource::new(true)), config, || {}).unwrap(),
    };

    let series = corpus.manifest["series"].as_array().unwrap();
    assert_eq!(series.len(), 12);
    for s in series {
        let folder = s["folder"].as_str().unwrap();
        // From the feet or right side up, by pydicom. Loaded in another order.
        let sorted: Vec<&str> = s["paths_along_normal"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p.as_str().unwrap())
            .collect();
        let n = sorted.len();
        let mut mixed = sorted.clone();
        mixed.sort_by_key(|p| p.bytes().rev().map(u32::from).collect::<Vec<_>>());
        let result = build(corpus.frames(&mixed));
        eprintln!("{folder}: {n} files: {}", state(&result));
        let volume = result.unwrap();
        let found: Vec<&str> = volume.source_order().iter().map(|i| mixed[*i]).collect();
        assert_eq!(found, sorted, "{folder}");
        assert!(volume.replaced().is_none());

        // Where each file is in the volume.
        let missing = folder.ends_with("ct_missing_slice_12");
        assert_eq!(s["uniform"].as_bool(), Some(!missing));
        match volume.spacing() {
            Spacing::Resampled { interpolated, .. } if missing => {
                assert_eq!(volume.volume().dims[2], 12);
                assert_eq!(interpolated.len(), 1);
                // The sixth of twelve slices, 5 mm apart: 25 mm above the first.
                assert_eq!(interpolated[0].slice, 5);
                assert!((interpolated[0].height_mm - 25.0).abs() < 1e-9);
            }
            Spacing::Even if !missing => assert_eq!(volume.volume().dims[2], n as u32),
            other => panic!("{folder}: {other:?}"),
        }
        let suv = corpus.file(sorted[0])["suv"]["suvbw_factor"].as_f64();
        // One PET series has no dose or weight, so its values stay in Bq/ml.
        let is_suv = suv.is_some();
        assert_eq!(
            *volume.unit() == PixelUnit::SuvBodyWeight,
            is_suv,
            "{folder}"
        );
        let [w, h, _] = volume.volume().dims.map(|n| n as usize);
        let (mut compared, mut worst) = (0, 0f64);
        for (i, path) in sorted.iter().enumerate() {
            let slice = if missing && i >= 5 { i + 1 } else { i };
            let file = corpus.file(path);
            let g = &file["geometry"];
            let (origin, o) = (numbers(&g["position"]), numbers(&g["orientation"]));
            let spacing = numbers(&g["pixel_spacing_row_col_mm"]);
            let stored = plane(
                [origin[0], origin[1], origin[2]],
                [o[0], o[1], o[2]],
                [o[3], o[4], o[5]],
                [spacing[1], spacing[0]],
            );
            let grid = volume.grid();
            for (c, r) in [(0, 0), (w - 1, 0), (0, h - 1), (w - 1, h - 1)] {
                let there = pixel(&stored, c as f64, r as f64);
                let here = grid.to_patient([c as f64, r as f64, slice as f64]);
                // Rounded positions and orientations of the files.
                assert!(dist(there, here) < 0.01, "{path}: {there:?} {here:?}");
            }
            let voxels = &volume.volume().voxels[slice * w * h..][..w * h];
            // The factor to SUV, or 1.
            let factor = suv.unwrap_or(1.0);
            let expected = |key: &str| file["rescaled"][key].as_f64().unwrap() * factor;
            let max = voxels.iter().copied().fold(f32::MIN, f32::max);
            let mean = voxels.iter().map(|v| f64::from(*v)).sum::<f64>() / (w * h) as f64;
            assert!((f64::from(max) - expected("max")).abs() <= 1e-5 * expected("max").abs());
            assert!((mean - expected("mean")).abs() <= 1e-5 * expected("max").abs());

            if folder.contains("synth/geometry") {
                // Every pixel of the file at its patient position, through the probe.
                for (k, _) in voxels.iter().enumerate() {
                    let p = pixel(&stored, (k % w) as f64, (k / w) as f64);
                    let Some(formula) = synthetic(p) else {
                        continue;
                    };
                    // MR files hold no negative values.
                    let formula = if folder.contains("mr_") {
                        formula.max(0.0)
                    } else {
                        formula
                    };
                    let v = grid.to_voxel(p);
                    // The outermost pixels may fall outside by rounding.
                    let Some(s) = volume.sample(p) else {
                        panic!("{path}: {v:?} is outside");
                    };
                    let error = (s.value - formula).abs();
                    // Half a unit from rounding, and positions with 10 digits.
                    if error > 0.51 {
                        worst = worst.max(error);
                    }
                    compared += 1;
                }
            }
        }
        if folder.contains("synth/geometry") {
            eprintln!("    {compared} pixels equal the formula at their patient position");
            assert!(worst == 0.0 && compared > 20_000, "{folder}: {worst}");
        }
        if missing {
            // In the hole, half way between two files. The largest ball ends before this corner.
            let first = numbers(&corpus.file(sorted[0])["geometry"]["position"]);
            let p = [-46.0, -46.0, first[2] + 25.0];
            let s = volume.sample(p).unwrap();
            assert!(s.interpolated && (s.value - synthetic(p).unwrap()).abs() <= 0.51);
        }
        let letters = |view| {
            let sizes = [[256; 2]; 3];
            let mpr = MprPlanes::new(*volume.grid(), Start::Acquisition, sizes);
            let l = mpr.output(view, Quality::Full).labels;
            [l.left, l.right, l.top, l.bottom].map(|l| l.chars().next().unwrap_or(' '))
        };
        assert_eq!(letters(View::Axial), ['R', 'L', 'A', 'P'], "{folder}");
        assert_eq!(letters(View::Sagittal), ['A', 'P', 'H', 'F'], "{folder}");
    }

    // Every file with several frames as a series of its own, as the library shows it.
    let mut several = 0;
    for file in corpus.manifest["files"].as_array().unwrap() {
        let count = file["frames"].as_u64().unwrap_or(1) as u32;
        if count < 2 {
            continue;
        }
        several += 1;
        let path = file["path"].as_str().unwrap();
        let result = build(corpus.frames_of(path, count));
        eprintln!("{path}: {count} frames: {}", state(&result));
        if path.contains("synth/enhanced") {
            // Stored in the order 0, 5, 10, 3, ... of twelve slices.
            let order: Vec<usize> = (0..12)
                .map(|slice| (0..12).find(|k| 5 * k % 12 == slice).unwrap())
                .collect();
            assert_eq!(result.as_ref().unwrap().source_order(), order);
        }
        let gray = file["photometric"]
            .as_str()
            .unwrap()
            .starts_with("MONOCHROME");
        let colour = matches!(result, Err(BuildError::Color { frame: 0 }));
        assert_eq!(colour, !gray, "{path}");
        if matches!(result, Err(BuildError::RepeatedPosition { .. })) {
            let plan = TimePlan::from_repeated(
                Arc::new(corpus.frames_of(path, count)),
                BuildOptions::default(),
                &CancelToken::default(),
                &mut |_| {},
            );
            match plan {
                Ok(p) => eprintln!(
                    "    as a time series: {} phases, {}",
                    p.len(),
                    p.dimension()
                ),
                Err(e) => eprintln!("    as a time series REFUSED: {e}"),
            }
        }
    }
    assert!(several >= 20);

    // Two series are not one volume, and a single image is none.
    let folder = |name: &str| -> Vec<&str> {
        series
            .iter()
            .find(|s| s["folder"].as_str().unwrap().ends_with(name))
            .unwrap()["paths_along_normal"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p.as_str().unwrap())
            .collect()
    };
    let mut both = folder("mr_sagittal_20");
    both.extend(folder("ct_missing_slice_12"));
    let result = build(corpus.frames(&both));
    eprintln!("sagittal and missing slice together: {}", state(&result));
    assert!(matches!(result, Err(BuildError::Mixed { .. })));
    let result = build(corpus.frames(&folder("mr_sagittal_20")[..1]));
    eprintln!("one image: {}", state(&result));
    assert_eq!(result.unwrap_err(), BuildError::TooFewSlices(1));
}
