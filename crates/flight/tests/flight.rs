//! Against values that were worked out by hand or are known from the shape.

use std::f64::consts::{PI, TAU};
use std::sync::Arc;
use viewer_flight::file::{self, FileError, Kind, Place};
use viewer_flight::{
    Between, Fill, Flight, Key, Lumen, Plane, Pose, Side, Step, TubeError, Way, find,
};
use viewer_mpr::Grid;
use viewer_types::{PlaneGeometry, Vec3, Volume, dot};

fn near(a: Vec3, b: Vec3, most: f64) -> bool {
    (0..3).all(|i| (a[i] - b[i]).abs() <= most)
}

fn far(a: Vec3, b: Vec3) -> f64 {
    let d: Vec3 = std::array::from_fn(|i| a[i] - b[i]);
    dot(d, d).sqrt()
}

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
struct Window(f64);

impl Between for Window {
    fn between(around: [&Self; 4], step: &Step) -> Self {
        Self(step.number(around.map(|w| w.0)))
    }
}

fn key(at: Vec3, degrees: f64, size: f64, window: f64) -> Key<Window> {
    // Turned about the long axis of the patient.
    let (s, c) = degrees.to_radians().sin_cos();
    Key {
        pose: Pose {
            at,
            direction: [s, c, 0.0],
            up: [0.0, 0.0, 1.0],
            size,
        },
        state: Window(window),
    }
}

fn three() -> Flight<Window> {
    Flight {
        keys: vec![
            key([0.0, 0.0, 0.0], 0.0, 100.0, 40.0),
            key([10.0, 20.0, 0.0], 90.0, 400.0, 80.0),
            key([40.0, 20.0, 0.0], 120.0, 100.0, 60.0),
        ],
        smooth: false,
        closed: false,
        frames: 21,
    }
}

#[test]
fn keys_are_exactly_in_the_flight() {
    for (smooth, closed) in [(false, false), (true, false), (false, true), (true, true)] {
        for frames in [0, 3, 4, 17, 50, 5000] {
            let mut flight = three();
            (flight.smooth, flight.closed, flight.frames) = (smooth, closed, frames);
            let mut before = None;
            for (i, key) in flight.keys.iter().enumerate() {
                let frame = flight.frame_of(i);
                assert!(before < Some(frame) && frame < flight.count());
                before = Some(frame);
                assert_eq!(flight.at(frame), Some((key.pose, key.state)));
            }
            assert_eq!(flight.frame_of(0), 0);
            if !closed {
                assert_eq!(flight.frame_of(2), flight.count() - 1);
            }
        }
    }
    let mut one = three();
    one.keys.truncate(1);
    assert_eq!((one.count(), one.at(0)), (0, None));
}

#[test]
fn straight_flights_are_even() {
    let flight = three();
    // Halfway to the second key, which is image 10.
    let (pose, window) = flight.at(5).unwrap();
    assert!(near(pose.at, [5.0, 10.0, 0.0], 1e-12));
    let half = 0.5f64.sqrt();
    assert!(near(pose.direction, [half, half, 0.0], 1e-12));
    assert!(near(pose.up, [0.0, 0.0, 1.0], 1e-12));
    // Twice as large and not the mean.
    assert!((pose.size - 200.0).abs() < 1e-9);
    assert!((window.0 - 60.0).abs() < 1e-12);
    // A third of a turn of 30 degrees after three tenths of the way.
    let (pose, _) = flight.at(13).unwrap();
    let (s, c) = 99f64.to_radians().sin_cos();
    assert!(near(pose.direction, [s, c, 0.0], 1e-12), "{pose:?}");
    assert!(near(pose.at, [19.0, 20.0, 0.0], 1e-12));
}

