//! Prints times; they are no pass mark.

use std::time::Instant;

use viewer_cpr::*;
use viewer_mpr::SlabMode;

use crate::common::*;

#[test]
fn time_for_512_by_1024() {
    // 512 x 512 x 300 voxels as in a CT of the chest.
    let first = viewer_types::PlaneGeometry {
        origin: [-179.0, -179.0, -150.0],
        row_dir: [1.0, 0.0, 0.0],
        col_dir: [0.0, 1.0, 0.0],
        col_spacing: 0.7,
        row_spacing: 0.7,
    };
    let volume = fill([512, 512, 300], first, [0.0, 0.0, 1.0], |p| p[0] + p[2]);
    let helix = Helix {
        center: [0.0, 0.0, -100.0],
        a: 60.0,
        b: 25.0,
        end: 8.0,
    };
    let points = helix.points(20);
    let started = Instant::now();
    let path = path(&points, [0.0, 0.0, 1.0]);
    println!("path: {:.2} ms", started.elapsed().as_secs_f64() * 1e3);
    let pixel_mm = Straightened::pixel_mm_for_rows(&path, 1024);
    for thickness in [0.0, 5.0, 20.0] {
        let slab = CurvedSlab {
            mode: SlabMode::Max,
            thickness,
        };
        let straight = Straightened::new(
            path.clone(),
            StraightenedOptions {
                pixel_mm,
                width_mm: 512.0 * pixel_mm,
                turn: 0.0,
                slab,
            },
        )
        .unwrap();
        assert_eq!(straight.size(), [512, 1024]);
        let direction = path.projection_direction(0.0);
        let stretched = Stretched::new(
            path.clone(),
            StretchedOptions {
                pixel_mm,
                direction,
                margin_mm: 40.0,
                slab,
            },
        )
        .unwrap();
        print("straightened", thickness, &straight, &volume);
        print("stretched", thickness, &stretched, &volume);
    }
}

fn print<V: CurvedView + Clone>(name: &str, slab: f64, view: &V, volume: &viewer_types::Volume) {
    for (what, view) in [("full", view.clone()), ("draft", view.draft())] {
        let started = Instant::now();
        let image = image(&view, volume);
        println!(
            "{name} {what} {:?}, slab {slab} mm in {} samples: {:.1} ms",
            view.size(),
            image.slab_samples(),
            started.elapsed().as_secs_f64() * 1e3
        );
    }
}
