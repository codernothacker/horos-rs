//! From where the volume is seen, in patient space. No widgets and no GPU.

use serde::{Deserialize, Serialize};
use viewer_engine::{EdgeLabels, direction_label};
use viewer_render::{Camera, CropBox, Projection, RenderError, ViewFrom};
use viewer_types::{Vec3, dot};

/// Distance of the eye from the focus for a perspective view, in radii of the volume: far
/// enough that nothing lies behind the eye, near enough that depth can be seen.
const EYE: f64 = 3.0;
/// Of the radius. Further in there are only single voxels, further out nothing.
const NEAREST: f64 = 0.004;
const FARTHEST: f64 = 12.0;

/// The ball around the volume.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Body {
    pub center: Vec3,
    pub radius: f64,
}

impl Body {
    pub fn of(whole: &CropBox) -> Self {
        let far = super::crop::corners(whole)
            .map(|c| length(sub(c, whole.center)))
            .into_iter()
            .fold(0.0, f64::max);
        Self {
            center: whole.center,
            radius: far,
        }
    }
}

pub fn sub(a: Vec3, b: Vec3) -> Vec3 {
    std::array::from_fn(|i| a[i] - b[i])
}

pub fn plus(a: Vec3, n: f64, b: Vec3) -> Vec3 {
    std::array::from_fn(|i| a[i] + n * b[i])
}

pub fn length(v: Vec3) -> f64 {
    dot(v, v).sqrt()
}

/// The viewer. The size of the picture is given with each question, as windows change theirs.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Eye {
    /// The point in the middle of the picture. Turning goes around it.
    focus: Vec3,
    direction: Vec3,
    up: Vec3,
    /// What the shorter side of the picture shows at the focus.
    mm: f64,
    pub perspective: bool,
}

/// The six fixed directions with the words for them.
pub const SIDES: [(ViewFrom, &str); 6] = [
    (ViewFrom::Anterior, "Front"),
    (ViewFrom::Posterior, "Back"),
    (ViewFrom::Left, "Left"),
    (ViewFrom::Right, "Right"),
    (ViewFrom::Head, "Head"),
    (ViewFrom::Feet, "Feet"),
];

impl Eye {
    /// All of the volume from the front.
    pub fn new(body: &Body) -> Self {
        let [direction, up] = ViewFrom::Anterior.axes();
        let mut eye = Self {
            focus: body.center,
            direction,
            up,
            mm: 1.0,
            perspective: false,
        };
        eye.fit(body);
        eye
    }

    fn distance(body: &Body) -> f64 {
        EYE * body.radius
    }

    /// Side by which the whole ball is in the picture, whatever direction it is seen from.
    fn whole(&self, body: &Body) -> f64 {
        let r = body.radius;
        if self.perspective {
            let d = Self::distance(body);
            2.0 * r * d / (d * d - r * r).sqrt()
        } else {
            2.0 * r
        }
    }

    pub fn fit(&mut self, body: &Body) {
        self.focus = body.center;
        self.mm = self.whole(body);
    }

    /// 1 when the whole volume just fits.
    pub fn zoom(&self, body: &Body) -> f64 {
        self.whole(body) / self.mm
    }

    pub fn camera(&self, body: &Body, size: [u32; 2]) -> Camera {
        let [w, h] = size.map(|n| f64::from(n.max(1)));
        let pixel = self.mm / w.min(h);
        Camera {
            focus: self.focus,
            direction: self.direction,
            up: self.up,
            field: [w * pixel, h * pixel],
            projection: if self.perspective {
                Projection::Perspective {
                    distance: Self::distance(body),
                }
            } else {
                Projection::Orthographic
            },
        }
    }

    /// The same distance, but the volume in the middle again.
    pub fn look_from(&mut self, from: ViewFrom, body: &Body) {
        [self.direction, self.up] = from.axes();
        self.focus = body.center;
    }

    /// Dragged by this many pixels: the front of the volume follows the pointer. The length
    /// of the shorter side is half a turn.
    pub fn turn(&mut self, by: [f64; 2], body: &Body, size: [u32; 2]) {
        let side = f64::from(size[0].min(size[1]).max(1));
        let [right, down] = by.map(|v| v / side * std::f64::consts::PI);
        if let Ok(camera) = self.camera(body, size).orbited(right, down) {
            (self.direction, self.up) = (camera.direction, camera.up);
        }
    }

    /// Around the vertical line of the picture through the middle: the front goes to the right.
    pub fn turn_by(&mut self, radians: f64, body: &Body) {
        if let Ok(camera) = self.camera(body, [100, 100]).orbited(radians, 0.0) {
            (self.direction, self.up) = (camera.direction, camera.up);
        }
    }

