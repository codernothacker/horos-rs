//! Three-dimensional views against a ray caster on the CPU that shares no code with the crate,
//! against formulas, and against positions known from how the phantoms are made.
//!
//! `VIEWER_REQUIRE_GPU=1` makes a missing adapter a failure, as in gpu.rs.

mod common;

use std::ops::ControlFlow;
use std::sync::OnceLock;
use std::time::Instant;
use viewer_render::wgpu;
use viewer_render::*;
use viewer_types::*;

/// Of projections of values within ±1000 that differ by up to 2000 between neighbours, where
/// this is one 6000th of a voxel. Rounding where a ray enters at a flat angle moves all of its
/// samples by almost that. Metal has 0.14.
const NOISE_TOLERANCE: f64 = 0.3;
/// Of colours in 0..=1: rounding to 8 bits, and what the table and early ends of rays add.
const COLOR_TOLERANCE: f64 = 1.5 / 255.0;

fn gpu() -> Option<&'static (wgpu::Device, wgpu::Queue)> {
    static GPU: OnceLock<Option<(wgpu::Device, wgpu::Queue)>> = OnceLock::new();
    let gpu = GPU.get_or_init(common::device);
    if gpu.is_none() {
        common::no_adapter();
    }
    gpu.as_ref()
}

macro_rules! gpu_or_skip {
    () => {
        match gpu() {
            Some((device, queue)) => (device, queue),
            None => return,
        }
    };
}

/// One for all tests, because Direct3D compiles the shaders for bricks slowly.
fn raycaster() -> &'static Raycaster {
    static ONE: OnceLock<Raycaster> = OnceLock::new();
    ONE.get_or_init(|| Raycaster::new(&gpu().unwrap().0).unwrap())
}

// Vectors, written again on purpose.

fn add(a: Vec3, n: f64, b: Vec3) -> Vec3 {
    [a[0] + n * b[0], a[1] + n * b[1], a[2] + n * b[2]]
}

fn times(n: f64, a: Vec3) -> Vec3 {
    [n * a[0], n * a[1], n * a[2]]
}

fn inner(a: Vec3, b: Vec3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn outer(a: Vec3, b: Vec3) -> Vec3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn normal(a: Vec3) -> Vec3 {
    times(1.0 / inner(a, a).sqrt(), a)
}

/// Solves `x[0] * a + x[1] * b + x[2] * c = d` by elimination with row swaps.
fn solve([a, b, c]: [Vec3; 3], d: Vec3) -> Vec3 {
    let mut m: [[f64; 4]; 3] = std::array::from_fn(|i| [a[i], b[i], c[i], d[i]]);
    for i in 0..3 {
        let best = (i..3)
            .max_by(|&p, &q| m[p][i].abs().total_cmp(&m[q][i].abs()))
            .unwrap();
        m.swap(i, best);
        for r in 0..3 {
            if r != i {
                let f = m[r][i] / m[i][i];
                let from = m[i];
                for (to, v) in m[r].iter_mut().zip(from) {
                    *to -= f * v;
                }
            }
        }
    }
    std::array::from_fn(|i| m[i][3] / m[i][i])
}

/// A scene for both sides.
#[derive(Clone)]
struct Scene<'a> {
    volume: &'a Volume,
    camera: Camera,
    mode: RayMode,
    crop: Option<CropBox>,
    /// One byte per voxel.
    mask: Option<&'a [u8]>,
    gap: f64,
    size: [u32; 2],
}

fn axes(volume: &Volume) -> [Vec3; 3] {
    let g = &volume.first_slice;
    [
        times(g.col_spacing, g.row_dir),
        times(g.row_spacing, g.col_dir),
        volume.slice_step,
    ]
}

fn patient(volume: &Volume, v: Vec3) -> Vec3 {
    let [x, y, z] = axes(volume);
    add(
        add(add(volume.first_slice.origin, v[0], x), v[1], y),
        v[2],
        z,
    )
}

/// Between the six faces of a parallelepiped, by their normals in patient space.
fn between(center: Vec3, half: [Vec3; 3], from: Vec3, along: Vec3, mut part: [f64; 2]) -> [f64; 2] {
    for i in 0..3 {
        let n = normal(outer(half[(i + 1) % 3], half[(i + 2) % 3]));
        let reach = inner(n, half[i]).abs();
        let (height, speed) = (inner(n, add(from, -1.0, center)), inner(n, along));
        if speed.abs() < 1e-12 {
            if height.abs() > reach {
                return [1.0, 0.0];
            }
        } else {
            let (a, b) = ((-reach - height) / speed, (reach - height) / speed);
            part = [part[0].max(a.min(b)), part[1].min(a.max(b))];
        }
    }
    part
}

/// What the CPU gets for a pixel.
struct Expected {
    /// The value, or red, green and blue.
    result: Vec<f64>,
    /// Rounding can decide about a sample, so that the GPU may be right with something else.
    unsure: bool,
}

impl Scene<'_> {
    fn value(&self, v: Vec3) -> f64 {
        let [nx, ny, nz] = self.volume.dims.map(i64::from);
        let mut sum = 0.0;
        for (dx, dy, dz) in (0..8).map(|i| (i & 1, i >> 1 & 1, i >> 2 & 1)) {
            let at = [
                v[0].floor() as i64 + dx,
                v[1].floor() as i64 + dy,
                v[2].floor() as i64 + dz,
            ];
            let weight = |v: f64, at: i64| 1.0 - (v - at as f64).abs();
            let w = weight(v[0], at[0]) * weight(v[1], at[1]) * weight(v[2], at[2]);
            let [x, y, z] = [
                at[0].clamp(0, nx - 1),
                at[1].clamp(0, ny - 1),
                at[2].clamp(0, nz - 1),
            ];
            sum += w * f64::from(self.volume.voxels[(x + nx * (y + ny * z)) as usize]);
        }
        sum
    }

    fn hidden(&self, v: Vec3) -> (bool, bool) {
        let Some(mask) = self.mask else {
            return (false, false);
        };
        let [nx, ny, nz] = self.volume.dims.map(|n| n as usize);
        let near = |v: f64, n: usize| (v.round().max(0.0) as usize).min(n - 1);
        let i = near(v[0], nx) + nx * (near(v[1], ny) + ny * near(v[2], nz));
        let unsure = v
            .iter()
            .any(|v| ((v + 0.5).fract().abs() - 0.5).abs() > 0.4999);
        (mask[i] == 0, unsure)
    }

    /// A point of the ray of a pixel, its direction, and where it begins, mm from there.
    fn ray(&self, x: f64, y: f64) -> (Vec3, Vec3, f64) {
        let c = &self.camera;
        let forward = normal(c.direction);
        let right = normal(outer(forward, c.up));
        let up = outer(right, forward);
        // From -0.5 to 0.5 over the picture.
        let place = [
            (x + 0.5) / f64::from(self.size[0]) - 0.5,
            (y + 0.5) / f64::from(self.size[1]) - 0.5,
        ];
        let on_plane = add(
            add(c.focus, place[0] * c.field[0], right),
            -place[1] * c.field[1],
            up,
        );
        match c.projection {
            Projection::Orthographic => (on_plane, forward, -1e9),
            Projection::OffAxis { distance, shift } => {
                let eye = add(add(c.focus, -distance, forward), shift, right);
                (eye, normal(add(on_plane, -1.0, eye)), 0.0)
            }
            Projection::Perspective { distance } => {
                let eye = add(c.focus, -distance, forward);
                (eye, normal(add(on_plane, -1.0, eye)), 0.0)
            }
        }
    }

    /// The part of a ray that is in the volume and in the crop box, mm.
    fn part(&self, (from, along, start): (Vec3, Vec3, f64)) -> [f64; 2] {
        let xyz = axes(self.volume);
        let dims = self.volume.dims.map(f64::from);
        let middle = patient(self.volume, dims.map(|n| (n - 1.0) / 2.0));
        let half = std::array::from_fn(|i| times(dims[i] / 2.0, xyz[i]));
        let part = between(middle, half, from, along, [start, 1e9]);
        match &self.crop {
            Some(crop) => between(crop.center, crop.half_axes, from, along, part),
            None => part,
        }
    }

    fn voxel(&self, p: Vec3) -> Vec3 {
        solve(
            axes(self.volume),
            add(p, -1.0, self.volume.first_slice.origin),
        )
    }

    /// The colour of a surface in the light of the viewer.
    fn lit(&self, v: Vec3, along: Vec3, rgb: [f64; 3], s: Shading) -> [f64; 3] {
        let xyz = axes(self.volume);
        let change: Vec3 = std::array::from_fn(|i| {
            let mut e = [0.0; 3];
            e[i] = 1.0;
            self.value(add(v, 1.0, e)) - self.value(add(v, -1.0, e))
        });
        // The change along each voxel axis is the slope times that axis.
        let rows = std::array::from_fn(|i| [xyz[0][i], xyz[1][i], xyz[2][i]]);
        let slope = solve(rows, change);
        let size = inner(slope, slope).sqrt();
        if size == 0.0 {
            return rgb;
        }
        let facing = inner(slope, along).abs() / size;
        let gloss = f64::from(s.specular) * facing.powf(f64::from(s.power));
        let lit = f64::from(s.ambient) + f64::from(s.diffuse) * facing;
        // Full from a thousandth of the range between the nearest voxels on.
        let nearest = xyz.map(|a| inner(a, a).sqrt()).into_iter();
        let nearest = nearest.fold(f64::MAX, f64::min);
        let voxels = self.volume.voxels.iter().map(|&v| f64::from(v));
        let range = voxels.clone().fold(f64::MIN, f64::max) - voxels.fold(f64::MAX, f64::min);
        let strength = (size * nearest / (range * 1e-3)).min(1.0);
        rgb.map(|c| c + ((c * lit + gloss).min(1.0) - c) * strength)
    }

    /// With another volume in it: step by step along the ray, with the light that each material
    /// takes on its own part of a step as a power of what is left after 1 mm.
    fn pixel_with(&self, top: &Volume, transfer: &TransferFunction, x: f64, y: f64) -> Expected {
        let RayMode::Volume(look) = &self.mode else {
            panic!("only for colours");
        };
        let over = Scene {
            volume: top,
            mask: None,
            ..self.clone()
        };
        let ray = self.ray(x, y);
        let (from, along, _) = ray;
        let parts = [self.part(ray), over.part(ray)];
        let there: Vec<[f64; 2]> = parts.into_iter().filter(|p| p[1] > p[0]).collect();
        let begin = there.iter().map(|p| p[0]).fold(f64::MAX, f64::min);
        let length = there.iter().map(|p| p[1]).fold(f64::MIN, f64::max) - begin;
        let count = match there.is_empty() {
            true => 0,
            false => (length / self.gap - 1e-3).ceil().max(1.0) as usize,
        };
        let step = length / count.max(1) as f64;
        // Where rounding decides whether a volume is met, or about the number of steps.
        let wanted = length / self.gap - 1e-3;
        let mut unsure = parts.iter().any(|p| (p[1] - p[0]).abs() < 1e-3)
            || (count > 0 && (wanted - wanted.round()).abs() < 2e-4);
        let (mut left, mut color) = (1.0, [0.0; 3]);
        for j in 0..count {
            let near = begin + j as f64 * step;
            let mut found: Vec<([f64; 3], f64)> = Vec::new();
            for (i, scene) in [self, &over].into_iter().enumerate() {
                let (a, b) = (near.max(parts[i][0]), (near + step).min(parts[i][1]));
                if b <= a {
                    continue;
                }
                let v = scene.voxel(add(from, (a + b) / 2.0, along));
                let (hidden, close) = scene.hidden(v);
                unsure |= close;
                if hidden {
                    continue;
                }
                let transfer = [&look.transfer, transfer][i];
                let [r, g, b_, a_] = transfer.at(scene.value(v));
                let mut rgb = [r, g, b_];
                if let (Some(s), 0) = (look.shading, i) {
                    rgb = scene.lit(v, along, rgb, s);
                }
                found.push((rgb, (1.0 - a_).powf(b - a)));
            }
            let through: f64 = found.iter().map(|f| f.1).product();
            if through == 1.0 {
                continue;
            }
            for (rgb, own) in found {
                let share = own.ln() / through.ln();
                for i in 0..3 {
                    color[i] += left * (1.0 - through) * share * rgb[i];
                }
            }
            left *= through;
        }
        Expected {
            result: (0..3)
                .map(|i| color[i] + left * f64::from(look.background[i]))
                .collect(),
            unsure,
        }
    }

    fn pixel(&self, x: f64, y: f64) -> Expected {
        let ray = self.ray(x, y);
        let (from, along, _) = ray;
        let part = self.part(ray);
        let length = part[1] - part[0];
        let wanted = length / self.gap - 1e-3;
        let mut unsure =
            length.abs() < 1e-3 || (length > 0.0 && (wanted - wanted.round()).abs() < 2e-4);
        let count = if length > 0.0 {
            wanted.ceil().max(1.0) as usize
        } else {
            0
        };
        let step = length / count.max(1) as f64;

        let mut values = Vec::new();
        let (mut light, mut color) = (1.0, [0.0; 3]);
        for j in 0..count {
            let p = add(from, part[0] + (j as f64 + 0.5) * step, along);
            let v = self.voxel(p);
            let (hidden, close) = self.hidden(v);
            unsure |= close;
            if hidden {
                continue;
            }
            let value = self.value(v);
            values.push(value);
            if let RayMode::Volume(look) = &self.mode {
                let [r, g, b, a] = look.transfer.at(value);
                let mut rgb = [r, g, b];
                if let Some(s) = look.shading {
                    rgb = self.lit(v, along, rgb, s);
                }
                let opacity = 1.0 - (1.0 - a).powf(step);
                for i in 0..3 {
                    color[i] += light * opacity * rgb[i];
                }
                light *= 1.0 - opacity;
            }
        }
        let result = match &self.mode {
            RayMode::Volume(look) => (0..3)
                .map(|i| color[i] + light * f64::from(look.background[i]))
                .collect(),
            RayMode::Projection { outside, .. } if values.is_empty() => vec![f64::from(*outside)],
            RayMode::Projection { mode, .. } => vec![match mode {
                SlabMode::Mean => values.iter().sum::<f64>() / values.len() as f64,
                SlabMode::Max => values.iter().copied().fold(f64::MIN, f64::max),
                SlabMode::Min => values.iter().copied().fold(f64::MAX, f64::min),
            }],
        };
        Expected { result, unsure }
    }

    fn job<'b>(&self, volume: &'b GpuVolume, mask: Option<&'b VolumeMask>) -> RaycastJob<'b> {
        RaycastJob {
            crop: self.crop,
            mask,
            gap: self.gap,
            ..RaycastJob::new(volume, self.camera, self.mode.clone(), FULL)
        }
    }

    fn mask_on_gpu(&self) -> Option<VolumeMask> {
        let (device, queue) = gpu().unwrap();
        self.mask
            .map(|m| VolumeMask::from_volume(device, queue, self.volume, |i, _| m[i] != 0).unwrap())
    }

    /// Per pixel as [`Expected::result`].
    fn on_gpu(&self, volume: &GpuVolume) -> Vec<Vec<f64>> {
        let mask = self.mask_on_gpu();
        drawn(raycaster(), &self.job(volume, mask.as_ref()), self.size)
    }

    /// The worst difference from the CPU without the unsure pixels, which must be few.
    fn error(&self, shown: &[Vec<f64>], tolerance: f64) -> f64 {
        self.error_of(shown, tolerance, |x, y| self.pixel(x, y))
    }

    fn error_of(
        &self,
        shown: &[Vec<f64>],
        tolerance: f64,
        pixel: impl Fn(f64, f64) -> Expected,
    ) -> f64 {
        let (mut worst, mut left_out) = (0.0f64, 0);
        for (i, got) in shown.iter().enumerate() {
            let i = i as u32;
            let expected = pixel(f64::from(i % self.size[0]), f64::from(i / self.size[0]));
            let error = difference(got, &expected.result);
            if error > tolerance && expected.unsure {
                left_out += 1;
            } else {
                worst = worst.max(error);
            }
        }
        assert!(left_out * 50 <= shown.len(), "{left_out} unsure pixels");
        worst
    }
}

