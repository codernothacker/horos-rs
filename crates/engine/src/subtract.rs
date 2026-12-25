//! Digital subtraction: an image with contrast medium in the vessels, less one without it
//! (the mask), so that only the vessels stay. The patient may have moved in between, so the
//! mask can be shifted, also by parts of a pixel, by hand or by [`find_shift`].

use viewer_types::Window;

use crate::source::{CancelToken, LoadError};

/// Pixels in each direction. As in Horos.
pub const MOST_SHIFT: f64 = 30.0;

/// How a mask is taken off.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Subtraction {
    /// How much of the mask, 0 to 1.
    pub part: f64,
    /// The mask is moved so many pixels to the right and down.
    pub shift: [f64; 2],
}

impl Default for Subtraction {
    fn default() -> Self {
        Self {
            part: 1.0,
            shift: [0.0; 2],
        }
    }
}

/// Values of a grey image, row by row.
#[derive(Clone, Copy)]
pub struct Gray<'a> {
    pub size: [usize; 2],
    pub values: &'a [f32],
}

impl Gray<'_> {
    fn check(&self, other: &Self) -> Result<(), LoadError> {
        let fits = |g: &Self| g.values.len() == g.size[0] * g.size[1] && !g.values.is_empty();
        if self.size != other.size || !fits(self) || !fits(other) {
            return Err(LoadError::decode(
                "The mask has another size than the image.",
            ));
        }
        Ok(())
    }
}

/// The image less the mask, in the unit of the values. Where the shifted mask has no pixel
/// there is no result, so the value is not a number.
pub fn subtracted(
    image: Gray,
    mask: Gray,
    how: &Subtraction,
    cancel: &CancelToken,
) -> Result<Vec<f32>, LoadError> {
    image.check(&mask)?;
    let mut out = shifted(mask, how.shift, cancel)?;
    let part = how.part.clamp(0.0, 1.0) as f32;
    for (o, v) in out.iter_mut().zip(image.values) {
        *o = v - part * *o;
    }
    Ok(out)
}

/// Zero shift copies the values, and whole pixels move them unchanged. In between a cubic
/// curve through four pixels keeps edges sharper than a straight line would.
fn shifted(mask: Gray, shift: [f64; 2], cancel: &CancelToken) -> Result<Vec<f32>, LoadError> {
    let [width, height] = mask.size;
    let across = Way::new(shift[0], width);
    let down = Way::new(shift[1], height);
    let no_memory = |_| LoadError::decode("There is not enough free memory.");
    let mut rows: Vec<f32> = Vec::new();
    rows.try_reserve_exact(width * height).map_err(no_memory)?;
    for row in mask.values.chunks_exact(width) {
        rows.extend((0..width).map(|x| across.sum(x, |i| row[i])));
    }
    cancel.check()?;
    if down.is_nothing() {
        return Ok(rows);
    }
    let mut out: Vec<f32> = Vec::new();
    out.try_reserve_exact(width * height).map_err(no_memory)?;
    for y in 0..height {
        if y % 64 == 0 {
            cancel.check()?;
        }
        let Some(from) = down.from(y) else {
            out.resize(out.len() + width, f32::NAN);
            continue;
        };
        let start = out.len();
        out.resize(start + width, 0.0);
        for (i, w) in from.into_iter().zip(down.weights) {
            if w != 0.0 {
                let row = &rows[i * width..][..width];
                for (o, v) in out[start..].iter_mut().zip(row) {
                    *o += w * v;
                }
            }
        }
    }
    Ok(out)
}

/// A shift along one side of the image.
struct Way {
    whole: i64,
    /// Of the four pixels around the place.
    weights: [f32; 4],
    part: f64,
    count: usize,
}

impl Way {
    fn new(shift: f64, count: usize) -> Self {
        // Pixel x of the result is at x - shift in the mask.
        let whole = (-shift).floor();
        let t = -shift - whole;
        let (t2, t3) = (t * t, t * t * t);
        let weights = [
            -0.5 * t3 + t2 - 0.5 * t,
            1.5 * t3 - 2.5 * t2 + 1.0,
            -1.5 * t3 + 2.0 * t2 + 0.5 * t,
            0.5 * t3 - 0.5 * t2,
        ];
        Self {
            whole: whole as i64,
            weights: weights.map(|w| w as f32),
            part: t,
            count,
        }
    }

