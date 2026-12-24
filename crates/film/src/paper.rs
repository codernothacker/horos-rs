//! Paper in millimetres, and the dots on it.

use crate::{Error, Result};

const MM_PER_INCH: f64 = 25.4;

/// In millimetres from the top left corner of the paper.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl Rect {
    pub fn right(&self) -> f64 {
        self.x + self.width
    }

    pub fn bottom(&self) -> f64 {
        self.y + self.height
    }

    pub(crate) fn meet(&self, other: &Self) -> Self {
        let (x, y) = (self.x.max(other.x), self.y.max(other.y));
        Self {
            x,
            y,
            width: (self.right().min(other.right()) - x).max(0.0),
            height: (self.bottom().min(other.bottom()) - y).max(0.0),
        }
    }

    pub(crate) fn inset(&self, by: f64) -> Self {
        Self {
            x: self.x + by,
            y: self.y + by,
            width: (self.width - 2.0 * by).max(0.0),
            height: (self.height - 2.0 * by).max(0.0),
        }
    }

    /// The smallest one around both.
    pub(crate) fn join(&self, other: &Self) -> Self {
        let (x, y) = (self.x.min(other.x), self.y.min(other.y));
        Self {
            x,
            y,
            width: self.right().max(other.right()) - x,
            height: self.bottom().max(other.bottom()) - y,
        }
    }
}

/// A sheet as it is held for reading.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Paper {
    /// Width and height, mm.
    pub size: [f64; 2],
    /// The part that a printer can reach.
    pub printable: Rect,
}

impl Paper {
    /// Printable to the edges.
    pub fn new(size: [f64; 2]) -> Self {
        Self {
            size,
            printable: Rect {
                x: 0.0,
                y: 0.0,
                width: size[0],
                height: size[1],
            },
        }
    }

    pub fn is_landscape(&self) -> bool {
        self.size[0] > self.size[1]
    }

    /// The whole sheet at a resolution, for a file or a preview.
    pub fn surface(&self, dpi: [f64; 2]) -> Surface {
        Surface {
            origin: [0.0; 2],
            dpi,
            size: std::array::from_fn(|i| (self.size[i] / MM_PER_INCH * dpi[i]).round() as u32),
        }
    }

    pub(crate) fn check(&self) -> Result<()> {
        let sizes = self
            .size
            .iter()
            .chain([&self.printable.width, &self.printable.height]);
        let good = |v: &f64| v.is_finite() && *v > 0.0 && *v < 5000.0;
        let corner = [self.printable.x, self.printable.y];
        let inside = corner.iter().all(|v| v.is_finite() && *v >= 0.0);
        if sizes.into_iter().all(good) && inside {
            Ok(())
        } else {
            Err(Error::BadPaper)
        }
    }
}

/// Dots on a part of a sheet: what a driver, a file or a preview wants.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Surface {
    /// Corner of the first dot on the paper, mm. For a printer that of its printable part.
    pub origin: [f64; 2],
    /// Dots per inch across and down, which can differ.
    pub dpi: [f64; 2],
    pub size: [u32; 2],
}

impl Surface {
    pub(crate) fn per_mm(&self) -> [f64; 2] {
        self.dpi.map(|d| d / MM_PER_INCH)
    }

    /// From mm on the paper to dots.
    pub(crate) fn dot(&self, mm: [f64; 2]) -> [f64; 2] {
        let per_mm = self.per_mm();
        std::array::from_fn(|i| (mm[i] - self.origin[i]) * per_mm[i])
    }

    pub(crate) fn mm(&self, dot: [f64; 2]) -> [f64; 2] {
        let per_mm = self.per_mm();
        std::array::from_fn(|i| dot[i] / per_mm[i] + self.origin[i])
    }

    pub(crate) fn check(&self) -> Result<()> {
        let good = self.dpi.iter().all(|d| (1.0..=10_000.0).contains(d))
            && self.origin.iter().all(|v| v.is_finite())
            && self.size.iter().all(|n| (1..=100_000).contains(n));
        good.then_some(()).ok_or(Error::BadPaper)
    }
}
