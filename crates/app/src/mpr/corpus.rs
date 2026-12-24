//! Public series on disk, which are not in the repository. Both tests are skipped without
//! `VIEWER_CORPUS`, the folder that holds `manifest.json`.

use super::look::unit_of;
use super::turns::Planes;
use serde::Deserialize;
use serde_json::json;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use viewer_engine::{DicomSource, FrameLoader, LoaderConfig};
use viewer_mpr::{
    BuildOptions, Command, Job, SeriesFrames, SeriesVolume, SlabMode, Start, View, slab_samples,
};
use viewer_render::{ReslicePlane, reference};
use viewer_types::{FrameRef, PlaneGeometry, Vec3};

fn corpus() -> Option<PathBuf> {
    let folder = std::env::var_os("VIEWER_CORPUS").map(PathBuf::from);
    if folder.is_none() {
        eprintln!("SKIPPED: VIEWER_CORPUS is not set");
    }
    folder
}

/// Read with the options of the program.
fn volume(root: &Path, series: &str) -> SeriesVolume {
    let folder = root.join("data").join(series);
    let mut files: Vec<PathBuf> = std::fs::read_dir(&folder)
        .unwrap_or_else(|e| panic!("{series}: {e}"))
        .map(|f| f.unwrap().path())
        .collect();
    files.sort();
    let frames = files.into_iter().map(|path| FrameRef { path, frame: 0 });
    let source = Arc::new(DicomSource::default());
    let loader = FrameLoader::new(source, LoaderConfig::default(), || {}).unwrap();
    let frames = SeriesFrames::new(loader.open(frames.collect()));
    let job = Job::volume(Arc::new(frames), BuildOptions::default(), || {});
    job.wait().unwrap_or_else(|e| panic!("{series}: {e}"))
}

/// Calculated from the stored values with pydicom and the formula for body weight: 9.73 kg,
/// 19.7 MBq, half-life 6586.2 s and 2461 s from injection to the start of the series. Nine
/// voxels at random and the hottest one.
const QIN: [(Vec3, f64); 10] = [
    ([36.91738, -110.48510, 196.53500], 0.895634),
    ([-37.75128, -120.66719, 145.91000], 1.060062),
    ([-37.75128, -69.75674, 89.21000], 1.037481),
    ([-88.66173, -185.15376, 154.01000], 1.017450),
    ([19.94723, -158.00152, 204.63500], 0.948588),
    ([-64.90352, -12.05823, 176.28500], 0.412584),
    ([142.13231, -107.09107, 186.41000], 0.551194),
    ([-129.39009, -144.42540, 62.88500], 0.746761),
    ([40.31141, -56.18062, 162.11000], 0.924345),
    ([57.28156, -124.06122, 139.83500], 8.084495),
];

#[test]
fn suv_of_the_qin_phantom() {
    let Some(root) = corpus() else {
        return;
    };
    let volume = volume(&root, "tcia/qin_pet_phantom_81");
    assert_eq!(unit_of(&volume).name, "SUVbw");
    for (point, expected) in QIN {
        let sample = volume.sample(point).expect("inside");
        let suv = sample.suv.expect("all values are present");
        println!("{point:?}: SUVbw {suv:.6}, expected {expected:.6}");
        // Points are written with 0.00001 mm, and values change by 8 within 3 mm.
        assert!(
            (suv - expected).abs() < 1e-4,
            "{point:?}: {suv}, {expected}"
        );
    }
}

/// A case names a plane, or how to turn the planes of the program to it.
#[derive(Deserialize)]
struct Case {
    name: String,
    series: String,
    #[serde(default)]
    crosshair: Vec3,
    #[serde(default)]
    turns: Vec<(String, f64)>,
    #[serde(default)]
    view: String,
    plane: Option<CasePlane>,
    size: [u32; 2],
    slab_mm: f64,
    mode: String,
}

#[derive(Deserialize)]
struct CasePlane {
    origin: Vec3,
    row_dir: Vec3,
    col_dir: Vec3,
    row_spacing: f64,
    col_spacing: f64,
}

fn view(name: &str) -> View {
    match name {
        "axial" => View::Axial,
        "coronal" => View::Coronal,
        "sagittal" => View::Sagittal,
        other => panic!("{other} is no view"),
    }
}

/// Writes geometry and pixels of oblique planes into the folder `VIEWER_MPR_EXPORT`, for
/// `horos/compare_planes.py`. `VIEWER_MPR_CASES` replaces the five cases of
/// `horos/cases.json`.
#[test]
fn horos_planes() {
    let Some(root) = corpus() else {
        return;
    };
    let cases = match std::env::var_os("VIEWER_MPR_CASES") {
        Some(file) => std::fs::read_to_string(file).unwrap(),
        None => include_str!("horos/cases.json").to_owned(),
    };
    let out = std::env::var_os("VIEWER_MPR_EXPORT").map(PathBuf::from);
    if let Some(out) = &out {
        std::fs::create_dir_all(out).unwrap();
    }
    let cases: Vec<Case> = serde_json::from_str(&cases).unwrap();
    for case in cases {
        let volume = volume(&root, &case.series);
        let mode = match case.mode.as_str() {
            "mean" => SlabMode::Mean,
            "max" => SlabMode::Max,
            "min" => SlabMode::Min,
            other => panic!("{other} is no mode"),
        };
        let geometry = match case.plane {
            Some(p) => PlaneGeometry {
                origin: p.origin,
                row_dir: p.row_dir,
                col_dir: p.col_dir,
                row_spacing: p.row_spacing,
                col_spacing: p.col_spacing,
            },
            None => {
                let mut planes = Planes::new(*volume.grid(), Start::Patient);
                for view in View::ALL {
                    planes.resize(view, case.size);
                }
                planes.apply(Command::MoveCrosshair { to: case.crosshair });
                for (name, degrees) in &case.turns {
                    assert!(planes.apply(Command::RotateLines {
                        view: view(name),
                        radians: degrees.to_radians(),
                        only: None,
                    }));
                }
                planes.output(view(&case.view)).plane
            }
        };
        let slab = super::gpu::slab(viewer_mpr::Slab {
            mode,
            thickness: case.slab_mm,
            samples: slab_samples(volume.grid(), geometry.normal(), case.slab_mm),
        });
        let plane = ReslicePlane {
            geometry,
            size: case.size,
        };
        let values = reference::reslice(volume.volume(), &plane, &slab, f32::NAN).unwrap();
        let inside = values.iter().filter(|v| v.is_finite()).count();
        println!("{}: {inside} of {} pixels inside", case.name, values.len());
        assert!(inside * 5 > values.len(), "{} misses the volume", case.name);
        let Some(out) = &out else {
            continue;
        };
        let info = json!({
            "name": case.name,
            "series": case.series,
            "plane": {
                "origin": geometry.origin,
                "row_dir": geometry.row_dir,
                "col_dir": geometry.col_dir,
                "row_spacing": geometry.row_spacing,
                "col_spacing": geometry.col_spacing,
            },
            "size": case.size,
            "slab_mm": case.slab_mm,
            "mode": case.mode,
            "samples": slab.samples.count(),
            "unit": volume.unit().label(),
        });
        let text = serde_json::to_string_pretty(&info).unwrap();
        std::fs::write(out.join(format!("{}.json", case.name)), text).unwrap();
        let bytes: Vec<u8> = values
            .iter()
            .flat_map(|v| (*v as f32).to_le_bytes())
            .collect();
        std::fs::write(out.join(format!("{}.f32", case.name)), bytes).unwrap();
    }
}
