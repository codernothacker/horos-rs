use viewer_cpr::*;
use viewer_types::Volume;

use crate::common::*;

fn find(volume: &Volume, from: [f64; 3], to: [f64; 3]) -> Result<Centreline, CentrelineError> {
    find_centreline(volume, from, to, &CentrelineOptions::default(), &|| false)
}

/// The smallest side of a voxel of `tilted`.
const VOXEL: f64 = 0.7;

/// How far the path is from the middle of the helix at most, and how far its length is off
/// what lies between its ends.
fn check(helix: Helix, found: &Centreline) -> f64 {
    let mut worst: f64 = 0.0;
    for i in 0..=1000 {
        let p = found
            .path
            .at(found.path.length().mm() * f64::from(i) / 1000.0)
            .point;
        worst = worst.max(helix.nearest(p).1);
    }
    let end = |p: &[f64; 3]| helix.nearest(*p).0;
    let turned = end(&found.points[found.points.len() - 1]) - end(&found.points[0]);
    let length = found.path.length().mm() / (turned * helix.speed()) - 1.0;
    println!(
        "found: {} points, off the middle by at most {worst:.3} mm, length off by {:.3} %",
        found.points.len(),
        length * 100.0
    );
    assert!(length.abs() < 0.01);
    worst
}

#[test]
fn middle_of_curved_vessels() {
    for (helix, radius) in [(HELIX, 5.0), (HELIX, 2.5), (ARC, 6.0), (ARC, 3.0)] {
        let volume = helix_volume(helix, radius);
        // Not in the middle, and a little before the ends.
        let place = |t: f64, k: f64| add(helix.point(t), helix.normal(t), k * radius);
        let (from, to) = (place(0.1, 0.5), place(helix.end - 0.1, -0.5));
        let found = find(&volume, from, to).unwrap();
        assert!(check(helix, &found) < VOXEL);
        // It ends across from the points that were given.
        let ends = [found.points[0], found.points[found.points.len() - 1]];
        for (p, t) in ends.into_iter().zip([0.1, helix.end - 0.1]) {
            assert!(distance(p, helix.point(t)) < VOXEL);
        }
        // The limit is halfway between tissue and lumen. In the narrow vessels the given point
        // is already in the soft edge, where the lumen looks fainter.
        let exact = if radius < 4.0 { 50.0 } else { 20.0 };
        assert!((f64::from(found.range[0]) - (TISSUE + LUMEN) / 2.0).abs() < exact);
        // The other way round it starts at the other end.
        let back = find(&volume, to, from).unwrap();
        assert!(distance(back.points[0], ends[1]) < VOXEL);
        let editor = PathEditor::from_points(found.points.clone()).unwrap();
        assert!(editor.path(None).is_ok());
    }
}

/// Along the helix from `t = 4` nothing is bright for the given length.
fn interrupted(gap_mm: f64) -> Volume {
    let h = HELIX;
    let height = h.b * h.end / 2.0;
    let middle = add(h.center, [0.0, 0.0, height], 1.0);
    tilted(middle, [28.0, 28.0, height + 8.0], |p| {
        let (t, away) = h.nearest(p);
        if ((t - 4.0) * h.speed()).abs() < gap_mm / 2.0 {
            TISSUE
        } else {
            tube(5.0, away)
        }
    })
}

#[test]
fn a_gap_is_refused() {
    let h = HELIX;
    let ends = (h.point(0.5), h.point(h.end - 0.5));
    for gap in [2.5, 5.0, 20.0] {
        let result = find(&interrupted(gap), ends.0, ends.1);
        assert_eq!(
            result.unwrap_err(),
            CentrelineError::NotConnected,
            "{gap} mm"
        );
    }
    assert!(find(&interrupted(0.0), ends.0, ends.1).is_ok());
}

#[test]
fn points_beside_the_vessel_are_refused() {
    let h = HELIX;
    let volume = helix_volume(h, 5.0);
    let good = h.point(1.0);
    let beside = add(h.point(5.0), h.normal(5.0), 9.0);
    let refused = |a, b| find(&volume, a, b).unwrap_err();
    assert_eq!(refused(good, beside), CentrelineError::NotInVessel);
    assert_eq!(refused(beside, good), CentrelineError::NotInVessel);
    assert_eq!(refused(good, good), CentrelineError::SamePlace);
    assert_eq!(refused(good, [1e4; 3]), CentrelineError::PointOutside);
    assert_eq!(refused([f64::NAN; 3], good), CentrelineError::PointOutside);
}

/// Tissue, air and bone around the vessel, a calcium plaque in its wall and a side branch.
#[test]
fn plaque_branch_and_bone_do_not_mislead() {
    let h = ARC;
    let plaque = add(h.point(1.2), h.binormal(1.2), 4.0);
    let branch = unit(add(h.normal(1.8), h.binormal(1.8), 0.5));
    let volume = tilted(h.center, [42.0, 42.0, 14.0], |p| {
        let from_branch = {
            let to = add(p, h.point(1.8), -1.0);
            let forward = dot(to, branch);
            if forward > 0.0 {
                norm(cross(to, branch))
            } else {
                f64::INFINITY
            }
        };
        let vessel = tube(5.0, h.nearest(p).1).max(tube(2.5, from_branch));
        if distance(p, plaque) < 2.5 {
            1300.0
        } else if p[2] - h.center[2] > 11.0 {
            1000.0
        } else if p[2] - h.center[2] < -11.0 {
            -1000.0
        } else {
            vessel
        }
    });
    let found = find(&volume, h.point(0.1), h.point(h.end - 0.1)).unwrap();
    let mut worst: f64 = 0.0;
    for i in 0..=1000 {
        let p = found
            .path
            .at(found.path.length().mm() * f64::from(i) / 1000.0)
            .point;
        worst = worst.max(h.nearest(p).1);
        assert!(distance(p, plaque) > 2.0);
    }
    println!("with plaque and branch: off the middle by at most {worst:.2} mm");
    // The plaque and the mouth of the branch narrow and widen the lumen.
    assert!(worst < 2.0);
}

