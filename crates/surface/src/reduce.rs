//! Reduction by moving a vertex onto a neighbour (half-edge collapse), ordered
//! by the quadric error of Garland and Heckbert.
//!
//! Remaining vertices therefore are original ones, and every removed vertex is
//! attached to the new triangle nearest to it. With an error limit each step
//! checks the true distance both ways: from these vertices to the new triangles,
//! and from the middle and the edge middles of the new triangles to the original
//! ones.

use std::collections::BinaryHeap;

use viewer_types::{cross, dot};

use crate::{Control, DEFAULT_MAX_MEMORY, Error, Mesh, filled, reserved, sub};

/// Part of the error limit that the tested points may use. The rest is for the
/// surface between them.
const TESTED: f64 = 0.9;

/// When to stop: at the target, or when nothing more fits under the error limit.
/// At least one of the two is needed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Reduction {
    pub target_triangles: Option<usize>,
    /// Largest distance between the original and the reduced surface. Tested at
    /// the original vertices and at the middle and the edge middles of the new
    /// triangles, with a tenth to spare for the points between.
    pub max_error_mm: Option<f64>,
    /// Bytes of extra memory.
    pub max_memory: u64,
}

impl Default for Reduction {
    fn default() -> Self {
        Self {
            target_triangles: None,
            max_error_mm: None,
            max_memory: DEFAULT_MAX_MEMORY,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ReductionReport {
    pub before: usize,
    /// Can be above the target when the shape or the error limit allows no more.
    pub after: usize,
    /// Largest distance of an original vertex from the reduced surface.
    pub error_mm: f64,
}

const NONE: u32 = u32::MAX;
const DEAD: [u32; 3] = [NONE; 3];
/// More triangles than this at one vertex give a poor mesh and slow steps.
const MAX_DEGREE: usize = 32;

type V3 = [f64; 3];

/// Sum of squared distances to planes, weighted by triangle area.
#[derive(Clone, Copy, Default)]
struct Quadric([f64; 10]);

impl Quadric {
    fn plane(n: V3, d: f64, w: f64) -> Self {
        let [a, b, c] = n;
        Self(
            [
                a * a,
                a * b,
                a * c,
                a * d,
                b * b,
                b * c,
                b * d,
                c * c,
                c * d,
                d * d,
            ]
            .map(|x| x * w),
        )
    }

    fn add(&mut self, other: &Self) {
        for (a, b) in self.0.iter_mut().zip(&other.0) {
            *a += b;
        }
    }

    fn at(&self, [x, y, z]: V3) -> f64 {
        let q = &self.0;
        q[0] * x * x
            + 2.0 * (q[1] * x * y + q[2] * x * z + q[3] * x)
            + q[4] * y * y
            + 2.0 * (q[5] * y * z + q[6] * y)
            + q[7] * z * z
            + 2.0 * q[8] * z
            + q[9]
    }
}

/// Lowest cost first; the vertex number makes the order definite.
struct Entry {
    cost: f64,
    vertex: u32,
    stamp: u32,
}

impl Ord for Entry {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        other
            .cost
            .total_cmp(&self.cost)
            .then(other.vertex.cmp(&self.vertex))
    }
}
impl PartialOrd for Entry {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}
impl PartialEq for Entry {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other).is_eq()
    }
}
impl Eq for Entry {}

struct Work<'a> {
    vertices: &'a [[f32; 3]],
    /// The mesh as it came, with its corner lists.
    original: &'a [[u32; 3]],
    original_first: Vec<u32>,
    original_next: Vec<u32>,
    /// Subtracted from every position, for precision.
    centre: V3,
    triangles: Vec<[u32; 3]>,
    /// Lists of the corners `3 * triangle + k` at each vertex.
    first_corner: Vec<u32>,
    next_corner: Vec<u32>,
    /// Lists of the removed vertices attached to each triangle.
    first_point: Vec<u32>,
    next_point: Vec<u32>,
    quadrics: Vec<Quadric>,
    stamps: Vec<u32>,
    heap: BinaryHeap<Entry>,
}

/// Bytes per vertex and per triangle of [`Work`], with the heap at its fullest.
const PER_VERTEX: u64 = 4 + 4 + 4 + 80 + 4 + 32;
const PER_TRIANGLE: u64 = 12 + 12 + 12 + 4;

