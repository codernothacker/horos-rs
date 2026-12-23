use crate::RenderError;
use viewer_types::PlaneGeometry;

/// `p -> m * p + t`, with `m` stored by rows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Affine2 {
    pub m: [[f64; 2]; 2],
    pub t: [f64; 2],
}

impl Affine2 {
    pub const IDENTITY: Self = Self {
        m: [[1.0, 0.0], [0.0, 1.0]],
        t: [0.0, 0.0],
    };

    pub fn apply(&self, p: [f64; 2]) -> [f64; 2] {
        std::array::from_fn(|i| self.m[i][0] * p[0] + self.m[i][1] * p[1] + self.t[i])
    }

    /// The transform that applies `first`, then `self`.
    pub fn after(&self, first: &Self) -> Self {
        let m = std::array::from_fn(|r| {
            std::array::from_fn(|c| self.m[r][0] * first.m[0][c] + self.m[r][1] * first.m[1][c])
        });
        Self {
            m,
            t: self.apply(first.t),
        }
    }
}

/// How an image is placed in a viewport.
///
/// Screen coordinates are physical pixels from the viewport's top-left corner, so the centre
/// of the first screen pixel is `(0.5, 0.5)`. Image coordinates are `(column, row)` with
/// integers at pixel centres. The image is flipped, then rotated, then scaled.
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
    /// Row spacing / column spacing: how tall a pixel is relative to its width.
    pub pixel_aspect: f64,
}

impl ViewTransform {
    /// Whole image visible and centred, unrotated.
    pub fn fit(image: [u32; 2], pixel_aspect: f64, viewport: [f64; 2]) -> Self {
        let mut view = Self {
            center: [0.0; 2],
            zoom: 1.0,
            rotation: 0.0,
            flip_h: false,
            flip_v: false,
            pixel_aspect,
        };
        view.refit(image, viewport);
        view
    }

    /// Re-centres and rescales to show the whole image, keeping rotation and flips.
    pub fn refit(&mut self, image: [u32; 2], viewport: [f64; 2]) {
        self.center = image.map(|n| (f64::from(n) - 1.0) / 2.0);
        let (w, h) = (f64::from(image[0]), f64::from(image[1]) * self.pixel_aspect);
        let (s, c) = (self.rotation.sin().abs(), self.rotation.cos().abs());
        let zoom = (viewport[0] / (w * c + h * s)).min(viewport[1] / (w * s + h * c));
        self.zoom = if zoom.is_finite() && zoom > 0.0 {
            zoom
        } else {
            1.0
        };
    }

    pub fn validate(&self) -> Result<(), RenderError> {
        let ok = |v: f64| v.is_finite() && v > 0.0;
        if ok(self.zoom)
            && ok(self.pixel_aspect)
            && self.rotation.is_finite()
            && self.center.iter().all(|v| v.is_finite())
        {
            Ok(())
        } else {
            Err(RenderError::InvalidView)
        }
    }

    fn signs(&self) -> [f64; 2] {
        [self.flip_h, self.flip_v].map(|f| if f { -1.0 } else { 1.0 })
    }

    pub fn pixel_to_screen(&self, viewport: [f64; 2]) -> Affine2 {
        let (s, c) = self.rotation.sin_cos();
        let [fx, fy] = self.signs();
        let (kx, ky) = (self.zoom * fx, self.zoom * fy * self.pixel_aspect);
        let linear = Affine2 {
            m: [[c * kx, -s * ky], [s * kx, c * ky]],
            t: [0.0; 2],
        };
        let moved = linear.apply(self.center);
        Affine2 {
            t: std::array::from_fn(|i| viewport[i] / 2.0 - moved[i]),
            ..linear
        }
    }

    pub fn screen_to_pixel(&self, viewport: [f64; 2]) -> Affine2 {
        let (s, c) = self.rotation.sin_cos();
        let [fx, fy] = self.signs();
        let (kx, ky) = (fx / self.zoom, fy / (self.zoom * self.pixel_aspect));
        let linear = Affine2 {
            m: [[c * kx, s * kx], [-s * ky, c * ky]],
            t: [0.0; 2],
        };
        let moved = linear.apply(viewport.map(|v| v / 2.0));
        Affine2 {
            t: std::array::from_fn(|i| self.center[i] - moved[i]),
            ..linear
        }
    }

    /// Moves the image by a screen-space distance.
    pub fn pan(&mut self, delta: [f64; 2]) {
        let moved = self.screen_to_pixel([0.0; 2]);
        let d = Affine2 {
            t: [0.0; 2],
            ..moved
        }
        .apply(delta);
        self.center = std::array::from_fn(|i| self.center[i] - d[i]);
    }

