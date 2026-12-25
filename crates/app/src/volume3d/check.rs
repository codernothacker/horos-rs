//! The picture as the CPU computes it from the volume in main memory, for `--flow` and the
//! tests. It follows the description of the ray caster in `viewer-render` and shares no code
//! with it.

use super::gpu::{Detail, Wanted, display};
use super::scene::Scene;
use crate::mpr::look::{CLUTS, Opacity};
use viewer_render::{Clut, FULL, Projection, RayMode, SlabMode, reference};
use viewer_types::{Frame, Pixels, Vec3, VoiFunction, Volume, dot};
use viewer_volume_edit::VolumeEdit;

/// What should be on the screen at some pixels.
pub struct Reference {
    /// Left, top, width and height in screen pixels.
    pub place: [u32; 4],
    pub points: Vec<Point>,
}

pub struct Point {
    /// Within the picture.
    pub pixel: [u32; 2],
    /// 0 to 1.
    pub color: [f64; 3],
}

impl Scene {
    /// The full picture, at every `step`th pixel of every `step`th row. Text on top is not
    /// included. A draft is an error.
    pub fn reference(&self, step: u32) -> Result<Reference, String> {
        let shown = self.picture.shown().ok_or("there is no picture")?;
        if !shown.is_full() {
            return Err("the picture is a draft".into());
        }
        if self.detail != Detail::Full {
            return Err("the volume has half the resolution".into());
        }
        let [_, _, width, height] = self.place;
        if shown.wanted.size != [width, height] {
            return Err("the picture has another size".into());
        }
        let hidden = match (&shown.wanted.mask, self.cuts.edit()) {
            (Some(_), Some(edit)) => Some(edit),
            (Some(_), None) => return Err("the cuts are changing".into()),
            (None, _) => None,
        };
        let rays = Rays::new(self.volume.volume(), &shown.wanted, hidden)?;
        let mut pixels = Vec::new();
        for y in (0..height).step_by(step.max(1) as usize) {
            pixels.extend((0..width).step_by(step.max(1) as usize).map(|x| [x, y]));
        }
        let results: Vec<[f64; 3]> = pixels.iter().map(|p| rays.pixel(*p)).collect();
        let colors = match &shown.wanted.mode {
            RayMode::Volume(_) => results,
            // Values, which get their colours from the window.
            RayMode::Projection { .. } => {
                let size = [pixels.len() as u32, 1];
                let frame = Frame {
                    width: size[0],
                    height: size[1],
                    pixels: Pixels::Gray(results.iter().map(|r| r[0] as f32).collect()),
                    inverted: false,
                    geometry: None,
                    pixel_spacing: None,
                    default_window: None,
                    voi_function: VoiFunction::Linear,
                    voi_lut: None,
                };
                let tables: Vec<Clut> = CLUTS.iter().map(|c| c.table(Opacity::Solid)).collect();
                let inverted = self.volume.inverted();
                let viewport = size.map(f64::from);
                let params = display(&frame, size, viewport, &self.look, inverted, |i| &tables[i]);
                reference::render(&params, size).map_err(|e| e.to_string())?
            }
        };
        let points = pixels.into_iter().zip(colors);
        Ok(Reference {
            place: self.place,
            points: points
                .map(|(pixel, color)| Point { pixel, color })
                .collect(),
        })
    }
}

fn times(n: f64, a: Vec3) -> Vec3 {
    a.map(|v| n * v)
}

fn add(a: Vec3, n: f64, b: Vec3) -> Vec3 {
    std::array::from_fn(|i| a[i] + n * b[i])
}

fn cross(a: Vec3, b: Vec3) -> Vec3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn unit(a: Vec3) -> Vec3 {
    times(1.0 / dot(a, a).sqrt(), a)
}

