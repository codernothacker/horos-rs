//! Types shared by every crate. No I/O and no UI.
//!
//! Conventions: patient space is DICOM LPS in millimetres. Pixel coordinates are
//! `(column, row)` and an integer coordinate is the *centre* of that pixel.

use std::sync::Arc;

pub type Vec3 = [f64; 3];

pub fn dot(a: Vec3, b: Vec3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

pub fn cross(a: Vec3, b: Vec3) -> Vec3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

/// Position of one image plane in patient space.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlaneGeometry {
    /// Image Position (Patient): centre of pixel (0, 0).
    pub origin: Vec3,
    /// Unit vector along increasing column index.
    pub row_dir: Vec3,
    /// Unit vector along increasing row index.
    pub col_dir: Vec3,
    /// Distance between adjacent columns, mm. DICOM PixelSpacing[1].
    pub col_spacing: f64,
    /// Distance between adjacent rows, mm. DICOM PixelSpacing[0].
    pub row_spacing: f64,
}

impl PlaneGeometry {
    pub fn normal(&self) -> Vec3 {
        cross(self.row_dir, self.col_dir)
    }

    pub fn pixel_to_patient(&self, col: f64, row: f64) -> Vec3 {
        std::array::from_fn(|i| {
            self.origin[i]
                + self.row_dir[i] * col * self.col_spacing
                + self.col_dir[i] * row * self.row_spacing
        })
    }

    /// Returns `(column, row, signed distance from the plane in mm)`.
    pub fn patient_to_pixel(&self, p: Vec3) -> (f64, f64, f64) {
        let d: Vec3 = std::array::from_fn(|i| p[i] - self.origin[i]);
        (
            dot(d, self.row_dir) / self.col_spacing,
            dot(d, self.col_dir) / self.row_spacing,
            dot(d, self.normal()),
        )
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Pixels {
    /// Rescaled modality values (HU, SUV, ...), row-major.
    Gray(Arc<[f32]>),
    /// 8-bit RGBA, row-major, 4 bytes per pixel.
    Rgba8(Arc<[u8]>),
}

/// One decoded frame, ready to display or measure.
#[derive(Clone, Debug)]
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub pixels: Pixels,
    /// MONOCHROME1: invert at display time. Pixel values are never negated.
    pub inverted: bool,
    pub geometry: Option<PlaneGeometry>,
    pub default_window: Option<Window>,
}

/// Contiguous scalar volume. Index = `x + dims[0] * (y + dims[1] * z)`.
#[derive(Clone, Debug)]
pub struct Volume {
    pub dims: [u32; 3],
    pub voxels: Arc<[f32]>,
    /// Geometry of slice 0.
    pub first_slice: PlaneGeometry,
    /// Patient-space offset between consecutive slices. Not necessarily parallel
    /// to the slice normal, so gantry tilt is representable.
    pub slice_step: Vec3,
}

/// DICOM window centre and width.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Window {
    pub center: f64,
    pub width: f64,
}

impl Window {
    /// PS3.3 C.11.2.1.2.1 LINEAR function, as a fraction in 0..=1.
    /// Widths below 1 are treated as 1, the smallest the standard allows.
    pub fn linear(&self, x: f64) -> f64 {
        let (c, w) = (self.center - 0.5, self.width.max(1.0) - 1.0);
        if x <= c - w / 2.0 {
            0.0
        } else if x > c + w / 2.0 {
            1.0
        } else {
            (x - c) / w + 0.5
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pixel_patient_round_trip_on_oblique_plane() {
        let s = std::f64::consts::FRAC_1_SQRT_2;
        let g = PlaneGeometry {
            origin: [10.0, -20.0, 30.0],
            row_dir: [s, s, 0.0],
            col_dir: [0.0, 0.0, -1.0],
            col_spacing: 0.5,
            row_spacing: 2.0,
        };
        let (c, r, d) = g.patient_to_pixel(g.pixel_to_patient(12.25, 7.5));
        assert!((c - 12.25).abs() < 1e-9 && (r - 7.5).abs() < 1e-9 && d.abs() < 1e-9);
    }

    #[test]
    fn linear_window_edges() {
        let w = Window { center: 2048.0, width: 4096.0 };
        assert_eq!((w.linear(0.0), w.linear(4095.0)), (0.0, 1.0));
        let step = Window { center: 5.0, width: 1.0 };
        assert_eq!((step.linear(4.0), step.linear(5.0)), (0.0, 1.0));
    }
}
