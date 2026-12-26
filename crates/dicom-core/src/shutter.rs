//! Display shutters, PS3.3 C.7.6.11 and C.7.6.15: what is covered around the part of an image
//! that is of interest. They never change a value.

use std::ops::Range;
use std::sync::Arc;

use dicom_core::Tag;

use crate::attrs::{Attr, Obj, PER_FRAME_GROUPS, SHARED_GROUPS, items, number, numbers, text};
use crate::error::{DicomError, Result};
use crate::overlay::Overlay;

const SHAPE: Attr = Attr(Tag(0x0018, 0x1600), "ShutterShape");
const LEFT: Attr = Attr(Tag(0x0018, 0x1602), "ShutterLeftVerticalEdge");
const RIGHT: Attr = Attr(Tag(0x0018, 0x1604), "ShutterRightVerticalEdge");
const UPPER: Attr = Attr(Tag(0x0018, 0x1606), "ShutterUpperHorizontalEdge");
const LOWER: Attr = Attr(Tag(0x0018, 0x1608), "ShutterLowerHorizontalEdge");
const CENTER: Attr = Attr(Tag(0x0018, 0x1610), "CenterOfCircularShutter");
const RADIUS: Attr = Attr(Tag(0x0018, 0x1612), "RadiusOfCircularShutter");
const VERTICES: Attr = Attr(Tag(0x0018, 0x1620), "VerticesOfThePolygonalShutter");
const SHADE: Attr = Attr(Tag(0x0018, 0x1622), "ShutterPresentationValue");
const OVERLAY_GROUP: Attr = Attr(Tag(0x0018, 0x1623), "ShutterOverlayGroup");
const FRAME_SHUTTER: Attr = Attr(Tag(0x0018, 0x9472), "FrameDisplayShutterSequence");

/// A polygon has no more corners than this.
const MOST_VERTICES: usize = 4096;
/// Pieces that a cover is drawn with at most. Real ones have a few thousand.
const MOST_PIECES: usize = 40_000;

/// What stays free. Columns and rows are counted from 0, and a whole number is the middle of a
/// pixel.
#[derive(Clone, Debug, PartialEq)]
pub enum ShutterShape {
    /// The first and last column and row that stay free.
    Rectangle { columns: [f64; 2], rows: [f64; 2] },
    Circle {
        column: f64,
        row: f64,
        /// In columns.
        radius: f64,
    },
    /// Column and row of each corner. It is closed by itself.
    Polygon(Arc<[[f64; 2]]>),
    /// What is set in it is covered.
    Bitmap(Arc<Overlay>),
}

/// One or more shapes at once: free is only what is free in all of them.
#[derive(Clone, Debug, PartialEq)]
pub struct Shutter {
    pub shapes: Vec<ShutterShape>,
    /// Of what is covered.
    pub gray: u8,
}

