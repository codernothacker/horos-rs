//! Tells a body from what lies around it, and bone from vessels with contrast medium, so that
//! they can have their own colours. It only has to look right: it is no measurement, and
//! nothing outside of the large picture uses it.
//!
//! In the end air and all soft tissue are 0, bone lies above 0 and vessels below. So the edge
//! of a bone does not go through the values of a vessel, which would make it red.

use super::Stop;
use super::body::Trouble;

/// Where bone and vessels begin, in HU.
pub const FLOOR: f32 = 100.0;
/// Bone grows from its dense parts into the neighbours down to here.
const SPONGY: f32 = 150.0;
/// Millimetres that it grows without contrast medium, when noise would be taken along.
const GROWS: f64 = 5.0;
/// Millimetres that it grows with contrast medium: the inside of a vertebra.
const INSIDE: f64 = 25.0;
/// Millimetres that anything grows, at most.
const FARTHEST: f64 = 250.0;
/// Cubic millimetres of even blood: a vessel and no spot in a bone.
const SPOT: f64 = 500.0;
/// Millimetres in which a vessel has soft tissue beside it.
const AROUND: f64 = 12.0;
/// Vessels that are less bright than this cannot be told from spongy bone, in HU.
const FAINT: f32 = 230.0;
/// Air counts less than this, and so do thin things such as blankets and the shell of a table.
const SOLID: f32 = -350.0;
/// Side of a coarse cell, in mm.
const CELL: f64 = 4.0;

/// Voxels of a volume along each axis, and millimetres between them.
#[derive(Clone, Copy)]
pub struct Grid {
    pub dims: [usize; 3],
    pub step: [f64; 3],
}

impl Grid {
    fn strides(&self) -> [usize; 3] {
        [1, self.dims[0], self.dims[0] * self.dims[1]]
    }

    fn len(&self) -> usize {
        self.dims.iter().product()
    }

    /// Calls `work` with the up to six neighbours of a voxel.
    fn neighbours(&self, i: usize, mut work: impl FnMut(usize)) {
        let [w, h, d] = self.dims;
        let at = [i % w, i / w % h, i / (w * h)];
        for ((at, count), stride) in at.into_iter().zip([w, h, d]).zip(self.strides()) {
            if at > 0 {
                work(i - stride);
            }
            if at + 1 < count {
                work(i + stride);
            }
        }
    }
}

/// Makes everything air that is not the largest body: the table, clothes and cables.
pub fn cut_free(values: &mut [f32], grid: Grid, stop: &Stop) -> Result<(), Trouble> {
    let [w, h, d] = grid.dims;
    let block = grid
        .step
        .map(|mm| ((CELL / mm.max(0.1)).round() as usize).clamp(1, 16));
    let coarse = Grid {
        dims: std::array::from_fn(|i| grid.dims[i].div_ceil(block[i])),
        step: std::array::from_fn(|i| grid.step[i] * block[i] as f64),
    };
    let [cw, ch, _] = coarse.dims;
    let cell =
        |x: usize, y: usize, z: usize| ((z / block[2]) * ch + y / block[1]) * cw + x / block[0];
    let mut sums = vec![(0.0f32, 0u32); coarse.len()];
    for z in 0..d {
        stop.check()?;
        for y in 0..h {
            for (x, v) in values[(z * h + y) * w..][..w].iter().enumerate() {
                let sum = &mut sums[cell(x, y, z)];
                sum.0 += v.max(-1000.0);
                sum.1 += 1;
            }
        }
    }
    let solid: Vec<bool> = sums
        .iter()
        .map(|(sum, n)| *n > 0 && sum / *n as f32 > SOLID)
        .collect();
    // Without its surface, so that what only touches it is not a part of it.
    let inner: Vec<bool> = (0..solid.len())
        .map(|i| {
            let mut all = solid[i];
            coarse.neighbours(i, |n| all &= solid[n]);
            all
        })
        .collect();
    let mut body = largest(&inner, coarse);
    for _ in 0..2 {
        body = wider(&body, coarse, Some(&solid));
    }
    stop.check()?;
    // Lungs are inside: what cannot be reached from the edges of a slice.
    let mut outside = vec![false; body.len()];
    for (z, slice) in outside.chunks_mut(cw * ch).enumerate() {
        let body = &body[z * cw * ch..][..cw * ch];
        let edge = |i: usize| {
            let (x, y) = (i % cw, i / cw);
            x == 0 || y == 0 || x + 1 == cw || y + 1 == ch
        };
        let mut front: Vec<usize> = (0..cw * ch).filter(|i| edge(*i) && !body[*i]).collect();
        front.iter().for_each(|i| slice[*i] = true);
        while let Some(i) = front.pop() {
            let (x, y) = (i % cw, i / cw);
            let next = [
                (x > 0).then(|| i - 1),
                (x + 1 < cw).then(|| i + 1),
                (y > 0).then(|| i - cw),
                (y + 1 < ch).then(|| i + cw),
            ];
            for n in next.into_iter().flatten() {
                if !slice[n] && !body[n] {
                    slice[n] = true;
                    front.push(n);
                }
            }
        }
    }
    let keep: Vec<bool> = outside.iter().map(|o| !o).collect();
    let keep = wider(&keep, coarse, None);
    for z in 0..d {
        stop.check()?;
        for y in 0..h {
            let row = &mut values[(z * h + y) * w..][..w];
            for (x, v) in row.iter_mut().enumerate() {
                if !keep[cell(x, y, z)] {
                    *v = -1000.0;
                }
            }
        }
    }
    Ok(())
}

