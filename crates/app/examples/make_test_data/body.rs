//! For the start screen: patients whose images have the shape of a body, made from formulas.
//! Studies are numbered from 9000. All names and numbers are invented.
//!
//! The first patient has a chest CT with contrast of today, which can be seen in 3D, and three
//! earlier studies. Two others have the same name.

use super::dicom::{CT_CLASS, Canvas, DX_CLASS, Dicom, EXPLICIT, Files, MR_CLASS};
use std::f64::consts::PI;
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

type Point = [f64; 3];

/// Voxels across the body, and slices. Coordinates go from -1 to 1 along each axis: x to the
/// patient's left, y to the back, z to the feet.
const SIDE: usize = 256;
const SLICES: usize = 180;
/// Millimetres of one unit.
pub const UNIT: f64 = 190.0;
pub const SPACING: f64 = 2.0 * UNIT / (SIDE as f64 - 1.0);
const STEP: f64 = 2.0 * UNIT / (SLICES as f64 - 1.0);

/// Numbers that look random and are the same each time.
struct Random(u64);

impl Random {
    fn next(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }

    /// Around 0, mostly within 1.
    fn normal(&mut self) -> f64 {
        (0..6).map(|_| self.next() - 0.5).sum::<f64>() * 1.4
    }
}

fn length(v: Point) -> f64 {
    v.iter().map(|x| x * x).sum::<f64>().sqrt()
}

/// How much of each voxel is filled: bone, then vessels.
struct Shape {
    bone: Vec<f32>,
    vessels: Vec<f32>,
}

fn index(v: f64, count: usize) -> f64 {
    (v + 1.0) / 2.0 * (count as f64 - 1.0)
}

fn ball(into: &mut [f32], p: Point, r: f64) {
    let counts = [SIDE, SIDE, SLICES];
    let range = |i: usize| {
        let edge = r + 0.02;
        let low = index(p[i] - edge, counts[i]).max(0.0) as usize;
        let high = index(p[i] + edge, counts[i]).ceil().max(0.0) as usize;
        low..(high + 1).min(counts[i])
    };
    let at = |i: usize, count: usize| i as f64 / (count as f64 - 1.0) * 2.0 - 1.0;
    for z in range(2) {
        for y in range(1) {
            for x in range(0) {
                let q = [at(x, SIDE) - p[0], at(y, SIDE) - p[1], at(z, SLICES) - p[2]];
                let fill = ((r - length(q)) / 0.011 + 0.5).clamp(0.0, 1.0) as f32;
                let v = &mut into[(z * SIDE + y) * SIDE + x];
                *v = v.max(fill);
            }
        }
    }
}

fn steps(from: f64, to: f64, count: usize) -> impl Iterator<Item = f64> {
    (0..count).map(move |i| from + (to - from) * i as f64 / (count as f64 - 1.0))
}

fn bones(v: &mut [f32]) {
    for k in 0..11 {
        let n = f64::from(k);
        let z = -0.80 + n * 0.128;
        let w = 0.36 + 0.33 * (((n + 1.3) / 7.0).min(1.0) * PI / 2.0).sin();
        let deep = 0.30 + 0.17 * (n / 6.0).min(1.0);
        let end = if k < 7 { 2.55 } else { 2.55 - 0.28 * (n - 6.0) };
        for side in [-1.0, 1.0] {
            for t in steps(0.12, end, 220) {
                let p = [
                    side * w * t.sin().powf(0.85),
                    0.10 + deep * t.cos() * 0.92,
                    z + 0.27 * (1.0 - t.cos()) / 2.0 + 0.02 * n * t / 3.0,
                ];
                ball(v, p, 0.021 + 0.004 * t.sin());
            }
        }
    }
    // Breastbone and collar bones.
    for z in steps(-0.72, 0.12, 60) {
        for s in [-1.0, -0.5, 0.0, 0.5, 1.0] {
            let x = s * (0.034 + 0.022 * (z * 9.0 + 1.0).cos());
            ball(v, [x, -0.36 - 0.05 * ((z + 0.72) * 2.0).sin(), z], 0.019);
        }
    }
    for side in [-1.0, 1.0] {
        for t in steps(0.0, 1.0, 70) {
            let p = [
                side * (0.05 + 0.60 * t),
                -0.33 + 0.30 * t * t,
                -0.80 - 0.07 * (t * 3.0).sin(),
            ];
            ball(v, p, 0.026);
        }
    }
    // Spine.
    for k in 0..15 {
        let z = -0.97 + f64::from(k) * 0.137;
        for a in steps(0.0, 2.0 * PI, 14) {
            for h in [-0.022, 0.0, 0.022] {
                // Wider at both ends, with a gap to the next one.
                let wide = 0.050 + 0.35 * f64::abs(h);
                let p = [wide * a.cos(), 0.42 + 0.82 * wide * a.sin(), z + h];
                ball(v, p, 0.036);
            }
        }
        for t in steps(0.0, 1.0, 9) {
            ball(v, [0.0, 0.50 + 0.13 * t, z + 0.09 * t], 0.02);
            for s in [-1.0, 1.0] {
                ball(v, [s * (0.05 + 0.12 * t), 0.49 + 0.03 * t, z], 0.02);
            }
        }
    }
}