    /// Turns the picture itself, clockwise.
    pub fn roll(&mut self, radians: f64, body: &Body, size: [u32; 2]) {
        if let Ok([right, down, _]) = self.camera(body, size).axes() {
            let (sin, cos) = radians.sin_cos();
            self.up = plus(down.map(|v| -v * cos), -sin, right);
        }
    }

    /// Moves the volume with the pointer.
    pub fn pan(&mut self, by: [f64; 2], body: &Body, size: [u32; 2]) {
        let camera = self.camera(body, size);
        let Ok([right, down, _]) = camera.axes() else {
            return;
        };
        let mm: [f64; 2] =
            std::array::from_fn(|i| by[i] * camera.field[i] / f64::from(size[i].max(1)));
        let new = plus(plus(self.focus, -mm[0], right), -mm[1], down);
        // Never so far that nothing of the volume can be found again.
        if length(sub(new, body.center)) <= 2.0 * body.radius {
            self.focus = new;
        }
    }

    /// Larger for more than 1. What is under the pixel at the depth of the focus stays there.
    pub fn zoom_at(&mut self, factor: f64, pixel: [f64; 2], body: &Body, size: [u32; 2]) {
        let mm = (self.mm / factor).clamp(NEAREST * body.radius, FARTHEST * body.radius);
        if !mm.is_finite() {
            return;
        }
        let from_middle: [f64; 2] =
            std::array::from_fn(|i| pixel[i] - (f64::from(size[i]) - 1.0) / 2.0);
        // As if the picture had grown around its middle and was then moved back.
        let back = from_middle.map(|v| -v * (self.mm / mm - 1.0));
        self.mm = mm;
        self.pan(back, body, size);
    }

    /// For saved values, which can be anything.
    pub fn is_usable(&self, body: &Body) -> bool {
        self.mm.is_finite()
            && (NEAREST..=FARTHEST).contains(&(self.mm / body.radius))
            && length(sub(self.focus, body.center)) <= 2.0 * body.radius
            && self.camera(body, [100, 100]).axes().is_ok()
    }
}

/// Patient directions at the edges of a picture.
pub fn letters(camera: &Camera) -> Result<EdgeLabels, RenderError> {
    let [right, down, _] = camera.axes()?;
    Ok(EdgeLabels {
        left: direction_label(right.map(|v| -v)),
        right: direction_label(right),
        top: direction_label(down.map(|v| -v)),
        bottom: direction_label(down),
    })
}

/// The side that faces the viewer: `From the front`, or its letters.
pub fn seen_from(camera: &Camera) -> String {
    let Ok([_, _, forward]) = camera.axes() else {
        return String::new();
    };
    for (from, _) in SIDES {
        let [direction, _] = from.axes();
        if dot(direction, forward) > 1f64.to_radians().cos() {
            let side = match from {
                ViewFrom::Anterior => "front",
                ViewFrom::Posterior => "back",
                ViewFrom::Left => "patient's left",
                ViewFrom::Right => "patient's right",
                ViewFrom::Head => "head",
                ViewFrom::Feet => "feet",
            };
            return format!("From the {side}");
        }
    }
    format!("From {}", direction_label(forward.map(|v| -v)))
}

/// Millimetres of a pixel, where they are the same everywhere.
pub fn pixel_mm(camera: &Camera, size: [u32; 2]) -> Option<f64> {
    (camera.projection == Projection::Orthographic)
        .then(|| camera.field[0] / f64::from(size[0].max(1)))
}