impl Work<'_> {
    fn position(&self, v: u32) -> V3 {
        sub(self.vertices[v as usize].map(f64::from), self.centre)
    }

    /// Triangles at a vertex. Unlinks the dead ones on the way.
    fn around(&mut self, v: u32, out: &mut Vec<u32>) {
        out.clear();
        let mut last = NONE;
        let mut c = self.first_corner[v as usize];
        while c != NONE {
            let next = self.next_corner[c as usize];
            if self.triangles[c as usize / 3] == DEAD {
                if last == NONE {
                    self.first_corner[v as usize] = next;
                } else {
                    self.next_corner[last as usize] = next;
                }
            } else {
                out.push(c / 3);
                last = c;
            }
            c = next;
        }
    }

    /// The neighbours over these triangles of `v`, each once, and whether the
    /// triangles form a full ring.
    fn ring(&self, v: u32, faces: &[u32], out: &mut Vec<u32>) -> bool {
        out.clear();
        for &f in faces {
            out.extend(self.triangles[f as usize].iter().filter(|&&n| n != v));
        }
        out.sort_unstable();
        let pairs = out.len() == 2 * faces.len()
            && out.len() >= 6
            && out.as_chunks::<2>().0.iter().all(|p| p[0] == p[1])
            && out
                .as_chunks::<2>()
                .0
                .iter()
                .is_sorted_by(|a, b| a[0] < b[0]);
        out.dedup();
        pairs
    }

    fn cost(&self, from: u32, to: u32) -> f64 {
        let (p, q) = (self.position(from), self.position(to));
        let l = sub(p, q);
        let quadric = self.quadrics[from as usize].at(q) + self.quadrics[to as usize].at(q);
        // The small term prefers short edges where everything is flat.
        quadric.max(0.0) + 1e-5 * dot(l, l) * dot(l, l)
    }

    fn enqueue(&mut self, v: u32, faces: &mut Vec<u32>, ring: &mut Vec<u32>) {
        self.stamps[v as usize] = self.stamps[v as usize].wrapping_add(1);
        self.around(v, faces);
        if faces.len() > MAX_DEGREE || !self.ring(v, faces, ring) {
            return;
        }
        let cost = ring
            .iter()
            .map(|&n| self.cost(v, n))
            .fold(f64::INFINITY, f64::min);
        self.push(cost, v);
    }

    fn push(&mut self, cost: f64, vertex: u32) {
        if self.heap.len() >= self.heap.capacity() {
            // At most one entry per vertex is current, so this frees half.
            let stamps = &self.stamps;
            self.heap.retain(|e| stamps[e.vertex as usize] == e.stamp);
        }
        let stamp = self.stamps[vertex as usize];
        self.heap.push(Entry {
            cost,
            vertex,
            stamp,
        });
    }

    fn normal(&self, t: [u32; 3]) -> V3 {
        let [a, b, c] = t.map(|v| self.position(v));
        cross(sub(b, a), sub(c, a))
    }

    /// Whether the mesh stays a proper surface when `a` moves onto `b`.
    fn allowed(&self, a: u32, b: u32, s: &Scratch) -> bool {
        // The common neighbours must be the two across the edge, and the edge
        // between those two must not close a triangle on both sides.
        let mut common = s.ring_a.iter().filter(|n| s.ring_b.contains(n));
        let (Some(&c), Some(&d), None) = (common.next(), common.next(), common.next()) else {
            return false;
        };
        let has = |faces: &[u32], x: u32, y: u32| {
            faces.iter().any(|&f| {
                let t = &self.triangles[f as usize];
                t.contains(&x) && t.contains(&y)
            })
        };
        if !has(&s.faces_a, b, c) || !has(&s.faces_a, b, d) {
            return false;
        }
        if has(&s.faces_a, c, d) && has(&s.faces_b, c, d) {
            return false;
        }
        if s.faces_a.len() + s.faces_b.len() > MAX_DEGREE + 4 {
            return false;
        }
        // No triangle may turn over or become much thinner than it was.
        s.faces_a.iter().all(|&f| {
            let old = self.triangles[f as usize];
            if old.contains(&b) {
                return true;
            }
            let new = old.map(|v| if v == a { b } else { v });
            let (n, m) = (self.normal(old), self.normal(new));
            let (ln, lm) = (dot(n, n).sqrt(), dot(m, m).sqrt());
            let shape = |t: [u32; 3], double_area: f64| {
                let [p, q, r] = t.map(|v| self.position(v));
                let sum: f64 = [sub(p, q), sub(q, r), sub(r, p)]
                    .iter()
                    .map(|&e| dot(e, e))
                    .sum();
                double_area / sum.max(f64::MIN_POSITIVE)
            };
            lm > 0.0 && dot(n, m) >= 0.2 * ln * lm && shape(new, lm) >= shape(old, ln).min(0.02)
        })
    }

    /// Nearest of the new triangles for each vertex to attach; `false` when one is
    /// further than allowed.
    fn attach(&self, a: u32, b: u32, limit: f64, s: &mut Scratch) -> bool {
        s.new_faces.clear();
        for &f in &s.faces_a {
            let t = self.triangles[f as usize];
            if !t.contains(&b) {
                let t = t.map(|v| self.position(if v == a { b } else { v }));
                s.new_faces.push((f, t));
            }
        }
        s.targets.clear();
        s.points.iter().all(|&(_, q)| {
            let best = s
                .new_faces
                .iter()
                .map(|(f, t)| (distance_squared(q, t), *f))
                .min_by(|x, y| x.0.total_cmp(&y.0));
            match best {
                Some((d, f)) if d <= limit => {
                    s.targets.push(f);
                    true
                }
                _ => false,
            }
        })
    }

    /// Whether the new triangles of the last [`Work::attach`] are close to the
    /// original surface, looked up around the original vertex nearest to each
    /// tested point.
    fn close_to_original(&self, b: u32, limit: f64, s: &Scratch) -> bool {
        let close = |q: V3| {
            let ring = s.ring_a.iter().map(|&v| (v, self.position(v)));
            let nearest = s
                .points
                .iter()
                .copied()
                .chain(ring)
                .map(|(v, p)| {
                    let d = sub(p, q);
                    (dot(d, d), v)
                })
                .min_by(|x, y| x.0.total_cmp(&y.0));
            let Some((_, v)) = nearest else {
                return false;
            };
            let mut c = self.original_first[v as usize];
            while c != NONE {
                let t = self.original[c as usize / 3].map(|v| self.position(v));
                if distance_squared(q, &t) <= limit {
                    return true;
                }
                c = self.original_next[c as usize];
            }
            false
        };
        let b = self.position(b);
        s.new_faces.iter().all(|(_, t)| {
            // Only edges at `b` are new. One per triangle covers each of them.
            let k = t.iter().position(|p| *p == b).unwrap_or(0);
            let next = t[(k + 1) % 3];
            close([0, 1, 2].map(|i| (t[0][i] + t[1][i] + t[2][i]) / 3.0))
                && close([0, 1, 2].map(|i| (b[i] + next[i]) / 2.0))
        })
    }

    fn collapse(&mut self, a: u32, b: u32, s: &Scratch) {
        for &f in &s.faces_a {
            self.first_point[f as usize] = NONE;
            let t = &mut self.triangles[f as usize];
            if t.contains(&b) {
                *t = DEAD;
            } else {
                *t = t.map(|v| if v == a { b } else { v });
            }
        }
        for (&(p, _), &f) in s.points.iter().zip(&s.targets) {
            self.next_point[p as usize] = self.first_point[f as usize];
            self.first_point[f as usize] = p;
        }
        let mut c = self.first_corner[a as usize];
        while c != NONE {
            let next = self.next_corner[c as usize];
            self.next_corner[c as usize] = self.first_corner[b as usize];
            self.first_corner[b as usize] = c;
            c = next;
        }
        self.first_corner[a as usize] = NONE;
        let q = self.quadrics[a as usize];
        self.quadrics[b as usize].add(&q);
        self.stamps[a as usize] = self.stamps[a as usize].wrapping_add(1);
    }
}