impl Shutter {
    /// That of a frame, or none. An error when there is one that cannot be read.
    pub(crate) fn read(
        obj: &Obj,
        frame: u32,
        overlays: &dyn Fn() -> Result<Vec<Overlay>>,
    ) -> Result<Option<Self>> {
        let of_frame = items(obj, PER_FRAME_GROUPS).get(frame as usize);
        let groups = [of_frame, items(obj, SHARED_GROUPS).first()];
        let in_groups = groups.into_iter().flatten();
        let mut in_groups = in_groups.filter_map(|g| items(g, FRAME_SHUTTER).first());
        let obj = in_groups.next().unwrap_or(obj);
        let Some(names) = text(obj, SHAPE) else {
            return Ok(None);
        };
        let need = |a: Attr| number(obj, a)?.ok_or_else(|| a.missing());
        let mut shapes = Vec::new();
        for name in names.split('\\').map(str::trim).filter(|n| !n.is_empty()) {
            if shapes.len() == 4 {
                return Err(SHAPE.invalid(names));
            }
            shapes.push(match name {
                "RECTANGULAR" => ShutterShape::Rectangle {
                    columns: [need(LEFT)? - 1.0, need(RIGHT)? - 1.0],
                    rows: [need(UPPER)? - 1.0, need(LOWER)? - 1.0],
                },
                "CIRCULAR" => {
                    let center = numbers(obj, CENTER)?.ok_or_else(|| CENTER.missing())?;
                    let [row, column] = center[..] else {
                        return Err(CENTER.invalid(format!("{} values", center.len())));
                    };
                    ShutterShape::Circle {
                        column: column - 1.0,
                        row: row - 1.0,
                        radius: need(RADIUS)?,
                    }
                }
                "POLYGONAL" => {
                    let all = numbers(obj, VERTICES)?.ok_or_else(|| VERTICES.missing())?;
                    let (pairs, rest) = all.as_chunks::<2>();
                    if !(3..=MOST_VERTICES).contains(&pairs.len()) || !rest.is_empty() {
                        return Err(VERTICES.invalid(format!("{} values", all.len())));
                    }
                    let corner = |[row, column]: &[f64; 2]| [column - 1.0, row - 1.0];
                    ShutterShape::Polygon(pairs.iter().map(corner).collect())
                }
                "BITMAP" => {
                    let group = need(OVERLAY_GROUP)?;
                    let mut bits = overlays()?.into_iter();
                    let bits = bits.find(|o| f64::from(o.group) == group);
                    let bits = bits.ok_or_else(|| OVERLAY_GROUP.invalid(group))?;
                    ShutterShape::Bitmap(Arc::new(bits))
                }
                other => {
                    let what = format!("shutter of the shape {other}");
                    return Err(DicomError::Unsupported(what));
                }
            });
        }
        if shapes.is_empty() {
            return Ok(None);
        }
        // Black where the file does not say it. A P-Value, so it is never inverted.
        let gray = number(obj, SHADE)?.unwrap_or(0.0).clamp(0.0, 65_535.0) / 257.0;
        Ok(Some(Self {
            shapes,
            gray: gray.round() as u8,
        }))
    }
}

/// What a shutter covers of an image: whole pixels.
#[derive(Clone, Debug, PartialEq)]
pub struct Cover {
    size: [u32; 2],
    /// The covered columns of each row, from the left.
    rows: Vec<Vec<Range<u32>>>,
    pieces: Vec<[u32; 4]>,
    pub gray: u8,
}

impl Cover {
    /// `aspect` is the height of a pixel, with its width as the unit. `None` when nothing is
    /// covered, and also when nothing would be left or when it has too many pieces: then the
    /// shutter cannot be meant like that, see [`Self::fault`].
    pub fn new(shutter: &Shutter, size: [u32; 2], aspect: f64) -> Option<Self> {
        Self::made(shutter, size, aspect).ok().flatten()
    }

    /// Why a shutter is not used.
    pub fn fault(shutter: &Shutter, size: [u32; 2], aspect: f64) -> Option<&'static str> {
        Self::made(shutter, size, aspect).err()
    }

    fn made(
        shutter: &Shutter,
        size: [u32; 2],
        aspect: f64,
    ) -> std::result::Result<Option<Self>, &'static str> {
        let [width, height] = size;
        let mut rows = vec![Vec::new(); height as usize];
        for shape in &shutter.shapes {
            shape.cover(size, aspect, &mut rows)?;
        }
        rows.iter_mut().for_each(join);
        if rows.iter().all(Vec::is_empty) {
            return Ok(None);
        }
        if rows.iter().all(|r| r.first() == Some(&(0..width))) {
            return Err("it would cover all of the image");
        }
        // Rows with the same columns make one piece.
        let mut pieces: Vec<[u32; 4]> = Vec::new();
        let mut first = 0;
        for y in 1..=height as usize {
            if y == height as usize || rows[y] != rows[first] {
                let rows_of = [first as u32, y as u32];
                let row = rows[first].iter();
                pieces.extend(row.map(|r| [r.start, rows_of[0], r.end, rows_of[1]]));
                first = y;
            }
            if pieces.len() > MOST_PIECES {
                return Err("it has too many pieces");
            }
        }
        Ok(Some(Self {
            size,
            rows,
            pieces,
            gray: shutter.gray,
        }))
    }

    /// Columns and rows of the image that it was made for.
    pub fn size(&self) -> [u32; 2] {
        self.size
    }

    /// Rectangles of covered pixels: the first column and row, and those after the last ones.
    pub fn pieces(&self) -> &[[u32; 4]] {
        &self.pieces
    }

    /// Whether a point is on a covered pixel. Whole numbers are the middles of pixels.
    pub fn hides(&self, [x, y]: [f64; 2]) -> bool {
        let at = |v: f64, n: u32| {
            let v = (v + 0.5).floor();
            (v >= 0.0 && v < f64::from(n)).then_some(v as u32)
        };
        let [Some(x), Some(y)] = [at(x, self.size[0]), at(y, self.size[1])] else {
            return false;
        };
        let row = &self.rows[y as usize];
        let after = row.partition_point(|r| r.end <= x);
        row.get(after).is_some_and(|r| r.contains(&x))
    }
}

