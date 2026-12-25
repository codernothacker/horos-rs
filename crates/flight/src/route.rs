//! Key positions and the images between them.

use crate::pose::Pose;
use serde::{Deserialize, Serialize};

/// More would be no flight that a person sets up.
pub const MAX_KEYS: usize = 1000;
pub const MAX_FRAMES: u32 = 5000;

/// Where an image is between two keys.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Step {
    /// From 0 at one key to 1 at the next.
    pub part: f64,
    pub smooth: bool,
}

impl Step {
    /// A number between the second and the third of four that follow each other. It is never
    /// beyond these two: a window or an opacity must not swing over.
    pub fn number(&self, [a, b, c, d]: [f64; 4]) -> f64 {
        let t = self.part;
        if !self.smooth {
            return b + (c - b) * t;
        }
        // Slopes as Fritsch and Butland choose them.
        let slope = |left: f64, right: f64| {
            if left * right <= 0.0 {
                0.0
            } else {
                2.0 * left * right / (left + right)
            }
        };
        let (m0, m1) = (slope(b - a, c - b), slope(c - b, d - c));
        hermite(b, c, m0, m1, t)
    }

    /// What cannot be mixed changes at its key.
    pub fn choice<'a, T: ?Sized>(&self, before: &'a T, after: &'a T) -> &'a T {
        if self.part >= 1.0 { after } else { before }
    }
}

fn hermite(b: f64, c: f64, m0: f64, m1: f64, t: f64) -> f64 {
    let (t2, t3) = (t * t, t * t * t);
    b * (2.0 * t3 - 3.0 * t2 + 1.0)
        + c * (3.0 * t2 - 2.0 * t3)
        + m0 * (t3 - 2.0 * t2 + t)
        + m1 * (t3 - t2)
}

/// What a key holds beside its pose: the window, the opacity and what else a picture has.
pub trait Between: Clone {
    /// Between the second and the third of four keys. At an end the outer one is there twice.
    fn between(around: [&Self; 4], step: &Step) -> Self;
}

impl Between for () {
    fn between(_: [&Self; 4], _: &Step) {}
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Key<S> {
    pub pose: Pose,
    pub state: S,
}

/// The images are spread evenly: as many from each key to the next, as in Horos. The first
/// image is the first key and the last one the last. A closed flight goes from the last key
/// back to the first, which is not shown twice.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Flight<S> {
    pub keys: Vec<Key<S>>,
    /// On a curve through the keys and not on straight lines.
    pub smooth: bool,
    pub closed: bool,
    /// Number of images. Never fewer than keys, see [`Self::count`].
    pub frames: u32,
}

impl<S> Default for Flight<S> {
    fn default() -> Self {
        Self {
            keys: Vec::new(),
            smooth: true,
            closed: false,
            frames: 50,
        }
    }
}

impl<S> Flight<S> {
    /// For one from a file, which can be anything. `state` checks what this crate knows
    /// nothing about.
    pub fn is_usable(&self, state: impl Fn(&Pose, &S) -> bool) -> bool {
        self.keys.len() <= MAX_KEYS
            && (2..=MAX_FRAMES).contains(&self.frames)
            && self
                .keys
                .iter()
                .all(|k| k.pose.is_usable() && state(&k.pose, &k.state))
    }

    /// Images, or 0 without two keys.
    pub fn count(&self) -> u32 {
        let keys = self.keys.len() as u32;
        if keys < 2 {
            0
        } else {
            self.frames.clamp(keys, MAX_FRAMES.max(keys))
        }
    }

    /// The image that is a key.
    pub fn frame_of(&self, key: usize) -> u32 {
        let (keys, count) = (self.keys.len() as u64, u64::from(self.count()));
        if keys < 2 {
            return 0;
        }
        let (all, spans) = if self.closed {
            (count, keys)
        } else {
            (count - 1, keys - 1)
        };
        // Rounded to the nearest.
        ((2 * key as u64 * all + spans) / (2 * spans)) as u32
    }

    /// The key before an image, or at it, and the part of the way to the next.
    fn place(&self, frame: u32) -> (usize, f64) {
        let frame = frame.min(self.count().saturating_sub(1));
        let keys = self.keys.len();
        let first = (0..keys).rev().find(|k| self.frame_of(*k) <= frame);
        let first = first.unwrap_or(0);
        let (from, to) = (self.frame_of(first), self.frame_of(first + 1));
        if frame == from || (!self.closed && first + 1 == keys) {
            return (first, 0.0);
        }
        (first, f64::from(frame - from) / f64::from(to - from))
    }

    /// The number of a key next to `key`, if there is one there.
    fn beside(&self, key: usize, by: isize) -> Option<usize> {
        let (keys, to) = (self.keys.len() as isize, key as isize + by);
        if self.closed {
            Some(to.rem_euclid(keys) as usize)
        } else {
            (0..keys).contains(&to).then_some(to as usize)
        }
    }

    /// Where the camera is in an image.
    pub fn pose(&self, frame: u32) -> Option<Pose> {
        if self.count() == 0 {
            return None;
        }
        let (key, part) = self.place(frame);
        Some(self.pose_at(key, part))
    }