fn difference(a: &[f64], b: &[f64]) -> f64 {
    headless::max_error(a.iter().copied(), b.iter().copied())
}

fn drawn(raycaster: &Raycaster, job: &RaycastJob, size: [u32; 2]) -> Vec<Vec<f64>> {
    let (device, queue) = gpu().unwrap();
    let target = raycaster.target(device, &job.mode, size).unwrap();
    raycaster.submit_job(device, queue, job, &target).unwrap();
    read(&target)
}

fn read(target: &RaycastTarget) -> Vec<Vec<f64>> {
    let (device, queue) = gpu().unwrap();
    if target.texture().format() == wgpu::TextureFormat::Rgba8Unorm {
        let bytes = headless::read_texture(device, queue, target.texture()).unwrap();
        let pixels = bytes.as_chunks::<4>().0.iter();
        pixels
            .map(|p| {
                assert_eq!(p[3], 255);
                p[..3].iter().map(|&c| f64::from(c) / 255.0).collect()
            })
            .collect()
    } else {
        let values = headless::read_values(device, queue, target.texture()).unwrap();
        values.into_iter().map(|v| vec![f64::from(v)]).collect()
    }
}

fn upload(volume: &Volume) -> GpuVolume {
    let (device, queue) = gpu().unwrap();
    GpuVolume::upload(device, queue, volume, ScalarFormat::R32Float).unwrap()
}

fn in_bricks(volume: &Volume, axis: u32) -> GpuVolume {
    let (device, queue) = gpu().unwrap();
    let options = VolumeOptions {
        max_axis: Some(axis),
        ..Default::default()
    };
    let slices = volume
        .voxels
        .chunks((volume.dims[0] * volume.dims[1]) as usize);
    GpuVolume::from_slices(device, queue, &volume.into(), options, slices, |_| {
        ControlFlow::Continue(())
    })
    .unwrap()
}

/// Oblique slices with three different spacings, and a step that is not at right angles.
fn tilted(dims: [u32; 3], f: impl Fn(u32) -> f32) -> Volume {
    let (s, c) = 0.3f64.sin_cos();
    Volume {
        dims,
        voxels: (0..dims.iter().product()).map(f).collect(),
        first_slice: PlaneGeometry {
            origin: [-30.0, 12.0, 100.0],
            row_dir: [c, s, 0.0],
            col_dir: [-s, c, 0.0],
            col_spacing: 0.8,
            row_spacing: 1.1,
        },
        slice_step: [0.2, 0.6, 2.3],
    }
}

/// Axial, 1 mm, with voxel (0, 0, 0) at the origin.
fn plain(dims: [u32; 3], f: impl Fn(Vec3) -> f32) -> Volume {
    let [nx, ny, _] = dims;
    Volume {
        dims,
        voxels: (0..dims.iter().product())
            .map(|i| [i % nx, i / nx % ny, i / (nx * ny)].map(f64::from))
            .map(f)
            .collect(),
        first_slice: PlaneGeometry {
            origin: [0.0; 3],
            row_dir: [1.0, 0.0, 0.0],
            col_dir: [0.0, 1.0, 0.0],
            col_spacing: 1.0,
            row_spacing: 1.0,
        },
        slice_step: [0.0, 0.0, 1.0],
    }
}

/// Different at every voxel, within ±1000.
fn noise(i: u32) -> f32 {
    (i.wrapping_mul(2_654_435_761) >> 12) as f32 % 2000.0 - 1000.0
}

fn project(mode: SlabMode) -> RayMode {
    RayMode::Projection {
        mode,
        outside: -3000.0,
    }
}

const MODES: [SlabMode; 3] = [SlabMode::Mean, SlabMode::Max, SlabMode::Min];

fn point(value: f32, color: [f32; 3], opacity: f32) -> TransferPoint {
    TransferPoint {
        value,
        color,
        opacity,
    }
}

fn look(points: &[TransferPoint], shading: Option<Shading>) -> RayMode {
    RayMode::Volume(VolumeLook {
        transfer: TransferFunction::new(points.to_vec()).unwrap(),
        shading,
        background: [0.1, 0.2, 0.3],
    })
}

/// Partly transparent, with a colour that depends on the value.
fn colorful(shading: Option<Shading>) -> RayMode {
    look(
        &[
            point(-900.0, [0.1, 0.2, 0.9], 0.0),
            point(-200.0, [0.2, 0.9, 0.3], 0.02),
            point(300.0, [0.9, 0.4, 0.1], 0.08),
            point(950.0, [1.0, 0.9, 0.8], 0.5),
        ],
        shading,
    )
}

/// Views from outside, from near by, from inside, and along an axis.
fn cameras(shape: &VolumeShape, size: [u32; 2]) -> Vec<Camera> {
    // Not on the middle, where symmetry puts many samples exactly between two voxels. For the
    // same reason the phantoms have odd numbers of voxels.
    let fit = |from, projection| {
        let camera = Camera::fit(shape, from, projection, size);
        Camera {
            focus: add(camera.focus, 1.0, [0.31, -0.23, 0.17]),
            ..camera
        }
    };
    let near = Projection::Perspective { distance: 90.0 };
    vec![
        fit(ViewFrom::Anterior, Projection::Orthographic),
        fit(ViewFrom::Feet, Projection::Orthographic)
            .orbited(0.7, -0.5)
            .unwrap(),
        fit(ViewFrom::Left, near).orbited(-0.4, 0.3).unwrap(),
        fit(ViewFrom::Head, near).orbited(2.0, 0.9).unwrap(),
        Camera {
            projection: Projection::Perspective { distance: 5.0 },
            field: [12.0, 9.0],
            ..fit(ViewFrom::Posterior, near)
        },
        // One eye of a pair, far to the side, so that a mistake is seen.
        fit(ViewFrom::Right, near).for_eye(-20.0),
    ]
}