    fn is_nothing(&self) -> bool {
        self.whole == 0 && self.part == 0.0
    }

    /// The four pixels. The outermost one goes on for half a pixel, then there is nothing.
    fn from(&self, at: usize) -> Option<[usize; 4]> {
        let first = at as i64 + self.whole;
        let place = first as f64 + self.part;
        let last = self.count as i64 - 1;
        if place < -0.5 || place > last as f64 + 0.5 {
            return None;
        }
        Some([-1, 0, 1, 2].map(|i| (first + i).clamp(0, last) as usize))
    }

    fn sum(&self, at: usize, value: impl Fn(usize) -> f32) -> f32 {
        let Some(from) = self.from(at) else {
            return f32::NAN;
        };
        if self.part == 0.0 {
            return value(from[1]);
        }
        let parts = from.into_iter().zip(self.weights);
        parts.map(|(i, w)| w * value(i)).sum()
    }
}

/// A window in whose middle nothing has changed, and in which the vessels have room.
pub fn subtraction_window(values: &[f32]) -> Option<Window> {
    let step = (values.len() / (1 << 16)) | 1;
    let some = values.iter().step_by(step).copied();
    let mut some: Vec<f32> = some.filter(|v| v.is_finite()).collect();
    let middle = median(&mut some)?;
    for v in &mut some {
        *v = (*v - middle).abs();
    }
    let at = (some.len() as f64 * 0.995) as usize;
    let at = at.min(some.len() - 1);
    let reach = *some.select_nth_unstable_by(at, f32::total_cmp).1;
    let reach = if reach > 0.0 { reach } else { 0.5 };
    Some(Window {
        center: f64::from(middle),
        width: 2.0 * f64::from(reach),
    })
}

fn median(values: &mut [f32]) -> Option<f32> {
    let half = values.len() / 2;
    (!values.is_empty()).then(|| *values.select_nth_unstable_by(half, f32::total_cmp).1)
}

/// Pixels that are compared at most, in the search and at the end.
const ROUGH: usize = 1 << 14;
const FINE: usize = 1 << 18;

/// How far the mask has to be moved so that it fits the image best. Vessels, which are in one
/// of the images only, do not pull it along: first the sum of the differences decides, then
/// pixels that do not fit count less and less.
pub fn find_shift(image: Gray, mask: Gray, cancel: &CancelToken) -> Result<[f64; 2], LoadError> {
    image.check(&mask)?;
    let nothing = || {
        LoadError::decode("The images have too few edges to find a shift. Move the mask by hand.")
    };
    // Each level has half the columns and rows of the one before.
    let mut levels = vec![(own(image), own(mask))];
    while let Some((a, b)) = levels.last()
        && a.size.iter().all(|n| *n >= 96)
        && levels.len() < 5
    {
        let next = (a.half(), b.half());
        levels.push(next);
    }
    let mut at = [0_i64; 2];
    for (level, (a, b)) in levels.iter().enumerate().rev() {
        let limit = (MOST_SHIFT / f64::from(1_u32 << level)).ceil() as i64;
        let coarsest = level + 1 == levels.len();
        let around = if coarsest { limit } else { 2 };
        if !coarsest {
            at = at.map(|v| v * 2);
        }
        let mut best = (f64::INFINITY, at);
        for dy in -around..=around {
            cancel.check()?;
            for dx in -around..=around {
                let shift = [at[0] + dx, at[1] + dy];
                if shift.iter().any(|v| v.abs() > limit) {
                    continue;
                }
                if let Some(cost) = difference(a.gray(), b.gray(), shift)
                    && cost < best.0
                {
                    best = (cost, shift);
                }
            }
        }
        at = best.1;
    }
    refined(image, mask, at.map(|v| v as f64), cancel)?.ok_or_else(nothing)
}

struct Own {
    size: [usize; 2],
    values: Vec<f32>,
}

fn own(image: Gray) -> Own {
    Own {
        size: image.size,
        values: image.values.to_vec(),
    }
}

