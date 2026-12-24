use crate::common::*;
use std::collections::BTreeSet;
use std::ops::ControlFlow;
use std::sync::Arc;
use viewer_roi_tools::grow::*;
use viewer_types::{Frame, Pixels, VoiFunction};

type Voxel = (u32, u32, u32);

fn run(
    dims: [u32; 3],
    values: &[f32],
    seed: [u32; 3],
    options: &Options,
) -> Result<Region, GrowError> {
    grow(Field::new(dims, values)?, seed, options, &mut |_| {
        ControlFlow::Continue(())
    })
}

fn voxels(dims: [u32; 3]) -> impl Iterator<Item = Voxel> {
    let [w, h, d] = dims;
    (0..d).flat_map(move |z| (0..h).flat_map(move |y| (0..w).map(move |x| (x, y, z))))
}

fn fill(dims: [u32; 3], f: impl Fn(f64, f64, f64) -> f32) -> Vec<f32> {
    voxels(dims)
        .map(|(x, y, z)| f(x.into(), y.into(), z.into()))
        .collect()
}

/// The set, also checked against the count, the bounds and the masks per slice.
fn found(region: &Region) -> BTreeSet<Voxel> {
    let set: BTreeSet<_> = voxels(region.dims())
        .filter(|&(x, y, z)| region.contains(x, y, z))
        .collect();
    assert_eq!(set.len() as u64, region.count());
    let ends = |f: fn(&Voxel) -> u32| {
        [
            set.iter().map(f).min().unwrap(),
            set.iter().map(f).max().unwrap(),
        ]
    };
    assert_eq!(
        region.bounds(),
        [ends(|v| v.0), ends(|v| v.1), ends(|v| v.2)]
    );
    let slices = (0..region.dims()[2]).filter_map(|z| Some((z, region.mask(z)?)));
    let from_masks: BTreeSet<_> = slices
        .flat_map(|(z, m)| {
            pixels(&m)
                .into_iter()
                .map(move |(x, y)| (x as u32, y as u32, z))
        })
        .collect();
    assert_eq!(set, from_masks);
    set
}

fn both(low: f64, high: f64) -> Options {
    Options::new(Criterion::Range { low, high })
}

#[test]
fn an_ellipsoid_gives_exactly_its_voxels() {
    // Half axes in voxels. A second body of the same value is not connected.
    let dims = [40, 36, 30];
    let inside = |x: f64, y: f64, z: f64| {
        ((x - 15.0) / 11.0).powi(2) + ((y - 17.0) / 13.5).powi(2) + ((z - 14.0) / 6.25).powi(2)
            <= 1.0
    };
    let other = |x: f64, _: f64, z: f64| x >= 30.0 && z >= 25.0;
    let values = fill(dims, |x, y, z| {
        if inside(x, y, z) || other(x, y, z) {
            100.0
        } else {
            -50.0
        }
    });
    let expected: BTreeSet<_> = voxels(dims)
        .filter(|&(x, y, z)| inside(x.into(), y.into(), z.into()))
        .collect();
    for connectivity in [Connectivity::Faces, Connectivity::Corners] {
        let options = Options {
            connectivity,
            ..both(99.0, 101.0)
        };
        assert_eq!(
            found(&run(dims, &values, [15, 17, 14], &options).unwrap()),
            expected
        );
    }
}

#[test]
fn a_ramp_is_cut_at_the_included_ends() {
    // value = x + 2 y + 3 z: the region is the slab between two planes, which is connected.
    let dims = [20, 15, 10];
    let values = fill(dims, |x, y, z| (x + 2.0 * y + 3.0 * z) as f32);
    let value = |(x, y, z): Voxel| x + 2 * y + 3 * z;
    let slab = |a: u32, b: u32| -> BTreeSet<_> {
        voxels(dims)
            .filter(|&v| (a..=b).contains(&value(v)))
            .collect()
    };
    let seed = [4, 5, 2]; // value 20
    assert_eq!(
        found(&run(dims, &values, seed, &both(18.0, 23.0)).unwrap()),
        slab(18, 23)
    );
    let around = Options::new(Criterion::AroundSeed {
        below: 3.0,
        above: 5.5,
    });
    let region = run(dims, &values, seed, &around).unwrap();
    assert_eq!(region.range(), [17.0, 25.5]);
    assert_eq!(found(&region), slab(17, 25));
    let all = both(f64::NEG_INFINITY, f64::INFINITY);
    assert_eq!(run(dims, &values, seed, &all).unwrap().count(), 3000);
}