fn every_scene(volume: &Volume, mode: &RayMode, mask: &[u8], mut run: impl FnMut(Scene, &str)) {
    let size = [48, 36];
    let shape = VolumeShape::from(volume);
    let whole = CropBox::whole(&shape);
    // Turned against the volume, and with a corner outside it.
    let oblique = CropBox {
        center: add(whole.center, 1.0, [4.0, -3.0, 2.0]),
        half_axes: [[9.0, 5.0, 0.0], [-4.0, 8.0, 1.0], [0.0, 1.5, 14.0]],
    };
    for (i, camera) in cameras(&shape, size).into_iter().enumerate() {
        for (crop, mask) in [
            (None, None),
            (Some(oblique), None),
            (None, Some(mask)),
            (Some(oblique), Some(mask)),
        ] {
            let scene = Scene {
                volume,
                camera,
                mode: mode.clone(),
                crop,
                mask,
                gap: 0.7,
                size,
            };
            let name = format!(
                "camera {i}, crop {}, mask {}",
                crop.is_some(),
                mask.is_some()
            );
            run(scene, &name);
        }
    }
}

/// Blocks and single voxels, so that wrong bits show.
fn some_mask(volume: &Volume) -> Vec<u8> {
    (0..volume.voxels.len() as u32)
        .map(|i| u8::from(i % 7 != 0 && i / 40 % 3 != 1))
        .collect()
}

#[test]
fn projections_match_the_cpu_and_bricks_match_one_texture() {
    gpu_or_skip!();
    let data = tilted([31, 27, 15], noise);
    let mask = some_mask(&data);
    let whole = upload(&data);
    let split = in_bricks(&data, 14);
    assert!(split.brick_count() > 8 && split.brick_count() < 16);
    let (mut worst, mut seams) = (0.0f64, 0.0f64);
    for mode in MODES {
        every_scene(&data, &project(mode), &mask, |scene, name| {
            let shown = scene.on_gpu(&whole);
            let error = scene.error(&shown, NOISE_TOLERANCE);
            assert!(error <= NOISE_TOLERANCE, "{mode:?} {name}: {error}");
            worst = worst.max(error);
            let in_parts = scene.on_gpu(&split);
            for (a, b) in shown.iter().zip(&in_parts) {
                seams = seams.max(difference(a, b));
            }
            assert!(seams <= NOISE_TOLERANCE, "{mode:?} {name}: seams {seams}");
        });
    }
    eprintln!("projections of ±1000: GPU - CPU {worst:.1e}, split - whole {seams:.1e}");
}

#[test]
fn volume_rendering_matches_the_cpu_and_bricks_match_one_texture() {
    gpu_or_skip!();
    let waves = |i: u32| {
        let [x, y, z] = [i % 31, i / 31 % 27, i / 837].map(f64::from);
        (((x * 0.5).sin() + (y * 0.4 + 1.0).cos() + (z * 0.7).sin()) * 330.0) as f32
    };
    let data = tilted([31, 27, 15], waves);
    let mask = some_mask(&data);
    let whole = upload(&data);
    let split = in_bricks(&data, 14);
    let (mut worst, mut seams) = (0.0f64, 0.0f64);
    for shading in [None, Some(Shading::default())] {
        every_scene(&data, &colorful(shading), &mask, |scene, name| {
            let shown = scene.on_gpu(&whole);
            let error = scene.error(&shown, COLOR_TOLERANCE);
            assert!(error <= COLOR_TOLERANCE, "{shading:?} {name}: {error}");
            worst = worst.max(error);
            for (a, b) in shown.iter().zip(&scene.on_gpu(&split)) {
                seams = seams.max(difference(a, b));
            }
            // One step, where rounding goes either way.
            assert!(seams <= 1.01 / 255.0, "{shading:?} {name}: seams {seams}");
        });
    }
    let steps = 255.0;
    eprintln!(
        "colours in steps of 8 bits: GPU - CPU {:.2}, split - whole {:.2}",
        worst * steps,
        seams * steps
    );
}