impl Own {
    fn gray(&self) -> Gray<'_> {
        Gray {
            size: self.size,
            values: &self.values,
        }
    }

    /// The mean of four pixels in one.
    fn half(&self) -> Self {
        let size = self.size.map(|n| n / 2);
        let at = |x: usize, y: usize| self.values[y * self.size[0] + x];
        let mean = |i: usize| {
            let (x, y) = (2 * (i % size[0]), 2 * (i / size[0]));
            (at(x, y) + at(x + 1, y) + at(x, y + 1) + at(x + 1, y + 1)) / 4.0
        };
        Self {
            size,
            values: (0..size[0] * size[1]).map(mean).collect(),
        }
    }
}

/// How far the values of both are apart in the middle, apart from an even difference in
/// brightness.
fn difference(image: Gray, mask: Gray, shift: [i64; 2]) -> Option<f64> {
    let [width, height] = image.size.map(|n| n as i64);
    let step = ((image.values.len() / ROUGH) as f64).sqrt().ceil().max(1.0) as usize;
    let range = |shift: i64, count: i64| (shift.max(0)..(count + shift.min(0)));
    let mut all = Vec::with_capacity(ROUGH);
    for y in range(shift[1], height).step_by(step) {
        for x in range(shift[0], width).step_by(step) {
            let a = image.values[(y * width + x) as usize];
            let b = mask.values[((y - shift[1]) * width + x - shift[0]) as usize];
            let d = a - b;
            if d.is_finite() {
                all.push(d);
            }
        }
    }
    if all.len() < 16 {
        return None;
    }
    let middle = median(&mut all)?;
    let sum: f64 = all.iter().map(|d| f64::from((d - middle).abs())).sum();
    Some(sum / all.len() as f64)
}

/// Least squares for the shift, the contrast and the brightness, in which pixels that are far
/// off do not count (Tukey's biweight). `None` when the images do not say where they fit.
fn refined(
    image: Gray,
    mask: Gray,
    mut shift: [f64; 2],
    cancel: &CancelToken,
) -> Result<Option<[f64; 2]>, LoadError> {
    let [width, height] = image.size;
    if width < 8 || height < 8 {
        return Ok(None);
    }
    let step = ((image.values.len() / FINE) as f64).sqrt().ceil().max(1.0) as usize;
    let (mut gain, mut offset) = (1.0_f64, None::<f64>);
    for _ in 0..40 {
        let moved = shifted(mask, shift, cancel)?;
        let mut points = Vec::new();
        for y in (2..height - 2).step_by(step) {
            for x in (2..width - 2).step_by(step) {
                let i = y * width + x;
                let dx = (moved[i + 1] - moved[i - 1]) / 2.0;
                let dy = (moved[i + width] - moved[i - width]) / 2.0;
                let point = [image.values[i], moved[i], dx, dy];
                if point.iter().all(|v| v.is_finite()) {
                    points.push(point.map(f64::from));
                }
            }
        }
        if points.len() < 64 {
            return Ok(None);
        }
        let plain = |p: &[f64; 4]| (p[0] - gain * p[1]) as f32;
        let mut rest: Vec<f32> = points.iter().map(plain).collect();
        let base = match offset {
            Some(offset) => offset,
            None => f64::from(median(&mut rest).unwrap_or(0.0)),
        };
        let mut rest: Vec<f32> = (points.iter().map(plain))
            .map(|r| (f64::from(r) - base).abs() as f32)
            .collect();
        let spread = f64::from(median(&mut rest).unwrap_or(0.0)) * 1.4826;
        // Images without noise fit exactly, and then nothing may be divided by 0.
        let size = points.iter().map(|p| p[0].abs()).fold(0.0, f64::max);
        let limit = (4.685 * spread).max(size * 1e-7).max(1e-12);
        // For the shift to the right and down, the contrast and the brightness.
        let mut sums = [[0.0_f64; 5]; 4];
        for p in &points {
            let r = p[0] - gain * p[1] - base;
            let t = r / limit;
            if t.abs() >= 1.0 {
                continue;
            }
            let weight = (1.0 - t * t).powi(2);
            let row = [-gain * p[2], -gain * p[3], p[1], 1.0, r];
            for (i, sums) in sums.iter_mut().enumerate() {
                for (sum, v) in sums.iter_mut().zip(row) {
                    *sum += weight * row[i] * v;
                }
            }
        }
        let Some(change) = solved(sums) else {
            return Ok(None);
        };
        // A straight line stands for the edges, which is right for small steps only.
        let far = change[0].abs().max(change[1].abs());
        let slower = (0.75 / far).min(1.0);
        shift[0] += change[0] * slower;
        shift[1] += change[1] * slower;
        gain += change[2] * slower;
        offset = Some(base + change[3] * slower);
        if shift.iter().any(|v| v.abs() > MOST_SHIFT + 1.0) || !(0.2..5.0).contains(&gain) {
            return Ok(None);
        }
        if far < 1e-4 {
            break;
        }
    }
    // More digits would say more than is known.
    Ok(Some(shift.map(|v| (v * 100.0).round() / 100.0 + 0.0)))
}