fn wider(cells: &[bool], grid: Grid, within: Option<&[bool]>) -> Vec<bool> {
    (0..cells.len())
        .map(|i| {
            let mut any = cells[i];
            grid.neighbours(i, |n| any |= cells[n]);
            any && within.is_none_or(|w| w[i])
        })
        .collect()
}

/// The largest group of cells that hang together.
fn largest(cells: &[bool], grid: Grid) -> Vec<bool> {
    let mut group = vec![0u32; cells.len()];
    let (mut count, mut best) = (0, (0, 0));
    let mut front = Vec::new();
    for start in 0..cells.len() {
        if !cells[start] || group[start] != 0 {
            continue;
        }
        count += 1;
        group[start] = count;
        front.push(start);
        let mut size = 0;
        while let Some(i) = front.pop() {
            size += 1;
            grid.neighbours(i, |n| {
                if cells[n] && group[n] == 0 {
                    group[n] = count;
                    front.push(n);
                }
            });
        }
        if size > best.0 {
            best = (size, count);
        }
    }
    group.iter().map(|g| *g != 0 && *g == best.1).collect()
}

/// How bright the inside of large vessels is, in HU. `None` when there is no contrast medium
/// in them that shows.
pub fn vessels(values: &[f32], grid: Grid) -> Option<f32> {
    let [w, h, d] = grid.dims;
    let far = grid.step.map(|mm| ((3.0 / mm).round() as usize).max(1));
    let mut found = Vec::new();
    for z in (far[2]..d.saturating_sub(far[2])).step_by(2) {
        for y in (far[1]..h.saturating_sub(far[1])).step_by(3) {
            for x in (far[0]..w.saturating_sub(far[0])).step_by(3) {
                let i = (z * h + y) * w + x;
                let v = values[i];
                if !(170.0..900.0).contains(&v) {
                    continue;
                }
                // Blood is even in all directions, spongy bone is not.
                let mut most = 0.0f32;
                for (step, stride) in far.into_iter().zip(grid.strides()) {
                    let near = [values[i - step * stride], values[i + step * stride]];
                    let off = near.map(|n| (n - v).abs());
                    most = most.max(off[0]).max(off[1]);
                }
                if most < 0.12 * v {
                    found.push(v);
                }
            }
        }
    }
    let volume = grid.step.iter().product::<f64>() * 18.0;
    // A few millilitres: an aorta or a chamber of the heart.
    if found.len() as f64 * volume < 5000.0 {
        return None;
    }
    let nth = found.len() * 9 / 10;
    let (_, level, _) = found.select_nth_unstable_by(nth, f32::total_cmp);
    Some(*level).filter(|l| *l >= FAINT)
}

