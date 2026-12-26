//! Which shutter covers an image: that of its file, or one that the user has set.

use std::ops::Range;
use std::sync::Arc;

use viewer_dicom_core::{Shutter, ShutterShape};

use crate::Affine2;
use crate::source::FrameHeader;

/// Said on an image that a shutter of the user covers in part.
pub const COVERED: &str = "Shutter set by hand: the image goes on below it";
/// The same for one that the file asks for.
pub const COVERED_BY_FILE: &str = "Shutter of the file";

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

    /// Whether a dot is covered whose middle is there in the image.
    fn covers(&self, [x, y]: [f64; 2], edge: f64) -> bool {
        let near = |v: f64| ((v + 0.5) - (v + 0.5).round()).abs() <= edge;
        self.hides([x, y])
            || (near(x) || near(y))
                && [-edge, edge]
                    .iter()
                    .any(|dx| [-edge, edge].iter().any(|dy| self.hides([x + dx, y + dy])))
    }

    /// [`Self::EDGE`] in pixels of the image.
    fn edge(to_pixel: &Affine2) -> f64 {
        let [[a, b], [c, d]] = to_pixel.m;
        Self::EDGE * (a * d - b * c).abs().sqrt()
    }

    /// Covers dots of an image that was drawn row by row in this size. `to_pixel` leads from
    /// there into the image.
    pub fn draw(&self, dots: &mut [[f64; 3]], size: [u32; 2], to_pixel: &Affine2) {
        let shade = f64::from(self.gray) / 255.0;
        let places = (0..size[1]).flat_map(|y| (0..size[0]).map(move |x| [x, y]));
        let edge = Self::edge(to_pixel);
        for (dot, at) in dots.iter_mut().zip(places) {
            if self.covers(to_pixel.apply(middle(at)), edge) {
                *dot = [shade; 3];
            }
        }
    }

    /// The same dots as rectangles: the first column and row, and those after the last ones.
    /// With whole dots every graphics card fills the same ones, which it does not where an
    /// edge goes through the middle of a dot.
    pub fn areas(&self, size: [u32; 2], to_pixel: &Affine2) -> Vec<[u32; 4]> {
        let edge = Self::edge(to_pixel);
        let [[a, b], [c, d]] = to_pixel.m;
        let far = f64::from(size[0].max(size[1]));
        // So little that it is much less than the edge: sines and cosines are not exact.
        let none = |v: f64| v.abs() * far < edge * 1e-3;
        // Which side of the picture goes along the columns of the image, and which along its rows.
        let along = match () {
            () if none(b) && none(c) => Some([(0, a), (1, d)]),
            () if none(a) && none(d) => Some([(1, b), (0, c)]),
            () => None,
        };
        let Some(along) = along else {
            return self.areas_of_a_turned_one(size, to_pixel, edge);
        };
        let areas = self.pieces().iter().filter_map(|p| {
            let mut area = [0; 4];
            for (i, (axis, step)) in along.into_iter().enumerate() {
                let ends = [
                    f64::from(p[i]) - 0.5 - edge,
                    f64::from(p[i + 2]) - 0.5 + edge,
                ];
                let [from, to] = ends.map(|v| (v - to_pixel.t[i]) / step - 0.5);
                let limit = |v: f64| v.clamp(0.0, f64::from(size[axis])) as u32;
                area[axis] = limit(from.min(to).ceil());
                area[axis + 2] = limit(from.max(to).floor() + 1.0);
            }
            (area[0] < area[2] && area[1] < area[3]).then_some(area)
        });
        areas.collect()
    }

    fn areas_of_a_turned_one(
        &self,
        size: [u32; 2],
        to_pixel: &Affine2,
        edge: f64,
    ) -> Vec<[u32; 4]> {
        let part = |rows: Range<u32>| {
            let mut out = Vec::new();
            for y in rows {
                let mut from = None;
                for x in 0..=size[0] {
                    let on = x < size[0] && self.covers(to_pixel.apply(middle([x, y])), edge);
                    match (on, from) {
                        (true, None) => from = Some(x),
                        (false, Some(first)) => {
                            out.push([first, y, x, y + 1]);
                            from = None;
                        }
                        _ => {}
                    }
                }
            }
            out
        };
        let threads = std::thread::available_parallelism().map_or(1, usize::from);
        let all = u64::from(size[0]) * u64::from(size[1]);
        if threads == 1 || all < 1 << 17 {
            return part(0..size[1]);
        }
        let rows = size[1].div_ceil(threads.min(8) as u32).max(1);
        std::thread::scope(|s| {
            let part = &part;
            let first = (0..size[1]).step_by(rows as usize);
            let all: Vec<_> = first
                .map(|y| s.spawn(move || part(y..(y + rows).min(size[1]))))
                .collect();
            all.into_iter()
                .flat_map(|t| t.join().unwrap_or_else(|e| std::panic::resume_unwind(e)))
                .collect()
        })
    }
}