/// Millimetres of a step along columns, rows and slices.
fn axes(volume: &Volume) -> [Vec3; 3] {
    let g = &volume.first_slice;
    [
        times(g.col_spacing, g.row_dir),
        times(g.row_spacing, g.col_dir),
        volume.slice_step,
    ]
}

struct Rays<'a> {
    volume: &'a Volume,
    wanted: &'a Wanted,
    cuts: Option<&'a VolumeEdit>,
    axes: [Vec3; 3],
    /// The voxel index along each axis is the product with these, from the first voxel.
    to_voxel: [Vec3; 3],
    gap: f64,
    right: Vec3,
    up: Vec3,
    forward: Vec3,
    /// A change per mm from which on a surface is lit in full.
    steep: f64,
}

impl<'a> Rays<'a> {
    fn new(
        volume: &'a Volume,
        wanted: &'a Wanted,
        cuts: Option<&'a VolumeEdit>,
    ) -> Result<Self, String> {
        let axes = axes(volume);
        let [x, y, z] = axes;
        let size = dot(x, cross(y, z));
        if size == 0.0 {
            return Err("the volume is flat".into());
        }
        let nearest = axes.map(|a| dot(a, a).sqrt()).into_iter();
        let nearest = nearest.fold(f64::MAX, f64::min);
        let (low, high) = volume
            .voxels
            .iter()
            .fold((f32::MAX, f32::MIN), |(a, b), v| (a.min(*v), b.max(*v)));
        let camera = &wanted.camera;
        let forward = unit(camera.direction);
        let right = unit(cross(forward, camera.up));
        Ok(Self {
            to_voxel: [cross(y, z), cross(z, x), cross(x, y)].map(|v| times(1.0 / size, v)),
            axes,
            gap: wanted.job(FULL).gap,
            up: cross(right, forward),
            right,
            forward,
            steep: f64::from(high - low) * 1e-3 / nearest,
            volume,
            wanted,
            cuts,
        })
    }

    fn value(&self, v: Vec3) -> f64 {
        let dims = self.volume.dims.map(|n| n as usize);
        let place = |i: usize| {
            let at = v[i].clamp(0.0, dims[i] as f64 - 1.0);
            let low = at.floor() as usize;
            (low, (low + 1).min(dims[i] - 1), at - at.floor())
        };
        let (x, y, z) = (place(0), place(1), place(2));
        let mix = |a: f64, b: f64, part: f64| a + (b - a) * part;
        let row = |y: usize, z: usize| {
            let at = |x: usize| f64::from(self.volume.voxels[x + dims[0] * (y + dims[1] * z)]);
            mix(at(x.0), at(x.1), x.2)
        };
        let slice = |z: usize| mix(row(y.0, z), row(y.1, z), y.2);
        mix(slice(z.0), slice(z.1), z.2)
    }