#[derive(Default)]
struct Scratch {
    faces_a: Vec<u32>,
    ring_a: Vec<u32>,
    faces_b: Vec<u32>,
    ring_b: Vec<u32>,
    candidates: Vec<(f64, u32)>,
    /// Vertices to attach, with their positions.
    points: Vec<(u32, V3)>,
    targets: Vec<u32>,
    new_faces: Vec<(u32, [V3; 3])>,
}

impl Mesh {
    /// Removes triangles where that changes the shape least. A closed mesh stays
    /// closed and open edges stay as they are. The result can cut itself where
    /// two walls are closer than the error.
    ///
    /// Vertices are only removed, so a round object loses a little volume, up to
    /// area times error: take [`Mesh::stats`] before this for measurements.
    ///
    /// Extra memory: about 105 bytes per triangle of a closed mesh.
    pub fn reduce(
        &mut self,
        how: &Reduction,
        control: &Control<'_>,
    ) -> Result<ReductionReport, Error> {
        if how.target_triangles.is_none() && how.max_error_mm.is_none() {
            return Err(Error::InvalidArgument("neither a target nor an error"));
        }
        if how.max_error_mm.is_some_and(|e| !e.is_finite() || e < 0.0) {
            return Err(Error::InvalidArgument("the largest error is not valid"));
        }
        self.validate()?;
        let before = self.triangles.len();
        let (n, target) = (self.vertices.len(), how.target_triangles.unwrap_or(0));
        let needed = PER_VERTEX * n as u64 + PER_TRIANGLE * before as u64;
        if needed > how.max_memory {
            return Err(Error::MemoryLimit {
                needed,
                limit: how.max_memory,
                triangles: before as u64,
            });
        }
        let unchanged = ReductionReport {
            before,
            after: before,
            error_mm: 0.0,
        };
        let Some([lo, hi]) = self.bounds() else {
            return Ok(unchanged);
        };
        if before <= target {
            return Ok(unchanged);
        }

        let mut triangles = reserved(before)?;
        triangles.extend_from_slice(&self.triangles);
        let mut heap = BinaryHeap::new();
        heap.try_reserve_exact(2 * n)
            .map_err(|_| Error::OutOfMemory)?;
        let mut w = Work {
            vertices: &self.vertices,
            original: &self.triangles,
            original_first: Vec::new(),
            original_next: Vec::new(),
            centre: [0, 1, 2].map(|i| (f64::from(lo[i]) + f64::from(hi[i])) / 2.0),
            triangles,
            first_corner: filled(n, NONE)?,
            next_corner: filled(3 * before, NONE)?,
            first_point: filled(before, NONE)?,
            next_point: filled(n, NONE)?,
            quadrics: filled(n, Quadric::default())?,
            stamps: filled(n, 0)?,
            heap,
        };
        let mut alive = before;
        for i in 0..before {
            let t = w.triangles[i];
            let normal = w.normal(t);
            let length = dot(normal, normal).sqrt();
            if length > 0.0 {
                let unit = normal.map(|c| c / length);
                let d = -dot(unit, w.position(t[0]));
                let q = Quadric::plane(unit, d, length / 6.0);
                for v in t {
                    w.quadrics[v as usize].add(&q);
                }
            }
            for (k, &v) in t.iter().enumerate() {
                let c = 3 * i + k;
                w.next_corner[c] = w.first_corner[v as usize];
                w.first_corner[v as usize] = c as u32;
            }
        }
        if how.max_error_mm.is_some() {
            w.original_first = reserved(n)?;
            w.original_first.extend_from_slice(&w.first_corner);
            w.original_next = reserved(3 * before)?;
            w.original_next.extend_from_slice(&w.next_corner);
        }
        let mut s = Scratch::default();
        for v in 0..n as u32 {
            if v.is_multiple_of(1 << 14) {
                control.step(0.1 * f64::from(v) / n as f64)?;
            }
            w.enqueue(v, &mut s.faces_a, &mut s.ring_a);
        }

        let limit = how
            .max_error_mm
            .map_or(f64::INFINITY, |e| (TESTED * e).powi(2));
        let mut done = 0.1f64;
        let mut steps = 0u32;
        while alive > target {
            let Some(Entry {
                cost,
                vertex: a,
                stamp,
            }) = w.heap.pop()
            else {
                break;
            };
            steps = steps.wrapping_add(1);
            if steps.is_multiple_of(1 << 12) {
                let part = (before - alive) as f64 / (before - target) as f64;
                done = done.max(0.1 + 0.8 * part);
                control.step(done)?;
            }
            if w.stamps[a as usize] != stamp {
                continue;
            }
            w.around(a, &mut s.faces_a);
            if !w.ring(a, &s.faces_a, &mut s.ring_a) {
                continue;
            }
            s.points.clear();
            s.points.push((a, w.position(a)));
            for &f in &s.faces_a {
                let mut p = w.first_point[f as usize];
                while p != NONE {
                    s.points.push((p, w.position(p)));
                    p = w.next_point[p as usize];
                }
            }
            s.candidates.clear();
            for &b in &s.ring_a {
                s.candidates.push((w.cost(a, b), b));
            }
            s.candidates
                .sort_unstable_by(|x, y| x.0.total_cmp(&y.0).then(x.1.cmp(&y.1)));
            for i in 0..s.candidates.len() {
                let (c, b) = s.candidates[i];
                // Those below the cost of this entry were refused before.
                if c < cost {
                    continue;
                }
                w.around(b, &mut s.faces_b);
                w.ring(b, &s.faces_b, &mut s.ring_b);
                if !w.allowed(a, b, &s) || !w.attach(a, b, limit, &mut s) {
                    continue;
                }
                if how.max_error_mm.is_some() && !w.close_to_original(b, limit, &s) {
                    continue;
                }
                if c > cost && w.heap.peek().is_some_and(|e| e.cost < c) {
                    // The cheaper ones failed, so others come first now.
                    w.push(c, a);
                    break;
                }
                w.collapse(a, b, &s);
                alive -= 2;
                w.enqueue(b, &mut s.faces_b, &mut s.ring_b);
                for i in 0..s.ring_a.len() {
                    let v = s.ring_a[i];
                    if v != b {
                        w.enqueue(v, &mut s.faces_b, &mut s.ring_b);
                    }
                }
                break;
            }
        }

        control.step(0.95)?;
        let mut worst = 0.0f64;
        for (f, t) in w.triangles.iter().enumerate() {
            if *t == DEAD {
                continue;
            }
            let corners = t.map(|v| w.position(v));
            let mut p = w.first_point[f];
            while p != NONE {
                worst = worst.max(distance_squared(w.position(p), &corners));
                p = w.next_point[p as usize];
            }
        }
        let Work {
            mut triangles,
            stamps,
            ..
        } = w;
        triangles.retain(|t| *t != DEAD);
        self.triangles = triangles;
        self.compact(stamps);
        control.step(1.0).ok();
        Ok(ReductionReport {
            before,
            after: self.triangles.len(),
            error_mm: worst.sqrt(),
        })
    }
}