fn middle(dot: [u32; 2]) -> [f64; 2] {
    dot.map(|v| f64::from(v) + 0.5)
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

    /// Fitted, enlarged, turned and mirrored, also with middles of dots exactly on edges of
    /// pixels, as in a tile with an odd width.
    #[test]
    fn whole_dots_are_those_of_the_reference() {
        use crate::ViewTransform;
        use viewer_dicom_core::{Shutter, ShutterShape};
        let header = FrameHeader {
            width: 60,
            height: 45,
            ..FrameHeader::default()
        };
        let shapes = [
            ShutterShape::Rectangle {
                columns: [7.0, 44.0],
                rows: [5.0, 31.0],
            },
            ShutterShape::Circle {
                column: 30.0,
                row: 22.0,
                radius: 19.0,
            },
            ShutterShape::Polygon([[30.0, 2.0], [55.0, 22.0], [30.0, 42.0], [5.0, 22.0]].into()),
        ];
        let mut on_an_edge = 0;
        for shape in shapes {
            let covering = Covering {
                shutter: Arc::new(Shutter {
                    shapes: vec![shape],
                    gray: 0,
                }),
                by_hand: false,
            };
            let cover = covering.cover(&header).unwrap();
            for size in [[121, 90], [120, 91], [97, 97]] {
                for zoom in [0.5, 1.0, 1.75, 2.0, 3.1] {
                    for (degrees, flip_h) in [
                        (0.0, false),
                        (0.0, true),
                        (90.0, false),
                        (180.0, true),
                        (270.0, false),
                        (33.0, false),
                    ] {
                        let view = ViewTransform {
                            center: [29.5, 22.0],
                            zoom,
                            rotation: f64::to_radians(degrees),
                            flip_h,
                            flip_v: false,
                            pixel_aspect: 1.0,
                        };
                        let to_pixel = view.screen_to_pixel(size.map(f64::from));
                        let mut dots = vec![[1.0; 3]; (size[0] * size[1]) as usize];
                        cover.draw(&mut dots, size, &to_pixel);
                        let mut filled = vec![[1.0; 3]; dots.len()];
                        for [left, top, right, low] in cover.areas(size, &to_pixel) {
                            for y in top..low {
                                let row = (y * size[0]) as usize;
                                filled[row + left as usize..row + right as usize].fill([0.0; 3]);
                            }
                        }
                        assert!(filled == dots, "{size:?} {zoom} {degrees} {flip_h}");
                        assert!(dots.contains(&[0.0; 3]) && dots.contains(&[1.0; 3]));
                        let [x, _] = to_pixel.apply([0.5; 2]);
                        on_an_edge += usize::from((x.fract().abs() - 0.5).abs() < 1e-9);
                    }
                }
            }
        }
        assert!(on_an_edge > 9, "{on_an_edge}");
    }
}
