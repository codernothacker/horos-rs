use crate::{Flip, Point, Shape, fill};
use std::{collections::BTreeMap, ops::Range};

/// Brush ROI: a rectangle of on/off pixels placed on the image pixel grid.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mask {
    x: i32,
    y: i32,
    width: u32,
    height: u32,
    data: Vec<u8>,
}

impl Mask {
    pub fn empty() -> Self {
        Mask {
            x: 0,
            y: 0,
            width: 0,
            height: 0,
            data: Vec::new(),
        }
    }

    /// `data` is row-major, non-zero means included. `(x, y)` is the image pixel of
    /// the first element. `None` if the length is not `width * height`.
    pub fn new(x: i32, y: i32, width: u32, height: u32, data: Vec<u8>) -> Option<Self> {
        let len = (width as usize).checked_mul(height as usize)?;
        (len == data.len()).then_some(Mask {
            x,
            y,
            width,
            height,
            data,
        })
    }

    /// Pixels of `shape` inside a frame of this size. `None` for shapes without area.
    pub fn from_shape(shape: &Shape, width: u32, height: u32) -> Option<Self> {
        let mut runs = Vec::new();
        fill::for_each_run(shape, width, height, |r, c| runs.push((r, c))).then_some(())?;
        let mut mask = Mask::empty();
        mask.set_runs(&runs, true);
        Some(mask)
    }

    /// Image column and row of the first stored pixel, then width and height.
    pub fn bounds(&self) -> (i32, i32, u32, u32) {
        (self.x, self.y, self.width, self.height)
    }

    pub fn data(&self) -> &[u8] {
        &self.data
    }

    pub fn count(&self) -> usize {
        self.data.iter().filter(|&&v| v != 0).count()
    }

    pub fn contains(&self, col: i64, row: i64) -> bool {
        self.index(col, row).is_some_and(|i| self.data[i] != 0)
    }

    /// Every pixel that is in one of them.
    pub fn union(masks: impl IntoIterator<Item = Mask>) -> Self {
        let mut all = Mask::empty();
        for mask in masks {
            let (x, y) = (i64::from(mask.x), i64::from(mask.y));
            let edges = |m: &Mask| {
                let (x, y) = (i64::from(m.x), i64::from(m.y));
                [x, y, x + i64::from(m.width), y + i64::from(m.height)]
            };
            if mask.data.is_empty() {
                continue;
            }
            if all.data.is_empty() {
                all = mask;
                continue;
            }
            all.grow(edges(&mask));
            for (j, line) in mask.data.chunks_exact(mask.width as usize).enumerate() {
                for (i, _) in line.iter().enumerate().filter(|(_, v)| **v != 0) {
                    if let Some(at) = all.index(x + i as i64, y + j as i64) {
                        all.data[at] = 0xFF;
                    }
                }
            }
        }
        all
    }

    /// Without empty rows and columns at its border, and with 255 for every pixel.
    pub fn cropped(&self) -> Self {
        let on = |v: &u8| *v != 0;
        let rows = || self.data.chunks_exact((self.width as usize).max(1));
        let Some(top) = rows().position(|r| r.iter().any(on)) else {
            return Mask::empty();
        };
        let bottom =
            self.height as usize - rows().rev().position(|r| r.iter().any(on)).unwrap_or(0);
        let left = rows().filter_map(|r| r.iter().position(on)).min();
        let right = rows().filter_map(|r| r.iter().rposition(on)).max();
        let (Some(left), Some(right)) = (left, right) else {
            return Mask::empty();
        };
        let kept = rows().take(bottom).skip(top);
        let data = kept.flat_map(|r| r[left..=right].iter().map(|v| if on(v) { 0xFF } else { 0 }));
        Mask {
            x: self.x.saturating_add(left as i32),
            y: self.y.saturating_add(top as i32),
            width: (right - left + 1) as u32,
            height: (bottom - top) as u32,
            data: data.collect(),
        }
    }

    /// Mirrored in the same place.
    pub(crate) fn flipped(&self, flip: Flip) -> Self {
        let rows = self.data.chunks(self.width.max(1) as usize);
        let data = match flip {
            Flip::Horizontal => rows.flat_map(|r| r.iter().rev()).copied().collect(),
            Flip::Vertical => rows.rev().flatten().copied().collect(),
        };
        Mask {
            data,
            ..self.clone()
        }
    }

    pub(crate) fn translate(&mut self, dx: i32, dy: i32) {
        self.x = self.x.saturating_add(dx);
        self.y = self.y.saturating_add(dy);
    }

    /// Paints (`on`) or erases a stroke from `from` to `to` with an elliptical brush
    /// of radii `(rx, ry)` in pixels, limited to a frame of this size.
    pub fn stroke(
        &mut self,
        from: Point,
        to: Point,
        (rx, ry): (f64, f64),
        on: bool,
        width: u32,
        height: u32,
    ) {
        if !from.is_finite() || !to.is_finite() {
            return;
        }
        let (dx, dy) = (to.x - from.x, to.y - from.y);
        let most = f64::from(width) + f64::from(height);
        let steps = dx.abs().max(dy.abs()).ceil().min(4.0 * most) as u32;
        // The union of the discs is one interval per row.
        let mut rows = BTreeMap::<u32, Range<u32>>::new();
        for i in 0..=steps {
            let t = if steps == 0 {
                0.0
            } else {
                f64::from(i) / f64::from(steps)
            };
            let c = Point::new(from.x + dx * t, from.y + dy * t);
            fill::ellipse(c, rx, ry, width, height, |r, cols| {
                let all = rows.entry(r).or_insert(cols.clone());
                *all = all.start.min(cols.start)..all.end.max(cols.end);
            });
        }
        let runs: Vec<_> = rows.into_iter().collect();
        self.set_runs(&runs, on);
    }