#[test]
fn smooth_flights_have_no_corners() {
    let mut flight = three();
    (flight.smooth, flight.frames) = (true, 2001);
    let at = |i: u32| flight.at(i).unwrap().0;
    // The slopes m of the natural spline for x = 0, 10, 40: 2 m0 + m1 = 30, m0 + 4 m1 + m2 = 120
    // and m1 + 2 m2 = 90 give 5, 20 and 35. For y = 0, 20, 20 they are 25, 10 and -5. All of
    // them are in 1000 images.
    for (a, b) in [(999, 1000), (1000, 1001)] {
        let (a, b) = (at(a).at, at(b).at);
        assert!((b[0] - a[0] - 0.02).abs() < 1e-4 && (b[1] - a[1] - 0.01).abs() < 1e-4);
    }
    // Halfway a cubic is off the middle by an eighth of the difference of the slopes.
    assert!(near(
        at(500).at,
        [5.0 - 15.0 / 8.0, 10.0 + 15.0 / 8.0, 0.0],
        1e-9
    ));
    assert!(near(
        at(1500).at,
        [25.0 - 15.0 / 8.0, 20.0 + 15.0 / 8.0, 0.0],
        1e-9
    ));
    // The turn has the same speed on both sides of the key, and stays about the same axis.
    let angle = |i: u32| {
        let d = at(i).direction;
        assert!(d[2].abs() < 1e-12);
        d[0].atan2(d[1]).to_degrees()
    };
    let (a, b) = (angle(1000) - angle(999), angle(1001) - angle(1000));
    assert!(a > 0.0 && (a - b).abs() < 0.02 * a, "{a} {b}");
    // Values that a reader sets do not swing beyond the keys.
    for i in 0..2001 {
        let (pose, window) = flight.at(i).unwrap();
        assert!((40.0..=80.0).contains(&window.0) && pose.size <= 400.0 + 1e-9);
        assert!((dot(pose.direction, pose.direction) - 1.0).abs() < 1e-9);
    }
}

#[test]
fn a_closed_flight_goes_round() {
    // Four keys on a circle that look to its middle.
    let place = |i: usize| {
        let (s, c) = (TAU * i as f64 / 4.0).sin_cos();
        Key {
            pose: Pose {
                at: [50.0 * c, 50.0 * s, 0.0],
                direction: [-c, -s, 0.0],
                up: [0.0, 0.0, 1.0],
                size: 90.0,
            },
            state: Window(1.0),
        }
    };
    let flight = Flight {
        keys: (0..4).map(place).collect(),
        smooth: true,
        closed: true,
        frames: 400,
    };
    let poses: Vec<Pose> = (0..400).map(|i| flight.at(i).unwrap().0).collect();
    let step = TAU * 50.0 / 400.0;
    for i in 0..400 {
        let (a, b) = (poses[i], poses[(i + 1) % 400]);
        // Also from the last to the first there is one step.
        assert!((far(a.at, b.at) / step - 1.0).abs() < 0.06, "{i}");
        let r = far(a.at, [0.0; 3]);
        assert!((48.0..=50.001).contains(&r), "{i} {r}");
        let inward = -dot(a.at, a.direction) / r;
        assert!(inward > 0.9998, "{i} {inward}");
    }
}

#[test]
fn half_turns_are_made_somehow() {
    for smooth in [false, true] {
        let mut flight = three();
        flight.keys[1] = key([10.0, 0.0, 0.0], 180.0, 100.0, 1.0);
        flight.keys[2] = key([20.0, 0.0, 0.0], 0.0, 100.0, 1.0);
        flight.smooth = smooth;
        for i in 0..flight.count() {
            assert!(flight.pose(i).unwrap().is_usable());
        }
    }
}

#[test]
fn a_camera_moves_and_looks() {
    // From the feet, as axial slices are seen: right is the patient's left, down the back.
    let pose = Pose {
        at: [1.0, 2.0, 3.0],
        direction: [0.0, 0.0, 1.0],
        up: [0.0, -1.0, 0.0],
        size: 90.0,
    };
    assert!(near(pose.moved([1.0, 2.0, 5.0]).at, [2.0, 4.0, 8.0], 1e-12));
    let right = pose.looking(PI / 2.0, 0.0);
    assert!(near(right.direction, [1.0, 0.0, 0.0], 1e-12));
    assert!(near(right.up, [0.0, -1.0, 0.0], 1e-12));
    let down = pose.looking(0.0, PI / 2.0);
    assert!(near(down.direction, [0.0, 1.0, 0.0], 1e-12));
    assert!(near(down.up, [0.0, 0.0, 1.0], 1e-12));
    assert!(near(pose.rolled(PI / 2.0).up, [1.0, 0.0, 0.0], 1e-12));
    let there = pose.toward([1.0, 2.0, -7.0]);
    assert!(near(there.direction, [0.0, 0.0, -1.0], 1e-12) && there.is_usable());
    // Along its own direction up.
    let up = pose.toward([1.0, -9.0, 3.0]);
    assert!(near(up.direction, [0.0, -1.0, 0.0], 1e-12) && up.is_usable());
}