/// An even material of opacity `a` per mm has 1 - (1 - a)^L after L mm, whatever the distance
/// between samples, the voxels and the direction.
#[test]
fn opacity_of_an_even_cube_follows_the_formula() {
    gpu_or_skip!();
    let cube = plain([20; 3], |_| 100.0);
    // The same 20 mm in voxels of 0.5 x 2 x 4 mm.
    let mut flat = plain([40, 10, 5], |_| 100.0);
    flat.first_slice.col_spacing = 0.5;
    flat.first_slice.row_spacing = 2.0;
    flat.slice_step = [0.0, 0.0, 4.0];
    let straight = ViewFrom::Anterior.axes();
    let diagonal = [[1.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    let corner = [[1.0, 1.0, 1.0], [0.0, 0.0, 1.0]];
    let mut worst = 0.0f64;
    for volume in [&cube, &flat] {
        let gpu_volume = upload(volume);
        let whole = CropBox::whole(&volume.into());
        for ([direction, up], length) in [
            (straight, 20.0),
            (diagonal, 20.0 * 2f64.sqrt()),
            (corner, 20.0 * 3f64.sqrt()),
        ] {
            for opacity in [0.002f32, 0.03, 0.2, 1.0] {
                for gap in [0.05, 0.25, 0.5, 1.0, 2.7, 50.0] {
                    let scene = Scene {
                        volume,
                        camera: Camera {
                            focus: whole.center,
                            direction,
                            up,
                            field: [0.1; 2],
                            projection: Projection::Orthographic,
                        },
                        mode: RayMode::Volume(VolumeLook {
                            transfer: TransferFunction::new(vec![point(0.0, [1.0; 3], opacity)])
                                .unwrap(),
                            shading: None,
                            background: [0.0; 3],
                        }),
                        crop: None,
                        mask: None,
                        gap,
                        size: [1, 1],
                    };
                    let shown = scene.on_gpu(&gpu_volume)[0][0];
                    let formula = 1.0 - (1.0 - f64::from(opacity)).powf(length);
                    let error = (shown - formula).abs();
                    worst = worst.max(error);
                    assert!(
                        // Half a step of 8 bits, and the early end at 0.001.
                        error <= 0.5 / 255.0 + 1.1e-3,
                        "{length} mm, {opacity}, {gap} mm: {shown} for {formula}"
                    );
                }
            }
        }
    }
    eprintln!("even cube: worst difference from the formula {worst:.1e}");
}

// Another volume on top

/// Glowing where the values are high.
fn glow() -> TransferFunction {
    TransferFunction::new(vec![
        point(-200.0, [0.0; 3], 0.0),
        point(300.0, [1.0, 0.2, 0.0], 0.05),
        point(900.0, [1.0, 1.0, 0.3], 0.4),
    ])
    .unwrap()
}

/// With other voxels than [`tilted`], turned against it, and reaching out of it.
fn other() -> Volume {
    let (s, c) = 1.1f64.sin_cos();
    let mut volume = plain([13, 17, 11], |p| {
        (900.0 * (p[0] * 0.7).sin() * (p[1] * 0.4).cos() + 200.0 * (p[2] - 5.0).cos()) as f32
    });
    volume.first_slice = PlaneGeometry {
        origin: [-26.0, 22.0, 104.0],
        row_dir: [c, 0.0, s],
        col_dir: [0.0, 1.0, 0.0],
        col_spacing: 2.1,
        row_spacing: 1.7,
    };
    volume.slice_step = [-2.5 * s, 0.0, 2.5 * c];
    volume
}

#[test]
fn two_volumes_match_the_cpu_and_bricks_match_one_texture() {
    gpu_or_skip!();
    let waves = |i: u32| {
        let [x, y, z] = [i % 31, i / 31 % 27, i / 837].map(f64::from);
        (((x * 0.5).sin() + (y * 0.4 + 1.0).cos() + (z * 0.7).sin()) * 330.0) as f32
    };
    let (data, second) = (tilted([31, 27, 15], waves), other());
    let mask = some_mask(&data);
    let whole = [upload(&data), upload(&second)];
    let split = [in_bricks(&data, 16), in_bricks(&second, 9)];
    let parts = split.each_ref().map(GpuVolume::brick_count);
    assert!(parts[0] >= 4 && parts[1] > 4, "{parts:?}");
    let (mut worst, mut seams) = (0.0f64, 0.0f64);
    for shading in [None, Some(Shading::default())] {
        every_scene(&data, &colorful(shading), &mask, |scene, name| {
            let gpu_mask = scene.mask_on_gpu();
            let draw = |[volume, second]: &[GpuVolume; 2]| {
                let job = RaycastJob {
                    top: Some(Top {
                        volume: second,
                        transfer: glow(),
                    }),
                    ..scene.job(volume, gpu_mask.as_ref())
                };
                drawn(raycaster(), &job, scene.size)
            };
            let shown = draw(&whole);
            let error = scene.error_of(&shown, COLOR_TOLERANCE, |x, y| {
                scene.pixel_with(&second, &glow(), x, y)
            });
            assert!(error <= COLOR_TOLERANCE, "{shading:?} {name}: {error}");
            worst = worst.max(error);
            // The second one changes much, or this would say nothing.
            let alone = scene.on_gpu(&whole[0]);
            let changed = alone.iter().zip(&shown);
            let changed = changed.map(|(a, b)| difference(a, b)).fold(0.0, f64::max);
            assert!(changed > 0.2, "{name}: {changed}");
            // 8 places for both and a mask are more than there are.
            if scene.mask.is_none() {
                for (a, b) in shown.iter().zip(&draw(&split)) {
                    seams = seams.max(difference(a, b));
                }
                assert!(seams <= 1.01 / 255.0, "{shading:?} {name}: seams {seams}");
            }
        });
    }
    eprintln!(
        "two volumes in steps of 8 bits: GPU - CPU {:.2}, split - whole {:.2}",
        worst * 255.0,
        seams * 255.0
    );
}

/// Red from 0 to 20 mm and green from 12.5 to 32.5 mm along the ray, both even. The light that is
/// left after 1 mm is 1 - a and 1 - b, so what comes from each of the three parts is known.
#[test]
fn two_even_cubes_follow_the_formula() {
    gpu_or_skip!();
    let red = plain([20; 3], |_| 100.0);
    // 20 mm in other voxels.
    let mut green = plain([40, 5, 10], |_| 7.0);
    green.first_slice.col_spacing = 0.5;
    green.first_slice.row_spacing = 4.0;
    green.slice_step = [0.0, 0.0, 2.0];
    // From -0.5 on in y, half a voxel before the first centre, as the other one.
    green.first_slice.origin = [-0.25, -0.5 + 12.5 + 2.0, 0.5];
    let (gpu_red, gpu_green) = (upload(&red), upload(&green));
    let camera = Camera {
        focus: [9.5; 3],
        // From the front to the back.
        direction: [0.0, 1.0, 0.0],
        up: [0.0, 0.0, 1.0],
        field: [0.1; 2],
        projection: Projection::Orthographic,
    };
    let even = |color, opacity| TransferFunction::new(vec![point(0.0, color, opacity)]).unwrap();
    for (a, b) in [(0.02f32, 0.05f32), (0.1, 0.01), (0.03, 0.0), (0.0, 0.2)] {
        let (left_a, left_b) = (1.0 - f64::from(a), 1.0 - f64::from(b));
        let first = left_a.powf(12.5);
        let both = (left_a * left_b).powf(7.5);
        let last = left_b.powf(12.5);
        let share = left_a.ln() / (left_a * left_b).ln();
        let from_red = (1.0 - first) + first * (1.0 - both) * share;
        let from_green = first * (1.0 - both) * (1.0 - share) + first * both * (1.0 - last);
        for gap in [0.05, 0.5, 1.3, 7.0, 90.0] {
            let look = VolumeLook {
                transfer: even([1.0, 0.0, 0.0], a),
                shading: None,
                background: [0.0, 0.0, 1.0],
            };
            let job = RaycastJob {
                gap,
                top: Some(Top {
                    volume: &gpu_green,
                    transfer: even([0.0, 1.0, 0.0], b),
                }),
                ..RaycastJob::new(&gpu_red, camera, RayMode::Volume(look), FULL)
            };
            let shown = &drawn(raycaster(), &job, [1, 1])[0];
            let all = shown[0] + shown[1] + shown[2];
            assert!((all - 1.0).abs() <= 2.0 / 255.0, "{shown:?}");
            // What is behind both is right for any distance between samples.
            let behind = first * both * last;
            let near = |x: f64, y: f64| (x - y).abs() <= 0.5 / 255.0 + 1.1e-3;
            assert!(near(shown[2], behind), "{a} {b} {gap}: {shown:?} {behind}");
            // The order within a sample is not seen, so the shares need small ones.
            if gap <= 0.05 {
                let wanted = [from_red, from_green];
                let error = difference(&shown[..2], &wanted);
                assert!(error <= 1.0 / 255.0, "{a} {b}: {shown:?} {wanted:?}");
            }
        }
    }
}

/// One hot voxel of coarse slices that are stored from the head to the feet, seen in a large even
/// volume. Where it has to be in the picture is worked out by hand from the meaning of LPS.
#[test]
fn a_hot_spot_on_top_is_at_its_place() {
    gpu_or_skip!();
    let mut base = plain([50, 60, 40], |_| 10.0);
    base.first_slice.origin = [-25.0, -30.0, 100.0];
    // Coronal slices of 3 mm, columns to the patient's left, rows to the feet, front to back.
    let mut hot = plain([10, 12, 14], |p| {
        if p == [7.0, 2.0, 9.0] { 1000.0 } else { 0.0 }
    });
    hot.first_slice = PlaneGeometry {
        origin: [-12.0, -20.0, 136.0],
        row_dir: [1.0, 0.0, 0.0],
        col_dir: [0.0, 0.0, -1.0],
        col_spacing: 2.0,
        row_spacing: 4.0,
    };
    hot.slice_step = [0.0, 3.0, 0.0];
    // 7 columns of 2 mm to the left, 9 slices of 3 mm to the back, 2 rows of 4 mm to the feet.
    let place = [-12.0 + 14.0, -20.0 + 27.0, 136.0 - 8.0];
    let (gpu_base, gpu_hot) = (upload(&base), upload(&hot));
    let size = [101, 101];
    let glass = look(&[point(0.0, [0.3; 3], 0.001)], None);
    let glow = [
        point(0.0, [0.0; 3], 0.0),
        point(1000.0, [1.0, 0.0, 0.0], 0.9),
    ];
    for (from, right, down) in [
        // The patient's left is at the right of the picture, and the head is up.
        (ViewFrom::Anterior, place[0], 120.0 - (place[2] - 120.0)),
        // The back is at the right.
        (ViewFrom::Left, place[1], 120.0 - (place[2] - 120.0)),
        // From the feet: left is at the right, and the front is up.
        (ViewFrom::Feet, place[0], place[1]),
    ] {
        let [direction, up] = from.axes();
        let camera = Camera {
            focus: [0.0, 0.0, 120.0],
            direction,
            up,
            // 0.5 mm for a pixel, with the middle of the picture at pixel 50.
            field: [50.5, 50.5],
            projection: Projection::Orthographic,
        };
        let middle_down = if from == ViewFrom::Feet { 0.0 } else { 120.0 };
        let wanted = [50.0 + right / 0.5, 50.0 + (down - middle_down) / 0.5];
        let top = Top {
            volume: &gpu_hot,
            transfer: TransferFunction::new(glow.to_vec()).unwrap(),
        };
        let job = RaycastJob::new(&gpu_base, camera, glass.clone(), FULL).with_top(top, FULL);
        let shown = drawn(raycaster(), &job, size);
        // The middle of what is red, by its weight.
        let (mut sum, mut at) = (0.0, [0.0; 2]);
        for (i, p) in shown.iter().enumerate() {
            let red = (p[0] - p[1]).max(0.0);
            sum += red;
            at[0] += red * (i % 101) as f64;
            at[1] += red * (i / 101) as f64;
        }
        let at = at.map(|v| v / sum);
        assert!(
            difference(&at, &wanted) < 0.1,
            "{from:?}: {at:?} {wanted:?}"
        );
        // Nothing else is red, such as a mirrored one.
        let far = shown.iter().enumerate().filter(|(i, p)| {
            let beside = [(i % 101) as f64 - wanted[0], (i / 101) as f64 - wanted[1]];
            beside[0].hypot(beside[1]) > 16.0 && p[0] - p[1] > -0.09
        });
        assert_eq!(far.count(), 0, "{from:?}");
    }
}

#[test]
fn a_volume_on_top_without_anything_changes_nothing() {
    let (device, queue) = gpu_or_skip!();
    let data = tilted([31, 27, 15], noise);
    let (base, second) = (upload(&data), upload(&other()));
    let size = [64, 48];
    let camera = Camera::fit(base.shape(), ViewFrom::Left, Projection::Orthographic, size);
    let mode = colorful(Some(Shading::default()));
    let clear = |volume| Top {
        volume,
        transfer: TransferFunction::new(vec![point(0.0, [1.0; 3], 0.0)]).unwrap(),
    };
    let alone = RaycastJob::new(&base, camera, mode.clone(), FULL);
    // The same volume, so that the samples are the same ones.
    let both = alone.clone().with_top(clear(&base), FULL);
    assert_eq!(alone.gap, both.gap);
    let pictures = [&alone, &both].map(|job| drawn(raycaster(), job, size));
    for (a, b) in pictures[0].iter().zip(&pictures[1]) {
        assert!(difference(a, b) <= 1.01 / 255.0, "{a:?} {b:?}");
    }
    // The finer voxels of either decide about the samples.
    let job = alone.clone().with_top(clear(&second), FULL);
    assert!((job.gap - 0.4).abs() < 1e-9, "{}", job.gap);
    let job = RaycastJob::new(&second, camera, mode, FULL).with_top(clear(&base), FULL);
    assert!((job.gap - 0.4).abs() < 1e-9, "{}", job.gap);
    // One that is ten metres away takes no more samples than a ray may have.
    let mut away = other();
    away.first_slice.origin[2] += 10_000.0;
    let away = upload(&away);
    let job = alone.clone().with_top(clear(&away), FULL);
    assert!(job.longest() / job.gap < f64::from(MAX_RAY_SAMPLES));
    let shown = drawn(raycaster(), &job, [4, 4]);
    assert_eq!(shown.len(), 16);
    // Two projections are two pictures.
    let job = RaycastJob::new(&base, camera, project(SlabMode::Max), FULL);
    let job = job.with_top(clear(&second), FULL);
    let target = raycaster().target(device, &job.mode, size).unwrap();
    let result = raycaster().submit_job(device, queue, &job, &target);
    assert!(matches!(result, Err(RenderError::InvalidRaycast(_))));
}

/// Rounding errors in even material must not look like a surface.
#[test]
fn even_material_is_not_shaded() {
    gpu_or_skip!();
    let volume = upload(&plain([24; 3], |p| if p[0] < 1.0 { -1000.0 } else { 40.0 }));
    let size = [32, 32];
    let camera = Camera::fit(
        volume.shape(),
        ViewFrom::Anterior,
        Projection::Perspective { distance: 50.0 },
        size,
    );
    let grey = look(&[point(40.0, [0.5; 3], 1.0)], Some(Shading::default()));
    let mut job = RaycastJob::new(&volume, camera, grey, FULL);
    job.crop = Some(CropBox::voxels(volume.shape(), [6, 6, 6], [20, 20, 20]));
    let shown = drawn(raycaster(), &job, size);
    let middle = shown[16 * 32 + 16][0];
    assert!((middle - 0.5).abs() < 1.0 / 255.0, "{middle}");
    let wrong = shown.iter().filter(|p| {
        let background = (p[2] - 0.3).abs() < 0.01 && p[0] < 0.2;
        !background && (p[0] - 0.5).abs() > 2.0 / 255.0
    });
    assert_eq!(wrong.count(), 0);
}

/// Small cubes at known places of a patient, of different values. Nothing is symmetric.
struct Marker {
    name: &'static str,
    at: Vec3,
    value: f32,
}

const MARKERS: [Marker; 4] = [
    Marker {
        name: "left",
        at: [14.0, 0.0, 3.0],
        value: 1000.0,
    },
    Marker {
        name: "head",
        at: [-2.0, 1.0, 13.0],
        value: 800.0,
    },
    Marker {
        name: "front",
        at: [-5.0, -12.0, -4.0],
        value: 600.0,
    },
    Marker {
        name: "right foot back",
        at: [-13.0, 11.0, -12.0],
        value: 400.0,
    },
];

/// The markers in 40 mm around the origin of the patient, stored with any axes.
fn patient_phantom(row_dir: Vec3, col_dir: Vec3, step: Vec3) -> Volume {
    let sum: Vec3 = std::array::from_fn(|i| row_dir[i] + col_dir[i] + step[i]);
    let mut volume = plain([41; 3], |_| 0.0);
    volume.first_slice.origin = times(-20.0, sum);
    volume.first_slice.row_dir = row_dir;
    volume.first_slice.col_dir = col_dir;
    volume.slice_step = step;
    let voxels = (0..41 * 41 * 41u32).map(|i| {
        let p = patient(&volume, [i % 41, i / 41 % 41, i / 1681].map(f64::from));
        let near = |m: &&Marker| (0..3).all(|k| (p[k] - m.at[k]).abs() <= 1.5);
        MARKERS.iter().find(near).map_or(0.0, |m| m.value)
    });
    volume.voxels = voxels.collect();
    volume
}

/// Which way is right and down is written here by hand from the meaning of LPS: x to the
/// patient's left, y to the back, z to the head.
#[test]
fn left_is_left_and_head_is_up() {
    let (device, queue) = gpu_or_skip!();
    let (x, y, z) = ([1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]);
    let back = |v: Vec3| times(-1.0, v);
    let volumes = [
        ("axial", patient_phantom(x, y, z)),
        // A mirrored order of voxels must not mirror the patient.
        ("axial from the head down", patient_phantom(x, y, back(z))),
        ("rows from left to right", patient_phantom(back(x), y, z)),
        ("sagittal", patient_phantom(y, back(z), x)),
        ("coronal", patient_phantom(x, back(z), back(y))),
    ];
    // Patient directions of right and down in the picture.
    let views = [
        (ViewFrom::Anterior, x, back(z)),
        (ViewFrom::Posterior, back(x), back(z)),
        (ViewFrom::Left, y, back(z)),
        (ViewFrom::Right, back(y), back(z)),
        (ViewFrom::Feet, x, y),
        (ViewFrom::Head, back(x), y),
    ];
    let size = [81, 81];
    for (name, volume) in &volumes {
        let gpu_volume = upload(volume);
        for (from, right, down) in views {
            for projection in [
                Projection::Orthographic,
                Projection::Perspective { distance: 4000.0 },
            ] {
                let camera = Camera {
                    field: [81.0; 2],
                    ..Camera::fit(gpu_volume.shape(), from, projection, size)
                };
                let job = RaycastJob::new(&gpu_volume, camera, project(SlabMode::Max), FULL);
                let shown = drawn(raycaster(), &job, size);
                for marker in &MARKERS {
                    // The middle of all pixels with its value.
                    let mut sum = [0.0; 3];
                    for (i, v) in shown.iter().enumerate() {
                        if (v[0] - f64::from(marker.value)).abs() < 1.0 {
                            sum[0] += (i % 81) as f64;
                            sum[1] += (i / 81) as f64;
                            sum[2] += 1.0;
                        }
                    }
                    let expected = [
                        40.0 + inner(marker.at, right),
                        40.0 + inner(marker.at, down),
                    ];
                    let found = [sum[0] / sum[2], sum[1] / sum[2]];
                    assert!(
                        difference(&found, &expected) < 0.6,
                        "{name}, {from:?}, {projection:?}, {}: {found:?} for {expected:?}",
                        marker.name
                    );
                    // The same through `pick`: the position in the patient.
                    let pick = raycaster()
                        .pick(device, queue, &job, size, expected)
                        .unwrap()
                        .unwrap();
                    assert!(
                        difference(&pick.position, &marker.at) < 1.6,
                        "{name} {from:?} {}: {pick:?}",
                        marker.name
                    );
                }
            }
        }
    }
}

/// What is nearer hides what is behind it, seen from both sides.
#[test]
fn the_near_side_is_in_front() {
    gpu_or_skip!();
    // Red at the front of the patient, blue at the back.
    let volume = plain([16, 16, 16], |p| match p[1] as u32 {
        2..=4 => 100.0,
        11..=13 => 200.0,
        _ => 0.0,
    });
    let gpu_volume = upload(&volume);
    let mode = look(
        &[
            point(90.0, [1.0, 0.0, 0.0], 0.0),
            point(95.0, [1.0, 0.0, 0.0], 1.0),
            point(120.0, [1.0, 0.0, 0.0], 1.0),
            point(121.0, [0.0, 0.0, 1.0], 1.0),
        ],
        None,
    );
    for projection in [
        Projection::Orthographic,
        Projection::Perspective { distance: 60.0 },
    ] {
        for (from, color) in [
            (ViewFrom::Anterior, [1.0, 0.0, 0.0]),
            (ViewFrom::Posterior, [0.0, 0.0, 1.0]),
        ] {
            let camera = Camera::fit(gpu_volume.shape(), from, projection, [9, 9]);
            let job = RaycastJob::new(&gpu_volume, camera, mode.clone(), FULL);
            let middle = &drawn(raycaster(), &job, [9, 9])[40];
            // Coming from below 90, blue has a thin red skin.
            let main = if color[0] > 0.0 { middle[0] } else { middle[2] };
            assert!(main > 0.4, "{from:?} {projection:?}: {middle:?}");
            if color[0] > 0.0 {
                assert!(middle[2] < 0.01, "{from:?}: {middle:?}");
            }
        }
    }
}

#[test]
fn picks_known_positions() {
    let (device, queue) = gpu_or_skip!();
    let size = [120, 100];
    // A ball of 60 with a smooth edge that passes 30 at 11 mm, and one bright and one dark
    // voxel inside.
    let (center, bright, dark) = ([20.0, 22.0, 18.0], [17.0, 25.0, 15.0], [24.0, 19.0, 20.0]);
    let data = plain([40, 44, 36], |p| {
        let d = add(p, -1.0, center);
        if p == bright {
            500.0
        } else if p == dark {
            -400.0
        } else {
            (60.0 * (11.5 - inner(d, d).sqrt()).clamp(0.0, 1.0)) as f32
        }
    });
    // Opaque from 30 on: at once, so that the surface is where the values say.
    let surface = look(
        &[
            point(0.0, [0.0; 3], 0.0),
            point(30.0, [0.0; 3], 0.0),
            point(30.0, [1.0; 3], 1.0),
            point(60.0, [1.0; 3], 1.0),
        ],
        None,
    );
    let mut worst = [0.0f64; 2];
    for volume in [upload(&data), in_bricks(&data, 22)] {
        for projection in [
            Projection::Orthographic,
            Projection::Perspective { distance: 70.0 },
        ] {
            for (right, down) in [(0.0, 0.0), (0.6, 0.3), (-1.9, 0.8), (3.0, -1.1)] {
                let camera = Camera::fit(volume.shape(), ViewFrom::Anterior, projection, size)
                    .orbited(right, down)
                    .unwrap();
                let job = |mode| RaycastJob::new(&volume, camera, mode, FULL);
                let pick = |job: &RaycastJob, pixel| {
                    raycaster().pick(device, queue, job, size, pixel).unwrap()
                };
                let pixel_of = |p| camera.pixel_of(size, p).unwrap().unwrap();

                for (mode, at, value) in [
                    (SlabMode::Max, bright, 500.0),
                    (SlabMode::Min, dark, -400.0),
                ] {
                    let found = pick(&job(project(mode)), pixel_of(at)).unwrap();
                    let error = difference(&found.position, &at);
                    worst[0] = worst[0].max(error);
                    assert!(error < 0.06, "{mode:?} {found:?}");
                    assert!((found.value - value).abs() < 60.0, "{mode:?} {found:?}");
                }

                // Where a ray through any pixel first meets the ball.
                for shift in [[0.0, 0.0], [5.3, 2.2], [-4.0, 7.5]] {
                    let middle = pixel_of(center);
                    let pixel = [middle[0] + shift[0], middle[1] + shift[1]];
                    let ray = camera.ray(size, pixel).unwrap();
                    let d = add(ray.origin, -1.0, center);
                    let b = inner(d, ray.direction);
                    let t = -b - (b * b - inner(d, d) + 121.0).sqrt();
                    let expected = add(ray.origin, t, ray.direction);
                    let found = pick(&job(surface.clone()), pixel).unwrap();
                    let error = difference(&found.position, &expected);
                    worst[1] = worst[1].max(error);
                    // Interpolation makes the ball slightly smaller than its formula.
                    assert!(error < 0.3, "{shift:?} {found:?} {expected:?}");
                    let again = pixel_of(found.position);
                    assert!(difference(&again, &pixel) < 1e-3, "{again:?} {pixel:?}");
                }
                // Beside everything.
                assert_eq!(pick(&job(surface.clone()), [0.0, 0.0]), None);
                assert_eq!(pick(&job(project(SlabMode::Max)), [-500.0, 0.0]), None);
            }
        }

        // From behind the cut of a crop box, and through a hidden part.
        let camera = Camera::fit(
            volume.shape(),
            ViewFrom::Anterior,
            Projection::Orthographic,
            size,
        );
        let through = camera.pixel_of(size, center).unwrap().unwrap();
        let mut job = RaycastJob::new(&volume, camera, surface.clone(), FULL);
        let pick = |job: &RaycastJob| raycaster().pick(device, queue, job, size, through).unwrap();
        job.crop = Some(CropBox::voxels(volume.shape(), [0, 20, 0], [39, 43, 35]));
        let found = pick(&job).unwrap().position;
        assert!((found[1] - 19.5).abs() < 0.06, "{found:?}");
        job.crop = None;
        let mask = VolumeMask::from_volume(device, queue, &data, |i, _| i / 40 % 44 >= 24).unwrap();
        job.mask = Some(&mask);
        let found = pick(&job).unwrap().position;
        assert!((found[1] - 23.5).abs() < 0.06, "{found:?}");
        job.mode = project(SlabMode::Mean);
        assert!(matches!(
            raycaster().pick(device, queue, &job, size, through),
            Err(RenderError::Unsupported { .. })
        ));
    }
    eprintln!(
        "picking: extremes within {:.3} mm, surface within {:.3} mm",
        worst[0], worst[1]
    );
}

/// After any number of updates of a part, pictures are those of the mask uploaded as a whole. In
/// the mean of noise along the voxels every wrong bit shows.
#[test]
fn a_part_of_a_mask_is_updated() {
    let (device, queue) = gpu_or_skip!();
    let dims = [150, 23, 17];
    let data = plain(dims, |[x, y, z]| noise((x + 150.0 * (y + 23.0 * z)) as u32));
    let volumes = [upload(&data), in_bricks(&data, 41)];
    let words = |bits: &[bool]| -> Vec<u64> {
        let rows = bits.chunks(150).flat_map(|row| row.chunks(64));
        rows.map(|part| {
            part.iter()
                .rev()
                .fold(0, |word, &b| word << 1 | u64::from(b))
        })
        .collect()
    };
    let views = [
        ([0.0, 0.0, 1.0], [0.0, -1.0, 0.0], [150, 23]),
        ([0.0, 1.0, 0.0], [0.0, 0.0, 1.0], [150, 17]),
    ];
    let pictures = |mask: &VolumeMask| -> Vec<Vec<Vec<f64>>> {
        let all = volumes
            .iter()
            .flat_map(|v| views.iter().map(move |view| (v, view)));
        all.map(|(volume, &(direction, up, size))| {
            let camera = Camera {
                focus: [74.5, 11.0, 8.0],
                direction,
                up,
                field: size.map(f64::from),
                projection: Projection::Orthographic,
            };
            let mut job = RaycastJob::new(volume, camera, project(SlabMode::Mean), FULL);
            job.mask = Some(mask);
            drawn(raycaster(), &job, size)
        })
        .collect()
    };
    let mut state = 1u32;
    let mut random = |n: u32| {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (state >> 12) % n
    };
    let mut bits: Vec<bool> = (0..150 * 23 * 17).map(|_| random(3) > 0).collect();
    let mut mask = VolumeMask::upload(device, queue, dims, &words(&bits)).unwrap();
    let mut last = pictures(&mask);
    // One voxel, all, the last one, some that end inside texels, and any.
    let mut boxes = vec![
        [70..71, 9..10, 5..6],
        [0..150, 0..23, 0..17],
        [149..150, 22..23, 16..17],
        [3..5, 7..9, 1..3],
        [63..66, 0..23, 7..8],
    ];
    boxes.extend((0..12).map(|_| {
        dims.map(|n| {
            let (a, b) = (random(n), random(n));
            a.min(b)..a.max(b) + 1
        })
    }));
    for part in boxes {
        for z in part[2].clone() {
            for y in part[1].clone() {
                for x in part[0].clone() {
                    let bit = &mut bits[(x + 150 * (y + 23 * z)) as usize];
                    *bit = if part[0].len() == 1 {
                        !*bit
                    } else {
                        random(3) > 0
                    };
                }
            }
        }
        let set = words(&bits);
        mask.update(device, queue, &set, &part).unwrap();
        let whole = VolumeMask::upload(device, queue, dims, &set).unwrap();
        let now = pictures(&mask);
        assert!(now == pictures(&whole), "{part:?}");
        assert!(now.iter().zip(&last).all(|(a, b)| a != b), "{part:?}");
        last = now;
    }

    // Nothing to do, and parts that are not there.
    let none = vec![0; words(&bits).len()];
    mask.update(device, queue, &none, &[5..5, 0..23, 0..17])
        .unwrap();
    assert!(pictures(&mask) == last);
    #[expect(clippy::reversed_empty_ranges)]
    let backwards = [9..5, 0..23, 0..17];
    for part in [backwards, [0..151, 0..23, 0..17], [0..150, 0..23, 17..18]] {
        assert!(matches!(
            mask.update(device, queue, &none, &part),
            Err(RenderError::InvalidRaycast(_))
        ));
    }
    let short = mask.update(device, queue, &none[1..], &[0..1, 0..1, 0..1]);
    assert!(matches!(short, Err(RenderError::BufferSize { .. })));
}

/// Small balls at known depths, seen by two eyes: how far apart they are in the two pictures is
/// known from similar triangles, and is in none of the code under test.
#[test]
fn balls_have_the_disparity_of_their_depth() {
    let _ = gpu_or_skip!();
    let focus = [15.0, 50.0, 40.0];
    // From the front: behind, in and before the plane of the focus, 30 mm apart in height.
    let balls = [[0.0, 40.0, 30.0], [0.0, 0.0, 0.0], [0.0, -40.0, -30.0]];
    let ball = |p: Vec3| {
        let near = |b: &Vec3| {
            let d = add(add(p, -1.0, focus), -1.0, *b);
            inner(d, d).sqrt() < 4.0
        };
        if balls.iter().any(near) { 1000.0 } else { 0.0 }
    };
    let volume = plain([31, 101, 81], ball);
    let on_gpu = upload(&volume);
    let middle = Camera::fit(
        on_gpu.shape(),
        ViewFrom::Anterior,
        Projection::Perspective { distance: 200.0 },
        [300, 300],
    );
    // 100 mm of the plane through the focus are 300 pixels.
    let camera = Camera {
        focus,
        field: [100.0; 2],
        ..middle
    };
    let (size, eyes) = ([300, 300], 20.0);
    let picture = |shift: f64| {
        let mode = project(SlabMode::Max);
        let job = RaycastJob::new(&on_gpu, camera.for_eye(shift), mode, FULL);
        drawn(raycaster(), &job, size)
    };
    let [left, right] = [-eyes / 2.0, eyes / 2.0].map(picture);
    for (i, b) in balls.into_iter().enumerate() {
        // The rows of a ball by its height: higher is further up.
        let depth = 200.0 + b[1];
        let row = 149.5 - b[2] * 3.0 * 200.0 / depth;
        let middle = |picture: &[Vec<f64>]| {
            let (mut sum, mut count) = (0.0, 0.0);
            for y in (row - 25.0) as usize..(row + 25.0) as usize {
                for x in 0..300 {
                    let bright = picture[y * 300 + x][0].max(0.0);
                    sum += bright * x as f64;
                    count += bright;
                }
            }
            assert!(count > 1000.0, "ball {i} is not there");
            sum / count
        };
        let found = middle(&right) - middle(&left);
        let expected = eyes * (depth - 200.0) / depth * 3.0;
        println!("ball {i}: {found:.2} pixels, calculated {expected:.2}");
        assert!((found - expected).abs() < 0.3, "{i}: {found} {expected}");
    }
}

/// Red comes from the left picture and green and blue from the right, both by their brightness.
#[test]
fn glasses_separate_the_eyes() {
    let (device, queue) = gpu_or_skip!();
    let size = [4, 3];
    let flat = |color: [f32; 3]| {
        let volume = upload(&plain([5, 5, 5], |_| 100.0));
        let front = ViewFrom::Anterior;
        let camera = Camera {
            field: [0.4, 0.3],
            ..Camera::fit(volume.shape(), front, Projection::Orthographic, size)
        };
        let mode = look(&[point(0.0, color, 1.0), point(200.0, color, 1.0)], None);
        let job = RaycastJob::new(&volume, camera, mode, FULL);
        let target = raycaster().target(device, &job.mode, size).unwrap();
        let cast = raycaster().submit_job(device, queue, &job, &target);
        cast.unwrap();
        target
    };
    let eyes = [[1.0, 0.0, 0.0], [0.2, 0.8, 0.4]].map(flat);
    let params = eyes.each_ref().map(|t| DisplayParams {
        base: Layer {
            image: t.image(),
            window: Window {
                center: 0.5,
                width: 1.0,
            },
            voi: VoiFunction::LinearExact,
            invert: false,
            clut: None,
            interpolation: Interpolation::Nearest,
        },
        overlay: None,
        view: ViewTransform::fit(size, 1.0, size.map(f64::from)),
        background: [0.0; 3],
    });
    let [left, right] = &params;
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let shown = headless::render_glasses(device, queue, [left, right], size, format).unwrap();
    // 0.299 of red; 0.299 * 0.2 + 0.587 * 0.8 + 0.114 * 0.4 = 0.575.
    for p in shown.as_chunks::<4>().0 {
        for (found, expected) in p.iter().zip([76, 147, 147, 255]) {
            assert!(found.abs_diff(expected) <= 2, "{p:?}");
        }
    }
}

/// A picture goes to the screen as a layer, pixel for pixel and the right way up.
#[test]
fn pictures_are_display_layers() {
    let (device, queue) = gpu_or_skip!();
    let volume = upload(&patient_phantom(
        [1.0, 0.0, 0.0],
        [0.0, 1.0, 0.0],
        [0.0, 0.0, 1.0],
    ));
    let size = [50, 40];
    let near = Projection::Perspective { distance: 200.0 };
    let camera = Camera::fit(volume.shape(), ViewFrom::Left, near, size);
    let mode = look(
        &[
            point(100.0, [0.9, 0.1, 0.1], 0.0),
            point(1000.0, [0.2, 0.9, 0.5], 1.0),
        ],
        None,
    );
    let job = RaycastJob::new(&volume, camera, mode, FULL);
    let target = raycaster().target(device, &job.mode, size).unwrap();
    raycaster()
        .submit_job(device, queue, &job, &target)
        .unwrap();
    let params = DisplayParams {
        base: Layer {
            image: target.image(),
            window: Window {
                center: 0.0,
                width: 1.0,
            },
            voi: VoiFunction::Linear,
            invert: false,
            clut: None,
            interpolation: Interpolation::Linear,
        },
        overlay: None,
        view: ViewTransform::fit(size, 1.0, size.map(f64::from)),
        background: [0.0; 3],
    };
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let shown = headless::render(device, queue, &params, size, format).unwrap();
    let raw = headless::read_texture(device, queue, target.texture()).unwrap();
    assert!(raw.chunks(4).any(|p| p[1] > 150));
    let worst = shown.iter().zip(&raw).map(|(a, b)| a.abs_diff(*b)).max();
    assert!(worst <= Some(1), "{worst:?}");
}

#[test]
fn passes_and_drafts_show_the_same() {
    let (device, queue) = gpu_or_skip!();
    let data = tilted([31, 27, 15], noise);
    let volume = upload(&data);
    let size = [64, 48];
    let camera = Camera::fit(
        volume.shape(),
        ViewFrom::Left,
        Projection::Orthographic,
        size,
    )
    .orbited(0.3, 0.4)
    .unwrap();
    let small = Raycaster::new(device).unwrap().with_pass_limit(40_000);
    for mode in [project(SlabMode::Mean), colorful(Some(Shading::default()))] {
        let job = RaycastJob::new(&volume, camera, mode, FULL);
        let target = small.target(device, &job.mode, size).unwrap();
        let mut passes = small.start(device, queue, &job, &target).unwrap();
        let (done, all) = passes.progress();
        assert!(done == 0 && all > 5, "{all}");
        while passes.submit_next(device, queue).unwrap().is_some() {}
        assert_eq!(passes.progress(), (all, all));
        assert!(read(&target) == drawn(raycaster(), &job, size));

        // One replaced half-way does not disturb the next one in the same target.
        let mut old = small.start(device, queue, &job, &target).unwrap();
        old.submit_next(device, queue).unwrap();
        let turned = RaycastJob {
            camera: camera.orbited(1.0, 0.0).unwrap(),
            ..job.clone()
        };
        let mut new = small.start(device, queue, &turned, &target).unwrap();
        old.submit_next(device, queue).unwrap();
        while new.submit_next(device, queue).unwrap().is_some() {}
        assert!(read(&target) == drawn(raycaster(), &turned, size));
    }

    // A draft has fewer pixels of the same scene: an edge stays where it was.
    let block = plain([40; 3], |_| 1.0);
    let volume = upload(&block);
    let camera = Camera {
        field: [80.0, 60.0],
        ..Camera::fit(
            volume.shape(),
            ViewFrom::Anterior,
            Projection::Orthographic,
            size,
        )
    };
    let mode = project(SlabMode::Mean);
    assert_eq!(DRAFT.size([65, 48]), [33, 24]);
    let full = RaycastJob::new(&volume, camera, mode.clone(), FULL);
    let draft = RaycastJob::new(&volume, camera, mode, DRAFT);
    assert!(draft.gap > full.gap);
    let covered = |job: &RaycastJob, size: [u32; 2]| {
        let shown = drawn(raycaster(), job, size);
        let inside = shown.iter().filter(|v| v[0] == 1.0).count();
        inside as f64 / shown.len() as f64
    };
    assert_eq!(covered(&full, size), covered(&draft, DRAFT.size(size)));
}

#[test]
fn shaders_are_made_in_the_background() {
    let (device, queue) = gpu_or_skip!();
    let data = tilted([31, 27, 15], noise);
    let volume = in_bricks(&data, 24);
    let caster = std::sync::Arc::new(Raycaster::new(device).unwrap());
    let modes = [project(SlabMode::Max), colorful(None)];
    let ready = |masked| {
        modes
            .each_ref()
            .map(|m| caster.is_ready(&volume, m, masked))
    };
    assert_eq!((ready(false), ready(true)), ([false; 2], [false; 2]));
    let thread = caster.prepare_in_background(device, queue, &volume, false);
    // Drawing meanwhile gives the same picture, whichever thread makes the shader.
    let size = [40, 30];
    let camera = cameras(volume.shape(), size)[1];
    for mode in &modes {
        let job = RaycastJob::new(&volume, camera, mode.clone(), FULL);
        assert!(drawn(&caster, &job, size) == drawn(raycaster(), &job, size));
    }
    let made = thread.join().unwrap().unwrap();
    assert_eq!((ready(false), ready(true)), ([true; 2], [false; 2]));
    assert_eq!(made.len(), 3);
    assert!(made.iter().all(|p| p.bricks == 4 && p.pass_samples > 0));
    // Nothing is made twice.
    let again = caster.prepare(device, queue, &volume, false).unwrap();
    assert_eq!(made, again);

    let one = upload(&data);
    assert!(caster.prepare(device, queue, &one, true).is_ok());
    let most = in_bricks(&plain([33, 33, 65], |_| 1.0), 17);
    assert_eq!(most.brick_count(), 16);
    assert!(matches!(
        caster.prepare(device, queue, &most, true),
        Err(RenderError::Unsupported { .. })
    ));
}

/// Neither colours nor picking need targets for values.
#[test]
fn colours_where_values_cannot_be_drawn() {
    let (device, queue) = gpu_or_skip!();
    let size = [40, 30];
    let without = Raycaster::with_format(device, ScalarFormat::R16Float);
    let volume = upload(&tilted([4; 3], |i| 30000.0 + i as f32));
    let shape = volume.shape();
    let camera = Camera::fit(shape, ViewFrom::Right, Projection::Orthographic, size);
    let job = RaycastJob::new(&volume, camera, project(SlabMode::Max), FULL);
    let target = without.target(device, &job.mode, size);
    assert!(matches!(target, Err(RenderError::Unsupported { .. })));
    drawn(
        &without,
        &RaycastJob::new(&volume, camera, colorful(None), FULL),
        size,
    );
    let found = without.pick(device, queue, &job, size, [19.5, 14.5]);
    assert!(found.unwrap().unwrap().value > 30000.0);
}

/// What adapters do that can render to no float format: nothing is lost.
#[test]
fn projections_as_bits_are_the_same() {
    let (device, _) = gpu_or_skip!();
    let data = tilted([31, 27, 15], |i| noise(i) * 250.7 + 200_000.0);
    let volume = upload(&data);
    let size = [40, 30];
    let camera = Camera::fit(
        volume.shape(),
        ViewFrom::Right,
        Projection::Orthographic,
        size,
    );
    let bits = Raycaster::with_format(device, ScalarFormat::R32Uint);
    for mode in MODES {
        let job = RaycastJob::new(&volume, camera, project(mode), FULL);
        let exact = drawn(raycaster(), &job, size);
        let same = drawn(&bits, &job, size);
        assert!(exact.iter().any(|v| v[0] > 200_000.0));
        for (a, b) in exact.iter().zip(&same) {
            // Two shaders, whose compilers may round differently.
            assert!((a[0] - b[0]).abs() <= 0.1, "{mode:?}: {a:?} {b:?}");
        }
    }
    drawn(
        &bits,
        &RaycastJob::new(&volume, camera, colorful(None), FULL),
        size,
    );
}

#[test]
fn bad_input_gives_typed_errors() {
    let (device, queue) = gpu_or_skip!();
    let data = plain([8; 3], |_| 1.0);
    let volume = upload(&data);
    let size = [8, 8];
    let camera = Camera::fit(
        volume.shape(),
        ViewFrom::Anterior,
        Projection::Orthographic,
        size,
    );
    let good = RaycastJob::new(&volume, camera, project(SlabMode::Max), FULL);
    let target = raycaster().target(device, &good.mode, size).unwrap();
    let run = |job: &RaycastJob| raycaster().submit_job(device, queue, job, &target);
    assert_eq!(run(&good), Ok(()));
    for gap in [0.0, -1.0, f64::NAN, f64::INFINITY, 1e-5] {
        let result = run(&RaycastJob {
            gap,
            ..good.clone()
        });
        assert!(
            matches!(result, Err(RenderError::InvalidRaycast(_))),
            "{gap}"
        );
    }
    let flat = CropBox {
        center: [0.0; 3],
        half_axes: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [1.0, 1.0, 0.0]],
    };
    let cropped = RaycastJob {
        crop: Some(flat),
        ..good.clone()
    };
    assert_eq!(run(&cropped), Err(RenderError::DegenerateGeometry));
    let other = VolumeMask::upload(device, queue, [8, 8, 7], &[u64::MAX; 56]).unwrap();
    let masked = RaycastJob {
        mask: Some(&other),
        ..good.clone()
    };
    assert!(matches!(run(&masked), Err(RenderError::InvalidRaycast(_))));
    assert!(matches!(
        VolumeMask::upload(device, queue, [8; 3], &[1; 63]),
        Err(RenderError::BufferSize { .. })
    ));
    let colors = RaycastJob {
        mode: colorful(None),
        ..good.clone()
    };
    assert!(matches!(run(&colors), Err(RenderError::Unsupported { .. })));
    let glaring = Shading {
        ambient: 2.0,
        ..Default::default()
    };
    let colors = RaycastJob {
        mode: colorful(Some(glaring)),
        ..good.clone()
    };
    let target = raycaster().target(device, &colors.mode, size).unwrap();
    assert!(matches!(
        raycaster().submit_job(device, queue, &colors, &target),
        Err(RenderError::InvalidRaycast(_))
    ));
    assert!(matches!(
        raycaster().target(device, &good.mode, [0, 4]),
        Err(RenderError::Empty(_))
    ));
    assert!(matches!(
        raycaster().pick(device, queue, &good, size, [f64::NAN, 0.0]),
        Err(RenderError::InvalidRaycast(_))
    ));
}

// Bodies and surfaces

const BALL: f64 = 10.0;

/// A ball around `center` in voxels of its own, which lie askew in the volume.
fn ball(center: Vec3) -> Bodies {
    let (device, queue) = gpu().unwrap();
    let (s, c) = 0.4f64.sin_cos();
    let steps = [
        times(0.8, [c, s, 0.0]),
        times(0.7, [-s, c, 0.0]),
        [0.0, 0.0, 0.9],
    ];
    let dims = [34, 38, 30];
    let half = dims.map(|n| f64::from(n - 1) / 2.0);
    let place = |v: Vec3| (0..3).fold(center, |p, i| add(p, v[i] - half[i], steps[i]));
    let [nx, ny, _] = dims;
    let depth: Vec<[u8; 4]> = (0..dims.iter().product::<u32>())
        .map(|i| [i % nx, i / nx % ny, i / (nx * ny)].map(f64::from))
        .map(|v| {
            let d = add(place(v), -1.0, center);
            let inside = BALL - inner(d, d).sqrt();
            // In the second place, so that the colours cannot be mixed up.
            [0, (127.5 + 50.0 * inside).round() as u8, 0, 0]
        })
        .collect();
    Bodies::upload(device, queue, dims, place([0.0; 3]), steps, &depth).unwrap()
}

/// Where a ray meets that ball, and how much it faces the viewer there.
fn meets(ray: Ray, center: Vec3) -> Option<([f64; 2], f64)> {
    let d = add(ray.origin, -1.0, center);
    let nearest = -inner(d, ray.direction);
    let beside = inner(d, d) - nearest * nearest;
    let half = (BALL * BALL - beside).max(0.0).sqrt();
    // Where it touches the edge, a pixel has a bit of both.
    (half > 3.0).then_some(([nearest - half, nearest + half], half / BALL))
}

const LIGHT: Shading = Shading {
    ambient: 0.2,
    diffuse: 0.6,
    specular: 0.1,
    power: 8.0,
};
const RED: [f32; 3] = [0.9, 0.3, 0.2];
const BEHIND: [f64; 3] = [0.1, 0.2, 0.3];

fn shone(facing: f64) -> [f64; 3] {
    RED.map(|c| (f64::from(c) * (0.2 + 0.6 * facing) + 0.1 * facing.powi(8)).min(1.0))
}

fn solids<'a>(bodies: Option<&'a Bodies>, opacity: f32) -> Solids<'a> {
    let paint = Paint {
        color: RED,
        opacity,
    };
    let mut paints = [Paint::default(); MOST_BODIES];
    paints[1] = paint;
    let surface = Isosurface { value: 40.0, paint };
    Solids {
        bodies,
        paints,
        surfaces: [None, bodies.is_none().then_some(surface)],
        light: LIGHT,
        alone: false,
    }
}