/// Gauss with exchange of rows. `None` when the rows say too little.
fn solved(mut m: [[f64; 5]; 4]) -> Option<[f64; 4]> {
    let size: [f64; 4] = std::array::from_fn(|i| m[i][i].sqrt());
    if size.iter().any(|s| !s.is_finite() || *s <= 0.0) {
        return None;
    }
    // In units in which each has the length 1, so that one limit is right for all.
    for i in 0..4 {
        for j in 0..4 {
            m[i][j] /= size[i] * size[j];
        }
        m[i][4] /= size[i];
    }
    for i in 0..4 {
        let best = (i..4).max_by(|a, b| m[*a][i].abs().total_cmp(&m[*b][i].abs()))?;
        m.swap(i, best);
        if m[i][i].abs() < 1e-9 {
            return None;
        }
        let from = m[i];
        for row in m.iter_mut().skip(i + 1) {
            let part = row[i] / from[i];
            for (v, f) in row.iter_mut().zip(from) {
                *v -= part * f;
            }
        }
    }
    let mut out = [0.0; 4];
    for i in (0..4).rev() {
        let known: f64 = (i + 1..4).map(|j| m[i][j] * out[j]).sum();
        out[i] = (m[i][4] - known) / m[i][i];
    }
    Some(std::array::from_fn(|i| out[i] / size[i]))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: [usize; 2] = [200, 160];

    /// A made-up X-ray: bones with soft edges, as a formula, so that it can be made at any
    /// place without interpolation.
    fn body(x: f64, y: f64) -> f64 {
        let spot = |cx: f64, cy: f64, r: f64, v: f64| {
            let d = ((x - cx).powi(2) + (y - cy).powi(2)).sqrt();
            v / (1.0 + ((d - r) / 1.5).exp())
        };
        let ribs = 60.0 * ((x * 0.18 + y * 0.31).sin() + (x * 0.05 - y * 0.12).cos());
        1000.0 + ribs + spot(60.0, 70.0, 25.0, -300.0) + spot(140.0, 90.0, 35.0, 250.0)
    }

    /// How much the contrast medium takes from the value.
    fn vessel(x: f64, y: f64) -> f64 {
        let middle = 80.0 + 30.0 * (x * 0.05).sin();
        let branch = 20.0 + 0.8 * x;
        let line = |at: f64, r: f64| 220.0 * (-(y - at).powi(2) / (2.0 * r * r)).exp();
        line(middle, 3.0) + line(branch, 1.8)
    }

    fn noise(i: usize) -> f64 {
        // Numbers that look like chance, the same every time.
        let mut n = (i as u64 + 1).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        n ^= n >> 29;
        n = n.wrapping_mul(0xbf58_476d_1ce4_e5b9);
        n ^= n >> 32;
        (n % 10_000) as f64 / 5000.0 - 1.0
    }

    fn made(of: impl Fn(f64, f64) -> f64, noisy: Option<usize>) -> Vec<f32> {
        let pixel = |i: usize| {
            let (x, y) = ((i % SIZE[0]) as f64, (i / SIZE[0]) as f64);
            let noise = noisy.map_or(0.0, |from| 8.0 * noise(i + from));
            (of(x, y) + noise) as f32
        };
        (0..SIZE[0] * SIZE[1]).map(pixel).collect()
    }

    fn gray(values: &[f32]) -> Gray<'_> {
        Gray { size: SIZE, values }
    }

    #[test]
    fn a_known_shift_is_found_to_a_twentieth_of_a_pixel() {
        for [sx, sy] in [
            [0.0, 0.0],
            [3.0, -2.0],
            [2.4, 1.3],
            [-7.65, 11.2],
            [21.5, -17.25],
        ] {
            for noisy in [false, true] {
                let mask = made(body, noisy.then_some(0));
                let image = made(
                    |x, y| body(x - sx, y - sy) - vessel(x, y),
                    noisy.then_some(1 << 20),
                );
                let found = find_shift(gray(&image), gray(&mask), &CancelToken::default());
                let found = found.unwrap();
                for (a, b) in found.iter().zip([sx, sy]) {
                    let far = (a - b).abs();
                    assert!(far < 0.05, "{found:?} instead of {sx} {sy}, noise {noisy}");
                }
            }
        }
    }

    #[test]
    fn with_the_shift_only_the_vessels_are_left() {
        let shift = [2.4, -1.3];
        let mask = made(body, None);
        let image = made(|x, y| body(x - shift[0], y - shift[1]) - vessel(x, y), None);
        let rest = |shift| {
            let how = Subtraction { part: 1.0, shift };
            let out = subtracted(gray(&image), gray(&mask), &how, &CancelToken::default());
            let out = out.unwrap();
            let mut worst = 0.0_f64;
            for (i, v) in out.iter().enumerate() {
                let (x, y) = (i % SIZE[0], i / SIZE[0]);
                if (4..SIZE[0] - 4).contains(&x) && (4..SIZE[1] - 4).contains(&y) {
                    let wanted = -vessel(x as f64, y as f64);
                    worst = worst.max((f64::from(*v) - wanted).abs());
                }
            }
            worst
        };
        // The cubic curve is not exact between the pixels: 4 of the 250 of an edge.
        assert!(rest(shift) < 5.0, "{}", rest(shift));
        assert!(rest([0.0; 2]) > 60.0, "{}", rest([0.0; 2]));
        assert!(rest([2.0, -1.0]) > 20.0, "{}", rest([2.0, -1.0]));
    }

    #[test]
    fn whole_pixels_move_values_and_nothing_is_made_up_outside() {
        let mask: Vec<f32> = (0..12).map(|v| v as f32).collect();
        let image = vec![100.0; 12];
        let gray = |values| Gray {
            size: [4, 3],
            values,
        };
        let how = |part, shift| Subtraction { part, shift };
        let of = |h: Subtraction| {
            subtracted(gray(&image), gray(&mask), &h, &CancelToken::default()).unwrap()
        };
        let plain = of(how(1.0, [0.0; 2]));
        assert_eq!(plain[..3], [100.0, 99.0, 98.0]);
        assert_eq!(of(how(0.5, [0.0; 2]))[11], 94.5);
        assert_eq!(of(how(0.0, [0.0; 2])), image);
        // One to the right and one down: the first row and column have no mask.
        let moved = of(how(1.0, [1.0, 1.0]));
        assert!(moved[..4].iter().all(|v| v.is_nan()) && moved[4].is_nan());
        assert_eq!(moved[5..8], [100.0, 99.0, 98.0]);
        // A quarter of a pixel on an even slope is a quarter of a step.
        let quarter = of(how(1.0, [0.25, 0.0]));
        assert!(
            (quarter[5 + 1] - (100.0 - 5.75)).abs() < 1e-4,
            "{}",
            quarter[6]
        );
    }

    #[test]
    fn what_cannot_be_compared_is_refused() {
        let stop = CancelToken::default();
        let (a, b) = (vec![1.0; 12], vec![1.0; 9]);
        let (a, b) = (
            Gray {
                size: [4, 3],
                values: &a,
            },
            Gray {
                size: [3, 3],
                values: &b,
            },
        );
        assert!(subtracted(a, b, &Subtraction::default(), &stop).is_err());
        let even = vec![5.0; SIZE[0] * SIZE[1]];
        let error = find_shift(gray(&even), gray(&even), &stop).unwrap_err();
        assert!(error.to_string().contains("too few edges"), "{error}");
        // Bars that go down say nothing about a shift down.
        let bars = made(|x, _| (x * 0.2).sin() * 100.0, None);
        assert!(find_shift(gray(&bars), gray(&bars), &stop).is_err());
    }

    #[test]
    fn the_window_has_no_change_in_its_middle() {
        let mut values = vec![2.0; 1000];
        values[..20].fill(-98.0);
        values[20] = f32::NAN;
        let window = subtraction_window(&values).unwrap();
        assert_eq!([window.center, window.width], [2.0, 200.0]);
        assert_eq!(subtraction_window(&[f32::NAN]), None);
        assert_eq!(subtraction_window(&[3.0; 9]).unwrap().width, 1.0);
    }
}
