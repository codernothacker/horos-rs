//! Rows and columns of viewports, and of images inside a viewport.

use serde::{Deserialize, Serialize};

/// Rows and columns, each at least 1.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "RawGrid")]
pub struct Grid {
    rows: u32,
    columns: u32,
}

#[derive(Deserialize)]
struct RawGrid {
    rows: u32,
    columns: u32,
}

impl From<RawGrid> for Grid {
    fn from(raw: RawGrid) -> Self {
        Self::new(raw.rows, raw.columns)
    }
}

impl Default for Grid {
    fn default() -> Self {
        Self::new(1, 1)
    }
}

/// A rectangle in screen pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl Grid {
    /// Zero counts as 1.
    pub fn new(rows: u32, columns: u32) -> Self {
        Self {
            rows: rows.max(1),
            columns: columns.max(1),
        }
    }

    /// The grid that gives `count` square images the most room in an area of this
    /// width / height.
    pub fn for_count(count: usize, aspect: f64) -> Self {
        let count = u32::try_from(count).unwrap_or(u32::MAX).clamp(1, 10_000);
        let side = |g: &Self| (aspect / f64::from(g.columns)).min(1.0 / f64::from(g.rows));
        (1..=count)
            .map(|columns| Self::new(count.div_ceil(columns), columns))
            .reduce(|best, next| {
                let gain = side(&next) - side(&best);
                if gain > 1e-9 || (gain > -1e-9 && next.cells() < best.cells()) {
                    next
                } else {
                    best
                }
            })
            .unwrap_or_default()
    }

    pub fn rows(&self) -> u32 {
        self.rows
    }

    pub fn columns(&self) -> u32 {
        self.columns
    }

    pub fn cells(&self) -> usize {
        self.rows as usize * self.columns as usize
    }

    /// Cells in reading order, on whole pixels, with `gap` pixels between them.
    pub fn split(&self, area: Rect, gap: f64) -> Vec<Rect> {
        let gap = gap.max(0.0).round();
        let columns = spans(area.x, area.width, self.columns, gap);
        let rows = spans(area.y, area.height, self.rows, gap);
        rows.iter()
            .flat_map(|(y, height)| {
                columns.iter().map(|(x, width)| Rect {
                    x: *x,
                    y: *y,
                    width: *width,
                    height: *height,
                })
            })
            .collect()
    }

    /// The cell at a position, counted in reading order. `None` in a gap or outside.
    pub fn cell_at(&self, area: Rect, gap: f64, x: f64, y: f64) -> Option<usize> {
        self.split(area, gap)
            .iter()
            .position(|r| (r.x..r.x + r.width).contains(&x) && (r.y..r.y + r.height).contains(&y))
    }
}

/// Start and length of `count` parts.
fn spans(start: f64, length: f64, count: u32, gap: f64) -> Vec<(f64, f64)> {
    let pitch = (length + gap) / f64::from(count);
    let edge = |i: u32| (start + pitch * f64::from(i)).round();
    (0..count)
        .map(|i| (edge(i), (edge(i + 1) - gap - edge(i)).max(0.0)))
        .collect()
}

/// Several images of one series in a viewport.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Tiling {
    pub grid: Grid,
    /// Frame in the first tile.
    pub first: usize,
}

impl Tiling {
    /// Frame of each tile; `None` past the end of the series.
    pub fn frames(&self, count: usize) -> Vec<Option<usize>> {
        (self.first..self.first.saturating_add(self.grid.cells()))
            .map(|i| (i < count).then_some(i))
            .collect()
    }

    /// Moves as little as needed to bring `frame` into view.
    pub fn show(&mut self, frame: usize, count: usize) {
        let frame = frame.min(count.saturating_sub(1));
        self.first = self
            .first
            .clamp((frame + 1).saturating_sub(self.grid.cells()), frame);
        self.scroll(0, count);
    }

    /// Moves by a number of images. The last page stays full.
    pub fn scroll(&mut self, by: i64, count: usize) {
        let last = count.saturating_sub(self.grid.cells());
        let step = usize::try_from(by.unsigned_abs()).unwrap_or(usize::MAX);
        self.first = if by < 0 {
            self.first.saturating_sub(step)
        } else {
            self.first.saturating_add(step)
        }
        .min(last);
    }
}
