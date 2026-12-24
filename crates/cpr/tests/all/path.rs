use viewer_cpr::*;

use crate::common::*;

#[test]
fn length_of_line_arc_and_helix() {
    let line = Path::new(&[[1.0, 2.0, 3.0], [4.0, 6.0, 15.0]], None).unwrap();
    assert!((line.length().mm() - 13.0).abs() < 1e-9);
    assert!(line.tightest_bend().is_none());
    // Points 1 cm apart, as a user sets them.
    for (name, h) in [("arc", ARC), ("helix", HELIX)] {
        let points = h.points((h.length() / 10.0).ceil() as usize + 1);
        let path = Path::new(&points, None).unwrap();
        let error = path.length().mm() / h.length() - 1.0;
        println!(
            "{name}: length {:.3} mm, off by {:.4} %",
            h.length(),
            error * 100.0
        );
        assert!(error.abs() < 0.002);
        // 1 / curvature = (a^2 + b^2) / a.
        let (_, radius) = path.tightest_bend().unwrap();
        assert!((radius * h.a / h.speed().powi(2) - 1.0).abs() < 0.1);
    }
}

#[test]
fn positions_are_lengths_of_the_curve() {
    let mut random = Random(7);
    for _ in 0..20 {
        let points: Vec<_> = (0..8)
            .map(|_| [0; 3].map(|_| random.within(-50.0, 50.0)))
            .collect();
        let path = Path::new(&points, None).unwrap();
        // The curve goes through the points.
        for (i, p) in points.iter().enumerate() {
            let arc = path.arc_of_point(i).unwrap();
            assert!(distance(path.at(arc).point, *p) < 1e-9);
        }
        // The sum of many short chords is the length, a little too short.
        let n = 40_000;
        let step = path.length().mm() / f64::from(n);
        let mut sum = 0.0;
        let mut before = path.at(0.0).point;
        for i in 1..=n {
            let p = path.at(step * f64::from(i)).point;
            sum += distance(p, before);
            before = p;
        }
        assert!((sum - path.length().mm()).abs() < LENGTH_TOLERANCE_MM);
        let (a, b) = (path.at(step * 100.0), path.at(step * 101.0));
        assert!((path.length_between(a.arc, b.arc).mm() - step).abs() < 1e-9);
    }
}

#[test]
fn nearest_place_and_insertion() {
    let path = Path::new(&HELIX.points(20), None).unwrap();
    for i in 0..20 {
        let t = HELIX.end * (f64::from(i) + 0.4) / 20.0;
        let p = add(HELIX.point(t), HELIX.binormal(t), 3.0);
        let (f, away) = path.nearest(p).unwrap();
        assert!((away - 3.0).abs() < 0.02);
        assert!((f.arc - HELIX.speed() * t).abs() < 0.05);
    }
    assert_eq!(path.insert_index(0.0), 1);
    assert_eq!(path.insert_index(path.arc_of_point(4).unwrap() + 0.1), 5);
    assert_eq!(path.insert_index(1e9), 19);
    assert_eq!(path.insert_index(f64::NAN), 1);
    assert!(path.nearest([f64::NAN; 3]).is_none());
}