    /// The part of a ray within three pairs of parallel faces.
    fn within(
        from: Vec3,
        along: Vec3,
        center: Vec3,
        half: [Vec3; 3],
        mut part: [f64; 2],
    ) -> [f64; 2] {
        for i in 0..3 {
            let n = unit(cross(half[(i + 1) % 3], half[(i + 2) % 3]));
            let reach = dot(n, half[i]).abs();
            let (height, speed) = (dot(n, add(from, -1.0, center)), dot(n, along));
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

    /// The value in all three numbers, or red, green and blue.
    fn pixel(&self, pixel: [u32; 2]) -> [f64; 3] {
        let camera = &self.wanted.camera;
        let place: [f64; 2] = std::array::from_fn(|i| {
            let part = (f64::from(pixel[i]) + 0.5) / f64::from(self.wanted.size[i]) - 0.5;
            part * camera.field[i]
        });
        let on_plane = add(add(camera.focus, place[0], self.right), -place[1], self.up);
        let (from, along, start) = match camera.projection {
            Projection::Orthographic => (on_plane, self.forward, -1e9),
            Projection::OffAxis { distance, shift } => {
                let eye = add(camera.focus, -distance, self.forward);
                let eye = add(eye, shift, self.right);
                (eye, unit(add(on_plane, -1.0, eye)), 0.0)
            }
            Projection::Perspective { distance } => {
                let eye = add(camera.focus, -distance, self.forward);
                (eye, unit(add(on_plane, -1.0, eye)), 0.0)
            }
        };
        let dims = self.volume.dims.map(f64::from);
        let half: [Vec3; 3] = std::array::from_fn(|i| times(dims[i] / 2.0, self.axes[i]));
        let first = self.volume.first_slice.origin;
        let middle = (0..3).fold(first, |c, i| add(c, (dims[i] - 1.0) / 2.0, self.axes[i]));
        let mut part = Self::within(from, along, middle, half, [start, 1e9]);
        if let Some(crop) = &self.wanted.crop {
            part = Self::within(from, along, crop.center, crop.half_axes, part);
        }
        let length = part[1] - part[0];
        let count = if length > 0.0 {
            (length / self.gap - 1e-3).ceil().max(1.0) as usize
        } else {
            0
        };
        let step = length / count.max(1) as f64;
        let samples = (0..count).map(|j| {
            let p = add(from, part[0] + (j as f64 + 0.5) * step, along);
            let from_first = add(p, -1.0, first);
            self.to_voxel.map(|row| dot(row, from_first))
        });
        // A sample belongs to the nearest voxel, and is not there when that is hidden.
        let samples = samples.filter(|v| {
            let near = |i: usize| (v[i] + 0.5).floor().clamp(0.0, dims[i] - 1.0) as u32;
            self.cuts
                .is_none_or(|c| c.is_shown([near(0), near(1), near(2)]))
        });
        match &self.wanted.mode {
            RayMode::Projection { mode, outside } => {
                let values: Vec<f64> = samples.map(|v| self.value(v)).collect();
                if values.is_empty() {
                    return [f64::from(*outside); 3];
                }
                let count = values.len() as f64;
                let values = values.into_iter();
                [match mode {
                    SlabMode::Mean => values.sum::<f64>() / count,
                    SlabMode::Max => values.fold(f64::MIN, f64::max),
                    SlabMode::Min => values.fold(f64::MAX, f64::min),
                }; 3]
            }
            RayMode::Volume(look) => {
                let (mut clear, mut color) = (1.0, [0.0; 3]);
                for v in samples {
                    let [r, g, b, a] = look.transfer.at(self.value(v));
                    let mut rgb = [r, g, b];
                    if a <= 0.0 {
                        continue;
                    }
                    if let Some(light) = &look.shading {
                        let change: Vec3 = std::array::from_fn(|i| {
                            let mut e = [0.0; 3];
                            e[i] = 1.0;
                            self.value(add(v, 1.0, e)) - self.value(add(v, -1.0, e))
                        });
                        // The change along an axis of the volume is the slope times that axis.
                        let slope =
                            (0..3).fold([0.0; 3], |s, i| add(s, change[i], self.to_voxel[i]));
                        let size = dot(slope, slope).sqrt();
                        if size > 0.0 {
                            let facing = dot(slope, along).abs() / size;
                            let gloss = facing.powf(f64::from(light.power));
                            let gloss = f64::from(light.specular) * gloss;
                            let lit = f64::from(light.ambient) + f64::from(light.diffuse) * facing;
                            let strength = (size / self.steep).min(1.0);
                            rgb = rgb.map(|c| c + ((c * lit + gloss).min(1.0) - c) * strength);
                        }
                    }
                    let opacity = 1.0 - (1.0 - a).powf(step);
                    for i in 0..3 {
                        color[i] += clear * opacity * rgb[i];
                    }
                    clear *= 1.0 - opacity;
                }
                let behind = look.background.map(f64::from);
                std::array::from_fn(|i| color[i] + clear * behind[i])
            }
        }
    }
}
