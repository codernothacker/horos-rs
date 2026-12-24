//! Erode, dilate, open, close and fill holes, on the mask of one image.
//!
//! The structuring element is a disc: a pixel is within reach of another one if the
//! distance between their centres is at most the radius. With [`Radius::Millimetres`]
//! that is the distance in the patient, so the disc is an ellipse where pixels are not
//! square.
//!
//! Only pixels of the image count. What lies outside is neither in nor out: dilation
//! stops at the border, and erosion does not start from it. So closing never loses a
//! pixel and opening never adds one, also at the border.
//!
//! The time does not depend on the radius.

use crate::image::MAX_PIXELS;
use crate::transform::trimmed;
use crate::{ImageInfo, Radius, Refusal};
use viewer_roi::{Mask, Spacing};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Operation {
    Erode,
    Dilate,
    /// Erode, then dilate: removes what is thinner than the disc.
    Open,
    /// Dilate, then erode: closes gaps narrower than the disc.
    Close,
}

/// The result has no empty rows or columns at its border, and no pixels outside the
/// image. It can be empty.
pub fn apply(
    mask: &Mask,
    operation: Operation,
    radius: Radius,
    image: &ImageInfo,
) -> Result<Mask, Refusal> {
    let disc = Disc::new(radius, image.spacing, [image.width, image.height])?;
    let work = |mask: &Mask, dilate| spread(mask, &disc, dilate, image.width, image.height);
    match operation {
        Operation::Erode => work(mask, false),
        Operation::Dilate => work(mask, true),
        Operation::Open => work(&work(mask, false)?, true),
        Operation::Close => work(&work(mask, true)?, false),
    }
}

/// Adds the background that is enclosed by the mask. A way out leads over the side of a
/// pixel, not over its corner. Background that reaches the border of the box around
/// the mask is not enclosed, so a hole that the image border cuts open stays.
pub fn fill_holes(mask: &Mask) -> Mask {
    let mask = trimmed(mask);
    let (x, y, w, h) = mask.bounds();
    let (width, height) = (w as usize, h as usize);
    if mask.data().is_empty() {
        return mask;
    }
    // 0: background not reached yet, 1: background with a way out, 255: mask.
    let mut data = mask.data().to_vec();
    let mut open = Vec::new();
    let visit = |data: &mut [u8], open: &mut Vec<usize>, i: usize| {
        if data[i] == 0 {
            data[i] = 1;
            open.push(i);
        }
    };
    for col in 0..width {
        visit(&mut data, &mut open, col);
        visit(&mut data, &mut open, (height - 1) * width + col);
    }
    for row in 0..height {
        visit(&mut data, &mut open, row * width);
        visit(&mut data, &mut open, row * width + width - 1);
    }
    while let Some(i) = open.pop() {
        let col = i % width;
        if col > 0 {
            visit(&mut data, &mut open, i - 1);
        }
        if col + 1 < width {
            visit(&mut data, &mut open, i + 1);
        }
        if i >= width {
            visit(&mut data, &mut open, i - width);
        }
        if i + width < data.len() {
            visit(&mut data, &mut open, i + width);
        }
    }
    data.iter_mut()
        .for_each(|v| *v = if *v == 1 { 0 } else { 0xFF });
    Mask::new(x, y, w, h, data).unwrap_or(mask)
}

struct Disc {
    /// Element `j`: how many columns the disc reaches to each side, `j` rows away.
    half_widths: Vec<u32>,
}

impl Disc {
    fn new(radius: Radius, spacing: Spacing, limit: [u32; 2]) -> Result<Self, Refusal> {
        let (r, [col, row]) = radius.metric(spacing)?;
        // A pixel exactly at the radius is in reach, whatever the rounding.
        let r = r * (1.0 + 1e-9);
        // More than the size of the image has no further effect. Casts saturate.
        let rows = ((r / row).floor() as u32).min(limit[1]);
        if rows > 1 << 24 {
            return Err(Refusal::TooLarge);
        }
        let half_widths = (0..=rows)
            .map(|j| {
                let y = f64::from(j) * row / r.max(f64::MIN_POSITIVE);
                let x = r * (1.0 - y * y).max(0.0).sqrt();
                ((x / col).floor() as u32).min(limit[0])
            })
            .collect();
        Ok(Disc { half_widths })
    }

    fn rows(&self) -> u32 {
        self.half_widths.len() as u32 - 1
    }

    fn columns(&self) -> u32 {
        self.half_widths[0]
    }
}

/// Dilates the mask, or its background within the image, which is erosion.
///
/// First the distance to the nearest source pixel in the same column, then every pixel
/// of a row covers the columns that the disc reaches at that distance.
fn spread(
    mask: &Mask,
    disc: &Disc,
    dilate: bool,
    width: u32,
    height: u32,
) -> Result<Mask, Refusal> {
    let mask = trimmed(mask);
    let (x, y, w, h) = mask.bounds();
    // The nearest background pixel is never further than one step outside the box.
    let (dx, dy) = if dilate {
        (disc.columns(), disc.rows())
    } else {
        (1, 1)
    };
    let range = |start: i32, size: u32, by: u32, limit: u32| {
        let low = i64::from(start) - i64::from(by);
        let high = i64::from(start) + i64::from(size) + i64::from(by);
        let limit = i64::from(limit);
        low.clamp(0, limit)..high.clamp(0, limit)
    };
    let (cols, rows) = (range(x, w, dx, width), range(y, h, dy, height));
    let across = (cols.end - cols.start) as usize;
    let down = (rows.end - rows.start) as usize;
    if w == 0 || across == 0 || down == 0 {
        return Ok(Mask::empty());
    }
    if across as u64 * down as u64 > MAX_PIXELS {
        return Err(Refusal::TooLarge);
    }

    const FAR: u32 = u32::MAX;
    let mut distance = vec![FAR; across * down];
    let mut i = 0;
    for row in rows.clone() {
        for col in cols.clone() {
            if mask.contains(col, row) == dilate {
                distance[i] = 0;
            } else if i >= across {
                distance[i] = distance[i - across].saturating_add(1);
            }
            i += 1;
        }
    }
    for i in (0..across * (down - 1)).rev() {
        distance[i] = distance[i].min(distance[i + across].saturating_add(1));
    }

    let mut data = vec![0u8; across * down];
    // Starts minus ends of the covered parts.
    let mut edges = vec![0i32; across + 1];
    for (line, out) in distance
        .chunks_exact(across)
        .zip(data.chunks_exact_mut(across))
    {
        edges.fill(0);
        for (col, far) in line.iter().enumerate() {
            if let Some(&half) = disc.half_widths.get(*far as usize) {
                edges[col.saturating_sub(half as usize)] += 1;
                edges[(col + half as usize + 1).min(across)] -= 1;
            }
        }
        let mut covered = 0;
        for (v, edge) in out.iter_mut().zip(&edges) {
            covered += edge;
            *v = if (covered > 0) == dilate { 0xFF } else { 0 };
        }
    }
    let all = Mask::new(
        cols.start as i32,
        rows.start as i32,
        across as u32,
        down as u32,
        data,
    );
    Ok(trimmed(&all.ok_or(Refusal::TooLarge)?))
}
