//! From where the volume is seen, in patient space. No widgets and no GPU.

use serde::{Deserialize, Serialize};
use viewer_engine::{EdgeLabels, direction_label};
use viewer_flight::Pose;
use viewer_render::{Camera, CropBox, Projection, RenderError, ViewFrom};
use viewer_types::{Vec3, dot};

/// Distance of the eye from the focus for a perspective view, in radii of the volume: far
/// enough that nothing lies behind the eye, near enough that depth can be seen.
const EYE: f64 = 3.0;
/// Of the radius. Further in there are only single voxels, further out nothing.
const NEAREST: f64 = 0.004;
const FARTHEST: f64 = 12.0;
/// Room around a volume that fits, so that it does not touch the edges.
const ROOM: f64 = 1.04;

/// The volume and the ball around it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Body {
    pub center: Vec3,
    pub radius: f64,
    corners: [Vec3; 8],
}

impl Body {
    pub fn of(whole: &CropBox) -> Self {
        let corners = super::crop::corners(whole);
        let far = corners
            .map(|c| length(sub(c, whole.center)))
            .into_iter()
            .fold(0.0, f64::max);
        Self {
            center: whole.center,
            radius: far,
            corners,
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
    /// Instead of `mm`: the whole volume fills the picture, whatever its size. Until the user
    /// turns, moves or enlarges it.
    #[serde(default)]
    fitted: bool,
    pub perspective: bool,
    /// The part of the height at the bottom of the picture that controls cover. What is above
    /// it has the focus in its middle, and the whole volume fits there.
    #[serde(skip)]
    covered: f64,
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
        Self {
            focus: body.center,
            direction,
            up,
            mm: 2.0 * body.radius,
            fitted: true,
            perspective: false,
            covered: 0.0,
        }
    }

    /// Without what belongs to the window, for a file.
    pub fn bare(self) -> Self {
        Self {
            covered: 0.0,
            ..self
        }
    }

    /// A part of the height, from 0 to 1. More than half is never left out.
    pub fn leave_free(&mut self, covered: f64) {
        self.covered = covered.clamp(0.0, 0.5);
    }

    fn distance(body: &Body) -> f64 {
        EYE * body.radius
    }

    /// What the shorter side has to show for the whole volume to be in the free part of a
    /// picture of this shape, seen from here.
    fn whole(&self, body: &Body, [w, h]: [f64; 2]) -> f64 {
        let camera = Camera {
            focus: body.center,
            direction: self.direction,
            up: self.up,
            field: [1.0; 2],
            projection: Projection::Orthographic,
        };
        let Ok([right, down, forward]) = camera.axes() else {
            return 2.0 * body.radius;
        };
        let far = Self::distance(body);
        let low = self.covered * h;
        let pixel = body.corners.iter().fold(0.0, |pixel: f64, corner| {
            let from = sub(*corner, body.center);
            let nearer = match self.perspective {
                true => far / (far + dot(from, forward)),
                false => 1.0,
            };
            let reach = |axis, side: f64| 2.0 * (dot(from, axis) * nearer).abs() / side;
            // The eye is before the middle of the picture, so what is near or far is moved
            // against the middle of the free part.
            let free = h - low - low * (nearer - 1.0).abs();
            pixel.max(reach(right, w)).max(reach(down, free))
        });
        pixel * w.min(h) * ROOM
    }

    pub fn fit(&mut self, body: &Body) {
        self.focus = body.center;
        self.fitted = true;
    }

    /// Keeps the present size from here on.
    pub fn hold(&mut self, body: &Body, size: [u32; 2]) {
        if std::mem::take(&mut self.fitted) {
            self.mm = self.whole(body, size.map(|n| f64::from(n.max(1))));
        }
    }

    /// 1 when the whole volume just fits into a picture of this shape.
    pub fn zoom(&self, body: &Body, shape: [f64; 2]) -> f64 {
        match self.fitted {
            true => 1.0,
            false => self.whole(body, shape) / self.mm,
        }
    }

    pub fn camera(&self, body: &Body, size: [u32; 2]) -> Camera {
        let [w, h] = size.map(|n| f64::from(n.max(1)));
        let mm = match self.fitted {
            true => self.whole(body, [w, h]),
            false => self.mm,
        };
        let pixel = mm / w.min(h);
        let camera = Camera {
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
        };
        match camera.axes() {
            Ok([_, down, _]) => Camera {
                focus: plus(self.focus, self.covered * h / 2.0 * pixel, down),
                ..camera
            },
            Err(_) => camera,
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
        self.hold(body, size);
        let side = f64::from(size[0].min(size[1]).max(1));
        let [right, down] = by.map(|v| v / side * std::f64::consts::PI);
        if let Ok(camera) = self.camera(body, size).orbited(right, down) {
            (self.direction, self.up) = (camera.direction, camera.up);
        }
    }

    /// Around the vertical line of the picture through the middle, so that the front goes to
    /// the right, or around the horizontal one, so that it goes down.
    pub fn turn_by(&mut self, radians: f64, down: bool, body: &Body) {
        let [right, down] = if down { [0.0, radians] } else { [radians, 0.0] };
        if let Ok(camera) = self.camera(body, [100, 100]).orbited(right, down) {
            (self.direction, self.up) = (camera.direction, camera.up);
        }
    }

    /// Turns the picture itself, clockwise.
    pub fn roll(&mut self, radians: f64, body: &Body, size: [u32; 2]) {
        self.hold(body, size);
        if let Ok([right, down, _]) = self.camera(body, size).axes() {
            let (sin, cos) = radians.sin_cos();
            self.up = plus(down.map(|v| -v * cos), -sin, right);
        }
    }

    /// Moves the volume with the pointer.
    pub fn pan(&mut self, by: [f64; 2], body: &Body, size: [u32; 2]) {
        self.hold(body, size);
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
        self.hold(body, size);
        let mm = (self.mm / factor).clamp(NEAREST * body.radius, FARTHEST * body.radius);
        if !mm.is_finite() {
            return;
        }
        let free = [1.0, 1.0 - self.covered];
        let from_middle: [f64; 2] =
            std::array::from_fn(|i| pixel[i] - (f64::from(size[i]) * free[i] - 1.0) / 2.0);
        // As if the picture had grown around its middle and was then moved back.
        let back = from_middle.map(|v| -v * (self.mm / mm - 1.0));
        self.mm = mm;
        self.pan(back, body, size);
    }

    /// For a key of a flight. The size is that of the picture as it is.
    pub fn pose(&self, body: &Body, size: [u32; 2]) -> Pose {
        let mut held = *self;
        held.hold(body, size);
        Pose {
            at: held.focus,
            direction: held.direction,
            up: held.up,
            size: held.mm,
        }
    }

    pub fn set_pose(&mut self, pose: &Pose) {
        (self.focus, self.direction, self.up) = (pose.at, pose.direction, pose.up);
        (self.mm, self.fitted) = (pose.size, false);
    }

    /// For saved values, which can be anything.
    pub fn is_usable(&self, body: &Body) -> bool {
        self.mm.is_finite()
            && (NEAREST..=FARTHEST).contains(&(self.mm / body.radius))
            && length(sub(self.focus, body.center)) <= 2.0 * body.radius
            && self.camera(body, [100, 100]).axes().is_ok()
    }
}

/// Of a key that comes from a file.
pub fn is_usable(pose: &Pose, body: &Body) -> bool {
    let mut eye = Eye::new(body);
    eye.set_pose(pose);
    pose.is_usable() && eye.is_usable(body)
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

/// Of a picture for `eye`, 1 when the whole volume just fits.
pub fn zoom(camera: &Camera, eye: &Eye, body: &Body) -> f64 {
    let eye = Eye {
        focus: camera.focus,
        direction: camera.direction,
        up: camera.up,
        mm: camera.field[0].min(camera.field[1]),
        fitted: false,
        perspective: camera.projection != Projection::Orthographic,
        covered: eye.covered,
    };
    eye.zoom(body, camera.field)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::PI;
    use std::sync::LazyLock;

    /// 120 mm wide, 100 mm deep and 192 mm high.
    static BODY: LazyLock<Body> = LazyLock::new(|| {
        Body::of(&CropBox {
            center: [10.0, -20.0, 300.0],
            half_axes: [[60.0, 0.0, 0.0], [0.0, 50.0, 0.0], [0.0, 0.0, 96.0]],
        })
    });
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

    /// By hand: from the front 192 mm and 4 % more are 400 pixels, the left of the patient is
    /// on the right, and the head is up.
    #[test]
    fn the_whole_volume_fits_from_the_front() {
        let eye = Eye::new(&BODY);
        close(at(&eye, BODY.center), [399.5, 199.5]);
        let mm = 192.0 * 1.04 / 400.0;
        close(at(&eye, [70.0, -20.0, 300.0]), [399.5 + 60.0 / mm, 199.5]);
        close(at(&eye, [10.0, -20.0, 396.0]), [399.5, 199.5 - 96.0 / mm]);
        let found = pixel_mm(&eye.camera(&BODY, SIZE), SIZE).unwrap();
        assert!((found - mm).abs() < 1e-9, "{found}");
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
            assert!((eye.zoom(&BODY, [2.0, 1.0]) - 1.7).abs() < 1e-9);
            eye.fit(&BODY);
            assert!((eye.zoom(&BODY, [2.0, 1.0]) - 1.0).abs() < 1e-9);
        }
    }

    /// What controls cover at the bottom stays free of a volume that fits, from all sides.
    #[test]
    fn a_whole_volume_is_above_what_covers_the_picture() {
        let size = [800, 500];
        for (from, _) in SIDES {
            for perspective in [false, true] {
                let mut eye = Eye::new(&BODY);
                eye.perspective = perspective;
                eye.look_from(from, &BODY);
                eye.leave_free(0.2);
                let camera = eye.camera(&BODY, size);
                let pixels = BODY
                    .corners
                    .map(|c| camera.pixel_of(size, c).unwrap().unwrap());
                let [x, y] = [0, 1].map(|i| {
                    let all = pixels.map(|p| p[i]);
                    [
                        all.into_iter().fold(f64::INFINITY, f64::min),
                        all.into_iter().fold(f64::NEG_INFINITY, f64::max),
                    ]
                });
                assert!(x[0] > 0.0 && x[1] < 799.0 && y[0] > 0.0, "{from:?} {x:?}");
                assert!(y[1] < 399.0, "{from:?} {perspective}: {y:?}");
                // No smaller than it has to be.
                let used = ((y[1] - y[0]) / 400.0).max((x[1] - x[0]) / 800.0);
                assert!(used > 0.8, "{from:?} {perspective}: {used}");
                assert!((eye.zoom(&BODY, [800.0, 500.0]) - 1.0).abs() < 1e-9);
                assert!((zoom(&camera, &eye, &BODY) - 1.0).abs() < 1e-9);
            }
        }
        // The middle of the volume stays where it is while it turns and grows.
        let mut eye = Eye::new(&BODY);
        eye.leave_free(0.2);
        let there = |eye: &Eye| {
            let camera = eye.camera(&BODY, size);
            camera.pixel_of(size, BODY.center).unwrap().unwrap()
        };
        close(there(&eye), [399.5, 199.5]);
        eye.turn([70.0, 40.0], &BODY, size);
        close(there(&eye), [399.5, 199.5]);
        eye.zoom_at(1.5, [399.5, 199.5], &BODY, size);
        close(there(&eye), [399.5, 199.5]);
    }

    /// At the start and after a reset the volume is as large as the window allows, in every
    /// shape of it; and it does not grow or shrink while the user turns it.
    #[test]
    fn the_volume_fills_windows_of_every_shape() {
        for size in [[1600, 400], [400, 1600], [500, 500], [1374, 640]] {
            for (from, _) in SIDES {
                for perspective in [false, true] {
                    let mut eye = Eye::new(&BODY);
                    eye.perspective = perspective;
                    eye.look_from(from, &BODY);
                    let camera = eye.camera(&BODY, size);
                    let mut most = [0.0f64; 2];
                    for corner in BODY.corners {
                        let p = camera.pixel_of(size, corner).unwrap().unwrap();
                        for i in 0..2 {
                            let half = f64::from(size[i]) / 2.0;
                            most[i] = most[i].max((p[i] + 0.5 - half).abs() / half);
                        }
                    }
                    let used = most[0].max(most[1]);
                    assert!((0.95..=0.97).contains(&used), "{size:?} {from:?}: {used}");
                }
            }
        }
        let mut eye = Eye::new(&BODY);
        let mm = |eye: &Eye| pixel_mm(&eye.camera(&BODY, SIZE), SIZE).unwrap();
        let before = mm(&eye);
        eye.turn([60.0, 30.0], &BODY, SIZE);
        assert_eq!(mm(&eye), before);
        eye.fit(&BODY);
        assert_ne!(mm(&eye), before);
    }

    #[test]
    fn perspective_has_no_scale_and_shows_everything() {
        let mut eye = Eye::new(&BODY);
        eye.perspective = true;
        eye.fit(&BODY);
        let camera = eye.camera(&BODY, SIZE);
        assert_eq!(pixel_mm(&camera, SIZE), None);
        // Also those near the eye.
        for corner in BODY.corners {
            let [_, y] = at(&eye, corner);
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
        (eye.mm, eye.fitted) = (f64::NAN, false);
        assert!(!eye.is_usable(&BODY));
    }
}