fn grow(v: &mut [f32], random: &mut Random, from: Point, to: Point, r: f64, more: u32) {
    let far = 0.05 + r * 3.3;
    let (mut at, mut way) = (from, to);
    for _ in 0..5 {
        way = way.map(|d| d + random.normal() * 0.07);
        let n = length(way);
        way = way.map(|d| d / n);
        let next: Point = std::array::from_fn(|i| at[i] + way[i] * far / 5.0);
        let [x, y, z] = next;
        let inside = (y / 0.36).powi(2) + (x.abs() / 0.62).powi(2) <= 1.05;
        if !inside || x.abs() > 0.60 || !(-0.78..=0.32).contains(&z) {
            return;
        }
        for t in [0.0, 0.33, 0.66] {
            let p = std::array::from_fn(|i| at[i] + (next[i] - at[i]) * t);
            ball(v, p, r.max(0.0065));
        }
        at = next;
    }
    if more == 0 {
        return;
    }
    let branches = if random.next() < 0.86 { 2 } else { 3 };
    for _ in 0..branches {
        let way = way.map(|d| d + random.normal() * 0.52);
        let r = r * (0.68 + 0.18 * random.next());
        grow(v, random, at, way, r, more - 1);
    }
}

fn vessels(v: &mut [f32]) {
    let mut random = Random(0x9E37_79B9_7F4A_7C15);
    let ways = [
        [0.6, 0.0, -0.8],
        [0.9, -0.3, -0.35],
        [1.0, 0.35, 0.1],
        [0.8, -0.2, 0.55],
        [0.6, 0.3, 0.8],
        [0.8, 0.4, -0.5],
        [0.8, -0.5, 0.35],
    ];
    for side in [-1.0, 1.0] {
        for [x, y, z] in ways {
            let from = [side * 0.13, 0.08, -0.18];
            grow(v, &mut random, from, [side * x, y, z], 0.026, 6);
        }
    }
    // The chambers of the heart, and the aorta with its branches.
    for (c, r) in [
        ([0.08, -0.10, 0.12], [0.22, 0.19, 0.27]),
        ([-0.09, -0.14, 0.0], [0.14, 0.13, 0.18]),
    ] {
        for z in 0..SLICES {
            for y in 0..SIDE {
                for x in 0..SIDE {
                    let at = |i: usize, n: usize| i as f64 / (n as f64 - 1.0) * 2.0 - 1.0;
                    let q: Point = [at(x, SIDE) - c[0], at(y, SIDE) - c[1], at(z, SLICES) - c[2]];
                    if q.iter().any(|d| d.abs() > 0.30) {
                        continue;
                    }
                    let (a, b) = (q[2] * 0.8 + q[0] * 0.6, q[0] * 0.8 - q[2] * 0.6);
                    let far = length([a / r[2], q[1] / r[1], b / r[0]]);
                    let place = &mut v[(z * SIDE + y) * SIDE + x];
                    *place = place.max((((1.0 - far) * 14.0).clamp(0.0, 1.0) * 0.7) as f32);
                }
            }
        }
    }
    for t in steps(0.0, 1.0, 120) {
        let z = -0.30 - 0.17 * (t * PI).sin();
        ball(v, [0.02 + 0.09 * t, -0.12 + 0.40 * t, z], 0.058);
    }
    for z in steps(-0.32, 0.95, 160) {
        ball(v, [0.11 - 0.05 * z.max(0.0), 0.28, z], 0.052);
    }
    for side in [-1.0, 1.0] {
        for t in steps(0.0, 1.0, 60) {
            ball(
                v,
                [side * (0.05 + 0.10 * t), -0.02, -0.44 - 0.42 * t],
                0.026,
            );
        }
    }
}

