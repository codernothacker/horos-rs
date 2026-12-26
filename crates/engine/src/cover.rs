//! Which shutter covers an image: that of its file, or one that the user has set.

use std::sync::Arc;

use viewer_dicom_core::{Shutter, ShutterShape};

use crate::Affine2;
use crate::source::FrameHeader;

/// Said on an image that a shutter of the user covers in part.
pub const COVERED: &str = "Shutter set by hand: the image goes on below it";

/// A shutter that is on.
#[derive(Clone, Debug, PartialEq)]
pub struct Covering {
    pub shutter: Arc<Shutter>,
    pub by_hand: bool,
}

impl Covering {
    /// A rectangle by the user: its first and last column, its first and last row.
    pub fn by_hand(columns: [f64; 2], rows: [f64; 2]) -> Self {
        Self {
            shutter: Arc::new(Shutter {
                shapes: vec![ShutterShape::Rectangle { columns, rows }],
                gray: 0,
            }),
            by_hand: true,
        }
    }

    /// The pixels of an image that it covers. `None` when that are none.
    pub fn cover(&self, header: &FrameHeader) -> Option<Cover> {
        let size = [header.width, header.height];
        viewer_dicom_core::Cover::new(&self.shutter, size, header.pixel_aspect).map(Cover)
    }
}

/// The pixels that a shutter covers.
#[derive(Clone, Debug, PartialEq)]
pub struct Cover(viewer_dicom_core::Cover);

impl std::ops::Deref for Cover {
    type Target = viewer_dicom_core::Cover;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl Cover {
    /// A dot whose middle lies on the edge of what is covered, or this part of a dot beside it,
    /// is covered too. So all that draws has the same dots.
    pub const EDGE: f64 = 0.002;

    /// Covers dots of an image that was drawn row by row in this size. `to_pixel` leads from
    /// there into the image.
    pub fn draw(&self, dots: &mut [[f64; 3]], size: [u32; 2], to_pixel: &Affine2) {
        let shade = f64::from(self.gray) / 255.0;
        let places = (0..size[1]).flat_map(|y| (0..size[0]).map(move |x| [x, y]));
        let [[a, b], [c, d]] = to_pixel.m;
        let edge = Self::EDGE * (a * d - b * c).abs().sqrt();
        let hides = |[x, y]: [f64; 2]| {
            let near = |v: f64| ((v + 0.5) - (v + 0.5).round()).abs() <= edge;
            self.hides([x, y])
                || (near(x) || near(y))
                    && [-edge, edge]
                        .iter()
                        .any(|dx| [-edge, edge].iter().any(|dy| self.hides([x + dx, y + dy])))
        };
        for (dot, at) in dots.iter_mut().zip(places) {
            if hides(to_pixel.apply(at.map(|v| f64::from(v) + 0.5))) {
                *dot = [shade; 3];
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Columns 4 and 5 of 8 are free. The middles of the dots lie between two columns.
    #[test]
    fn a_dot_on_the_edge_is_covered() {
        let header = FrameHeader {
            width: 8,
            height: 1,
            ..FrameHeader::default()
        };
        let cover = Covering::by_hand([3.0, 4.0], [0.0, 0.0]).cover(&header);
        let cover = cover.unwrap();
        let free = |shift: f64| {
            let mut dots = [[1.0; 3]; 8];
            let to_pixel = Affine2 {
                m: [[1.0, 0.0], [0.0, 1.0]],
                t: [shift, -0.5],
            };
            cover.draw(&mut dots, [8, 1], &to_pixel);
            let free = (0..8).filter(|i| dots[*i] == [1.0; 3]);
            free.collect::<Vec<_>>()
        };
        assert_eq!(free(0.0), [3]);
        assert_eq!(free(-0.5), [3, 4]);
    }
}
