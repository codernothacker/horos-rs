//! Image to screen mapping.
//!
//! This has the same fields, meaning and arithmetic as `viewer_render::ViewTransform`, which
//! cannot be used here because that crate depends on wgpu. Copy it field by field:
//! `center`, `zoom`, `rotation`, `flip_h`, `flip_v`, `pixel_aspect`.

/// `p -> m * p + t`, with `m` stored by rows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Affine2 {
    pub m: [[f64; 2]; 2],
    pub t: [f64; 2],
}

impl Affine2 {
    pub fn apply(&self, p: [f64; 2]) -> [f64; 2] {
        let v = self.vector(p);
        [v[0] + self.t[0], v[1] + self.t[1]]
    }

    /// Maps a direction, without the translation.
    pub fn vector(&self, v: [f64; 2]) -> [f64; 2] {
        self.m.map(|row| row[0] * v[0] + row[1] * v[1])
    }
}

/// How an image is placed in a viewport. The image is flipped, then rotated, then scaled.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ViewTransform {
    /// Image coordinate shown at the middle of the viewport.
    pub center: [f64; 2],
    /// Screen pixels per image column.
    pub zoom: f64,
    /// Clockwise on screen, radians.
    pub rotation: f64,
    pub flip_h: bool,
    pub flip_v: bool,
    /// Row spacing / column spacing.
    pub pixel_aspect: f64,
}

impl ViewTransform {
    /// Screen pixels per column and per row, negative when flipped.
    fn scales(&self) -> [f64; 2] {
        let sign = |flip| if flip { -1.0 } else { 1.0 };
        [
            self.zoom * sign(self.flip_h),
            self.zoom * sign(self.flip_v) * self.pixel_aspect,
        ]
    }

    pub fn pixel_to_screen(&self, viewport: [f64; 2]) -> Affine2 {
        let (s, c) = self.rotation.sin_cos();
        let [kx, ky] = self.scales();
        let mut map = Affine2 {
            m: [[c * kx, -s * ky], [s * kx, c * ky]],
            t: [0.0; 2],
        };
        let moved = map.vector(self.center);
        map.t = std::array::from_fn(|i| viewport[i] / 2.0 - moved[i]);
        map
    }

    pub fn screen_to_pixel(&self, viewport: [f64; 2]) -> Affine2 {
        let (s, c) = self.rotation.sin_cos();
        let [kx, ky] = self.scales();
        let mut map = Affine2 {
            m: [[c / kx, s / kx], [-s / ky, c / ky]],
            t: [0.0; 2],
        };
        let moved = map.vector(viewport.map(|v| v / 2.0));
        map.t = std::array::from_fn(|i| self.center[i] - moved[i]);
        map
    }

    /// Largest zoom that shows a whole image of `[columns, rows]` at this rotation.
    pub fn fit_zoom(&self, image: [u32; 2], viewport: [f64; 2]) -> f64 {
        let (w, h) = (
            f64::from(image[0]),
            f64::from(image[1]) * self.pixel_aspect,
        );
        let (s, c) = (self.rotation.sin().abs(), self.rotation.cos().abs());
        let zoom = (viewport[0] / (w * c + h * s)).min(viewport[1] / (w * s + h * c));
        if zoom.is_finite() && zoom > 0.0 {
            zoom
        } else {
            1.0
        }
    }
}