/// See the top of this file. With `vessels` they are shown as well.
///
/// Both grow from places that are sure at the same time, and the first one to reach a voxel
/// has it: the blood of a large vessel is even and as bright as `vessels`, and the shell of a
/// bone is denser than any vessel. So the spongy inside of a bone belongs to its shell, and a
/// thin artery to the large one that it comes from. What nothing reaches is not shown.
pub fn separate(
    values: &mut [f32],
    grid: Grid,
    vessels: Option<f32>,
    stop: &Stop,
) -> Result<(), Trouble> {
    // Denser than any vessel here.
    let dense = vessels.map_or(280.0, |v| (v + 110.0).max(400.0));
    let mut kind = vec![NOTHING; values.len()];
    let mut blood = match vessels {
        Some(level) => blood(values, &mut kind, grid, [level, dense], stop)?,
        None => Vec::new(),
    };
    let mut bone: Vec<u32> = Vec::new();
    for (i, v) in values.iter().enumerate() {
        if *v >= dense {
            kind[i] = BONE;
            bone.push(i as u32);
        }
    }
    let step = grid.step.iter().copied().fold(f64::MAX, f64::min).max(0.2);
    let steps = |mm: f64| (mm / step).round().max(1.0) as usize;
    let bone_steps = match blood.is_empty() {
        false => steps(INSIDE),
        true => steps(GROWS),
    };
    for turn in 0..steps(FARTHEST) {
        stop.check()?;
        if turn < bone_steps {
            bone = grow(values, &mut kind, grid, &bone, BONE);
        } else {
            bone.clear();
        }
        blood = grow(values, &mut kind, grid, &blood, VESSEL);
        if bone.is_empty() && blood.is_empty() {
            break;
        }
    }
    stop.check()?;
    for (v, kind) in values.iter_mut().zip(kind) {
        *v = match kind {
            BONE => (*v - FLOOR).max(0.0),
            VESSEL => (FLOOR - *v).min(0.0),
            _ => 0.0,
        };
    }
    Ok(())
}

const NOTHING: u8 = 0;
const BONE: u8 = 1;
const VESSEL: u8 = 2;

fn grow(values: &[f32], kinds: &mut [u8], grid: Grid, front: &[u32], kind: u8) -> Vec<u32> {
    let mut next = Vec::new();
    for i in front {
        grid.neighbours(*i as usize, |n| {
            if kinds[n] == NOTHING && values[n] >= SPONGY {
                kinds[n] = kind;
                next.push(n as u32);
            }
        });
    }
    next
}

/// Whether it is the spongy inside of a bone, such as the head of a femur.
fn has_shell(values: &[f32], grid: Grid, group: &[u32], dense: f32) -> bool {
    let [w, h, _] = grid.dims;
    let (mut shell, mut all) = (0, 0);
    for i in group.iter().map(|i| *i as usize) {
        let at = [i % w, i / w % h, i / (w * h)];
        for (axis, stride) in grid.strides().into_iter().enumerate() {
            let far = (AROUND / grid.step[axis]).round().max(1.0) as usize;
            let ways = [
                (at[axis].min(far), -(stride as isize)),
                ((grid.dims[axis] - 1 - at[axis]).min(far), stride as isize),
            ];
            for (room, step) in ways {
                let ahead = (1..=room as isize).map(|n| values[i.wrapping_add_signed(n * step)]);
                // What comes first, the wall of a bone or soft tissue.
                for v in ahead {
                    if v >= dense || v < FLOOR {
                        all += 1;
                        shell += u32::from(v >= dense);
                        break;
                    }
                }
            }
        }
    }
    // Blood is of one brightness, also in the metal net of a stent.
    let mut sorted: Vec<f32> = group.iter().map(|i| values[*i as usize]).collect();
    sorted.sort_unstable_by(f32::total_cmp);
    let part = |tenths: usize| sorted[(sorted.len() - 1) * tenths / 10];
    shell * 5 > all && part(9) - part(1) > 0.25 * part(5)
}

