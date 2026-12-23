//! Straightforward f64 implementations of what the shaders do. Used to check the GPU.

use crate::display::{Clut, DisplayParams, Interpolation, Layer};
use crate::reslice::{ReslicePlane, Slab, SlabMode, voxel_mapping};
use crate::{Affine2, RenderError};
use viewer_types::{Frame, Pixels, VoiFunction, Volume};

fn mix(a: f64, b: f64, t: f64) -> f64 {
    a + (b - a) * t
}

fn fetch(frame: &Frame, x: i64, y: i64) -> [f64; 4] {
    let x = x.clamp(0, i64::from(frame.width) - 1) as usize;
    let y = y.clamp(0, i64::from(frame.height) - 1) as usize;
    let i = y * frame.width as usize + x;
    match &frame.pixels {
        Pixels::Gray(v) => [f64::from(v[i]), 0.0, 0.0, 1.0],
        Pixels::Rgba8(v) => std::array::from_fn(|c| f64::from(v[i * 4 + c]) / 255.0),
    }
}

/// Straight-alpha colour of a layer at an image coordinate; alpha 0 outside the image.
fn shade(layer: &Layer<Frame, Clut>, p: [f64; 2]) -> Result<[f64; 4], RenderError> {
    let frame = layer.image;
    let inside = |v: f64, n: u32| v >= -0.5 && v < f64::from(n) - 0.5;
    if !inside(p[0], frame.width) || !inside(p[1], frame.height) {
        return Ok([0.0; 4]);
    }
    let v = match layer.interpolation {
        Interpolation::Nearest => fetch(
            frame,
            (p[0] + 0.5).floor() as i64,
            (p[1] + 0.5).floor() as i64,
        ),
        Interpolation::Linear => {
            let (x, y) = (p[0].floor(), p[1].floor());
            let (fx, fy) = (p[0] - x, p[1] - y);
            let at = |dx, dy| fetch(frame, x as i64 + dx, y as i64 + dy);
            let (a, b, c, d) = (at(0, 0), at(1, 0), at(0, 1), at(1, 1));
            std::array::from_fn(|i| mix(mix(a[i], b[i], fx), mix(c[i], d[i], fx), fy))
        }
    };
    let invert = frame.inverted ^ layer.invert;
    let flip = |g: f64| if invert { 1.0 - g } else { g };
    if matches!(frame.pixels, Pixels::Rgba8(_)) {
        return Ok([flip(v[0]), flip(v[1]), flip(v[2]), v[3]]);
    }
    let shown = match layer.voi {
        VoiFunction::Lut => frame.voi_lut.as_ref().map(|lut| lut.fraction(v[0])),
        function => layer.window.apply(function, v[0]),
    };
    let g = flip(shown.ok_or(RenderError::MissingVoiLut)?);
    Ok(match layer.clut {
        Some(clut) => clut.0[(g * 255.0 + 0.5).floor() as usize].map(|c| f64::from(c) / 255.0),
        None => [g, g, g, 1.0],
    })
}

/// RGB in 0..=1 for every viewport pixel, row-major.
pub fn render(
    params: &DisplayParams<Frame, Clut>,
    viewport: [u32; 2],
) -> Result<Vec<[f64; 3]>, RenderError> {
    let to_pixel: Affine2 = params.view.screen_to_pixel(viewport.map(f64::from));
    let mut out = Vec::with_capacity(viewport[0] as usize * viewport[1] as usize);
    for y in 0..viewport[1] {
        for x in 0..viewport[0] {
            let p = to_pixel.apply([f64::from(x) + 0.5, f64::from(y) + 0.5]);
            let mut rgb = params.background.map(f64::from);
            let mut blend = |c: [f64; 4], opacity: f64| {
                rgb = std::array::from_fn(|i| mix(rgb[i], c[i], c[3] * opacity));
            };
            blend(shade(&params.base, p)?, 1.0);
            if let Some(o) = &params.overlay {
                blend(
                    shade(&o.layer, o.pixel_from_base.apply(p))?,
                    f64::from(o.opacity),
                );
            }
            out.push(rgb);
        }
    }
    Ok(out)
}

fn trilinear(volume: &Volume, v: [f64; 3]) -> f64 {
    let lo = v.map(f64::floor);
    let f: [f64; 3] = std::array::from_fn(|i| v[i] - lo[i]);
    let mut sum = 0.0;
    for corner in 0..8usize {
        let mut weight = 1.0;
        let mut index = [0usize; 3];
        for i in 0..3 {
            let hi = corner >> i & 1;
            weight *= if hi == 1 { f[i] } else { 1.0 - f[i] };
            index[i] = (lo[i] as i64 + hi as i64).clamp(0, i64::from(volume.dims[i]) - 1) as usize;
        }
        let [nx, ny, _] = volume.dims.map(|n| n as usize);
        sum += weight * f64::from(volume.voxels[index[0] + nx * (index[1] + ny * index[2])]);
    }
    sum
}

pub fn reslice(
    volume: &Volume,
    plane: &ReslicePlane,
    slab: &Slab,
    outside: f32,
) -> Result<Vec<f64>, RenderError> {
    reslice_draft(volume, plane, slab, outside, 1)
}

/// With [`crate::ResliceJob::every`].
pub fn reslice_draft(
    volume: &Volume,
    plane: &ReslicePlane,
    slab: &Slab,
    outside: f32,
    every: u32,
) -> Result<Vec<f64>, RenderError> {
    let chosen = slab.chosen(every)?;
    let map = voxel_mapping(volume, plane, slab)?;
    let mut out = Vec::with_capacity(plane.size[0] as usize * plane.size[1] as usize);
    for row in 0..plane.size[1] {
        for col in 0..plane.size[0] {
            let samples: Vec<f64> = (0..chosen.count)
                .map(|j| chosen.first + j * chosen.every)
                .map(|k| map.at(f64::from(col), f64::from(row), f64::from(k)))
                .filter(|v| (0..3).all(|i| v[i] >= -0.5 && v[i] <= f64::from(volume.dims[i]) - 0.5))
                .map(|v| trilinear(volume, v))
                .collect();
            out.push(match slab.mode {
                _ if samples.is_empty() => f64::from(outside),
                SlabMode::Mean => samples.iter().sum::<f64>() / samples.len() as f64,
                SlabMode::Max => samples.iter().copied().fold(f64::NEG_INFINITY, f64::max),
                SlabMode::Min => samples.iter().copied().fold(f64::INFINITY, f64::min),
            });
        }
    }
    Ok(out)
}