/// Clear below 1000 and opaque white from there on.
fn only_high() -> RayMode {
    let clear = [0.0f32, 1000.0].map(|v| point(v, [1.0; 3], 0.0));
    let white = [1000.0f32, 2000.0].map(|v| point(v, [1.0; 3], 1.0));
    look(&[clear, white].concat(), None)
}

#[test]
fn a_translucent_ball_has_two_surfaces_as_the_formula_says() {
    gpu_or_skip!();
    let size = [120, 100];
    let data = tilted([60, 50, 30], |_| 0.0);
    let center = patient(&data, [30.0, 24.0, 14.0]);
    let bodies = ball(center);
    let distance = |i: u32| {
        let v = [i % 60, i / 60 % 50, i / 3000].map(f64::from);
        let d = add(patient(&data, v), -1.0, center);
        inner(d, d).sqrt()
    };
    // The same ball as values, which are 40 at its surface.
    let values = tilted([60, 50, 30], |i| (40.0 + 5.0 * (BALL - distance(i))) as f32);
    for (volume, bodies, tolerance) in [
        (upload(&data), Some(&bodies), 0.012),
        (in_bricks(&data, 32), Some(&bodies), 0.012),
        // Voxels of 2.4 mm make corners.
        (upload(&values), None, 0.05),
        (in_bricks(&values, 32), None, 0.05),
    ] {
        for projection in [
            Projection::Orthographic,
            Projection::Perspective { distance: 90.0 },
        ] {
            let camera = Camera::fit(volume.shape(), ViewFrom::Anterior, projection, size)
                .orbited(0.4, 0.3)
                .unwrap();
            for opacity in [0.0f32, 0.3, 1.0] {
                let job = RaycastJob {
                    solids: Some(solids(bodies, opacity)),
                    ..RaycastJob::new(&volume, camera, only_high(), FULL)
                };
                let shown = drawn(raycaster(), &job, size);
                let (mut met, a) = (0, f64::from(opacity));
                for (i, got) in (0..).zip(&shown) {
                    let pixel = [i % size[0], i / size[0]].map(f64::from);
                    let ray = camera.ray(size, pixel).unwrap();
                    let d = add(ray.origin, -1.0, center);
                    let along = inner(d, ray.direction);
                    let beside = (inner(d, d) - along * along).sqrt();
                    let expected = match meets(ray, center) {
                        Some((_, facing)) => {
                            met += 1;
                            let light = shone(facing);
                            let both = a + (1.0 - a) * a;
                            [0, 1, 2].map(|k| both * light[k] + (1.0 - both) * BEHIND[k])
                        }
                        None if beside > BALL + 1.0 => BEHIND,
                        None => continue,
                    };
                    let error = difference(got, &expected);
                    assert!(
                        error < tolerance,
                        "{projection:?} {opacity} {pixel:?}: {got:?} for {expected:?}"
                    );
                }
                assert!(met > 100, "{met}");
            }
        }
    }
}

