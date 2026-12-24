use crate::{Control, Error, Mesh, filled};

/// Which connected parts of a mesh stay.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Keep {
    /// The largest ones by enclosed volume. The walls of cavities are parts of
    /// their own and go, so the kept parts become solid. An open mesh has no
    /// volume; there the area decides.
    Largest(usize),
    /// All that enclose at least this many mm3, cavities included. Only for a
    /// closed mesh.
    MinVolume(f64),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PartsReport {
    pub kept: usize,
    pub removed: usize,
    /// How many of the removed parts were walls of cavities.
    pub cavities_removed: usize,
}

/// Smoothing after Taubin: each pass moves every vertex towards the mean of its
/// neighbours and then slightly further back, so that noise goes and size stays.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Smoothing {
    pub passes: u32,
    /// Above 0 and below 1.
    pub strength: f64,
}

impl Default for Smoothing {
    fn default() -> Self {
        Self {
            passes: 20,
            strength: 0.5,
        }
    }
}

/// 1/lambda + 1/mu, the frequency that passes unchanged. Taubin suggests 0.1.
const PASS_BAND: f64 = 0.1;

impl Mesh {
    /// Removes parts that are not connected to the wanted ones. Extra memory: 14
    /// bytes per triangle.
    pub fn keep_parts(&mut self, keep: Keep) -> Result<PartsReport, Error> {
        match keep {
            Keep::Largest(0) => return Err(Error::InvalidArgument("no part to keep")),
            Keep::MinVolume(v) if !v.is_finite() || v < 0.0 => {
                return Err(Error::InvalidArgument("the smallest volume is not valid"));
            }
            _ => {}
        }
        let closed = self.stats()?.closed;
        if self.triangles.is_empty() {
            return Ok(PartsReport {
                kept: 0,
                removed: 0,
                cavities_removed: 0,
            });
        }
        if !closed && matches!(keep, Keep::MinVolume(_)) {
            return Err(Error::InvalidArgument("an open mesh has no volume"));
        }

        let mut parent: Vec<u32> = filled(self.vertices.len(), 0)?;
        for (v, p) in parent.iter_mut().enumerate() {
            *p = v as u32;
        }
        fn root(parent: &mut [u32], mut v: u32) -> u32 {
            while parent[v as usize] != v {
                parent[v as usize] = parent[parent[v as usize] as usize];
                v = parent[v as usize];
            }
            v
        }
        for t in &self.triangles {
            let a = root(&mut parent, t[0]);
            for &v in &t[1..] {
                let b = root(&mut parent, v);
                let a = root(&mut parent, a);
                parent[a.max(b) as usize] = a.min(b);
            }
        }
        // A root is the lowest vertex of its part, so parts can be numbered on
        // the way up, in place.
        let mut parts: Vec<f64> = Vec::new();
        const PART: u32 = 1 << 31;
        for v in 0..parent.len() {
            let p = parent[v] as usize;
            parent[v] = if p == v {
                parts.push(0.0);
                PART | (parts.len() - 1) as u32
            } else {
                parent[p]
            };
        }
        let part = |t: &[u32; 3]| (parent[t[0] as usize] & !PART) as usize;
        let base = self.vertices[0].map(f64::from);
        let mut used: Vec<bool> = filled(parts.len(), false)?;
        for t in &self.triangles {
            let (area, volume) = self.measure(*t, base);
            parts[part(t)] += if closed { volume } else { area };
            used[part(t)] = true;
        }

        let mut kept: Vec<bool> = filled(parts.len(), false)?;
        match keep {
            Keep::MinVolume(min) => {
                for (k, size) in kept.iter_mut().zip(&parts) {
                    *k = size.abs() >= min;
                }
            }
            Keep::Largest(n) => {
                let mut order: Vec<usize> = (0..parts.len())
                    .filter(|&i| used[i] && (!closed || parts[i] > 0.0))
                    .collect();
                order.sort_by(|&a, &b| parts[b].total_cmp(&parts[a]));
                for &i in order.iter().take(n) {
                    kept[i] = true;
                }
            }
        }
        let count =
            |f: &dyn Fn(usize) -> bool| (0..parts.len()).filter(|&i| used[i] && f(i)).count();
        let report = PartsReport {
            kept: count(&|i| kept[i]),
            removed: count(&|i| !kept[i]),
            cavities_removed: count(&|i| !kept[i] && closed && parts[i] < 0.0),
        };
        self.triangles.retain(|t| kept[part(t)]);
        self.compact(parent);
        Ok(report)
    }

    /// Smooths in place; the triangles stay, so a closed mesh stays closed.
    /// Vertices at an open edge do not move. Extra memory: 36 bytes per vertex.
    pub fn smooth(&mut self, how: Smoothing, control: &Control<'_>) -> Result<(), Error> {
        self.validate()?;
        let lambda = how.strength;
        if !(lambda > 0.0 && lambda < 1.0) {
            return Err(Error::InvalidArgument(
                "the strength is not between 0 and 1",
            ));
        }
        let mu = 1.0 / (PASS_BAND - 1.0 / lambda);
        let n = self.vertices.len();

        // Around an inner vertex every neighbour follows once and precedes once,
        // so these sums cancel. Elsewhere they do not.
        let mut balance: Vec<u64> = filled(n, 0)?;
        let hash = |v: u32| {
            let h = (u64::from(v) + 1).wrapping_mul(0x9e37_79b9_7f4a_7c15);
            (h ^ h >> 29).wrapping_mul(0xbf58_476d_1ce4_e5b9)
        };
        for t in &self.triangles {
            for k in 0..3 {
                let sum = &mut balance[t[k] as usize];
                *sum = sum
                    .wrapping_add(hash(t[(k + 1) % 3]))
                    .wrapping_sub(hash(t[(k + 2) % 3]));
            }
        }

        let mut now: Vec<[f32; 3]> = crate::reserved(n)?;
        now.extend_from_slice(&self.vertices);
        // Sum of the offsets to the neighbours, and their number.
        let mut sums: Vec<[f32; 4]> = filled(n, [0.0; 4])?;
        let steps = 2 * u64::from(how.passes);
        for step in 0..steps {
            control.step(step as f64 / steps as f64)?;
            sums.fill([0.0; 4]);
            for t in &self.triangles {
                let p = t.map(|v| now[v as usize]);
                for k in 0..3 {
                    let (from, to) = (p[k], p[(k + 1) % 3]);
                    let sum = &mut sums[t[k] as usize];
                    for i in 0..3 {
                        sum[i] += to[i] - from[i];
                    }
                    sum[3] += 1.0;
                }
            }
            let factor = if step % 2 == 0 { lambda } else { mu } as f32;
            for ((p, sum), balance) in now.iter_mut().zip(&sums).zip(&balance) {
                if *balance == 0 && sum[3] > 0.0 {
                    for i in 0..3 {
                        p[i] += factor * sum[i] / sum[3];
                    }
                }
            }
        }
        if !now.iter().flatten().all(|c| c.is_finite()) {
            return Err(Error::InvalidMesh);
        }
        control.step(1.0)?;
        self.vertices = now;
        Ok(())
    }
}