    pub(crate) fn for_each_pixel(&self, width: u32, height: u32, mut f: impl FnMut(u32, u32)) {
        if self.width == 0 {
            return;
        }
        for (j, line) in self.data.chunks_exact(self.width as usize).enumerate() {
            let Ok(row) = u32::try_from(i64::from(self.y) + j as i64) else {
                continue;
            };
            if row >= height {
                break;
            }
            for (i, _) in line.iter().enumerate().filter(|(_, v)| **v != 0) {
                if let Ok(col) = u32::try_from(i64::from(self.x) + i as i64)
                    && col < width
                {
                    f(col, row);
                }
            }
        }
    }

    /// Number of pixel edges between inside and outside: `(horizontal, vertical)`.
    pub(crate) fn border_edges(&self) -> (usize, usize) {
        let wide = (self.width as usize).max(1);
        // Whole rows at once: it is counted again with every movement of a brush.
        let differ = |a: &[u8], b: &[u8]| -> usize {
            let pairs = a.iter().zip(b);
            pairs
                .map(|(a, b)| usize::from((*a != 0) != (*b != 0)))
                .sum()
        };
        let nothing = vec![0; wide];
        let (mut h, mut v) = (0, 0);
        let mut above = &nothing[..];
        for row in self.data.chunks_exact(wide) {
            h += differ(above, row);
            v += differ(row, &row[1..]);
            v += usize::from(row[0] != 0) + usize::from(row[wide - 1] != 0);
            above = row;
        }
        (h + differ(above, &nothing), v)
    }

    fn index(&self, col: i64, row: i64) -> Option<usize> {
        let c = u32::try_from(col.checked_sub(self.x.into())?)
            .ok()
            .filter(|&c| c < self.width)?;
        let r = u32::try_from(row.checked_sub(self.y.into())?)
            .ok()
            .filter(|&r| r < self.height)?;
        Some(r as usize * self.width as usize + c as usize)
    }

    fn set_runs(&mut self, runs: &[(u32, Range<u32>)], on: bool) {
        if on {
            self.grow_to(runs);
        }
        for (row, cols) in runs {
            for col in cols.clone() {
                if let Some(i) = self.index(i64::from(col), i64::from(*row)) {
                    self.data[i] = if on { 0xFF } else { 0 };
                }
            }
        }
    }

    fn grow_to(&mut self, runs: &[(u32, Range<u32>)]) {
        // Work in i64: the mask may start left of or above the image.
        let old = (!self.data.is_empty()).then(|| {
            let (x, y) = (i64::from(self.x), i64::from(self.y));
            (x, y, x + i64::from(self.width), y + i64::from(self.height))
        });
        let new = runs.iter().fold(old, |b, (row, cols)| {
            let r = i64::from(*row);
            let (c0, c1) = (i64::from(cols.start), i64::from(cols.end));
            Some(match b {
                None => (c0, r, c1, r + 1),
                Some((x0, y0, x1, y1)) => (x0.min(c0), y0.min(r), x1.max(c1), y1.max(r + 1)),
            })
        });
        if let Some((x0, y0, x1, y1)) = new {
            self.grow([x0, y0, x1, y1]);
        }
    }

    /// Makes room for left, top, right and bottom. It never gets smaller.
    fn grow(&mut self, [x0, y0, x1, y1]: [i64; 4]) {
        let (x, y) = (i64::from(self.x), i64::from(self.y));
        let (right, bottom) = (x + i64::from(self.width), y + i64::from(self.height));
        let (x0, y0, x1, y1) = if self.data.is_empty() {
            (x0, y0, x1, y1)
        } else {
            (x0.min(x), y0.min(y), x1.max(right), y1.max(bottom))
        };
        if !self.data.is_empty() && (x0, y0, x1, y1) == (x, y, right, bottom) {
            return;
        }
        let (Ok(x), Ok(y), Ok(w), Ok(h)) = (
            i32::try_from(x0),
            i32::try_from(y0),
            u32::try_from(x1 - x0),
            u32::try_from(y1 - y0),
        ) else {
            return;
        };
        let Some(len) = (w as usize).checked_mul(h as usize) else {
            return;
        };
        let mut grown = Mask {
            x,
            y,
            width: w,
            height: h,
            data: vec![0; len],
        };
        if self.width > 0 {
            for (j, line) in self.data.chunks_exact(self.width as usize).enumerate() {
                let start = grown.index(i64::from(self.x), i64::from(self.y) + j as i64);
                if let Some(i) = start {
                    grown.data[i..i + line.len()].copy_from_slice(line);
                }
            }
        }
        *self = grown;
    }
}
