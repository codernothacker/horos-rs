//! Turns shapes into runs of pixels. The rule is documented at the crate root.

use crate::{Point, Shape};
use std::ops::Range;

/// 1 plus a margin, so that rounding does not drop a pixel centre that lies exactly
/// on an ellipse.
pub(crate) const ON_ELLIPSE: f64 = 1.0 + 1e-12;

/// Calls `run(row, columns)` for every run of included pixels inside a
/// `width` x `height` frame. Returns `false` if the shape encloses no area by
/// nature (length, angle, arrow, text, layer).
pub(crate) fn for_each_run(
    shape: &Shape,
    width: u32,
    height: u32,
    mut run: impl FnMut(u32, Range<u32>),
) -> bool {
    match shape {
        Shape::Rect { a, b } => {
            if a.is_finite() && b.is_finite() {
                let cols = clamp_range(a.x.min(b.x).ceil(), a.x.max(b.x).ceil(), width);
                for row in clamp_range(a.y.min(b.y).ceil(), a.y.max(b.y).ceil(), height) {
                    emit(row, cols.clone(), &mut run);
                }
            }
        }
        Shape::Oval { center, rx, ry } => ellipse(*center, *rx, *ry, width, height, run),
        Shape::ClosedPolygon(p) | Shape::OpenPolygon(p) | Shape::Pencil(p) => {
            polygon(p, width, height, run);
        }
        Shape::Point(p) => {
            if p.is_finite() {
                let (c, r) = ((p.x + 0.5).floor(), (p.y + 0.5).floor());
                for row in clamp_range(r, r + 1.0, height) {
                    emit(row, clamp_range(c, c + 1.0, width), &mut run);
                }
            }
        }
        Shape::Brush(m) => m.for_each_pixel(width, height, |c, r| run(r, c..c + 1)),
        Shape::Length { .. }
        | Shape::Angle { .. }
        | Shape::Cobb { .. }
        | Shape::Axis(_)
        | Shape::Perpendicular { .. }
        | Shape::Arrow { .. }
        | Shape::Text { .. }
        | Shape::Layer(_) => return false,
    }
    true
}

/// `start..end` limited to `0..limit`. Float to integer casts saturate.
fn clamp_range(start: f64, end: f64, limit: u32) -> Range<u32> {
    let end = (end as u32).min(limit);
    (start as u32).min(end)..end
}

fn emit(row: u32, cols: Range<u32>, run: &mut impl FnMut(u32, Range<u32>)) {
    if !cols.is_empty() {
        run(row, cols);
    }
}

pub(crate) fn ellipse(
    center: Point,
    rx: f64,
    ry: f64,
    width: u32,
    height: u32,
    mut run: impl FnMut(u32, Range<u32>),
) {
    let (rx, ry) = (rx.abs(), ry.abs());
    if !(center.is_finite() && rx.is_finite() && ry.is_finite() && rx > 0.0 && ry > 0.0) {
        return;
    }
    let rows = clamp_range(
        (center.y - ry).ceil(),
        (center.y + ry).floor() + 1.0,
        height,
    );
    for row in rows {
        let t = (f64::from(row) - center.y) / ry;
        let half = rx * (ON_ELLIPSE - t * t).max(0.0).sqrt();
        let cols = clamp_range(
            (center.x - half).ceil(),
            (center.x + half).floor() + 1.0,
            width,
        );
        emit(row, cols, &mut run);
    }
}

struct Edge {
    rows: Range<u32>,
    /// Upper end, and dx/dy. Ordering the ends makes an edge shared by two
    /// polygons cross each row at exactly the same x in both.
    top: Point,
    slope: f64,
}

fn polygon(points: &[Point], width: u32, height: u32, mut run: impl FnMut(u32, Range<u32>)) {
    if points.len() < 3 || !points.iter().all(Point::is_finite) {
        return;
    }
    let next = points.iter().cycle().skip(1);
    let mut edges: Vec<Edge> = points
        .iter()
        .zip(next)
        .filter_map(|(&a, &b)| {
            let (top, bottom) = if a.y <= b.y { (a, b) } else { (b, a) };
            let rows = clamp_range(top.y.ceil(), bottom.y.ceil(), height);
            let slope = (bottom.x - top.x) / (bottom.y - top.y);
            (!rows.is_empty()).then_some(Edge { rows, top, slope })
        })
        .collect();
    edges.sort_by_key(|e| e.rows.start);

    let (Some(first), Some(last)) = (
        edges.first().map(|e| e.rows.start),
        edges.iter().map(|e| e.rows.end).max(),
    ) else {
        return;
    };
    let mut waiting = edges.iter().peekable();
    let mut active: Vec<&Edge> = Vec::new();
    let mut xs: Vec<f64> = Vec::new();
    for row in first..last {
        active.retain(|e| e.rows.end > row);
        while let Some(e) = waiting.next_if(|e| e.rows.start <= row) {
            active.push(e);
        }
        xs.clear();
        xs.extend(
            active
                .iter()
                .map(|e| e.top.x + (f64::from(row) - e.top.y) * e.slope),
        );
        xs.sort_by(f64::total_cmp);
        for pair in xs.as_chunks::<2>().0 {
            emit(
                row,
                clamp_range(pair[0].ceil(), pair[1].ceil(), width),
                &mut run,
            );
        }
    }
}