/// Squared distance of a point from a triangle. NaN never comes out for finite
/// positions, also when the triangle has no area.
fn distance_squared(p: V3, [a, b, c]: &[V3; 3]) -> f64 {
    let (a, b, c) = (*a, *b, *c);
    let n = cross(sub(b, a), sub(c, a));
    let nn = dot(n, n);
    let inside = |a: V3, b: V3| dot(cross(sub(b, a), sub(p, a)), n) >= 0.0;
    if nn > 0.0 && inside(a, b) && inside(b, c) && inside(c, a) {
        let d = dot(sub(p, a), n);
        return d * d / nn;
    }
    let to_edge = |a: V3, b: V3| {
        let (e, q) = (sub(b, a), sub(p, a));
        let l = dot(e, e);
        let t = if l > 0.0 {
            (dot(e, q) / l).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let r = sub(q, e.map(|x| x * t));
        dot(r, r)
    };
    to_edge(a, b).min(to_edge(b, c)).min(to_edge(c, a))
}

#[cfg(test)]
mod tests {
    use super::distance_squared;

    #[test]
    fn point_to_triangle_by_hand() {
        let t = [[0.0, 0.0, 0.0], [4.0, 0.0, 0.0], [0.0, 4.0, 0.0]];
        for (p, d) in [
            ([1.0, 1.0, 3.0], 9.0),
            ([-3.0, -4.0, 0.0], 25.0),
            ([2.0, -2.0, 1.0], 5.0),
            ([4.0, 4.0, 0.0], 8.0),
            ([6.0, 0.0, 0.0], 4.0),
        ] {
            assert!((distance_squared(p, &t) - d).abs() < 1e-12, "{p:?}");
        }
        assert_eq!(distance_squared([3.0, 4.0, 0.0], &[[0.0; 3]; 3]), 25.0);
    }
}