/// The inside of large vessels: even, as bright as `level`, and more than a small spot.
fn blood(
    values: &[f32],
    kinds: &mut [u8],
    grid: Grid,
    [level, dense]: [f32; 2],
    stop: &Stop,
) -> Result<Vec<u32>, Trouble> {
    let mut even = Vec::new();
    for (i, v) in values.iter().enumerate() {
        if i % (1 << 20) == 0 {
            stop.check()?;
        }
        if !(0.7 * level..1.2 * level).contains(v) {
            continue;
        }
        let mut most = 0.0f32;
        grid.neighbours(i, |n| most = most.max((values[n] - v).abs()));
        if most < 0.12 * level {
            kinds[i] = VESSEL;
            even.push(i as u32);
        }
    }
    // Each group is taken out of `kinds` and put back when it is large enough.
    let least = (SPOT / grid.step.iter().product::<f64>()) as usize;
    let mut found = Vec::new();
    let mut group: Vec<u32> = Vec::new();
    for start in even {
        if kinds[start as usize] != VESSEL {
            continue;
        }
        group.clear();
        group.push(start);
        kinds[start as usize] = NOTHING;
        let mut at = 0;
        while at < group.len() {
            grid.neighbours(group[at] as usize, |n| {
                if kinds[n] == VESSEL {
                    kinds[n] = NOTHING;
                    group.push(n as u32);
                }
            });
            at += 1;
        }
        if group.len() > least && !has_shell(values, grid, &group, dense) {
            found.extend_from_slice(&group);
        }
    }
    found.iter().for_each(|i| kinds[*i as usize] = VESSEL);
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    const GRID: Grid = Grid {
        dims: [100, 100, 40],
        step: [2.0, 2.0, 2.0],
    };

    fn ball(values: &mut [f32], center: [f32; 3], r: f32, value: f32) {
        let [w, h, _] = GRID.dims;
        for (i, v) in values.iter_mut().enumerate() {
            let at = [i % w, i / w % h, i / (w * h)].map(|n| n as f32);
            let far: f32 = at.iter().zip(center).map(|(a, c)| (a - c).powi(2)).sum();
            if far < r * r {
                *v = value;
            }
        }
    }

    fn at(values: &[f32], [x, y, z]: [usize; 3]) -> f32 {
        values[(z * 100 + y) * 100 + x]
    }

    /// A trunk with a lung, a bone, a vessel beside it, and a table below that has a rail.
    fn scene() -> Vec<f32> {
        let mut v = vec![-1000.0; GRID.len()];
        let [w, h, _] = GRID.dims;
        for (i, v) in v.iter_mut().enumerate() {
            let (x, y) = ((i % w) as f32 - 50.0, (i / w % h) as f32 - 40.0);
            if (x / 40.0).powi(2) + (y / 28.0).powi(2) < 1.0 {
                *v = 40.0;
            }
            if (75.0..77.0).contains(&(y + 40.0)) && x.abs() < 45.0 {
                *v = 300.0;
            }
        }
        ball(&mut v, [30.0, 40.0, 20.0], 9.0, -850.0);
        // Dense outside and spongy inside.
        ball(&mut v, [50.0, 55.0, 20.0], 6.0, 900.0);
        ball(&mut v, [50.0, 55.0, 20.0], 4.0, 220.0);
        ball(&mut v, [62.0, 40.0, 20.0], 8.0, 350.0);
        // As bright as the vessel, in a shell.
        ball(&mut v, [40.0, 25.0, 20.0], 8.0, 900.0);
        let inside = |x: f32, y: f32, z: f32| (x - 40.0).hypot(y - 25.0).hypot(z - 20.0);
        for (i, v) in v.iter_mut().enumerate() {
            let r = inside((i % w) as f32, (i / w % h) as f32, (i / (w * h)) as f32);
            if r < 6.5 {
                *v = 160.0 + 38.0 * r;
            }
        }
        v
    }

    #[test]
    fn only_the_body_stays() {
        let mut v = scene();
        cut_free(&mut v, GRID, &Stop::default()).ok().unwrap();
        assert_eq!(at(&v, [50, 76, 20]), -1000.0, "the table");
        assert_eq!(at(&v, [30, 40, 20]), -850.0, "the lung");
        assert_eq!(at(&v, [50, 30, 20]), 40.0);
    }

    #[test]
    fn bone_goes_up_and_vessels_go_down() {
        let mut v = scene();
        cut_free(&mut v, GRID, &Stop::default()).ok().unwrap();
        let level = vessels(&v, GRID);
        assert!((345.0..360.0).contains(&level.unwrap()), "{level:?}");
        let raw = v.clone();
        separate(&mut v, GRID, level, &Stop::default())
            .ok()
            .unwrap();
        assert_eq!(at(&v, [50, 55, 25]), 800.0);
        assert_eq!(at(&v, [50, 55, 22]), 120.0, "its spongy inside");
        assert_eq!(at(&v, [62, 40, 20]), -250.0);
        let bright = at(&v, [40, 25, 20]);
        assert!(bright > 0.0, "bright bone {bright}");
        assert_eq!((at(&v, [50, 30, 20]), at(&v, [2, 2, 2])), (0.0, 0.0));
        // Without contrast medium only bone is left.
        let mut v = raw;
        separate(&mut v, GRID, None, &Stop::default()).ok().unwrap();
        assert!(at(&v, [50, 55, 25]) > 0.0);
        assert!(v.iter().all(|v| *v >= 0.0));
    }

    #[test]
    fn a_body_without_contrast_medium_has_no_bright_vessels() {
        let mut v = scene();
        ball(&mut v, [62.0, 40.0, 20.0], 8.5, 45.0);
        cut_free(&mut v, GRID, &Stop::default()).ok().unwrap();
        assert_eq!(vessels(&v, GRID), None);
    }
}