/// Sorts ranges and joins those that touch.
fn join(ranges: &mut Vec<Range<u32>>) {
    ranges.retain(|r| r.start < r.end);
    ranges.sort_unstable_by_key(|r| r.start);
    ranges.dedup_by(|next, before| {
        let touches = next.start <= before.end;
        if touches {
            before.end = before.end.max(next.end);
        }
        touches
    });
}

/// The pixels from one place to another, both of them among it.
fn pixels([from, to]: [f64; 2], count: u32) -> Range<u32> {
    let limit = |v: f64| v.clamp(0.0, f64::from(count)) as u32;
    // So much a computed place may be off.
    let (first, end) = ((from - 1e-6).ceil(), (to + 1e-6).floor() + 1.0);
    let (first, end) = (limit(first), limit(end));
    first..end.max(first)
}

impl ShutterShape {
    /// Adds what it covers.
    fn cover(
        &self,
        [width, height]: [u32; 2],
        aspect: f64,
        rows: &mut [Vec<Range<u32>>],
    ) -> std::result::Result<(), &'static str> {
        let free_only = |row: &mut Vec<Range<u32>>, free: Range<u32>| {
            row.extend([0..free.start, free.end..width]);
        };
        match self {
            Self::Rectangle {
                columns,
                rows: high,
            } => {
                let (free, high) = (pixels(*columns, width), pixels(*high, height));
                for (y, row) in (0..).zip(rows) {
                    let free = if high.contains(&y) {
                        free.clone()
                    } else {
                        0..0
                    };
                    free_only(row, free);
                }
            }
            Self::Circle {
                column,
                row: middle,
                radius,
            } => {
                let aspect = if aspect.is_finite() && aspect > 0.0 {
                    aspect
                } else {
                    1.0
                };
                for (y, row) in (0..).zip(rows) {
                    let down = (f64::from(y) - middle) * aspect;
                    let half = radius * radius - down * down;
                    let free = if half >= 0.0 && *radius > 0.0 {
                        let half = half.sqrt();
                        pixels([column - half, column + half], width)
                    } else {
                        0..0
                    };
                    free_only(row, free);
                }
            }
            Self::Polygon(corners) => {
                let mut cuts: Vec<Vec<f64>> = vec![Vec::new(); rows.len()];
                // Corners and level edges, which belong to the polygon too.
                let mut edges: Vec<Vec<Range<u32>>> = vec![Vec::new(); rows.len()];
                let after = corners.iter().cycle().skip(1);
                let mut all = 0;
                for (a, b) in corners.iter().zip(after) {
                    let (top, low) = if a[1] <= b[1] { (a, b) } else { (b, a) };
                    let on_row = |p: &[f64; 2]| {
                        let whole = p[1].fract() == 0.0 && p[1] >= 0.0;
                        (whole && p[1] < f64::from(height)).then_some(p[1] as usize)
                    };
                    if let Some(y) = on_row(a) {
                        let to = if a[1] == b[1] { b[0] } else { a[0] };
                        edges[y].push(pixels([a[0].min(to), a[0].max(to)], width));
                    }
                    let limit = |v: f64| v.ceil().clamp(0.0, f64::from(height)) as usize;
                    let span = limit(top[1])..limit(low[1]);
                    all += span.len();
                    if all > 8 << 20 {
                        return Err("it has too many pieces");
                    }
                    for y in span {
                        let part = (y as f64 - top[1]) / (low[1] - top[1]);
                        cuts[y].push(top[0] + part * (low[0] - top[0]));
                    }
                }
                for ((row, mut cuts), mut free) in rows.iter_mut().zip(cuts).zip(edges) {
                    cuts.sort_unstable_by(f64::total_cmp);
                    let inside = cuts.as_chunks::<2>().0;
                    free.extend(inside.iter().map(|c| pixels(*c, width)));
                    join(&mut free);
                    let mut from = 0;
                    for free in free {
                        row.push(from..free.start);
                        from = free.end;
                    }
                    row.push(from..width);
                }
            }
            Self::Bitmap(bits) => {
                let lines = bits.mask.chunks_exact(bits.width.max(1) as usize);
                let mut all = 0;
                for (y, line) in lines.enumerate() {
                    let y = i64::from(bits.origin_row) + y as i64;
                    let row = usize::try_from(y).ok().and_then(|y| rows.get_mut(y));
                    let Some(row) = row else {
                        continue;
                    };
                    let mut x = 0;
                    for run in line.chunk_by(|a, b| (*a != 0) == (*b != 0)) {
                        if run[0] != 0 {
                            let at = |x: usize| {
                                let x = i64::from(bits.origin_column) + x as i64;
                                x.clamp(0, i64::from(width)) as u32
                            };
                            row.push(at(x)..at(x + run.len()));
                            all += 1;
                        }
                        x += run.len();
                    }
                    if all > 1 << 20 {
                        return Err("it has too many pieces");
                    }
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cover(shapes: Vec<ShutterShape>, size: [u32; 2], aspect: f64) -> Option<Cover> {
        Cover::new(&Shutter { shapes, gray: 0 }, size, aspect)
    }

    /// `.` for what stays free.
    fn drawn(cover: &Cover) -> Vec<String> {
        let [w, h] = cover.size();
        let row = |y| {
            let one = |x| cover.hides([f64::from(x), f64::from(y)]);
            (0..w).map(|x| if one(x) { '#' } else { '.' }).collect()
        };
        (0..h).map(row).collect()
    }

    fn is_as_its_pieces(cover: &Cover) {
        let [w, h] = cover.size();
        for y in 0..h {
            for x in 0..w {
                let all = cover.pieces().iter();
                let of = all.filter(|p| (p[0]..p[2]).contains(&x) && (p[1]..p[3]).contains(&y));
                let hidden = cover.hides([f64::from(x), f64::from(y)]);
                assert_eq!(of.count(), usize::from(hidden), "{x} {y}");
            }
        }
    }

    #[test]
    fn shapes_by_hand() {
        let rect = ShutterShape::Rectangle {
            columns: [1.0, 4.0],
            rows: [1.0, 2.0],
        };
        let made = cover(vec![rect.clone()], [6, 4], 1.0).unwrap();
        assert_eq!(drawn(&made), ["######", "#....#", "#....#", "######"]);
        assert_eq!(made.pieces().len(), 4);
        is_as_its_pieces(&made);
        // Between two pixels, and outside of the image.
        assert!(made.hides([0.49, 1.0]) && !made.hides([0.51, 1.0]));
        assert!(!made.hides([-0.6, 1.0]) && !made.hides([f64::NAN, 1.0]));

        // Radius 2 about (2, 2): 2 columns to each side in the middle, sqrt(3) in the next row.
        let circle = |radius| ShutterShape::Circle {
            column: 2.0,
            row: 2.0,
            radius,
        };
        let made = cover(vec![circle(2.0)], [6, 5], 1.0).unwrap();
        let round = ["##.###", "#...##", ".....#", "#...##", "##.###"];
        assert_eq!(drawn(&made), round);
        is_as_its_pieces(&made);
        // Rows twice as high as columns are wide: one row away is already the edge.
        let made = cover(vec![circle(2.0)], [6, 5], 2.0).unwrap();
        let flat = ["######", "##.###", ".....#", "##.###", "######"];
        assert_eq!(drawn(&made), flat);

        // Both at once: only what is free in both.
        let made = cover(vec![rect, circle(2.0)], [6, 5], 1.0).unwrap();
        let both = ["######", "#...##", "#....#", "######", "######"];
        assert_eq!(drawn(&made), both);
        is_as_its_pieces(&made);
    }

    #[test]
    fn a_polygon_has_its_edges_and_can_be_hollow() {
        let of = |p: &[[f64; 2]]| ShutterShape::Polygon(p.into());
        // The same as a rectangle.
        let square = of(&[[1.0, 1.0], [4.0, 1.0], [4.0, 2.0], [1.0, 2.0]]);
        let made = cover(vec![square], [6, 4], 1.0).unwrap();
        assert_eq!(drawn(&made), ["######", "#....#", "#....#", "######"]);
        // A triangle that stands on its tip.
        let tip = of(&[[0.0, 0.0], [4.0, 0.0], [2.0, 2.0]]);
        let made = cover(vec![tip], [5, 3], 1.0).unwrap();
        assert_eq!(drawn(&made), [".....", "#...#", "##.##"]);
        is_as_its_pieces(&made);
        // A U: two parts in one row.
        let u = of(&[
            [0.0, 0.0],
            [1.0, 0.0],
            [1.0, 2.0],
            [3.0, 2.0],
            [3.0, 0.0],
            [4.0, 0.0],
            [4.0, 3.0],
            [0.0, 3.0],
        ]);
        let made = cover(vec![u], [6, 4], 1.0).unwrap();
        assert_eq!(drawn(&made), ["..#..#", "..#..#", ".....#", ".....#"]);
        is_as_its_pieces(&made);
    }

    #[test]
    fn a_shutter_that_leaves_nothing_is_not_used() {
        let rect = |columns, rows| Shutter {
            shapes: vec![ShutterShape::Rectangle { columns, rows }],
            gray: 0,
        };
        let nothing_left = rect([-1.0, -1.0], [-1.0, -1.0]);
        assert_eq!(Cover::new(&nothing_left, [9, 9], 1.0), None);
        assert!(Cover::fault(&nothing_left, [9, 9], 1.0).is_some());
        // All of the image is free: there is nothing to draw, and nothing wrong.
        let all = rect([0.0, 8.0], [0.0, 8.0]);
        assert_eq!(Cover::new(&all, [9, 9], 1.0), None);
        assert_eq!(Cover::fault(&all, [9, 9], 1.0), None);
        for bad in [f64::MAX, f64::MIN, 1e300] {
            let _ = Cover::new(&rect([-bad, bad], [bad, -bad]), [9, 9], bad);
        }
    }

    #[test]
    fn a_bitmap_covers_what_is_set() {
        let bits = Overlay {
            group: 0x6000,
            label: None,
            description: None,
            is_roi: false,
            width: 3,
            height: 2,
            origin_column: 1,
            origin_row: -1,
            mask: [1, 1, 1, 1, 0, 1].into(),
        };
        let made = cover(vec![ShutterShape::Bitmap(Arc::new(bits))], [4, 2], 1.0).unwrap();
        assert_eq!(drawn(&made), [".#.#", "...."]);
        // A chequered one of this size is no shutter.
        let (w, h) = (700_u32, 700_u32);
        let bits = Overlay {
            group: 0x6000,
            label: None,
            description: None,
            is_roi: false,
            width: w,
            height: h,
            origin_column: 0,
            origin_row: 0,
            mask: (0..w * h).map(|i| ((i % w + i / w) % 2) as u8).collect(),
        };
        let shutter = Shutter {
            shapes: vec![ShutterShape::Bitmap(Arc::new(bits))],
            gray: 0,
        };
        assert!(Cover::fault(&shutter, [w, h], 1.0).is_some());
    }
}