/// The values of a chest in HU.
pub struct Body {
    values: Vec<f32>,
}

impl Body {
    /// `lump` is the radius of something round in the right lung.
    pub fn new(lump: f64) -> Self {
        let mut shape = Shape {
            bone: vec![0.0; SIDE * SIDE * SLICES],
            vessels: vec![0.0; SIDE * SIDE * SLICES],
        };
        bones(&mut shape.bone);
        vessels(&mut shape.vessels);
        let mut random = Random(77);
        let mut values = Vec::with_capacity(shape.bone.len());
        let at = |i: usize, n: usize| i as f64 / (n as f64 - 1.0) * 2.0 - 1.0;
        for i in 0..shape.bone.len() {
            let (x, y) = (at(i % SIDE, SIDE), at(i / SIDE % SIDE, SIDE));
            let z = at(i / SIDE / SIDE, SLICES);
            let noise = random.normal() * 14.0;
            let shoulders = 0.10 * (1.0 - ((z + 0.75) / 0.35).abs()).max(0.0);
            let oval = |rx: f64, ry: f64| (x / rx).powi(2) + ((y - 0.09) / ry).powi(2);
            if oval(0.80 + shoulders, 0.60) > 1.0 {
                values.push(-1000.0);
                continue;
            }
            let mut value: f64 = if oval(0.755 + shoulders, 0.555) > 1.0 {
                -100.0
            } else {
                50.0
            };
            let lung = |side: f64| {
                let (x, y, z) = (x - side * 0.33, y - 0.05, z + 0.22);
                // Narrow at the top, and hollow above the diaphragm.
                let wide = 0.27 * (1.0 - 0.35 * (-z / 0.55).clamp(0.0, 1.0).powi(2));
                let floor = 0.50 - 0.9 * (x * x + y * y);
                (x / wide).powi(2) + (y / 0.38).powi(2) + (z / 0.62).powi(4) < 1.0 && z < floor
            };
            if lung(-1.0) || lung(1.0) {
                value = -860.0;
            }
            if length([x, y - 0.12, 0.0]) < 0.042 && z < -0.25 {
                value = -990.0;
            }
            if length([x + 0.36, y + 0.05, z + 0.2]) < lump {
                value = 40.0;
            }
            let (vessel, bone) = (f64::from(shape.vessels[i]), f64::from(shape.bone[i]));
            value += (330.0 - value).max(0.0) * vessel;
            value += (1150.0 - value).max(0.0) * bone;
            values.push((value + noise) as f32);
        }
        Self { values }
    }

    /// `part` goes from 0 at the head to 1 at the feet.
    pub fn slice(&self, part: f64) -> Canvas {
        let z = ((part * (SLICES as f64 - 1.0)).round() as usize).min(SLICES - 1);
        Canvas {
            width: SIDE,
            height: SIDE,
            values: self.values[z * SIDE * SIDE..][..SIDE * SIDE].to_vec(),
        }
    }

    /// As an X-ray from the front, brighter where there is more. The patient's left is at the
    /// right.
    fn shadow(&self) -> Canvas {
        let mut c = Canvas::new(SIDE, SIDE, 0.0);
        for (i, v) in c.values.iter_mut().enumerate() {
            let (x, z) = (i % SIDE, i / SIDE * SLICES / SIDE);
            let sum: f32 = (0..SIDE)
                .map(|y| (self.values[(z * SIDE + y) * SIDE + x] + 1000.0).max(0.0) / 1000.0)
                .sum();
            *v = 4000.0 * (1.0 - (-sum / 70.0).exp());
        }
        c
    }
}