// Tubes

const HOLE: f32 = -1000.0;
const TISSUE: f32 = 40.0;

/// Voxels of 1 mm with the value that a function gives for every place.
fn volume(dims: [u32; 3], value: impl Fn(Vec3) -> f32) -> Volume {
    let half = dims.map(|n| (f64::from(n) - 1.0) / 2.0);
    let mut voxels = Vec::new();
    for z in 0..dims[2] {
        for y in 0..dims[1] {
            for x in 0..dims[0] {
                let v = [x, y, z].map(f64::from);
                voxels.push(value(std::array::from_fn(|i| v[i] - half[i])));
            }
        }
    }
    Volume {
        dims,
        voxels: Arc::from(voxels),
        first_slice: PlaneGeometry {
            origin: half.map(|h| -h),
            row_dir: [1.0, 0.0, 0.0],
            col_dir: [0.0, 1.0, 0.0],
            col_spacing: 1.0,
            row_spacing: 1.0,
        },
        slice_step: [0.0, 0.0, 1.0],
    }
}

/// Of a ring in the plane of the slices.
const RING: f64 = 40.0;
const RADIUS: f64 = 6.0;

/// A hollow ring filled with `inside`, open for all of its length.
fn torus(inside: f32) -> Volume {
    volume([110, 110, 25], |[x, y, z]| {
        let from_middle = (x.hypot(y) - RING).hypot(z);
        // The wall takes a voxel, as in a real picture.
        let part = (from_middle - RADIUS + 0.5).clamp(0.0, 1.0) as f32;
        inside + (TISSUE - inside) * part
    })
}

/// How far a point is from the middle line of the ring, which is known exactly.
fn off(p: Vec3) -> f64 {
    (p[0].hypot(p[1]) - RING).hypot(p[2])
}

fn on_ring(angle: f64) -> Vec3 {
    [RING * angle.cos(), RING * angle.sin(), 0.0]
}

#[test]
fn a_flight_through_a_ring_stays_in_its_middle() {
    for (fill, inside) in [(Fill::Air, HOLE), (Fill::Contrast, 400.0)] {
        let volume = torus(inside);
        // Beside the middle, as a hand clicks.
        let mut ends = [on_ring(0.2), on_ring(2.6)];
        (ends[0][2], ends[1][0]) = (2.5, ends[1][0] + 2.0);
        let tube = find(&volume, ends, fill, &|| false).unwrap();
        let long = tube.length();
        assert!((long - RING * 2.4).abs() < 1.5, "{long}");
        let wall = f64::from(inside + TISSUE) / 2.0;
        assert!(
            tube.range
                .iter()
                .any(|v| (f64::from(*v) - wall).abs() < 60.0)
        );
        for back in [false, true] {
            let way = Way { back, angle: 90.0 };
            let poses = tube.poses(&volume, &way).unwrap();
            let flight = Flight {
                keys: poses
                    .iter()
                    .map(|p| Key {
                        pose: *p,
                        state: (),
                    })
                    .collect(),
                frames: 600,
                ..Default::default()
            };
            let lumen = Lumen::new(&volume, tube.range).unwrap();
            let (mut worst, mut last) = (0.0f64, None::<Pose>);
            for i in 0..flight.count() {
                let pose = flight.pose(i).unwrap();
                worst = worst.max(off(pose.at));
                assert!(lumen.contains(pose.at));
                // Along the ring, or back.
                let r = pose.at[0].hypot(pose.at[1]);
                let along = [-pose.at[1] / r, pose.at[0] / r, 0.0];
                let sign = if back { -1.0 } else { 1.0 };
                assert!(sign * dot(along, pose.direction) > 0.9, "{fill:?} {i}");
                if let Some(last) = last {
                    assert!(dot(last.direction, pose.direction) > 0.999);
                    assert!(dot(last.up, pose.up) > 0.999);
                    assert!(far(last.at, pose.at) < 0.5);
                }
                last = Some(pose);
            }
            println!("{fill:?}, back {back}: at most {worst:.3} mm from the middle");
            assert!(worst < 0.5, "{worst}");
        }
    }
}