#[test]
fn material_in_front_of_a_body_hides_it_and_a_cut_shows_its_inside() {
    let (device, queue) = gpu_or_skip!();
    let center = [20.0; 3];
    let bodies = ball(center);
    // From the front one looks along y.
    let wall = |from: f64, to: f64| {
        let data = plain([41; 3], move |p| {
            if (from..=to).contains(&p[1]) {
                1500.0
            } else {
                0.0
            }
        });
        upload(&data)
    };
    let (front, through) = (wall(2.0, 5.0), wall(20.0, 38.0));
    let camera = Camera {
        focus: center,
        direction: ViewFrom::Anterior.axes()[0],
        up: ViewFrom::Anterior.axes()[1],
        field: [0.1; 2],
        projection: Projection::Orthographic,
    };
    let of = |volume, opacity| RaycastJob {
        solids: Some(solids(Some(&bodies), opacity)),
        ..RaycastJob::new(volume, camera, only_high(), FULL)
    };
    let one = |job: &RaycastJob| drawn(raycaster(), job, [1, 1]).remove(0);
    let close = |got: &[f64], wanted: [f64; 3], what: &str| {
        assert!(
            difference(got, &wanted) < 0.012,
            "{what}: {got:?} {wanted:?}"
        );
    };
    let light = shone(1.0);
    let mix = |a: f64, over: [f64; 3], under: [f64; 3]| {
        [0, 1, 2].map(|k| a * over[k] + (1.0 - a) * under[k])
    };
    close(&one(&of(&front, 1.0)), [1.0; 3], "behind the wall");
    let half = mix(0.4, light, [1.0; 3]);
    close(&one(&of(&through, 0.4)), half, "in front of it");
    let mut alone = of(&front, 0.4);
    alone.solids.as_mut().unwrap().alone = true;
    let twice = mix(0.4, light, mix(0.4, light, BEHIND));
    close(&one(&alone), twice, "without the volume");

    // Cut through its middle: a flat inside, with the light of a surface that faces the viewer.
    let mut cut = of(&front, 1.0);
    cut.crop = Some(CropBox {
        center: [20.0, 30.0, 20.0],
        half_axes: [[20.0, 0.0, 0.0], [0.0, 10.0, 0.0], [0.0, 0.0, 20.0]],
    });
    close(&one(&cut), light, "cut");
    cut.solids = Some(solids(Some(&bodies), 0.4));
    close(&one(&cut), twice, "cut and translucent");

    // A mask hides the volume, not the body.
    let mask = VolumeMask::from_volume(device, queue, &plain([41; 3], |_| 0.0), |_, _| false);
    let mask = mask.unwrap();
    let mut masked = of(&front, 1.0);
    masked.mask = Some(&mask);
    close(&one(&masked), light, "masked");
}

