//! Writes test shapes in every format, with what a reader should find in
//! `expected.json`, for `tools/check_files.py`.
//!
//! usage: shapes <new folder>

#[path = "../tests/common/mod.rs"]
mod common;

use std::f64::consts::PI;
use std::fmt::Write;
use std::path::PathBuf;

use common::*;
use viewer_surface::*;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let folder = PathBuf::from(std::env::args_os().nth(1).ok_or("usage: shapes <folder>")?);
    std::fs::create_dir_all(&folder)?;
    let control = Control::default();
    // The arms overlap in the box that belongs to the longest two.
    let arms_volume = {
        let (n, mut inside) = (460, 0u64);
        let at = |i: i32| (f64::from(i) + 0.5) * 0.05 - 3.0;
        for (x, y) in (0..n).flat_map(|x| (0..n).map(move |y| (x, y))) {
            inside += (0..n)
                .filter(|&z| arms([at(x), at(y), at(z)]) > 0.0)
                .count() as u64;
        }
        inside as f64 * 0.05f64.powi(3)
    };
    type Shape = (
        &'static str,
        Box<dyn Fn([f64; 3]) -> f64>,
        f64,
        [[f64; 3]; 2],
    );
    let shapes: [Shape; 3] = [
        (
            "sphere",
            Box::new(sphere(15.0)),
            4.0 / 3.0 * PI * 3375.0,
            [[-15.0; 3], [15.0; 3]],
        ),
        (
            "torus",
            Box::new(torus(11.0, 4.0)),
            2.0 * PI * PI * 11.0 * 16.0,
            [[-15.0, -15.0, -4.0], [15.0, 15.0, 4.0]],
        ),
        (
            "arms",
            Box::new(arms),
            arms_volume,
            [[-2.5, -3.0, -3.0], [20.0, 14.0, 9.0]],
        ),
    ];
    let mut json = String::new();
    for (name, f, volume, bounds) in &shapes {
        let v = awkward(0.4, 27.0, f);
        let full = extract(&v, &Options::new(0.0, Side::Above), &control)?;
        let mut small = full.clone();
        small.smooth(Smoothing::default(), &control)?;
        let how = Reduction {
            max_error_mm: Some(0.05),
            ..Default::default()
        };
        small.reduce(&how, &control)?;
        for (kind, mesh) in [("full", &full), ("reduced", &small)] {
            let s = mesh.stats()?;
            for (axes, sign, axes_name) in [(Axes::Lps, 1.0, "LPS"), (Axes::Ras, -1.0, "RAS")] {
                for (format, extension) in [
                    (Format::StlBinary, "bin.stl"),
                    (Format::StlAscii, "text.stl"),
                    (Format::Obj, "obj"),
                ] {
                    let file = format!("{name}-{kind}-{axes_name}.{extension}");
                    mesh.export(&folder.join(&file), format, axes, &control)?;
                    let corner = |i: usize| {
                        let p: [f64; 3] = std::array::from_fn(|k| CENTRE[k] + bounds[i][k]);
                        [sign * p[0], sign * p[1], p[2]]
                    };
                    if !json.is_empty() {
                        json.push_str(",\n");
                    }
                    write!(
                        json,
                        "{{\"file\": \"{file}\", \"triangles\": {}, \"volume\": {}, \"area\": {}, \
                         \"true_volume\": {volume}, \"true_corners\": {:?}}}",
                        s.triangles,
                        s.volume_mm3.ok_or("not closed")?,
                        s.area_mm2,
                        [corner(0), corner(1)],
                    )?;
                }
            }
        }
    }
    std::fs::write(folder.join("expected.json"), format!("[\n{json}\n]\n"))?;
    Ok(())
}