#[test]
fn limits_and_cancelling() {
    let h = HELIX;
    let volume = helix_volume(h, 5.0);
    let (a, b) = (h.point(0.5), h.point(6.0));
    let with = |options: CentrelineOptions| find_centreline(&volume, a, b, &options, &|| false);
    let small = CentrelineOptions {
        max_voxels: 1000,
        ..Default::default()
    };
    assert_eq!(with(small).unwrap_err(), CentrelineError::TooLarge);
    let range = |r| {
        with(CentrelineOptions {
            range: Some(r),
            ..Default::default()
        })
    };
    assert!(range([200.0, 400.0]).is_ok());
    assert_eq!(
        range([500.0, 900.0]).unwrap_err(),
        CentrelineError::NotInVessel
    );
    assert_eq!(
        range([f32::NAN; 2]).unwrap_err(),
        CentrelineError::NotInVessel
    );
    // Everything belongs to it: the path is found, but not the vessel.
    let _ = range([f32::MIN, f32::MAX]);
    let options = CentrelineOptions::default();
    let result = find_centreline(&volume, a, b, &options, &|| true);
    assert_eq!(result.unwrap_err(), CentrelineError::Cancelled);
    // The same value everywhere, and values that are no numbers.
    for value in [1.0, f64::NAN, f64::INFINITY] {
        let even = tilted([0.0; 3], [8.0; 3], |_| value);
        let result = find(&even, [0.0; 3], [5.0, 0.0, 0.0]);
        assert_eq!(
            result.unwrap_err(),
            if value.is_nan() || value.is_infinite() {
                // Nothing can be read there.
                CentrelineError::PointOutside
            } else {
                CentrelineError::NotInVessel
            }
        );
    }
    let mut broken = volume.clone();
    broken.dims[0] += 1;
    assert_eq!(find(&broken, a, b).unwrap_err(), CentrelineError::BadVolume);
}

/// Noise as in a CT, a vessel beside the lung, and one that fills its surroundings.
#[test]
fn surroundings_of_other_kinds() {
    let h = ARC;
    let mut random = Random(77);
    let noise: Vec<f64> = (0..100_003)
        .map(|_| (0..4).map(|_| random.within(-30.0, 30.0)).sum::<f64>() / 2.0)
        .collect();
    let grain = |p: [f64; 3]| {
        let k = p[0].to_bits() ^ p[1].to_bits().rotate_left(17) ^ p[2].to_bits().rotate_left(31);
        noise[(k % 100_003) as usize]
    };
    for (name, radius, lung) in [
        ("noise", 4.0, false),
        ("lung", 4.0, true),
        ("wide", 18.0, false),
    ] {
        let volume = tilted(h.center, [55.0, 55.0, 24.0], |p| {
            let air = lung && p[2] > h.center[2] + 6.0;
            if air {
                -850.0
            } else {
                tube(radius, h.nearest(p).1) + grain(p)
            }
        });
        let found = find(&volume, h.point(0.2), h.point(h.end - 0.2)).unwrap();
        println!("{name}: {:?}", found.range);
        let limit = f64::from(found.range[0]);
        assert!((limit - 200.0).abs() < 35.0, "{limit}");
        assert!(check(h, &found) < VOXEL);
    }
}

/// Two vessels that run side by side with 3 mm of tissue between them are not mixed up.
#[test]
fn a_neighbour_is_not_entered() {
    let away = |p: [f64; 3], x: f64| (p[0] - x).hypot(p[1]);
    let volume = tilted([0.0; 3], [18.0, 14.0, 26.0], |p| {
        tube(4.0, away(p, -5.5)).max(tube(4.0, away(p, 5.5)))
    });
    let found = find(&volume, [-5.0, 1.0, -20.0], [-6.0, 0.0, 20.0]).unwrap();
    for i in 0..=100 {
        let p = found
            .path
            .at(found.path.length().mm() * f64::from(i) / 100.0)
            .point;
        assert!(away(p, -5.5) < VOXEL);
    }
    let other = find(&volume, [-5.0, 1.0, -20.0], [5.5, 0.0, 20.0]);
    assert_eq!(other.unwrap_err(), CentrelineError::NotConnected);
}

#[test]
fn noise_gives_an_answer_without_a_panic() {
    let mut random = Random(21);
    let mut found = 0;
    for _ in 0..60 {
        let level = random.within(0.0, 800.0);
        let seed = random.bits();
        let volume = tilted([0.0; 3], [9.0; 3], |p| {
            let mut r = Random(seed ^ p[0].to_bits() ^ p[1].to_bits().rotate_left(20) | 1);
            r.bits();
            tube(4.0, p[0].hypot(p[1])) + r.within(-level, level)
        });
        let mut end = || [0; 3].map(|_| random.within(-9.0, 9.0));
        found += usize::from(find(&volume, end(), end()).is_ok());
    }
    println!("{found} of 60 noisy volumes gave a path");
}
