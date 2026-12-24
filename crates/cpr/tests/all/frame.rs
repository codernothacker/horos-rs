//! The view must not twist: the frame turns about the path only as much as the curve makes it.

use std::f64::consts::FRAC_PI_2;

use viewer_cpr::Path;
use viewer_types::Vec3;

use crate::common::*;

/// A vector that is carried along a helix without twist turns against its normal and binormal
/// at the rate of the torsion, `b / (a^2 + b^2)` per millimetre.
fn carried(h: &Helix, t: f64) -> Vec3 {
    let turned = -h.b / (h.a * h.a + h.b * h.b) * h.speed() * t;
    let (s, c) = turned.sin_cos();
    add(h.normal(t).map(|v| v * c), h.binormal(t), s)
}

#[test]
fn helix_turns_by_its_torsion() {
    let h = HELIX;
    let path = path(&h.points(40), h.normal(0.0));
    let mut worst: f64 = 0.0;
    for i in 0..=1000 {
        let t = h.end * f64::from(i) / 1000.0;
        let f = path.at(h.speed() * t);
        worst = worst.max(angle(f.normal, carried(&h, t)));
        assert!((dot(f.normal, f.tangent)).abs() < 1e-12);
        assert!((norm(f.normal) - 1.0).abs() < 1e-12);
        assert!(distance(f.binormal, cross(f.tangent, f.normal)) < 1e-12);
    }
    // In all it turns by 135 degrees against the normal of the helix.
    println!(
        "helix: frame off by at most {:.5} degrees",
        worst.to_degrees()
    );
    assert!(worst.to_degrees() < 0.2);
}

/// An arc in the xy plane from the x to the y direction, a straight part along y, and an arc
/// that either bends the other way in the same plane, or up in the yz plane.
fn s_curve(up: bool) -> (Vec<Vec3>, f64) {
    let (r, straight) = (20.0, 30.0);
    let mut points = Vec::new();
    for i in 0..=9 {
        let a = FRAC_PI_2 * f64::from(i) / 9.0;
        points.push([r * a.sin(), r * (1.0 - a.cos()), 0.0]);
    }
    for i in 1..=9 {
        points.push([r, r + straight * f64::from(i) / 9.0, 0.0]);
    }
    for i in 1..=9 {
        let a = FRAC_PI_2 * f64::from(i) / 9.0;
        let (forward, side) = (r * a.sin(), r * (1.0 - a.cos()));
        let y = r + straight + forward;
        points.push(if up { [r, y, side] } else { [r + side, y, 0.0] });
    }
    (points, r * FRAC_PI_2 * 2.0 + straight)
}

#[test]
fn flat_s_curve_does_not_twist_or_flip() {
    let (points, length) = s_curve(false);
    for reference in [[0.0, 0.0, 1.0], [0.0, 1.0, 0.0]] {
        let path = path(&points, reference);
        assert!((path.length().mm() - length).abs() < 0.002 * length);
        for i in 0..=2000 {
            let f = path.at(path.length().mm() * f64::from(i) / 2000.0);
            // Out of the plane it stays, and in the plane it stays on the left, although the
            // centre of the bend changes sides.
            let expected = if reference[2] == 1.0 {
                [0.0, 0.0, 1.0]
            } else {
                [-f.tangent[1], f.tangent[0], 0.0]
            };
            assert!(angle(f.normal, expected) < 1e-9);
        }
    }
}

#[test]
fn bent_s_curve_turns_only_with_the_curve() {
    let (points, _) = s_curve(true);
    let path = path(&points, [0.0, 0.0, 1.0]);
    let length = path.length().mm();
    let mut before = path.at(0.0);
    for i in 0..=2000 {
        let f = path.at(length * f64::from(i) / 2000.0);
        // The least turn that keeps the normal across the path.
        assert!(angle(f.normal, before.normal) <= angle(f.tangent, before.tangent) + 1e-9);
        before = f;
    }
    // Carried by hand: nothing changes in the first arc and the straight part, and the second
    // arc turns everything about x, z to -y.
    assert!(angle(path.at(length / 2.0).normal, [0.0, 0.0, 1.0]).to_degrees() < 0.5);
    let end = path.at(length);
    let off = angle(end.normal, [0.0, -1.0, 0.0]).to_degrees();
    println!("bent S curve: frame off by {off:.3} degrees at the end");
    assert!(off < 1.5);
}

#[test]
fn rows_of_the_picture_do_not_jump() {
    let h = HELIX;
    let path = path(&h.points(16), [0.0, 0.0, 1.0]);
    let view = straightened(&path, 0.3, 20.0, 0.7);
    use viewer_cpr::CurvedView;
    let last = f64::from(view.size()[0]) - 1.0;
    let side = |row: f64| {
        let a = view.to_patient([0.0, row]).unwrap();
        let b = view.to_patient([last, row]).unwrap();
        unit(add(b, a, -1.0))
    };
    for row in 1..view.size()[1] {
        // The helix bends by a / (a^2 + b^2) per millimetre.
        let bend = 0.3 * h.a / h.speed().powi(2);
        let row = f64::from(row);
        assert!(angle(side(row), side(row - 1.0)) < 1.3 * bend);
    }
}

#[test]
fn reference_along_the_path_is_replaced() {
    let points = [[0.0; 3], [0.0, 0.0, 10.0], [0.0, 1.0, 20.0]];
    for reference in [
        None,
        Some([0.0; 3]),
        Some([f64::NAN; 3]),
        Some([1e300; 3]),
        Some([f64::INFINITY, 0.0, 0.0]),
    ] {
        let f = Path::new(&points, reference).unwrap().at(0.0);
        assert!((norm(f.normal) - 1.0).abs() < 1e-12);
        assert!(dot(f.normal, f.tangent).abs() < 1e-12);
    }
}
