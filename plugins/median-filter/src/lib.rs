//! An image filter: the median of the pixels around each pixel.

use viewer_plugin_guest::{Input, plugin, write_frame};

plugin!(filter);

fn filter(input: Input) {
    let radius = input.number("radius") as usize;
    for n in input.write[0]..input.write[1] {
        let image = &input.images[n];
        let size = [image.columns as usize, image.rows as usize];
        write_frame(n, &median(&input.frame(n), size, radius));
    }
}

fn median(values: &[f32], [columns, rows]: [usize; 2], radius: usize) -> Vec<f32> {
    let side = 2 * radius + 1;
    let wide = columns + 2 * radius;
    // Each row with its edges repeated, so that nothing has to be asked for each pixel.
    let mut padded = Vec::with_capacity(wide * rows);
    for row in values.chunks_exact(columns) {
        padded.extend(std::iter::repeat_n(row[0], radius));
        padded.extend_from_slice(row);
        padded.extend(std::iter::repeat_n(row[columns - 1], radius));
    }
    let mut out = Vec::with_capacity(values.len());
    let mut around = vec![0.0; side * side];
    for y in 0..rows {
        let row = |d: usize| {
            let y = (y + d).saturating_sub(radius).min(rows - 1);
            &padded[y * wide..][..wide]
        };
        if radius == 1 {
            let (a, b, c) = (row(0), row(1), row(2));
            for ((a, b), c) in a.windows(3).zip(b.windows(3)).zip(c.windows(3)) {
                out.push(of_nine([
                    a[0], a[1], a[2], b[0], b[1], b[2], c[0], c[1], c[2],
                ]));
            }
            continue;
        }
        for x in 0..columns {
            for (d, part) in around.chunks_exact_mut(side).enumerate() {
                part.copy_from_slice(&row(d)[x..x + side]);
            }
            let middle = side * side / 2;
            out.push(*around.select_nth_unstable_by(middle, f32::total_cmp).1);
        }
    }
    out
}

/// Nineteen comparisons (J. L. Smith, "Implementing median filters in XC4000E FPGAs", 1996).
fn of_nine(mut v: [f32; 9]) -> f32 {
    for (a, b) in [
        (1, 2),
        (4, 5),
        (7, 8),
        (0, 1),
        (3, 4),
        (6, 7),
        (1, 2),
        (4, 5),
        (7, 8),
        (0, 3),
        (5, 8),
        (4, 7),
        (3, 6),
        (1, 4),
        (2, 5),
        (4, 7),
        (4, 2),
        (6, 4),
        (4, 2),
    ] {
        let (low, high) = (v[a].min(v[b]), v[a].max(v[b]));
        (v[a], v[b]) = (low, high);
    }
    v[4]
}