#[test]
fn there_is_no_flight_through_walls() {
    let ring = torus(HOLE);
    let go = |volume: &Volume, a, b, fill| find(volume, [a, b], fill, &|| false).err();
    let (a, b) = (on_ring(0.0), on_ring(2.0));
    let wrong = TubeError::NotInside(Fill::Contrast);
    assert_eq!(go(&ring, a, b, Fill::Contrast), Some(wrong));
    let tissue = go(&ring, a, [0.0; 3], Fill::Air);
    assert_eq!(tissue, Some(TubeError::NotInside(Fill::Air)));
    let away = go(&ring, a, [500.0; 3], Fill::Air);
    assert_eq!(away, Some(TubeError::PointOutside));
    let same = go(&ring, a, a, Fill::Air);
    assert_eq!(same, Some(TubeError::SamePlace));
    let stopped = find(&ring, [a, b], Fill::Air, &|| true).err();
    assert_eq!(stopped, Some(TubeError::Cancelled));
    // Two walls across the ring.
    let closed = volume([110, 110, 25], |[x, y, z]| {
        let hollow = (x.hypot(y) - RING).hypot(z) < RADIUS && x.abs() > 2.0;
        if hollow { HOLE } else { TISSUE }
    });
    let a = on_ring(0.3);
    let b = on_ring(PI - 0.3);
    assert_eq!(go(&closed, a, b, Fill::Air), Some(TubeError::NotConnected));
}

#[test]
fn free_way_to_the_wall() {
    let volume = torus(HOLE);
    let lumen = Lumen::new(&volume, [-2000.0, -480.0]).unwrap();
    let a = on_ring(0.0);
    let out = lumen.free(a, [1.0, 0.0, 0.0], 100.0);
    assert!((out - RADIUS).abs() <= 0.5, "{out}");
    assert_eq!(lumen.free(a, [1.0, 0.0, 0.0], 3.0), 3.0);
    assert_eq!(lumen.free([0.0; 3], [1.0, 0.0, 0.0], 3.0), 0.0);
}

#[test]
fn the_start_is_inside() {
    let volume = torus(HOLE);
    let lumen = Lumen::new(&volume, [-2000.0, -480.0]).unwrap();
    // The middle of the volume is in tissue, and the ring is nowhere nearer than another.
    let found = lumen.hollow_near([5.0, 0.0, 0.0]).unwrap();
    assert!(off(found) < 3.0 && found[0] > 0.0, "{found:?}");
    let solid = self::volume([20, 20, 20], |_| TISSUE);
    let lumen = Lumen::new(&solid, [-2000.0, -480.0]).unwrap();
    assert_eq!(lumen.hollow_near([0.0; 3]), None);
    // Air around a body is no organ.
    let body = self::volume([40, 40, 40], |[x, y, z]| {
        if x.hypot(y).hypot(z) < 12.0 {
            TISSUE
        } else {
            HOLE
        }
    });
    let lumen = Lumen::new(&body, [-2000.0, -480.0]).unwrap();
    assert_eq!(lumen.hollow_near([0.0; 3]), None);
}

// Planes

