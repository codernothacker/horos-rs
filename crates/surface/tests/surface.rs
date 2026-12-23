mod common;

use std::cell::Cell;
use std::f64::consts::PI;
use std::sync::atomic::{AtomicBool, Ordering};

use common::*;
use viewer_surface::*;
use viewer_types::{Vec3, Volume, cross, dot};

fn surface(v: &Volume, value: f32, side: Side) -> Mesh {
    extract(v, &Options::new(value, side), &Control::default()).unwrap()
}

/// Relative errors of volume and area.
fn errors(mesh: &Mesh, volume: f64, area: f64) -> [f64; 2] {
    let s = mesh.stats().unwrap();
    assert!(s.closed, "{s:?}");
    [
        s.volume_mm3.unwrap() / volume - 1.0,
        s.area_mm2 / area - 1.0,
    ]
}

fn assert_closed(mesh: &Mesh) -> Stats {
    let s = mesh.stats().unwrap();
    assert!(s.closed && s.volume_mm3.is_some(), "{s:?}");
    s
}

fn vertices(mesh: &Mesh) -> impl Iterator<Item = Vec3> {
    mesh.vertices
        .iter()
        .map(|v| [0, 1, 2].map(|i| f64::from(v[i]) - CENTRE[i]))
}

#[test]
fn sphere_box_and_torus_within_one_percent_and_converging() {
    type Shape = (&'static str, Box<dyn Fn(Vec3) -> f64>, f64, f64);
    let shapes: [Shape; 3] = [
        (
            "sphere r 15",
            Box::new(sphere(15.0)),
            4.0 / 3.0 * PI * 15f64.powi(3),
            4.0 * PI * 225.0,
        ),
        (
            "box 21.3 x 15.1 x 24.7",
            Box::new(cuboid([10.65, 7.55, 12.35])),
            21.3 * 15.1 * 24.7,
            2.0 * (21.3 * 15.1 + 15.1 * 24.7 + 21.3 * 24.7),
        ),
        (
            "torus 11, 4",
            Box::new(torus(11.0, 4.0)),
            2.0 * PI * PI * 11.0 * 16.0,
            4.0 * PI * PI * 44.0,
        ),
    ];
    for (name, f, volume, area) in &shapes {
        for awkward_axes in [false, true] {
            let mut last = [f64::MAX; 2];
            // Sharp edges are cut off by part of a voxel, so the box needs finer
            // ones for its area.
            let finest = if name.starts_with("box") { 0.25 } else { 0.5 };
            for spacing in [4.0 * finest, 2.0 * finest, finest] {
                let v = if awkward_axes {
                    awkward(spacing, 24.0, f)
                } else {
                    axial(spacing, 18.0, f)
                };
                let e = errors(&surface(&v, 0.0, Side::Above), *volume, *area);
                println!(
                    "{name}, spacing {spacing}, awkward {awkward_axes}: volume {:+.3} %, area {:+.3} %",
                    e[0] * 100.0,
                    e[1] * 100.0
                );
                for i in 0..2 {
                    assert!(e[i].abs() < last[i], "{name} does not converge");
                    last[i] = e[i].abs();
                }
            }
            assert!(last[0] < 0.01 && last[1] < 0.01, "{name}: {last:?}");
        }
    }
}

#[test]
fn both_sides_and_both_hands_point_outward_at_the_right_place() {
    // x flipped gives left-handed axes.
    let flipped = |f: &dyn Fn(Vec3) -> f64| {
        volume(
            [-1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.7; 2],
            [0.0, 0.0, 0.7],
            23.0,
            f,
        )
    };
    for sign in [1.0, -1.0] {
        let f = |p: Vec3| sign * arms(p);
        let side = if sign > 0.0 { Side::Above } else { Side::Below };
        for v in [axial(0.7, 23.0, f), flipped(&f), awkward(0.7, 28.0, f)] {
            let mesh = surface(&v, 0.0, side);
            let s = assert_closed(&mesh);
            // Three arms, less what they share near the origin.
            assert!((900.0..1150.0).contains(&s.volume_mm3.unwrap()), "{s:?}");
            for p in vertices(&mesh) {
                assert!(arms(p).abs() < 0.45, "{p:?} is not on the surface");
            }
            let [lo, hi] = mesh.bounds().unwrap();
            let hi: Vec3 = [0, 1, 2].map(|i| f64::from(hi[i]) - CENTRE[i]);
            let lo: Vec3 = [0, 1, 2].map(|i| f64::from(lo[i]) - CENTRE[i]);
            for (got, expected) in hi
                .iter()
                .chain(&lo)
                .zip([20.0, 14.0, 9.0, -2.5, -3.0, -3.0])
            {
                assert!((got - expected).abs() < 0.4, "{lo:?} {hi:?}");
            }
            // One step along the normal leaves the object, except for a few small
            // triangles in the grooves between the arms.
            let (mut right, mut wrong) = (0.0, 0.0);
            for t in &mesh.triangles {
                let [a, b, c] = t.map(|v| mesh.vertices[v as usize].map(f64::from));
                let sub = |a: Vec3, b: Vec3| -> Vec3 { std::array::from_fn(|i| a[i] - b[i]) };
                let n = cross(sub(b, a), sub(c, a));
                let l = dot(n, n).sqrt();
                if l < 0.05 {
                    continue;
                }
                let at = |d: f64| {
                    arms([0, 1, 2].map(|i| (a[i] + b[i] + c[i]) / 3.0 - CENTRE[i] + n[i] / l * d))
                };
                if at(0.2) < at(-0.2) {
                    right += l;
                } else {
                    wrong += l;
                }
            }
            assert!(wrong < 0.01 * right, "{wrong} {right}");
        }
    }
}

#[test]
fn noise_is_closed_with_every_edge_twice() {
    for seed in 0..6 {
        let v = noise([23, 17, 19], seed);
        for value in [0.1, 0.5, 0.9] {
            for side in [Side::Above, Side::Below] {
                assert_closed(&surface(&v, value, side));
            }
        }
        // With a random mask and a region too.
        let mut n = Noise(seed + 100);
        let mask: Vec<u8> = v.voxels.iter().map(|_| u8::from(n.next() > 0.3)).collect();
        let mut o = Options::new(0.4, Side::Above);
        o.mask = Some(&mask);
        o.region = Some([2..20, 0..17, 5..6]);
        let mesh = extract(&v, &o, &Control::default()).unwrap();
        assert_closed(&mesh);
        o.close_edges = false;
        o.region = None;
        let s = extract(&v, &o, &Control::default())
            .unwrap()
            .stats()
            .unwrap();
        assert!(s.open_edges > 0 && s.bad_edges == 0 && s.volume_mm3.is_none());
    }
}

#[test]
fn all_256_cubes_are_closed() {
    for case in 0..256u32 {
        let mut v = noise([2, 2, 2], 0);
        v.voxels = (0..8).map(|i| (case >> i & 1) as f32).collect();
        let mesh = surface(&v, 0.5, Side::Above);
        if case == 0 {
            assert!(mesh.triangles.is_empty());
        } else {
            assert!(assert_closed(&mesh).volume_mm3.unwrap() > 0.0);
        }
    }
}

#[test]
fn volume_edge_region_and_mask_are_closed_half_a_voxel_out() {
    // Everything inside: the surface is the outside of the voxels.
    let full = |_| 1.0;
    let v = axial(1.0, 6.0, full);
    let mesh = surface(&v, 0.0, Side::Above);
    let s = assert_closed(&mesh);
    // 13 mm cube with bevelled edges.
    assert!((s.volume_mm3.unwrap() / 2197.0 - 1.0).abs() < 0.03, "{s:?}");
    let b = mesh.bounds().unwrap();
    assert_eq!(b[0][0], 30.0 - 6.5);
    assert_eq!(b[1][2], 120.0 + 6.5);

    let mut o = Options::new(0.0, Side::Above);
    o.region = Some([1..4, 0..13, 12..13]);
    let mesh = extract(&v, &o, &Control::default()).unwrap();
    assert_closed(&mesh);
    let b = mesh.bounds().unwrap();
    assert_eq!([b[0][0], b[1][0]], [24.5, 27.5]);
    assert_eq!([b[0][2], b[1][2]], [125.5, 126.5]);

    // The same box as a mask gives the same mesh.
    let mask: Vec<u8> = (0..13 * 13 * 13)
        .map(|i| u8::from((1..4).contains(&(i % 13)) && i / 169 == 12))
        .collect();
    let mut m = Options::new(0.0, Side::Above);
    m.mask = Some(&mask);
    let masked = extract(&v, &m, &Control::default()).unwrap();
    assert_eq!(masked.stats().unwrap(), mesh.stats().unwrap());
    assert_eq!(masked.bounds(), mesh.bounds());

    // A sphere cut by the volume: closed, or open with a hole.
    let v = axial(0.5, 8.0, |p| sphere(6.0)([p[0] - 6.0, p[1], p[2]]));
    assert_closed(&surface(&v, 0.0, Side::Above));
    let mut o = Options::new(0.0, Side::Above);
    o.close_edges = false;
    let open = extract(&v, &o, &Control::default()).unwrap();
    let s = open.stats().unwrap();
    assert!(!s.closed && s.open_edges > 0 && s.bad_edges == 0, "{s:?}");
}

#[test]
fn parts() {
    // Radius 8 with a cavity of 3, and two loose balls.
    let ball = |p: Vec3, x: f64, r: f64| sphere(r)([p[0] - x, p[1], p[2]]);
    let v = axial(0.5, 18.0, |p| {
        let shell = ball(p, -8.0, 8.0).min(-ball(p, -8.0, 3.0));
        shell.max(ball(p, 5.0, 3.0)).max(ball(p, 13.0, 2.0))
    });
    let all = surface(&v, 0.0, Side::Above);
    let volume = |r: f64| 4.0 / 3.0 * PI * r.powi(3);
    let check = |mesh: &Mesh, expected: f64| {
        let v = assert_closed(mesh).volume_mm3.unwrap();
        assert!((v / expected - 1.0).abs() < 0.01, "{v} {expected}");
    };
    check(&all, volume(8.0) - volume(3.0) + volume(3.0) + volume(2.0));

    let mut m = all.clone();
    let r = m.keep_parts(Keep::Largest(1)).unwrap();
    assert_eq!((r.kept, r.removed, r.cavities_removed), (1, 3, 1));
    check(&m, volume(8.0));
    let mut m = all.clone();
    m.keep_parts(Keep::Largest(2)).unwrap();
    check(&m, volume(8.0) + volume(3.0));
    let mut m = all.clone();
    let r = m.keep_parts(Keep::MinVolume(60.0)).unwrap();
    assert_eq!((r.kept, r.removed, r.cavities_removed), (3, 1, 0));
    check(&m, volume(8.0));
    m.keep_parts(Keep::MinVolume(1e9)).unwrap();
    assert_eq!(m, Mesh::default());
}

#[test]
fn smoothing_keeps_the_size_and_removes_noise() {
    // Noise shows as area beyond that of the sphere.
    let sphere_area = 4.0 * PI * 225.0;
    for amount in [0.0, 1.0] {
        let n = std::cell::RefCell::new(Noise(7));
        let v = axial(0.7, 18.0, |p| {
            sphere(15.0)(p) + amount * (f64::from(n.borrow_mut().next()) - 0.5)
        });
        let full = surface(&v, 0.0, Side::Above);
        let before = assert_closed(&full);
        for passes in [10, Smoothing::default().passes, 50] {
            let mut m = full.clone();
            let how = Smoothing {
                passes,
                ..Default::default()
            };
            m.smooth(how, &Control::default()).unwrap();
            let after = assert_closed(&m);
            let change = after.volume_mm3.unwrap() / before.volume_mm3.unwrap() - 1.0;
            let excess = [before, after].map(|s| s.area_mm2 / sphere_area - 1.0);
            println!(
                "noise {amount}, {passes} passes: volume {:+.3} %, extra area {:+.2} % -> {:+.2} %",
                change * 100.0,
                excess[0] * 100.0,
                excess[1] * 100.0
            );
            assert!(change.abs() < 0.01);
            assert!(amount == 0.0 || excess[1] < excess[0] / 3.0);
        }
    }
    // The edge of an open mesh stays.
    let v = axial(0.5, 8.0, |p| p[2] + 0.3 * (p[0] * 3.0).sin());
    let mut o = Options::new(0.0, Side::Above);
    o.close_edges = false;
    let mut m = extract(&v, &o, &Control::default()).unwrap();
    let b = m.bounds().unwrap();
    m.smooth(Smoothing::default(), &Control::default()).unwrap();
    let c = m.bounds().unwrap();
    assert_eq!(
        (b[0][..2].to_vec(), b[1][..2].to_vec()),
        (c[0][..2].to_vec(), c[1][..2].to_vec())
    );
}

/// Points spread over every triangle.
fn samples(m: &Mesh) -> Vec<Vec3> {
    let mut out = Vec::new();
    for t in &m.triangles {
        let p = t.map(|v| [0, 1, 2].map(|i| f64::from(m.vertices[v as usize][i]) - CENTRE[i]));
        const N: u32 = 8;
        for a in 0..=N {
            for b in 0..=N - a {
                let w = [a, b, N - a - b].map(|x| f64::from(x) / f64::from(N));
                out.push([0, 1, 2].map(|i| w[0] * p[0][i] + w[1] * p[1][i] + w[2] * p[2][i]));
            }
        }
    }
    out
}

#[test]
fn reduction_stays_under_its_error_and_closed() {
    type Shape = (&'static str, Box<dyn Fn(Vec3) -> f64>);
    let shapes: [Shape; 3] = [
        ("sphere", Box::new(sphere(15.0))),
        ("torus", Box::new(torus(11.0, 4.0))),
        ("arms", Box::new(arms)),
    ];
    for (name, f) in &shapes {
        let full = surface(&awkward(0.5, 28.0, f), 0.0, Side::Above);
        // How far the full mesh is from the true shape.
        let own = samples(&full)
            .iter()
            .map(|&p| f(p).abs())
            .fold(0.0, f64::max);
        for limit in [0.02, 0.1, 0.5] {
            let mut m = full.clone();
            let how = Reduction {
                max_error_mm: Some(limit),
                ..Default::default()
            };
            let r = m.reduce(&how, &Control::default()).unwrap();
            assert_closed(&m);
            assert_eq!(r.after, m.triangles.len());
            // Both directions against the true shape: every reduced point is near
            // it, and `error_mm` covers the original vertices.
            let far = samples(&m).iter().map(|&p| f(p).abs()).fold(0.0, f64::max);
            println!(
                "{name}, limit {limit}: {} -> {}, error {:.4}, from the true shape {far:.4} (full mesh {own:.4})",
                r.before, r.after, r.error_mm
            );
            assert!(r.error_mm <= limit && far <= limit + own, "{name}");
            assert!(r.after < r.before / 2);
        }
        let mut m = full.clone();
        let how = Reduction {
            target_triangles: Some(1000),
            ..Default::default()
        };
        let r = m.reduce(&how, &Control::default()).unwrap();
        assert_closed(&m);
        println!("{name}, target 1000: {}, error {:.4}", r.after, r.error_mm);
        assert!((998..=1000).contains(&r.after));
    }
}

#[test]
fn reduction_of_noise_and_open_meshes() {
    for seed in 0..4 {
        let mut m = surface(&noise([20, 21, 22], seed), 0.5, Side::Above);
        let how = Reduction {
            target_triangles: Some(0),
            ..Default::default()
        };
        let r = m.reduce(&how, &Control::default()).unwrap();
        assert_closed(&m);
        assert!(r.after < r.before / 2, "{r:?}");
    }
    let v = axial(0.5, 8.0, sphere(9.0));
    let mut o = Options::new(0.0, Side::Above);
    o.close_edges = false;
    let mut m = extract(&v, &o, &Control::default()).unwrap();
    let before = m.stats().unwrap();
    let how = Reduction {
        max_error_mm: Some(0.1),
        ..Default::default()
    };
    m.reduce(&how, &Control::default()).unwrap();
    let after = m.stats().unwrap();
    assert_eq!(before.open_edges, after.open_edges);
    assert!(after.bad_edges == 0 && after.triangles < before.triangles / 2);
}

#[test]
fn limits_cancel_and_progress() {
    let v = noise([40, 40, 40], 1);
    let mut o = Options::new(0.5, Side::Above);
    o.max_memory = 1 << 20;
    let e = extract(&v, &o, &Control::default()).unwrap_err();
    assert!(e.to_string().starts_with("too many triangles"), "{e}");
    assert!(matches!(e, Error::MemoryLimit { needed, limit, .. } if needed > limit));
    o.max_memory = 0;
    assert!(extract(&v, &o, &Control::default()).is_err());

    let last = Cell::new(0.0);
    let progress = |p: f32| {
        assert!(p >= last.get() && p <= 1.0);
        last.set(p);
    };
    let watch = Control {
        cancel: None,
        progress: Some(&progress),
    };
    let mut mesh = extract(&v, &Options::new(0.5, Side::Above), &watch).unwrap();
    assert_eq!(last.replace(0.0), 1.0);
    let half = Reduction {
        target_triangles: Some(mesh.triangles.len() / 2),
        ..Default::default()
    };
    mesh.clone().reduce(&half, &watch).unwrap();
    assert_eq!(last.replace(0.0), 1.0);

    // Cancelled half way, nothing changes.
    let flag = AtomicBool::new(false);
    let stop = |p: f32| flag.store(p > 0.3, Ordering::Relaxed);
    let control = Control {
        cancel: Some(&flag),
        progress: Some(&stop),
    };
    let copy = mesh.clone();
    let cancelled = |r: Result<(), Error>| {
        assert!(matches!(r, Err(Error::Cancelled)));
        flag.store(false, Ordering::Relaxed);
    };
    cancelled(extract(&v, &Options::new(0.5, Side::Above), &control).map(|_| ()));
    cancelled(mesh.smooth(Smoothing::default(), &control));
    cancelled(mesh.reduce(&half, &control).map(|_| ()));
    cancelled(mesh.write_to(&mut Vec::new(), Format::StlBinary, Axes::Lps, &control));
    assert_eq!(mesh, copy);
    let small = Reduction {
        max_memory: 1000,
        ..half
    };
    assert!(matches!(
        mesh.reduce(&small, &Control::default()),
        Err(Error::MemoryLimit { .. })
    ));
    assert_eq!(mesh, copy);
}

#[test]
fn degenerate_input_never_panics() {
    let c = Control::default();
    let good = noise([3, 3, 3], 0);
    let o = Options::new(0.5, Side::Above);
    let with = |f: &dyn Fn(&mut Volume)| {
        let mut v = good.clone();
        f(&mut v);
        extract(&v, &o, &c)
    };
    assert!(with(&|_| ()).is_ok());
    for dims in [[0, 3, 3], [3, 3, 2], [u32::MAX; 3]] {
        assert!(matches!(
            with(&|v| v.dims = dims),
            Err(Error::InvalidVolume)
        ));
    }
    let bad_geometry: [&dyn Fn(&mut Volume); 7] = [
        &|v| v.slice_step = [0.0; 3],
        &|v| v.slice_step = [1.0, 1.0, 0.0],
        &|v| v.slice_step[1] = f64::NAN,
        &|v| v.first_slice.col_spacing = 0.0,
        &|v| v.first_slice.row_spacing = f64::INFINITY,
        &|v| v.first_slice.origin[2] = f64::NAN,
        &|v| v.first_slice.origin[0] = 1e9,
    ];
    for f in bad_geometry {
        assert!(matches!(with(f), Err(Error::InvalidGeometry)));
    }
    // Values that cannot be interpolated.
    for value in [
        f32::NAN,
        f32::INFINITY,
        f32::NEG_INFINITY,
        f32::MAX,
        f32::MIN,
    ] {
        let odd = |v: &mut Volume| {
            let mut n = Noise(3);
            v.voxels = (0..27)
                .map(|_| if n.next() > 0.5 { value } else { 1.0 })
                .collect();
        };
        assert_closed(&with(&odd).unwrap());
        assert!(extract(&good, &Options::new(value, Side::Below), &c).is_ok() == value.is_finite());
    }
    // One voxel.
    let one = with(&|v| {
        v.dims = [1; 3];
        v.voxels = [1.0].into();
    });
    let mut one = one.unwrap();
    assert_eq!(assert_closed(&one).triangles, 8);
    one.smooth(Smoothing::default(), &c).unwrap();
    let all = Reduction {
        target_triangles: Some(0),
        ..Default::default()
    };
    one.reduce(&all, &c).unwrap();
    assert_closed(&one);

    let mut o = Options::new(0.5, Side::Above);
    o.mask = Some(&[1; 5]);
    assert!(extract(&good, &o, &c).is_err());
    o.mask = None;
    #[allow(clippy::reversed_empty_ranges)]
    for region in [[0..4, 0..3, 0..3], [1..1, 0..3, 0..3], [2..1, 0..3, 0..3]] {
        o.region = Some(region);
        assert!(extract(&good, &o, &c).is_err());
    }

    // Damaged and strange meshes.
    let v = vec![[0.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    let mesh = |triangles: &[[u32; 3]]| Mesh {
        vertices: v.clone(),
        triangles: triangles.to_vec(),
    };
    let mut nan = mesh(&[[0, 1, 2]]);
    nan.vertices[3][0] = f32::NAN;
    for mut m in [mesh(&[[0, 1, 9]]), nan] {
        assert!(matches!(m.stats(), Err(Error::InvalidMesh)));
        assert!(m.keep_parts(Keep::Largest(1)).is_err());
        assert!(m.smooth(Smoothing::default(), &c).is_err());
        assert!(m.reduce(&all, &c).is_err());
        assert!(
            m.write_to(&mut Vec::new(), Format::Obj, Axes::Lps, &c)
                .is_err()
        );
    }
    for m in [
        Mesh::default(),
        mesh(&[]),
        mesh(&[[0, 0, 0]]),
        mesh(&[[1, 1, 2], [2, 1, 1]]),
        mesh(&[[0, 1, 2], [0, 1, 2]]),
        mesh(&[[0, 1, 2], [0, 2, 1]]),
        mesh(&[[0, 1, 2], [0, 1, 3], [1, 0, 2]]),
        mesh(&[[0, 2, 1], [0, 1, 3], [1, 2, 3], [0, 3, 2]]),
    ] {
        let mut m = m;
        m.stats().unwrap();
        m.smooth(Smoothing::default(), &c).unwrap();
        m.reduce(&all, &c).unwrap();
        m.keep_parts(Keep::Largest(1)).unwrap();
    }
    let mut m = mesh(&[[0, 2, 1], [0, 1, 3], [1, 2, 3], [0, 3, 2]]);
    let s = assert_closed(&m);
    assert!((s.volume_mm3.unwrap() - 1.0 / 6.0).abs() < 1e-12);
    for strength in [0.0, 1.0, -1.0, f64::NAN] {
        assert!(
            m.smooth(
                Smoothing {
                    passes: 1,
                    strength
                },
                &c
            )
            .is_err()
        );
    }
    assert!(m.keep_parts(Keep::Largest(0)).is_err());
    assert!(m.keep_parts(Keep::MinVolume(f64::NAN)).is_err());
    assert!(m.reduce(&Reduction::default(), &c).is_err());
}