#[test]
fn corners_connect_only_when_asked() {
    // Two cubes that share one corner.
    let dims = [8, 8, 8];
    let low = |x: f64, y: f64, z: f64| x < 4.0 && y < 4.0 && z < 4.0;
    let high = |x: f64, y: f64, z: f64| x >= 4.0 && y >= 4.0 && z >= 4.0;
    let values = fill(dims, |x, y, z| {
        f32::from(u8::from(low(x, y, z) || high(x, y, z)))
    });
    let count = |connectivity| {
        let options = Options {
            connectivity,
            ..both(1.0, 1.0)
        };
        found(&run(dims, &values, [0, 0, 0], &options).unwrap()).len()
    };
    assert_eq!(
        (count(Connectivity::Faces), count(Connectivity::Corners)),
        (64, 128)
    );
}

#[test]
fn noise_agrees_with_a_voxel_by_voxel_search() {
    for seed in 0..60 {
        let mut rng = Rng::new(seed + 7);
        let dims = [1 + rng.below(70), 1 + rng.below(14), 1 + rng.below(9)].map(|d| d as u32);
        let share = [0.35, 0.5, 0.65, 0.95][rng.below(4)];
        let mut values: Vec<f32> = voxels(dims)
            .map(|_| match rng.chance(share) {
                true => 1.0,
                false => [0.0, 2.0, f32::NAN, f32::INFINITY][rng.below(4)],
            })
            .collect();
        let start = [0, 1, 2].map(|i| rng.below(dims[i] as usize) as u32);
        let at = |v: Voxel| (v.0 + dims[0] * (v.1 + dims[1] * v.2)) as usize;
        let start_voxel = (start[0], start[1], start[2]);
        values[at(start_voxel)] = 1.0;
        for corners in [false, true] {
            // Grow a set by one layer at a time.
            let mut set = BTreeSet::from([start_voxel]);
            let mut layer = vec![start_voxel];
            while !layer.is_empty() {
                let mut next = Vec::new();
                for (x, y, z) in layer {
                    for d in 0..27i64 {
                        let (dx, dy, dz) = (d % 3 - 1, d / 3 % 3 - 1, d / 9 - 1);
                        if !corners && dx.abs() + dy.abs() + dz.abs() != 1 {
                            continue;
                        }
                        let q = [x, y, z].map(i64::from);
                        let q = [q[0] + dx, q[1] + dy, q[2] + dz];
                        if (0..3).any(|i| q[i] < 0 || q[i] >= i64::from(dims[i])) {
                            continue;
                        }
                        let q = (q[0] as u32, q[1] as u32, q[2] as u32);
                        if values[at(q)] == 1.0 && set.insert(q) {
                            next.push(q);
                        }
                    }
                }
                layer = next;
            }
            let connectivity = [Connectivity::Faces, Connectivity::Corners][usize::from(corners)];
            let options = Options {
                connectivity,
                ..both(0.5, 1.5)
            };
            assert_eq!(
                found(&run(dims, &values, start, &options).unwrap()),
                set,
                "seed {seed}"
            );
        }
    }
}