#[test]
fn a_pick_meets_what_is_seen_of_bodies_and_surfaces() {
    let (device, queue) = gpu_or_skip!();
    let center = [20.0; 3];
    let bodies = ball(center);
    let data = plain([41; 3], move |p| {
        let d = add(p, -1.0, center);
        (40.0 + 5.0 * (BALL - inner(d, d).sqrt())) as f32
    });
    let size = [80, 80];
    let mut camera = Camera::fit(
        &VolumeShape::from(&data),
        ViewFrom::Anterior,
        Projection::Orthographic,
        size,
    );
    camera.focus = center;
    for volume in [upload(&data), in_bricks(&data, 24)] {
        for bodies in [Some(&bodies), None] {
            let pick = |opacity, pixel| {
                let job = RaycastJob {
                    solids: Some(solids(bodies, opacity)),
                    ..RaycastJob::new(&volume, camera, only_high(), FULL)
                };
                let found = raycaster().pick(device, queue, &job, size, pixel);
                found.unwrap().map(|p| p.position)
            };
            for pixel in [[39.5, 39.5], [47.0, 33.0], [30.0, 40.0]] {
                let ray = camera.ray(size, pixel).unwrap();
                let ([near, far], _) = meets(ray, center).unwrap();
                // The front of an opaque one, and the back of one through which one sees: with
                // 0.3 each, only both together hide more than half of what is behind.
                for (opacity, at) in [(1.0, near), (0.3, far)] {
                    let found = pick(opacity, pixel).unwrap();
                    let wrong = add(found, -1.0, add(ray.origin, at, ray.direction));
                    let wrong = inner(wrong, wrong).sqrt();
                    assert!(wrong < 0.15, "{opacity} {pixel:?}: {wrong} mm");
                }
                assert_eq!(pick(0.1, pixel), None);
            }
            assert_eq!(pick(1.0, [2.0, 2.0]), None);
        }
    }
}