#[test]
fn planes_show_where_a_place_is() {
    // Values that tell the place: x + 200 y + 40000 z would lose digits, so one at a time.
    let sides = [
        (Side::Axial, [21, 31], 2),
        (Side::Coronal, [21, 41], 1),
        (Side::Sagittal, [31, 41], 0),
    ];
    for axis in 0..3 {
        let volume = volume([21, 31, 41], |p| p[axis] as f32);
        let grid = Grid::of(&volume).unwrap();
        let point = [3.25, -4.5, 7.75];
        for (side, size, normal) in sides {
            let most = size.into_iter().max().unwrap();
            let plane = Plane::through(&grid, side, point, most);
            assert_eq!(plane.size, size);
            assert!((plane.geometry.col_spacing - 1.0).abs() < 1e-12);
            let values = plane.values(&volume);
            for row in 0..size[1] {
                for col in 0..size[0] {
                    let g = &plane.geometry;
                    let p = g.pixel_to_patient(f64::from(col), f64::from(row));
                    assert!((p[normal] - point[normal]).abs() < 1e-12);
                    let value = values[(row * size[0] + col) as usize].unwrap();
                    assert!((f64::from(value) - p[axis]).abs() < 1e-5);
                }
            }
        }
        // Up is to the head, and to the front.
        let top = |side| Plane::through(&grid, side, point, 41).geometry.origin;
        assert!(near(top(Side::Axial), [-10.0, -15.0, 7.75], 0.5));
        assert!(near(top(Side::Coronal), [-10.0, -4.5, 20.0], 1e-9));
        assert!(near(top(Side::Sagittal), [3.25, -15.0, 20.0], 1e-9));
        let beside = Plane::through(&grid, Side::Axial, [0.0, 0.0, 99.0], 31);
        assert!(beside.values(&volume).iter().all(Option::is_none));
    }
}

// Files

fn place() -> Place {
    Place::of(&Grid::of(&volume([4, 5, 6], |_| 0.0)).unwrap())
}

#[test]
fn files_keep_everything() {
    let mut flight = three();
    (flight.smooth, flight.closed) = (true, true);
    flight.keys[1].pose.at = [0.1, 1.0 / 3.0, -1e-7];
    let bytes = file::write(&flight, Kind::Inside, place()).unwrap();
    let good = |_: &Pose, w: &Window| w.0 > 0.0;
    let read = |bytes: &[u8]| file::read(bytes, Kind::Inside, place(), good);
    assert_eq!(read(&bytes), Ok((flight.clone(), true)));
    let elsewhere = Place::of(&Grid::of(&volume([4, 5, 7], |_| 0.0)).unwrap());
    let other = file::read(&bytes, Kind::Inside, elsewhere, good);
    assert_eq!(other, Ok((flight, false)));
    let outside = file::read(&bytes, Kind::Outside, place(), good);
    assert_eq!(outside, Err(FileError::Kind(Kind::Inside)));
}

#[test]
fn damaged_files_are_refused() {
    let bytes = file::write(&three(), Kind::Inside, place()).unwrap();
    let read = |bytes: &[u8]| {
        file::read(bytes, Kind::Inside, place(), |_, w: &Window| w.0 > 0.0).map(|_| ())
    };
    // No part of a file is taken for the whole.
    for end in 0..bytes.len() - 1 {
        assert!(read(&bytes[..end]).is_err(), "{end}");
    }
    let text = String::from_utf8(bytes).unwrap();
    let with = |from: &str, to: &str| {
        assert!(text.contains(from), "{from}");
        read(text.replacen(from, to, 1).as_bytes())
    };
    let damaged = Err(FileError::Damaged);
    assert_eq!(with("viewer-flight", "other"), Err(FileError::Other));
    assert_eq!(
        with("\"version\": 1", "\"version\": 2"),
        Err(FileError::Newer)
    );
    assert_eq!(with("\"version\": 1", "\"version\": 0"), damaged);
    assert_eq!(with("\"frames\": 21", "\"frames\": 4000000000"), damaged);
    assert_eq!(with("\"frames\": 21", "\"frames\": 0"), damaged);
    assert_eq!(with("\"size\": 400.0", "\"size\": -1.0"), damaged);
    assert_eq!(with("\"size\": 400.0", "\"size\": 1e999"), damaged);
    assert_eq!(with("\"state\": 80.0", "\"state\": -80.0"), damaged);
    assert_eq!(with("20.0,", "1e200,"), damaged);
    assert_eq!(read(b"[]"), Err(FileError::Other));
}
