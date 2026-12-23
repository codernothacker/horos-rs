//! Made-up volumes. Nothing here comes from a patient.

use viewer_types::{PlaneGeometry, Vec3, Volume};

/// Edge of the cube, mm, that every synthetic volume fills in x and y.
pub const FIELD: f64 = 400.0;

fn volume(n: u32, f: impl Fn(Vec3) -> f32 + Sync) -> Volume {
    let depth = (n / 2).max(1);
    let spacing = FIELD / f64::from(n);
    let half = |count: u32| -(f64::from(count) - 1.0) / 2.0 * spacing;
    let first_slice = PlaneGeometry {
        origin: [half(n), half(n), half(depth)],
        row_dir: [1.0, 0.0, 0.0],
        col_dir: [0.0, 1.0, 0.0],
        col_spacing: spacing,
        row_spacing: spacing,
    };
    let slice = n as usize * n as usize;
    let mut voxels = vec![0.0f32; slice * depth as usize];
    let threads = 3;
    let per_thread = (depth as usize).div_ceil(threads);
    std::thread::scope(|scope| {
        for (t, block) in voxels.chunks_mut(slice * per_thread).enumerate() {
            let f = &f;
            scope.spawn(move || {
                for (i, v) in block.iter_mut().enumerate() {
                    let z = (t * per_thread + i / slice) as f64;
                    let (row, col) = (i % slice / n as usize, i % n as usize);
                    let mut p = first_slice.pixel_to_patient(col as f64, row as f64);
                    p[2] += z * spacing;
                    *v = f(p);
                }
            });
        }
    });
    Volume {
        dims: [n, n, depth],
        voxels: voxels.into(),
        first_slice,
        slice_step: [0.0, 0.0, spacing],
    }
}

fn inside(p: Vec3, center: Vec3, radii: Vec3) -> bool {
    (0..3)
        .map(|i| ((p[i] - center[i]) / radii[i]).powi(2))
        .sum::<f64>()
        < 1.0
}

/// CT-like phantom in HU: body, lungs, spine, a bright helical vessel and fine rods.
pub fn ct(n: u32) -> Volume {
    volume(n, |p| {
        if !inside(p, [0.0; 3], [170.0, 120.0, 400.0]) {
            return -1000.0;
        }
        let mut hu = 40.0 + 12.0 * (p[0] * 0.11).sin() * (p[1] * 0.13).cos();
        if inside(p, [-75.0, -10.0, 0.0], [55.0, 75.0, 90.0])
            || inside(p, [75.0, -10.0, 0.0], [55.0, 75.0, 90.0])
        {
            hu = -820.0;
        }
        if inside(p, [0.0, 80.0, p[2]], [22.0, 22.0, 1.0]) {
            hu = 700.0;
        }
        let (s, c) = (p[2] * 0.06).sin_cos();
        if inside(p, [80.0 * c, 50.0 * s, p[2]], [6.0, 6.0, 1.0]) {
            hu = 350.0;
        }
        for k in 0..6 {
            let r = 0.8 + f64::from(k) * 0.6;
            if inside(p, [-50.0 + 20.0 * f64::from(k), -85.0, p[2]], [r, r, 1.0]) {
                hu = 1500.0;
            }
        }
        hu as f32
    })
}

/// PET-like uptake in SUV, with fractional values.
pub fn pet(n: u32) -> Volume {
    volume(n, |p| {
        let blob = |c: Vec3, peak: f64, sigma: f64| {
            let d2: f64 = (0..3).map(|i| (p[i] - c[i]).powi(2)).sum();
            peak * (-d2 / (2.0 * sigma * sigma)).exp()
        };
        (blob([60.0, -30.0, 10.0], 9.0, 9.0)
            + blob([-70.0, 20.0, -30.0], 5.0, 14.0)
            + blob([0.0, 0.0, 0.0], 0.8, 80.0)) as f32
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volumes_are_consistent_and_finite() {
        for v in [ct(32), pet(32)] {
            assert_eq!(v.voxels.len(), 32 * 32 * 16);
            assert!(v.voxels.iter().all(|x| x.is_finite()));
            let mid = v.first_slice.pixel_to_patient(15.5, 15.5);
            assert!(mid[0].abs() < 1e-9 && mid[1].abs() < 1e-9);
        }
        assert_eq!(ct(32).voxels[0], -1000.0);
    }
}