/// As `YYYYMMDD`, so many days before today.
pub fn day(before: u64) -> String {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    let days = now.unwrap_or(Duration::ZERO).as_secs() / 86_400 - before;
    // From the first of March of year 0, see Howard Hinnant's days_from_civil.
    let z = days + 719_468;
    let (era, doe) = (z / 146_097, z % 146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let (d, m) = (
        doy - (153 * mp + 2) / 5 + 1,
        if mp < 10 { mp + 3 } else { mp - 9 },
    );
    let y = yoe + era * 400 + u64::from(m <= 2);
    format!("{y:04}{m:02}{d:02}")
}

struct Series<'a> {
    study: u32,
    number: u32,
    description: &'a str,
    /// Centre and width.
    window: [i32; 2],
    slices: usize,
}

struct Person<'a> {
    name: &'a str,
    id: &'a str,
    born: &'a str,
    sex: &'a str,
}

fn write(
    files: &mut Files,
    body: &Body,
    who: &Person,
    when: (&str, &str),
    study: &str,
    series: &Series,
) -> std::io::Result<()> {
    for i in 1..=series.slices {
        // One slice alone is the most telling one.
        let part = match series.slices {
            1 => 0.44,
            n => (i - 1) as f64 / (n - 1) as f64,
        };
        let step = 2.0 * UNIT / (series.slices.max(2) - 1) as f64;
        let image = Dicom::new(
            series.study,
            series.number,
            i as u32,
            CT_CLASS,
            "CT",
            series.description,
        )
        .patient(who.name, who.id, who.born, who.sex)
        .study(when.0, study)
        .set(0x0008, 0x0030, "TM", when.1)
        .set(
            0x0018,
            0x0010,
            "LO",
            if study.contains("contrast") {
                "Yes"
            } else {
                ""
            },
        )
        .plane(
            [-UNIT, -UNIT, UNIT - part * 2.0 * UNIT],
            "1\\0\\0\\0\\1\\0",
            [SPACING, SPACING],
            step.min(STEP.max(5.0)),
        )
        .set(0x0028, 0x1050, "DS", &series.window[0].to_string())
        .set(0x0028, 0x1051, "DS", &series.window[1].to_string())
        .signed(&body.slice(part), -1024.0, 1.0);
        let name = format!("{}/{}/{i:03}.dcm", series.study, series.number);
        files.write(&name, image.bytes(EXPLICIT))?;
    }
    Ok(())
}

fn x_ray(
    files: &mut Files,
    body: &Body,
    who: &Person,
    study: u32,
    date: &str,
) -> std::io::Result<()> {
    let image = Dicom::new(study, 1, 1, DX_CLASS, "DX", "Chest, front")
        .patient(who.name, who.id, who.born, who.sex)
        .study(date, "X-ray of the chest")
        .set(0x0028, 0x1050, "DS", "2100")
        .set(0x0028, 0x1051, "DS", "3400")
        .signed(&body.shadow(), 0.0, 1.0);
    files.write(&format!("{study}/1/001.dcm"), image.bytes(EXPLICIT))
}

const LUNG: [i32; 2] = [-500, 1500];
const SOFT: [i32; 2] = [45, 420];
const BONE: [i32; 2] = [420, 1900];

pub const PATIENTS: u32 = 10;
pub const STUDIES: u32 = 13;