    /// Scales while keeping the image point under `anchor` (screen coordinates) still.
    pub fn zoom_about(&mut self, factor: f64, anchor: [f64; 2], viewport: [f64; 2]) {
        let before = self.screen_to_pixel(viewport).apply(anchor);
        self.zoom *= factor;
        let after = self.screen_to_pixel(viewport).apply(anchor);
        self.center = std::array::from_fn(|i| self.center[i] + before[i] - after[i]);
    }
}

/// Maps pixel coordinates of `base` to those of `overlay`, for fusing two image planes.
/// Points are projected along the overlay's normal, so the planes should be parallel.
pub fn plane_pixel_map(base: &PlaneGeometry, overlay: &PlaneGeometry) -> Affine2 {
    let at = |c, r| {
        let (x, y, _) = overlay.patient_to_pixel(base.pixel_to_patient(c, r));
        [x, y]
    };
    let (o, x, y) = (at(0.0, 0.0), at(1.0, 0.0), at(0.0, 1.0));
    Affine2 {
        m: std::array::from_fn(|i| [x[i] - o[i], y[i] - o[i]]),
        t: o,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const VP: [f64; 2] = [800.0, 600.0];

    fn close(a: [f64; 2], b: [f64; 2]) {
        assert!(
            (a[0] - b[0]).abs() < 1e-8 && (a[1] - b[1]).abs() < 1e-8,
            "{a:?} != {b:?}"
        );
    }

    fn busy() -> ViewTransform {
        ViewTransform {
            center: [100.0, 37.5],
            zoom: 2.7,
            rotation: 0.6,
            flip_h: true,
            flip_v: false,
            pixel_aspect: 1.8,
        }
    }

    #[test]
    fn round_trip_for_every_flip() {
        for (flip_h, flip_v) in [(false, false), (true, false), (false, true), (true, true)] {
            let v = ViewTransform {
                flip_h,
                flip_v,
                ..busy()
            };
            for p in [[0.0, 0.0], [13.25, 499.0], [-20.0, 7.0]] {
                let s = v.pixel_to_screen(VP).apply(p);
                close(v.screen_to_pixel(VP).apply(s), p);
            }
            close(v.pixel_to_screen(VP).apply(v.center), [400.0, 300.0]);
        }
    }

    #[test]
    fn unit_zoom_maps_pixel_centres_to_screen_pixel_centres() {
        let v = ViewTransform::fit([800, 600], 1.0, VP);
        assert_eq!(v.zoom, 1.0);
        close(v.pixel_to_screen(VP).apply([0.0, 0.0]), [0.5, 0.5]);
        close(v.pixel_to_screen(VP).apply([799.0, 599.0]), [799.5, 599.5]);
    }

    #[test]
    fn rotation_is_clockwise_and_flip_comes_first() {
        let mut v = ViewTransform::fit([101, 101], 1.0, VP);
        v.zoom = 1.0;
        v.rotation = std::f64::consts::FRAC_PI_2;
        // One column right of centre appears below centre.
        close(v.pixel_to_screen(VP).apply([51.0, 50.0]), [400.0, 301.0]);
        v.flip_h = true;
        close(v.pixel_to_screen(VP).apply([51.0, 50.0]), [400.0, 299.0]);
    }

    #[test]
    fn fit_respects_aspect_and_rotation() {
        let mut v = ViewTransform::fit([100, 100], 3.0, VP);
        assert!((v.zoom - 2.0).abs() < 1e-12);
        v.rotation = std::f64::consts::FRAC_PI_2;
        v.refit([100, 100], VP);
        assert!((v.zoom - 800.0 / 300.0).abs() < 1e-9);
    }

    #[test]
    fn pan_and_zoom_track_the_pointer() {
        let mut v = busy();
        let p = v.screen_to_pixel(VP).apply([120.0, 80.0]);
        v.pan([33.0, -12.0]);
        close(v.screen_to_pixel(VP).apply([153.0, 68.0]), p);
        v.zoom_about(1.7, [153.0, 68.0], VP);
        close(v.screen_to_pixel(VP).apply([153.0, 68.0]), p);
    }

    #[test]
    fn invalid_views_are_rejected() {
        for zoom in [0.0, -1.0, f64::NAN] {
            assert!(ViewTransform { zoom, ..busy() }.validate().is_err());
        }
        assert!(busy().validate().is_ok());
    }

    #[test]
    fn plane_map_follows_patient_space() {
        let base = PlaneGeometry {
            origin: [0.0; 3],
            row_dir: [1.0, 0.0, 0.0],
            col_dir: [0.0, 1.0, 0.0],
            col_spacing: 0.5,
            row_spacing: 0.5,
        };
        let pet = PlaneGeometry {
            origin: [-10.0, 4.0, 0.0],
            col_spacing: 4.0,
            row_spacing: 2.0,
            ..base
        };
        close(plane_pixel_map(&base, &pet).apply([20.0, 40.0]), [5.0, 8.0]);
    }
}