/// Of a picture, 1 when the whole volume just fits.
pub fn zoom(camera: &Camera, body: &Body) -> f64 {
    let eye = Eye {
        focus: camera.focus,
        direction: camera.direction,
        up: camera.up,
        mm: camera.field[0].min(camera.field[1]),
        perspective: camera.projection != Projection::Orthographic,
    };
    eye.zoom(body)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::PI;

    const BODY: Body = Body {
        center: [10.0, -20.0, 300.0],
        radius: 100.0,
    };
    const SIZE: [u32; 2] = [800, 400];

    fn at(eye: &Eye, p: Vec3) -> [f64; 2] {
        let camera = eye.camera(&BODY, SIZE);
        camera.pixel_of(SIZE, p).unwrap().unwrap()
    }

    fn close(a: [f64; 2], b: [f64; 2]) {
        let far = (a[0] - b[0]).hypot(a[1] - b[1]);
        assert!(far < 1e-6, "{a:?} {b:?}");
    }

    fn words(eye: &Eye) -> [String; 5] {
        let camera = eye.camera(&BODY, SIZE);
        let l = letters(&camera).unwrap();
        [l.left, l.right, l.top, l.bottom, seen_from(&camera)]
    }

    /// By hand: from the front half a millimetre is a pixel, the left of the patient is on
    /// the right, and the head is up.
    #[test]
    fn the_whole_volume_fits_from_the_front() {
        let eye = Eye::new(&BODY);
        close(at(&eye, BODY.center), [399.5, 199.5]);
        close(at(&eye, [110.0, -20.0, 300.0]), [599.5, 199.5]);
        close(at(&eye, [10.0, -20.0, 400.0]), [399.5, -0.5]);
        assert_eq!(pixel_mm(&eye.camera(&BODY, SIZE), SIZE), Some(0.5));
        assert_eq!(words(&eye), ["R", "L", "H", "F", "From the front"]);
    }

    #[test]
    fn every_fixed_view_has_its_letters() {
        for (from, wanted) in [
            (ViewFrom::Anterior, ["R", "L", "H", "F", "From the front"]),
            (ViewFrom::Posterior, ["L", "R", "H", "F", "From the back"]),
            (
                ViewFrom::Left,
                ["A", "P", "H", "F", "From the patient's left"],
            ),
            (
                ViewFrom::Right,
                ["P", "A", "H", "F", "From the patient's right"],
            ),
            (ViewFrom::Head, ["L", "R", "A", "P", "From the head"]),
            (ViewFrom::Feet, ["R", "L", "A", "P", "From the feet"]),
        ] {
            let mut eye = Eye::new(&BODY);
            eye.turn([31.0, 77.0], &BODY, SIZE);
            eye.pan([20.0, 3.0], &BODY, SIZE);
            eye.look_from(from, &BODY);
            assert_eq!(words(&eye), wanted);
        }
    }

    /// The front of the patient goes with the pointer: after a quarter turn to the right the
    /// viewer sees the patient's right side.
    #[test]
    fn letters_follow_every_turn() {
        let mut eye = Eye::new(&BODY);
        eye.turn([200.0, 0.0], &BODY, SIZE);
        assert_eq!(
            words(&eye),
            ["P", "A", "H", "F", "From the patient's right"]
        );
        let mut eye = Eye::new(&BODY);
        eye.turn([0.0, 200.0], &BODY, SIZE);
        assert_eq!(words(&eye), ["R", "L", "P", "A", "From the head"]);
        // In small steps, as a drag does it, and half of it.
        let mut eye = Eye::new(&BODY);
        for _ in 0..100 {
            eye.turn([1.0, 0.0], &BODY, SIZE);
        }
        let mixed = words(&eye);
        assert!(["PR", "RP"].contains(&&*mixed[0]), "{mixed:?}");
        assert!(["AL", "LA"].contains(&&*mixed[1]), "{mixed:?}");
        // The picture itself turned clockwise: what was up is right.
        let mut eye = Eye::new(&BODY);
        eye.roll(PI / 2.0, &BODY, SIZE);
        assert_eq!(words(&eye), ["F", "H", "R", "L", "From the front"]);
    }

    #[test]
    fn pan_and_zoom_keep_what_is_under_the_pointer() {
        for perspective in [false, true] {
            let mut eye = Eye::new(&BODY);
            eye.perspective = perspective;
            eye.fit(&BODY);
            let before = at(&eye, BODY.center);
            eye.pan([37.0, -12.0], &BODY, SIZE);
            close(at(&eye, BODY.center), [before[0] + 37.0, before[1] - 12.0]);
            // A point at the depth of the focus.
            let p = [25.0, -20.0, 310.0];
            let there = at(&eye, p);
            eye.zoom_at(1.7, there, &BODY, SIZE);
            close(at(&eye, p), there);
            assert!((eye.zoom(&BODY) - 1.7).abs() < 1e-9);
            eye.fit(&BODY);
            assert!((eye.zoom(&BODY) - 1.0).abs() < 1e-9);
        }
    }

    #[test]
    fn perspective_has_no_scale_and_shows_everything() {
        let mut eye = Eye::new(&BODY);
        eye.perspective = true;
        eye.fit(&BODY);
        let camera = eye.camera(&BODY, SIZE);
        assert_eq!(pixel_mm(&camera, SIZE), None);
        // Points of the ball, also those near the eye.
        for i in 0..100 {
            let a = f64::from(i) / 100.0 * 2.0 * PI;
            let p = plus(BODY.center, 100.0, [0.0, -a.cos(), a.sin()]);
            let [_, y] = at(&eye, p);
            assert!((-0.5..=399.5).contains(&y), "{y}");
        }
    }

    #[test]
    fn a_volume_cannot_get_lost() {
        let mut eye = Eye::new(&BODY);
        for _ in 0..1000 {
            eye.pan([300.0, 0.0], &BODY, SIZE);
            eye.zoom_at(1.3, [0.0, 0.0], &BODY, SIZE);
        }
        assert!(eye.is_usable(&BODY));
        eye.mm = f64::NAN;
        assert!(!eye.is_usable(&BODY));
    }
}