pub fn make(folder: &Path) -> std::io::Result<usize> {
    let mut files = Files::new(folder);
    let (now, before) = (Body::new(0.075), Body::new(0.05));
    let maria = Person {
        name: "Example^Maria",
        id: "EX-20418",
        born: "19610314",
        sex: "F",
    };
    let today = day(0);
    let series = |study, number, description, window, slices| Series {
        study,
        number,
        description,
        window,
        slices,
    };
    let name = "CT chest with contrast";
    for s in [
        series(9000, 1, "Lung", LUNG, 60),
        series(9000, 2, "Soft tissue", SOFT, SLICES),
        series(9000, 3, "Bone", BONE, 45),
    ] {
        write(&mut files, &now, &maria, (&today, "094200"), name, &s)?;
    }
    for s in [
        series(9001, 1, "Lung", LUNG, 40),
        series(9001, 2, "Soft tissue", SOFT, 120),
    ] {
        write(&mut files, &before, &maria, (&day(400), "101500"), name, &s)?;
    }
    let s = series(9002, 1, "Lung", LUNG, 20);
    write(
        &mut files,
        &before,
        &maria,
        (&day(1500), "101500"),
        "CT chest",
        &s,
    )?;
    x_ray(&mut files, &before, &maria, 9003, &day(2600))?;

    let other = |name, id, born, sex| Person {
        name,
        id,
        born,
        sex,
    };
    let people = [
        (
            other("Sample^Jonas", "EX-20391", "19580902", "M"),
            "CT chest",
            "091500",
            SOFT,
            0,
        ),
        (
            other("Berger^Anna", "EX-20377", "19740521", "F"),
            "CT follow-up",
            "085000",
            LUNG,
            0,
        ),
        (
            other("Test^Oliver", "EX-20360", "19490117", "M"),
            "CT thoracic spine",
            "083100",
            BONE,
            0,
        ),
        // The same name twice.
        (
            other("Muster^Eva", "EX-20344", "19830709", "F"),
            "CT angiography",
            "080400",
            SOFT,
            0,
        ),
        (
            other("Muster^Eva", "EX-11872", "19510228", "F"),
            "CT chest",
            "074800",
            LUNG,
            0,
        ),
        // Ideographic and phonetic parts beside the letters, and only a family name.
        (
            other(
                "Yamada^Tarou=山田^太郎=やまだ^たろう",
                "EX-20310",
                "19691130",
                "M",
            ),
            "CT chest",
            "073000",
            SOFT,
            3,
        ),
        (
            other("Specimen", "EX-20298", "19770414", "O"),
            "CT chest",
            "071200",
            LUNG,
            4,
        ),
        (
            other(
                "Featherstonehaugh-Cholmondeley^Maximiliana Bartholomea",
                "EX-20285",
                "19350606",
                "F",
            ),
            "CT chest, low dose",
            "114000",
            LUNG,
            12,
        ),
    ];
    for (i, (who, study, time, window, days)) in people.iter().enumerate() {
        let s = series(9010 + i as u32, 1, "Axial", *window, 5);
        write(&mut files, &now, who, (&day(*days), time), study, &s)?;
    }
    // No 3D for MR.
    let who = other("Model^Peter", "EX-20271", "19660325", "M");
    for i in 1..=30u32 {
        let mut c = Canvas::new(192, 192, 0.0);
        let t = f64::from(i) / 30.0;
        c.paint(|x, y| {
            let (x, y) = ((x - 95.5) / 80.0, (y - 95.5) / 92.0);
            let r = (x * x + y * y).sqrt() / (0.55 + 0.45 * (t * PI).sin());
            Some(match r {
                _ if r > 1.0 => 5.0,
                _ if r > 0.94 => 620.0,
                _ if r > 0.88 => 60.0,
                _ if (x.abs() - 0.14).hypot(y * 0.5) < 0.11 => 150.0,
                _ => (330.0 + 90.0 * ((x * 19.0).sin() * (y * 17.0 + x * 6.0).cos())) as f32,
            })
        });
        let image = Dicom::new(9030, 1, i, MR_CLASS, "MR", "T1 axial")
            .patient(who.name, who.id, who.born, who.sex)
            .study(&day(5), "MR head")
            .plane(
                [-95.0, -95.0, 5.0 * f64::from(i)],
                "1\\0\\0\\0\\1\\0",
                [1.0, 1.0],
                5.0,
            )
            .set(0x0028, 0x1050, "DS", "330")
            .set(0x0028, 0x1051, "DS", "640")
            .signed(&c, 0.0, 1.0);
        files.write(&format!("9030/{i:03}.dcm"), image.bytes(EXPLICIT))?;
    }
    Ok(files.count)
}