/// Not allowed is the same as not finite, for every criterion.
#[test]
fn a_set_of_allowed_voxels() {
    let mut found_all = [0; 3];
    for seed in 0..150 {
        let mut rng = Rng::new(seed + 1);
        let dims = [1 + rng.below(140), 1 + rng.below(12), 1 + rng.below(7)].map(|d| d as u32);
        let values: Vec<f32> = voxels(dims).map(|_| rng.below(100) as f32).collect();
        let share = [0.6, 0.8, 0.97][rng.below(3)];
        let allowed: Vec<bool> = voxels(dims).map(|_| rng.chance(share)).collect();
        let size = dims[0].div_ceil(64) as usize;
        // What is after the last column does not matter.
        let mut bits = vec![u64::MAX; size * (dims[1] * dims[2]) as usize];
        for ((x, y, z), _) in voxels(dims).zip(&allowed).filter(|(_, a)| !**a) {
            bits[size * (y + dims[1] * z) as usize + x as usize / 64] &= !(1 << (x % 64));
        }
        let copy = values.iter().zip(&allowed);
        let copy: Vec<f32> = copy.map(|(v, a)| if *a { *v } else { f32::NAN }).collect();
        let start = [0, 1, 2].map(|i| rng.below(dims[i] as usize) as u32);
        let kind = rng.below(3);
        let options = Options {
            criterion: match kind {
                0 => Criterion::Range {
                    low: 10.0,
                    high: 85.0,
                },
                1 => Criterion::AroundSeed {
                    below: 30.0,
                    above: 40.0,
                },
                _ => Criterion::Confidence {
                    factor: 1.3,
                    radius: 2,
                    repeats: 4,
                },
            },
            connectivity: [Connectivity::Faces, Connectivity::Corners][rng.below(2)],
            max_bytes: 1 << 30,
        };
        let field = Field::new(dims, &values).unwrap().within(&bits).unwrap();
        let region = grow(field, start, &options, &mut |_| ControlFlow::Continue(()));
        assert_eq!(region, run(dims, &copy, start, &options), "seed {seed}");
        let Ok(region) = region else { continue };
        for (x, y, z) in found(&region) {
            let row = region.row(y, z);
            assert!(row.len() == size && row[x as usize / 64] >> (x % 64) & 1 == 1);
            found_all[kind] += 1;
        }
    }
    assert!(found_all.iter().all(|n| *n > 5000), "{found_all:?}");
    let values = [0.0; 130];
    let field = Field::new([65, 2, 1], &values).unwrap();
    assert!(field.within(&[0; 4]).is_ok());
    assert_eq!(field.within(&[0; 3]).unwrap_err(), GrowError::BadSize);
}

#[test]
fn confidence_follows_mean_and_deviation() {
    // Disc of 100 and 102 in a checkerboard, on 0, with a ring of 104 around it.
    let dims = [41, 41, 1];
    let r2 = |x: f64, y: f64| (x - 20.0).powi(2) + (y - 20.0).powi(2);
    let values = fill(dims, |x, y, _| match r2(x, y) {
        r if r <= 100.0 => 100.0 + 2.0 * ((x + y) % 2.0) as f32,
        r if r <= 196.0 => 104.0,
        _ => 0.0,
    });
    let grown = |factor, repeats| {
        let options = Options::new(Criterion::Confidence {
            factor,
            radius: 1,
            repeats,
        });
        run(dims, &values, [20, 20, 0], &options).unwrap()
    };
    let within = |limit: f64| -> BTreeSet<_> {
        voxels(dims)
            .filter(|v| r2(v.0.into(), v.1.into()) <= limit)
            .collect()
    };
    // Box: five values of 100 and four of 102.
    let mean = 100.0 + 8.0 / 9.0;
    let sd = ((5.0 * (mean - 100.0f64).powi(2) + 4.0 * (102.0 - mean).powi(2)) / 8.0).sqrt();
    let region = grown(1.5, 0);
    let [low, high] = region.range();
    assert!((low - (mean - 1.5 * sd)).abs() < 1e-9 && (high - (mean + 1.5 * sd)).abs() < 1e-9);
    assert_eq!(found(&region), within(100.0));
    assert_eq!(found(&grown(1.5, 5)), within(100.0));
    // Wide enough for the ring.
    assert_eq!(found(&grown(3.0, 0)), within(196.0));
    // One value only: the deviation is zero, and the seed belongs to the region.
    let flat = vec![7.0; 25];
    let options = Options::new(Criterion::Confidence {
        factor: 2.5,
        radius: 0,
        repeats: 3,
    });
    assert_eq!(
        run([5, 5, 1], &flat, [2, 2, 0], &options).unwrap().count(),
        25
    );
}

