//! What Horos 4.0.1 measures, for comparison only. Written from the behaviour of
//! `spline()` and `points` (`ROI.m`), `ras_FillPolygon` and `computeROI` (`DCMPix.m`);
//! not used by the viewer. Coordinates are those of Horos: an integer is the top-left
//! corner of a pixel.

/// Outline as Horos samples it: a point every fifth of a pixel of the parameter. The
/// equations are solved by repeated sweeps, so this does not share code or method with
/// `src/spline.rs`.
///
/// The last step before a control point reaches it exactly when their distance is a
/// multiple of a fifth. In Horos the last bit then decides whether a coordinate falls
/// just below a whole number, so that the vertex is cut to the pixel before. `below`
/// chooses that case for x and for y.
pub fn smooth_closed(points: &[[f64; 2]], below: [bool; 2]) -> Vec<[f64; 2]> {
    let n = points.len();
    let q: Vec<[f64; 2]> = (0..n + 3).map(|i| points[(i + n - 1) % n]).collect();
    let h: Vec<f64> = q
        .windows(2)
        .map(|w| 5.0 * (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1]))
        .collect();
    let mut second = vec![[0.0; 2]; n + 3];
    for _ in 0..200 {
        for i in 1..n + 2 {
            for k in 0..2 {
                let bend = (q[i + 1][k] - q[i][k]) / h[i] - (q[i][k] - q[i - 1][k]) / h[i - 1];
                let sides = h[i - 1] * second[i - 1][k] + h[i] * second[i + 1][k];
                second[i][k] = (6.0 * bend - sides) / (2.0 * (h[i - 1] + h[i]));
            }
        }
    }
    let mut out = Vec::new();
    for i in 1..=n {
        for step in 0..=h[i].floor() as u64 {
            let t = step as f64;
            out.push([0, 1].map(|k| {
                let (p, r) = (q[i][k], q[i + 1][k]);
                let (c0, c1) = (second[i][k] / 2.0, second[i + 1][k] / 2.0);
                let slope = (r - p) / h[i] - (h[i] / 3.0) * (c1 + 2.0 * c0);
                let v = p + slope * t + c0 * (t * t) + (c1 - c0) / (3.0 * h[i]) * (t * t * t);
                let whole = v.round();
                match step > 0 && (v - whole).abs() < 1e-9 {
                    true if below[k] => whole - 1e-9,
                    true => whole,
                    false => v,
                }
            }));
        }
    }
    out
}

pub fn oval([x, y]: [f64; 2], [rx, ry]: [f64; 2]) -> Vec<[f64; 2]> {
    (0..200)
        .map(|i| f64::from((f64::from(i) * std::f64::consts::TAU / 200.0) as f32))
        .map(|angle| [x + rx * angle.cos(), y + ry * angle.sin()])
        .collect()
}

/// Runs `(row, first column, last column)`, both ends included. `None` if a point is
/// outside the image, because the clipping of Horos is not imitated.
pub fn runs(outline: &[[f64; 2]], width: u32, height: u32) -> Option<Vec<(i64, i64, i64)>> {
    let points: Vec<[i64; 2]> = outline.iter().map(|p| p.map(|v| v as i64)).collect();
    let fits = |p: &[i64; 2]| {
        (0..i64::from(width)).contains(&p[0]) && (0..i64::from(height)).contains(&p[1])
    };
    if points.len() < 3 || !points.iter().all(fits) {
        return None;
    }
    let mut rows = vec![Vec::new(); height as usize];
    let n = points.len();
    for i in 0..n {
        let (a, b) = (points[i], points[(i + 1) % n]);
        if a[1] == b[1] {
            continue;
        }
        // Where the outline goes on in the same direction, the row of `b` belongs to
        // the next edge only.
        let next = (2..n + 2)
            .map(|k| points[(i + k) % n])
            .find(|c| c[1] != b[1])?;
        let goes_on = (b[1] > a[1]) == (next[1] > b[1]);
        let (top, bottom) = if a[1] < b[1] { (a, b) } else { (b, a) };
        let (dx, dy) = (bottom[0] - top[0], bottom[1] - top[1]);
        for row in top[1]..=bottom[1] {
            if goes_on && row == b[1] {
                continue;
            }
            // Nearest column, half a pixel away from the start of the edge.
            let moved = (dy / 2 + (row - top[1]) * dx.abs()) / dy;
            rows[row as usize].push(top[0] + dx.signum() * moved);
        }
    }
    let mut out = Vec::new();
    for (row, mut columns) in (0..).zip(rows).skip_while(|(_, c)| c.is_empty()) {
        // Horos stops at the first row without an edge.
        if columns.is_empty() {
            break;
        }
        columns.sort_unstable();
        out.extend(columns.chunks(2).map(|c| (row, c[0], c[c.len() - 1])));
    }
    Some(out)
}

/// Count, mean, standard deviation, minimum and maximum, with the roundings of Horos.
pub fn statistics(
    runs: &[(i64, i64, i64)],
    pixels: &[f32],
    width: u32,
) -> (usize, f32, f32, f32, f32) {
    let values: Vec<f32> = runs
        .iter()
        .flat_map(|&(row, first, last)| {
            let start = row * i64::from(width);
            &pixels[(start + first) as usize..=(start + last) as usize]
        })
        .copied()
        .collect();
    let n = values.len();
    let total: f64 = values.iter().map(|&v| f64::from(v)).sum();
    let mean = total / n as f64;
    let squares: f64 = values
        .iter()
        .map(|&v| (mean - f64::from(v)) as f32)
        .map(|d| f64::from(d * d))
        .sum();
    (
        n,
        mean as f32,
        (squares as f32 / (n as f32 - 1.0)).sqrt(),
        values.iter().copied().fold(f32::MAX, f32::min),
        values.iter().copied().fold(-f32::MAX, f32::max),
    )
}