#[test]
fn solids_that_cannot_be_are_refused() {
    let (device, queue) = gpu_or_skip!();
    let volume = upload(&plain([8; 3], |_| 1.0));
    let size = [8, 8];
    let camera = Camera::fit(
        volume.shape(),
        ViewFrom::Anterior,
        Projection::Orthographic,
        size,
    );
    let refused = |job: &RaycastJob| {
        let target = raycaster().target(device, &job.mode, size).unwrap();
        let result = raycaster().submit_job(device, queue, job, &target);
        assert!(
            matches!(result, Err(RenderError::InvalidRaycast(_))),
            "{result:?}"
        );
    };
    let with = |mode, solids| RaycastJob {
        solids: Some(solids),
        ..RaycastJob::new(&volume, camera, mode, FULL)
    };
    refused(&with(project(SlabMode::Max), solids(None, 0.5)));
    refused(&with(only_high(), solids(None, 1.5)));
    refused(&with(only_high(), solids(None, f32::NAN)));
    let mut nowhere = solids(None, 0.5);
    nowhere.surfaces[0] = Some(Isosurface {
        value: f32::NAN,
        paint: Paint::default(),
    });
    refused(&with(only_high(), nowhere));
    let mut both = with(only_high(), solids(None, 0.5));
    both.top = Some(Top {
        volume: &volume,
        transfer: glow(),
    });
    refused(&both);
    let steps = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    let body = |dims, steps, n| {
        Bodies::upload(device, queue, dims, [0.0; 3], steps, &vec![[0; 4]; n]).map(|_| ())
    };
    assert_eq!(body([2; 3], steps, 8), Ok(()));
    assert!(matches!(
        body([2; 3], steps, 7),
        Err(RenderError::BufferSize { .. })
    ));
    let flat = [steps[0], steps[1], steps[0]];
    assert_eq!(body([2; 3], flat, 8), Err(RenderError::DegenerateGeometry));
    let max = device.limits().max_texture_dimension_3d + 1;
    assert!(matches!(
        body([max, 1, 1], steps, max as usize),
        Err(RenderError::TooLarge { .. })
    ));
}

/// Simple shapes in Hounsfield units: skin, lungs, a spine at the back, ribs, and a heart with
/// contrast medium on the patient's left.
fn chest(n: u32) -> Volume {
    let scale = 320.0 / f64::from(n);
    let mut volume = plain([n, n, n], |p| {
        let q = p.map(|v| (v + 0.5) * scale - 160.0);
        let ball = |c: Vec3, r: Vec3| {
            let d: Vec3 = std::array::from_fn(|i| (q[i] - c[i]) / r[i]);
            inner(d, d).sqrt()
        };
        let body = ball([0.0; 3], [145.0, 100.0, 400.0]);
        let shell = ball([0.0; 3], [122.0, 80.0, 400.0]);
        if body > 1.0 {
            -1000.0
        } else if ball([32.0, -18.0, -20.0], [42.0, 34.0, 50.0]) < 1.0 {
            330.0
        } else if ball([0.0, 62.0, q[2]], [16.0, 14.0, 1.0]) < 1.0 {
            if (q[2] + 160.0) % 28.0 < 22.0 {
                700.0
            } else {
                90.0
            }
        } else if (shell - 1.0).abs() < 0.05 && (q[2] + 0.5 * q[1] + 400.0) % 34.0 < 13.0 {
            900.0
        } else if ball([65.0, 0.0, 0.0], [48.0, 62.0, 130.0]) < 1.0
            || ball([-65.0, 0.0, 0.0], [48.0, 62.0, 130.0]) < 1.0
        {
            let vessels = (q[0] * 0.21).sin() * (q[1] * 0.19).sin() * (q[2] * 0.17).sin();
            if vessels > 0.55 { -150.0 } else { -860.0 }
        } else {
            40.0
        }
    });
    volume.first_slice.origin = [-160.0; 3];
    volume.first_slice.col_spacing = scale;
    volume.first_slice.row_spacing = scale;
    volume.slice_step = [0.0, 0.0, scale];
    volume
}

/// Prints times, and writes pictures to the folder in `VIEWER_PICTURES` if there is one.
#[test]
#[ignore = "for looking at, and for times without other work on the machine"]
fn pictures_and_times() {
    let (device, queue) = gpu_or_skip!();
    let volume = upload(&chest(192));
    let shape = volume.shape();
    let window = Window {
        center: 40.0,
        width: 400.0,
    };
    let far = Projection::Orthographic;
    let near = Projection::Perspective { distance: 600.0 };
    let preset = |p: Preset| RayMode::Volume(p.look(window).unwrap());
    let front = Some(CropBox::voxels(shape, [0, 60, 0], [191; 3]));
    let views = [
        (
            "mip-anterior",
            project(SlabMode::Max),
            ViewFrom::Anterior,
            far,
            None,
        ),
        (
            "bone-anterior",
            preset(Preset::CtBone),
            ViewFrom::Anterior,
            far,
            None,
        ),
        (
            "bone-posterior",
            preset(Preset::CtBone),
            ViewFrom::Posterior,
            near,
            None,
        ),
        (
            "vessels-anterior",
            preset(Preset::CtVessels),
            ViewFrom::Anterior,
            near,
            None,
        ),
        (
            "skin-cropped",
            preset(Preset::CtSkin),
            ViewFrom::Anterior,
            near,
            front,
        ),
        (
            "lungs-anterior",
            preset(Preset::CtLungs),
            ViewFrom::Anterior,
            far,
            None,
        ),
    ];
    for quality in [FULL, DRAFT] {
        let size = quality.size([512, 512]);
        for (name, mode, from, projection, crop) in &views {
            let camera = Camera::fit(shape, *from, *projection, size);
            let camera = Camera {
                field: camera.field.map(|v| v * 0.65),
                ..camera.orbited(0.25, 0.15).unwrap()
            };
            let job = RaycastJob {
                crop: *crop,
                ..RaycastJob::new(&volume, camera, mode.clone(), quality)
            };
            let target = raycaster().target(device, mode, size).unwrap();
            let draw = || {
                let started = Instant::now();
                raycaster()
                    .submit_job(device, queue, &job, &target)
                    .unwrap();
                let _ = device.poll(wgpu::PollType::wait_indefinitely());
                started.elapsed().as_secs_f64() * 1e3
            };
            draw();
            let time = (0..5).map(|_| draw()).fold(f64::INFINITY, f64::min);
            eprintln!("{name}, {size:?}: {time:.1} ms");
            if let Some(folder) = std::env::var_os("VIEWER_PICTURES") {
                let mut ppm = format!("P6 {} {} 255\n", size[0], size[1]).into_bytes();
                for p in read(&target) {
                    ppm.extend((0..3).map(|i| match p[..] {
                        // From -200 to 1000.
                        [v] => ((v + 200.0) / 1200.0 * 255.0).clamp(0.0, 255.0) as u8,
                        _ => (p[i] * 255.0).round() as u8,
                    }));
                }
                let file = format!("{name}-{}.ppm", size[0]);
                std::fs::write(std::path::Path::new(&folder).join(file), ppm).unwrap();
            }
        }
    }
}
