use viewer_cpr::*;
use viewer_render::ReslicePlane;
use viewer_render::reference::reslice;

use crate::common::*;

/// The reslicer cuts a round disc with the diameter of the tube out of the helix.
#[test]
fn section_of_a_helical_tube_is_round() {
    let h = HELIX;
    let volume = helix_volume(h, 5.0);
    let path = path(&h.points(17), [0.0, 0.0, 1.0]);
    let mut worst: f64 = 0.0;
    for i in 1..8 {
        let t = h.end * f64::from(i) / 8.0;
        let section = CrossSection::new(&path, h.speed() * t, 0.4, [81, 81], 0.25).unwrap();
        assert!(angle(section.plane.normal(), h.tangent(t)).to_degrees() < 1.0);
        let plane = ReslicePlane {
            geometry: section.plane,
            size: section.size,
        };
        let values = reslice(&volume, &plane, &viewer_render::Slab::THIN, 0.0).unwrap();
        // The area of the lumen: the edge is as wide on both sides of the radius, which adds
        // the area of a ring of a twelfth of its width squared.
        let share: f64 = values.iter().map(|v| (v - TISSUE) / (LUMEN - TISSUE)).sum();
        let area = share * 0.25 * 0.25;
        let radius = (area / std::f64::consts::PI - 9.0 / 12.0).sqrt();
        worst = worst.max((radius / 5.0 - 1.0).abs());
    }
    println!(
        "cross section: diameter off by at most {:.3} %",
        worst * 100.0
    );
    assert!(worst < 0.01);
}

#[test]
fn section_lies_as_the_straightened_view() {
    let path = path(&HELIX.points(17), [0.0, 0.0, 1.0]);
    let view = straightened(&path, 0.5, 20.0, 1.1);
    let row = 77.0;
    let (arc, _) = view.arc_at([19.5, row]).unwrap();
    let section = CrossSection::new(&path, arc, 1.1, [40, 30], 0.5).unwrap();
    for column in [0.0, 12.0, 39.0] {
        let p = section.plane.pixel_to_patient(column, 14.5);
        assert!(distance(p, view.to_patient([column, row]).unwrap()) < 1e-9);
    }
    // Down in the section is into the slab.
    let deep = section.plane.pixel_to_patient(12.0, 18.5);
    let found = view.locate(deep).unwrap();
    assert!((found.depth_mm - 2.0).abs() < 1e-9);
    let mm = section.distance([0.0, 0.0], [3.0, 4.0]).unwrap().mm();
    assert!((mm - 2.5).abs() < 1e-12);
}
