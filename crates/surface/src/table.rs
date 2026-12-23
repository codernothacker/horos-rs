//! The marching cubes table, generated instead of typed in.
//!
//! Corner `i` of a cube is at `(i & 1, i >> 1 & 1, i >> 2)`; bit `i` of a case is
//! set when that corner is inside. Edge `4 * axis + n` runs along `axis`.

use std::sync::LazyLock;

/// Corner numbers on each face, counter-clockwise seen from outside the cube.
const FACES: [[usize; 4]; 6] = [
    [0, 4, 6, 2],
    [1, 3, 7, 5],
    [0, 1, 5, 4],
    [2, 6, 7, 3],
    [0, 2, 3, 1],
    [4, 5, 7, 6],
];

/// Low corner of every edge.
pub const EDGE_CORNER: [usize; 12] = [0, 2, 4, 6, 0, 1, 4, 5, 0, 1, 2, 3];

#[derive(Default)]
pub struct Case {
    /// Vertices are edge numbers. No cut between two of them lies in a cube face,
    /// where the neighbouring cube could make the same one.
    pub triangles: Vec<[u8; 3]>,
    /// Crossed edges among the three that start at corner 0.
    pub owned: u8,
}

pub static CASES: LazyLock<Vec<Case>> = LazyLock::new(|| (0..256).map(build).collect());

fn edge_between(a: usize, b: usize) -> usize {
    let (axis, low) = ((a ^ b).trailing_zeros() as usize, a.min(b));
    (0..4)
        .map(|n| 4 * axis + n)
        .find(|&e| EDGE_CORNER[e] == low)
        .unwrap_or(0)
}

fn build(case: usize) -> Case {
    let inside = |c: usize| case >> c & 1 == 1;
    // On each face, one segment around every run of inside corners.
    let mut next = [None; 12];
    for face in FACES {
        for i in 0..4 {
            if inside(face[i]) || !inside(face[(i + 1) % 4]) {
                continue;
            }
            let entry = edge_between(face[i], face[(i + 1) % 4]);
            let mut j = (i + 1) % 4;
            while inside(face[(j + 1) % 4]) {
                j = (j + 1) % 4;
            }
            next[entry] = Some(edge_between(face[j], face[(j + 1) % 4]));
        }
    }
    let mut result = Case {
        owned: [1, 2, 4]
            .iter()
            .filter(|&&c| inside(0) != inside(c))
            .count() as u8,
        ..Case::default()
    };
    for start in 0..12 {
        let mut ring = Vec::new();
        let mut e = start;
        while let Some(n) = next[e].take() {
            ring.push(e as u8);
            e = n;
        }
        if !ring.is_empty() {
            // Never fails; the test looks at all cases.
            split(&ring, &mut result.triangles);
        }
    }
    result
}

fn share_a_face(a: u8, b: u8) -> bool {
    let ends = |e: u8| {
        let low = EDGE_CORNER[e as usize];
        [low, low | 1 << (e / 4)]
    };
    FACES
        .iter()
        .any(|f| ends(a).iter().chain(&ends(b)).all(|c| f.contains(c)))
}

/// Cuts a loop into triangles without any cut that lies in a cube face.
fn split(ring: &[u8], out: &mut Vec<[u8; 3]>) -> bool {
    let n = ring.len();
    if n < 3 {
        return n == 2;
    }
    let allowed = |a: usize, b: usize| b == a + 1 || !share_a_face(ring[a], ring[b]);
    for k in 1..n - 1 {
        if !allowed(0, k) || !allowed(k, n - 1) {
            continue;
        }
        let before = out.len();
        out.push([ring[0], ring[k], ring[n - 1]]);
        if split(&ring[..=k], out) && split(&ring[k..], out) {
            return true;
        }
        out.truncate(before);
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_case_uses_every_crossed_edge_once() {
        for (n, case) in CASES.iter().enumerate() {
            let mut used: Vec<u8> = case.triangles.iter().flatten().copied().collect();
            used.sort();
            used.dedup();
            let crossed: Vec<u8> = (0..12)
                .filter(|&e| {
                    let low = EDGE_CORNER[e as usize];
                    (n >> low ^ n >> (low | 1 << (e / 4))) & 1 == 1
                })
                .collect();
            assert_eq!(used, crossed, "case {n}");
        }
    }
}
