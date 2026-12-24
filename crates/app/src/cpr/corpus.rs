//! Comparison with exports of Horos, which stay on the computer where they were made. Skipped
//! without `VIEWER_CORPUS`, the folder that holds `manifest.json`, and `VIEWER_CPR_CASE`, a file
//! with the series and the points of a path.

use super::curve::Curve;
use super::work::{Geometry, Kind, Shape};
use serde::Deserialize;
use serde_json::json;
use std::path::PathBuf;
use std::sync::Arc;
use viewer_cpr::{CurvedSlab, Path, compute};
use viewer_engine::{DicomSource, FrameLoader, LoaderConfig};
use viewer_mpr::{BuildOptions, Job, SeriesFrames, SeriesVolume, SlabMode};
use viewer_types::{FrameRef, Vec3};

#[derive(Deserialize)]
struct Case {
    series: String,
    /// In patient coordinates, mm.
    points: Vec<Vec3>,
    /// Across the path at its start.
    reference: Vec3,
    turn_degrees: f64,
    pixel_mm: f64,
    width_mm: f64,
    slab_mm: f64,
    /// Places on the curve of the other program.
    #[serde(default)]
    theirs: Vec<Vec3>,
}

/// Prints the length, and writes both views and the values on the path into the folder
/// `VIEWER_CPR_EXPORT`, for `horos/compare_curved.py`.
#[test]
fn horos_path() {
    let var = |name| std::env::var_os(name).map(PathBuf::from);
    let (Some(root), Some(case)) = (var("VIEWER_CORPUS"), var("VIEWER_CPR_CASE")) else {
        eprintln!("SKIPPED: VIEWER_CORPUS or VIEWER_CPR_CASE is not set");
        return;
    };
    let case: Case = serde_json::from_str(&std::fs::read_to_string(case).unwrap()).unwrap();
    let mut files: Vec<PathBuf> = std::fs::read_dir(root.join("data").join(&case.series))
        .unwrap()
        .map(|f| f.unwrap().path())
        .collect();
    files.sort();
    let frames = files.into_iter().map(|path| FrameRef { path, frame: 0 });
    let source = Arc::new(DicomSource::default());
    let loader = FrameLoader::new(source, LoaderConfig::default(), || {}).unwrap();
    let frames = SeriesFrames::new(loader.open(frames.collect()));
    let job = Job::volume(Arc::new(frames), BuildOptions::default(), || {});
    let volume: SeriesVolume = job.wait().unwrap();

    // As in the window.
    let mut curve = Curve::default();
    assert!(curve.replace(&case.points));
    println!("length along the centreline: {:.4} mm", curve.length_mm());

    let path = Arc::new(Path::new(&case.points, Some(case.reference)).unwrap());
    assert!((path.length().mm() - curve.length_mm()).abs() < 1e-6);
    let Some(out) = var("VIEWER_CPR_EXPORT") else {
        return;
    };
    std::fs::create_dir_all(&out).unwrap();
    let mut views = Vec::new();
    for (name, kind) in [
        ("straightened", Kind::Straightened),
        ("stretched", Kind::Stretched),
    ] {
        let shape = Shape {
            kind,
            turn: case.turn_degrees.to_radians(),
            width_mm: case.width_mm,
            slab: CurvedSlab {
                mode: SlabMode::Max,
                thickness: case.slab_mm,
            },
        };
        let view = Geometry::new(&path, &shape, case.pixel_mm).unwrap();
        let volume = volume.volume();
        let values = match &view {
            Geometry::Straightened(v) => {
                compute(v, volume, f32::NAN, &|| false).map(|image| image.values().to_vec())
            }
            Geometry::Stretched(v) => {
                compute(v, volume, f32::NAN, &|| false).map(|image| image.values().to_vec())
            }
        };
        let values = values.unwrap();
        let bytes: Vec<u8> = values.iter().flat_map(|v| v.to_le_bytes()).collect();
        std::fs::write(out.join(format!("{name}.f32")), bytes).unwrap();
        let first = view.view().pixel_at(0.0);
        views.push(json!({
            "name": name, "size": view.view().size(), "pixel_mm": case.pixel_mm, "start": first,
        }));
    }
    let along: Vec<_> = (0..=1000)
        .map(|i| path.length().mm() * f64::from(i) / 1000.0)
        .map(|arc| (arc, path.at(arc).point))
        .map(|(arc, p)| json!([arc, p, volume.sample(p).map(|s| s.value)]))
        .collect();
    let theirs = case.theirs.iter().map(|p| volume.sample(*p));
    let theirs: Vec<_> = theirs.map(|s| s.map(|s| s.value)).collect();
    let info = json!({
        "theirs": theirs,
        "length_mm": path.length().mm(), "views": views, "along": along,
        "points": case.points.iter().enumerate().map(|(i, _)| path.arc_of_point(i))
            .collect::<Vec<_>>(),
    });
    std::fs::write(out.join("curved.json"), info.to_string()).unwrap();
}