#[test]
fn progress_cancel_and_memory_limit() {
    let dims = [256, 256, 64];
    let values = vec![1.0; 256 * 256 * 64];
    let field = Field::new(dims, &values).unwrap();
    let options = both(1.0, 1.0);
    let mut seen = Vec::new();
    let region = grow(field, [3, 3, 3], &options, &mut |p| {
        seen.push(p);
        ControlFlow::Continue(())
    });
    assert_eq!(region.unwrap().count(), 1 << 22);
    assert!(seen.len() > 10 && seen.windows(2).all(|w| w[0].found <= w[1].found));
    assert_eq!((seen[0].found, seen.last().unwrap().found), (0, 1 << 22));
    // Cancel at the first call, and in the middle.
    for stop in [1, 5] {
        let mut calls = 0;
        let result = grow(field, [3, 3, 3], &options, &mut |_| {
            calls += 1;
            if calls == stop {
                ControlFlow::Break(())
            } else {
                ControlFlow::Continue(())
            }
        });
        assert_eq!((result, calls), (Err(GrowError::Cancelled), stop));
    }
    // One bit per voxel is 512 KB.
    for max_bytes in [0, (1 << 19) - 1, 1 << 19] {
        let options = Options {
            max_bytes,
            ..options
        };
        assert_eq!(
            grow(field, [3, 3, 3], &options, &mut |_| ControlFlow::Continue(
                ()
            )),
            Err(GrowError::TooLarge { limit: max_bytes })
        );
    }
    let options = Options {
        max_bytes: (1 << 19) + (1 << 21),
        ..options
    };
    assert!(run(dims, &values, [3, 3, 3], &options).is_ok());
}

#[test]
fn refusals_and_frames() {
    let options = both(0.0, 1.0);
    let values = [0.0, 1.0, 2.0, f32::NAN];
    let error = |seed, options| run([4, 1, 1], &values, seed, &options).unwrap_err();
    assert_eq!(error([4, 0, 0], options), GrowError::SeedOutside);
    assert_eq!(error([0, 1, 0], options), GrowError::SeedOutside);
    assert_eq!(error([2, 0, 0], options), GrowError::SeedNotIncluded);
    assert_eq!(error([3, 0, 0], options), GrowError::SeedNotIncluded);
    for bad in [
        Criterion::Range {
            low: 1.0,
            high: 0.0,
        },
        Criterion::Range {
            low: f64::NAN,
            high: 0.0,
        },
        Criterion::AroundSeed {
            below: -1.0,
            above: 2.0,
        },
        Criterion::AroundSeed {
            below: f64::NAN,
            above: 2.0,
        },
        Criterion::Confidence {
            factor: f64::NAN,
            radius: 1,
            repeats: 1,
        },
    ] {
        assert_eq!(error([0, 0, 0], Options::new(bad)), GrowError::BadCriterion);
    }
    assert_eq!(
        Field::new([2, 2, 2], &values).unwrap_err(),
        GrowError::BadSize
    );
    assert_eq!(
        Field::new([u32::MAX; 3], &values).unwrap_err(),
        GrowError::BadSize
    );
    assert_eq!(
        run([0, 5, 1], &[], [0, 0, 0], &options),
        Err(GrowError::SeedOutside)
    );

    let frame = |pixels| Frame {
        width: 4,
        height: 1,
        pixels,
        inverted: false,
        geometry: None,
        pixel_spacing: None,
        default_window: None,
        voi_function: VoiFunction::Linear,
        voi_lut: None,
    };
    let grey = frame(Pixels::Gray(Arc::from(values)));
    let field = Field::of_frame(&grey).unwrap();
    let region = grow(field, [0, 0, 0], &options, &mut |_| {
        ControlFlow::Continue(())
    })
    .unwrap();
    assert_eq!(region.mask(0).unwrap().bounds(), (0, 0, 2, 1));
    let colour = frame(Pixels::Rgba8(Arc::from([0u8; 16])));
    assert_eq!(Field::of_frame(&colour).unwrap_err(), GrowError::Colour);
}