    /// After a key, at a part of the way to the next.
    pub fn pose_at(&self, key: usize, part: f64) -> Pose {
        let pose = |by: isize| self.beside(key, by).map(|k| self.keys[k].pose);
        let here = self.keys[key].pose;
        let (Some(next), true) = (pose(1), part > 0.0) else {
            return here;
        };
        // A curve needs three keys, as in Horos.
        let smooth = self.smooth && self.keys.len() > 2;
        let step = Step { part, smooth };
        let sizes = [
            pose(-1).unwrap_or(here),
            here,
            next,
            pose(2).unwrap_or(next),
        ];
        // In proportion, as a zoom is seen.
        let size = step.number(sizes.map(|p| p.size.ln())).exp();
        // The keys that have a say here. Round a closed flight some can be there twice.
        let reach = if smooth { REACH } else { 1 };
        let before = (1..reach).map_while(|by| pose(-by));
        let mut around: Vec<Pose> = before.collect();
        around.reverse();
        let index = around.len();
        around.extend((0..=reach).map_while(pose));
        let at = curve(around.iter().map(|p| p.at), index, &step);
        let turned = turn(&around, index, &step).map_or(here, |q| here.turned_to(q));
        Pose { at, size, ..turned }
    }
}

impl<S: Between> Flight<S> {
    /// An image: where the camera is, and the rest of the picture.
    pub fn at(&self, frame: u32) -> Option<(Pose, S)> {
        let pose = self.pose(frame)?;
        let (key, part) = self.place(frame);
        let state = |by: isize| self.beside(key, by).map(|k| &self.keys[k].state);
        let here = &self.keys[key].state;
        if part == 0.0 {
            return Some((pose, here.clone()));
        }
        let next = state(1)?;
        let around = [
            state(-1).unwrap_or(here),
            here,
            next,
            state(2).unwrap_or(next),
        ];
        let smooth = self.smooth && self.keys.len() > 2;
        Some((pose, S::between(around, &Step { part, smooth })))
    }
}

/// So many keys to each side decide about a curve. Those further away would change it by less
/// than a millionth of a millionth.
const REACH: isize = 20;

/// The natural cubic spline through points that follow each other in even steps, between
/// `index` and the next. Its speed and its bend have no jumps.
fn curve<const N: usize>(
    points: impl Iterator<Item = [f64; N]>,
    index: usize,
    step: &Step,
) -> [f64; N] {
    let p: Vec<[f64; N]> = points.collect();
    let (b, c) = (p[index], p[index + 1]);
    if !step.smooth {
        return std::array::from_fn(|k| b[k] + (c[k] - b[k]) * step.part);
    }
    // The slopes m at the points: m[i-1] + 4 m[i] + m[i+1] = 3 (p[i+1] - p[i-1]), and at the
    // ends 2 m[0] + m[1] = 3 (p[1] - p[0]).
    let last = p.len() - 1;
    let mut upper = vec![0.0; p.len()];
    let mut m = vec![[0.0; N]; p.len()];
    for i in 0..=last {
        let (left, right) = (i.saturating_sub(1), (i + 1).min(last));
        let middle = if i == 0 || i == last { 2.0 } else { 4.0 };
        let (above, before) = if i == 0 {
            (0.0, [0.0; N])
        } else {
            (upper[i - 1], m[i - 1])
        };
        let divide = middle - above;
        upper[i] = 1.0 / divide;
        m[i] = std::array::from_fn(|k| (3.0 * (p[right][k] - p[left][k]) - before[k]) / divide);
    }
    for i in (index..last).rev() {
        let after = m[i + 1];
        m[i] = std::array::from_fn(|k| m[i][k] - upper[i] * after[k]);
    }
    std::array::from_fn(|k| hermite(b[k], c[k], m[index][k], m[index + 1][k], step.part))
}

/// The way a camera is turned, as a quaternion.
fn turn(around: &[Pose], index: usize, step: &Step) -> Option<[f64; 4]> {
    let mut all: Vec<[f64; 4]> = around.iter().map(Pose::quaternion).collect::<Option<_>>()?;
    let dot4 = |a: [f64; 4], b: [f64; 4]| (0..4).map(|i| a[i] * b[i]).sum::<f64>();
    // The same turn can be written with either sign: the one nearer to its neighbour.
    for i in 1..all.len() {
        if dot4(all[i - 1], all[i]) < 0.0 {
            all[i] = all[i].map(|v| -v);
        }
    }
    let normal = |q: [f64; 4]| {
        let n = dot4(q, q).sqrt();
        (n > 0.2).then(|| q.map(|v| v / n))
    };
    if step.smooth
        && let Some(q) = normal(curve(all.iter().copied(), index, step))
    {
        return Some(q);
    }
    // With an even speed around one axis.
    let (b, c) = (all[index], all[index + 1]);
    let angle = dot4(b, c).clamp(-1.0, 1.0).acos();
    let part = |f: f64| {
        if angle < 1e-6 {
            f
        } else {
            (f * angle).sin() / angle.sin()
        }
    };
    let (m, n) = (part(1.0 - step.part), part(step.part));
    normal(std::array::from_fn(|i| b[i] * m + c[i] * n))
}
