//! ROIs on the image: outlines, handles, brushes and the values beside them.

use super::images::Facts;
use super::places::{
    CHOSEN, IN_A_FRAME, Lines, MANY, Scene, Trace, Wanted, goes_through, points_of_each,
};
use super::settings::LETTERS;
use super::sheet::{Kept, Sheet};
use super::values::{self, Pixels};
use super::{Canvas, Label, Place, Rois, Settings, icons};
use crate::theme::{self, Symbol};
use crate::viewer::image_text;
use eframe::egui::epaint::{Mesh, QuadraticBezierShape, Vertex};
use eframe::egui::text::{LayoutJob, TextFormat};
use eframe::egui::{
    Align2, Color32, ColorImage, Context, Galley, Painter, Pos2, Rect, Shape as Line, Stroke,
    StrokeKind, TextureFilter, TextureHandle, TextureOptions, Ui, Vec2, pos2, vec2,
};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use viewer_render::memory::Reservation;
use viewer_roi::{Mask, Point, Roi, Shape, axes};
use viewer_roi_tools::{RoiId, Tool, View};

/// Columns and rows of a brush in one texture.
const PART: i32 = 256;
/// Of the texture of one part.
const PART_BYTES: u64 = (PART * PART * 4) as u64;
const HANDLE: f32 = 7.0;

/// A part of a brush on the graphics card.
struct Part {
    pixels: Vec<u8>,
    texture: TextureHandle,
    /// egui makes the textures, so nobody else counts them.
    #[cfg_attr(not(test), expect(dead_code))]
    memory: Reservation,
}

/// What is kept between frames, so that only what changes is worked out again.
#[derive(Default)]
pub struct Drawings {
    /// `None` is the ROI that is being drawn.
    brushes: HashMap<Option<RoiId>, HashMap<(i32, i32), Part>>,
    /// The brushes of the document that are on the graphics card as they are.
    loaded: HashMap<RoiId, Arc<Roi>>,
    blocks: HashMap<RoiId, (Arc<Roi>, Blocks)>,
    /// Points on the edges of brushes.
    edges: HashMap<RoiId, (Arc<Roi>, Arc<Vec<Point>>)>,
    outlines: HashMap<RoiId, Outline>,
    drawn: HashSet<Option<RoiId>>,
}

struct Outline {
    of: Arc<Roi>,
    /// What a pixel is on the screen, when the outline is only as exact as is seen there.
    scale: Option<[f64; 2]>,
    paths: Arc<Vec<Path>>,
}

/// Left, top, right and bottom of pixels in a brush. The last two are not in it.
type Block = [i32; 4];
/// None when there would be too many of them.
type Blocks = Option<Arc<Vec<Block>>>;

/// Points that are joined by lines.
pub(super) struct Path {
    pub points: Vec<Point>,
    pub closed: bool,
}

impl Drawings {
    /// ROIs that were drawn in the last frame.
    #[cfg(test)]
    pub fn count(&self) -> usize {
        let small = self.blocks.values().filter(|b| b.1.is_some()).count();
        let drawn = |o: &&Outline| !o.paths.is_empty();
        small + self.outlines.values().filter(drawn).count()
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// Points on the edge of the painted pixels.
    fn edge(&mut self, id: Option<RoiId>, roi: &Arc<Roi>, mask: &Mask) -> Arc<Vec<Point>> {
        let Some(id) = id else {
            return Arc::new(edge_of(mask));
        };
        self.drawn.insert(Some(id));
        match self.edges.get(&id) {
            Some((of, edge)) if Arc::ptr_eq(of, roi) => Arc::clone(edge),
            _ => {
                let edge = Arc::new(edge_of(mask));
                self.edges.insert(id, (Arc::clone(roi), Arc::clone(&edge)));
                edge
            }
        }
    }

    /// After a frame: what was not shown gives its memory back.
    pub fn end_frame(&mut self) {
        let drawn = std::mem::take(&mut self.drawn);
        self.brushes.retain(|id, _| drawn.contains(id));
        self.loaded.retain(|id, _| drawn.contains(&Some(*id)));
        self.blocks.retain(|id, _| drawn.contains(&Some(*id)));
        self.edges.retain(|id, _| drawn.contains(&Some(*id)));
        self.outlines.retain(|id, _| drawn.contains(&Some(*id)));
    }

    /// The pixels of a small brush. None when it has too many parts, and needs a texture.
    fn blocks(&mut self, id: RoiId, roi: &Arc<Roi>, mask: &Mask) -> Blocks {
        self.drawn.insert(Some(id));
        match self.blocks.get(&id) {
            Some((of, blocks)) if Arc::ptr_eq(of, roi) => blocks.clone(),
            _ => {
                let blocks = blocks(mask).map(Arc::new);
                self.blocks.insert(id, (Arc::clone(roi), blocks.clone()));
                blocks
            }
        }
    }

    /// As [`Self::load`], but one of the document is only looked at when it is another.
    fn load_stored(&mut self, ctx: &Context, id: RoiId, roi: &Arc<Roi>, mask: &Mask) -> bool {
        if self.loaded.get(&id).is_some_and(|of| Arc::ptr_eq(of, roi)) {
            self.drawn.insert(Some(id));
            return true;
        }
        let done = self.load(ctx, Some(id), mask);
        if done {
            self.loaded.insert(id, Arc::clone(roi));
        } else {
            self.loaded.remove(&id);
        }
        done
    }

    /// False when there is no room for it on the graphics card. Nothing is kept of it then.
    fn load(&mut self, ctx: &Context, id: Option<RoiId>, mask: &Mask) -> bool {
        self.drawn.insert(id);
        let parts = self.brushes.entry(id).or_default();
        let new = split(mask, |at| parts.get(&at).map(|p| &p.pixels[..]));
        parts.retain(|at, _| new.iter().any(|n| n.0 == *at));
        // For all of it at once, or a part of a brush would look like the whole.
        let missing = new.iter().filter(|n| !parts.contains_key(&n.0)).count();
        let room = (0..missing).map(|_| Reservation::new("a brush ROI", PART_BYTES));
        let Ok(mut room) = room.collect::<Result<Vec<_>, _>>() else {
            self.brushes.remove(&id);
            return false;
        };
        for (at, pixels) in new {
            let Some(pixels) = pixels else {
                continue;
            };
            let side = PART as usize;
            let white = |v: &u8| {
                if *v == 0 {
                    Color32::TRANSPARENT
                } else {
                    Color32::WHITE
                }
            };
            let image = ColorImage::new([side, side], pixels.iter().map(white).collect());
            let options = TextureOptions {
                magnification: TextureFilter::Nearest,
                minification: TextureFilter::Linear,
                ..TextureOptions::NEAREST
            };
            match parts.get_mut(&at) {
                Some(part) => {
                    part.texture.set(image, options);
                    part.pixels = pixels;
                }
                None => {
                    let Some(memory) = room.pop() else {
                        continue;
                    };
                    let part = Part {
                        pixels,
                        texture: ctx.load_texture("roi-brush", image, options),
                        memory,
                    };
                    parts.insert(at, part);
                }
            }
        }
        true
    }

    fn outline(
        &mut self,
        id: Option<RoiId>,
        roi: &Arc<Roi>,
        scale: Option<[f64; 2]>,
    ) -> Arc<Vec<Path>> {
        self.drawn.insert(id);
        let make = || {
            let mut paths = paths(roi);
            if let Some(scale) = scale {
                for path in &mut paths {
                    path.points = as_seen(&path.points, scale);
                }
            }
            Arc::new(paths)
        };
        let Some(id) = id else {
            return make();
        };
        match self.outlines.get(&id) {
            Some(o) if Arc::ptr_eq(&o.of, roi) && o.scale == scale => Arc::clone(&o.paths),
            _ => {
                let paths = make();
                let kept = Outline {
                    of: Arc::clone(roi),
                    scale,
                    paths: Arc::clone(&paths),
                };
                self.outlines.insert(id, kept);
                paths
            }
        }
    }
}

/// Without the points that change nothing that can be seen: less than half a point of the screen.
pub(super) fn as_seen(points: &[Point], [x, y]: [f64; 2]) -> Vec<Point> {
    const OFF: f64 = 0.4;
    /// Longer pieces are not looked for, so that the work stays small.
    const SKIPPED: usize = 32;
    let to = |p: Point, q: Point| [(q.x - p.x) * x, (q.y - p.y) * y];
    let is_near = |from: Point, end: Point, p: &Point| {
        let ([ex, ey], [px, py]) = (to(from, end), to(from, *p));
        let length = ex * ex + ey * ey;
        let along = if length > 0.0 {
            ((px * ex + py * ey) / length).clamp(0.0, 1.0)
        } else {
            0.0
        };
        (px - along * ex).hypot(py - along * ey) <= OFF
    };
    let Some((first, last)) = points.first().zip(points.last()) else {
        return Vec::new();
    };
    let mut out = vec![*first];
    let mut from = 0;
    for i in 1..points.len() {
        // Everything between the last point that stays and this one.
        let between = &points[from + 1..i];
        let whole =
            between.len() > SKIPPED || !between.iter().all(|p| is_near(points[from], points[i], p));
        if whole {
            out.push(points[i - 1]);
            from = i - 1;
        }
    }
    if points.len() > 1 {
        out.push(*last);
    }
    out
}

/// Rows of pixels that are next to each other, with the same ones below them in one block.
fn blocks(mask: &Mask) -> Option<Vec<Block>> {
    /// More are drawn faster as a texture.
    const MOST: usize = 128;
    let (x, y, w, _) = mask.bounds();
    let mut done: Vec<Block> = Vec::new();
    // Those that end at the row before.
    let mut above: Vec<Block> = Vec::new();
    for (row, top) in mask.data().chunks(w.max(1) as usize).zip(y..) {
        let mut here = Vec::new();
        let mut at = x;
        for run in row.chunk_by(|a, b| (*a != 0) == (*b != 0)) {
            let end = at + run.len() as i32;
            if run[0] != 0 {
                let same = above.iter().position(|b| b[0] == at && b[2] == end);
                let begin = same.map_or(top, |i| above.swap_remove(i)[1]);
                here.push([at, begin, end, top + 1]);
            }
            at = end;
        }
        done.append(&mut above);
        above = here;
        if done.len() + above.len() > MOST {
            return None;
        }
    }
    done.append(&mut above);
    Some(done)
}

/// Column and row of a part in the grid, and its pixels where they are new.
type Split = ((i32, i32), Option<Vec<u8>>);

/// Parts of a mask that are not empty. They lie on a fixed grid of the image, so that a stroke
/// changes few of them. Without the pixels where they are the same as those of `known`.
fn split<'a>(mask: &Mask, known: impl Fn((i32, i32)) -> Option<&'a [u8]>) -> Vec<Split> {
    let (x, y, w, h) = mask.bounds();
    if w == 0 || h == 0 {
        return Vec::new();
    }
    let (right, bottom) = (x + w as i32, y + h as i32);
    let mut out = Vec::new();
    for py in y.div_euclid(PART)..=(bottom - 1).div_euclid(PART) {
        for px in x.div_euclid(PART)..=(right - 1).div_euclid(PART) {
            let (left, top) = (px * PART, py * PART);
            let (from, to) = (left.max(x), (left + PART).min(right));
            if known((px, py)).is_some_and(|known| is_part(mask, [px, py], known)) {
                out.push(((px, py), None));
                continue;
            }
            let mut pixels = vec![0; (PART * PART) as usize];
            let mut any = false;
            for row in top.max(y)..(top + PART).min(bottom) {
                let source = (row - y) as usize * w as usize;
                let source = &mask.data()[source..][(from - x) as usize..(to - x) as usize];
                any |= source.iter().any(|v| *v != 0);
                let target = ((row - top) * PART + from - left) as usize;
                pixels[target..][..source.len()].copy_from_slice(source);
            }
            if any {
                out.push(((px, py), Some(pixels)));
            }
        }
    }
    out
}

/// Whether a part of the mask has these pixels. Parts that are kept are never empty.
fn is_part(mask: &Mask, [px, py]: [i32; 2], known: &[u8]) -> bool {
    let (x, y, w, h) = mask.bounds();
    let (left, top) = (px * PART, py * PART);
    let (from, to) = (left.max(x), (left + PART).min(x + w as i32));
    let empty = |pixels: &[u8]| pixels.iter().all(|v| *v == 0);
    known
        .as_chunks::<{ PART as usize }>()
        .0
        .iter()
        .zip(top..)
        .all(|(line, row)| {
            if row < y || row >= y + h as i32 {
                return empty(line);
            }
            let source = (row - y) as usize * w as usize;
            let source = &mask.data()[source..][(from - x) as usize..(to - x) as usize];
            let (before, rest) = line.split_at((from - left) as usize);
            let (inside, after) = rest.split_at(source.len());
            inside == source && empty(before) && empty(after)
        })
}

pub(super) fn paths(roi: &Roi) -> Vec<Path> {
    let open = |points: Vec<Point>| Path {
        points,
        closed: false,
    };
    let closed = |points: Vec<Point>| Path {
        points,
        closed: true,
    };
    match &*roi.outline() {
        Shape::Length { a, b } => vec![open(vec![*a, *b])],
        Shape::Arrow { head, tail } => vec![open(vec![*tail, *head])],
        Shape::Angle { a, vertex, b } => vec![open(vec![*a, *vertex, *b])],
        Shape::Cobb { first, second } => vec![open(first.to_vec()), open(second.to_vec())],
        Shape::Axis(p) => {
            let mut paths = vec![closed(p.to_vec())];
            paths.extend(axes(p).map(|axis| open(axis.to_vec())));
            paths
        }
        shape @ Shape::Perpendicular { .. } => {
            let lines = shape.segments().into_iter();
            lines.map(|line| open(line.to_vec())).collect()
        }
        shape @ (Shape::Rect { .. } | Shape::Oval { .. }) => {
            vec![closed(shape.segments().iter().map(|s| s[0]).collect())]
        }
        Shape::ClosedPolygon(p) | Shape::Pencil(p) => vec![closed(p.clone())],
        Shape::OpenPolygon(p) => vec![open(p.clone())],
        Shape::Layer(layer) => vec![closed(layer.corners.to_vec())],
        Shape::Point(_) | Shape::Text { .. } | Shape::Brush(_) => Vec::new(),
    }
}

/// What is written at the lines of an ROI, so that each value beside it has its line.
pub(super) fn letters(shape: &Shape) -> Vec<(Point, &'static str)> {
    match shape {
        Shape::Axis(p) => {
            let [first, second] = axes(p);
            vec![(first[0], "1"), (second[0], "2")]
        }
        Shape::Perpendicular { line, ends, .. } => {
            vec![(line[1], "A"), (ends[0], "B"), (ends[1], "C")]
        }
        _ => Vec::new(),
    }
}

pub(super) fn color_of(roi: &Roi) -> Color32 {
    let [r, g, b] = roi.color.map(|c| (c.clamp(0.0, 1.0) * 255.0).round() as u8);
    Color32::from_rgb(r, g, b)
}

/// The colour of an ROI for its values and the edge round them, so that nobody reads them for
/// another ROI. Dark colours, such as pure blue, become lighter until letters can be read on the
/// dark ground of the card, also where a white image shines through that.
pub(super) fn color_of_values(roi: &Roi) -> Color32 {
    /// Relative luminance with a contrast of 4.5 (WCAG) on glass over white.
    const LEAST: f32 = 0.35;
    let color = eframe::egui::Rgba::from(color_of(roi));
    let light = 0.2126 * color.r() + 0.7152 * color.g() + 0.0722 * color.b();
    let white = ((LEAST - light) / (1.0 - light)).max(0.0);
    let [r, g, b] = [color.r(), color.g(), color.b()].map(|v| v + (1.0 - v) * white);
    eframe::egui::Rgba::from_rgb(r, g, b).into()
}

/// With more ROIs than this on an image, their lines are one picture.
const PLAIN: usize = 1000;

/// Draws lines with a dark edge, so that they are seen on white as well.
pub(super) struct Pen<'a> {
    pub painter: &'a Painter,
    /// All lines of an image with very many ROIs.
    sheet: Option<Sheet>,
    /// Where it has drawn, for the values that are written beside the ROIs.
    lines: Option<Lines>,
    /// The outline of one ROI, in this part of the screen.
    trace: Option<(Rect, Trace)>,
}

impl<'a> Pen<'a> {
    fn new(painter: &'a Painter, rois: usize) -> Self {
        let place = painter.clip_rect();
        let sheet = (rois > PLAIN).then(|| Sheet::new(painter.ctx(), place));
        let sheet = sheet.flatten();
        Pen {
            painter,
            sheet,
            lines: None,
            trace: None,
        }
    }

    /// Notes what belongs to the outline of the ROI.
    fn follow(&mut self, points: &[Pos2], closed: bool) {
        if let Some((room, trace)) = &mut self.trace {
            let last = closed.then(|| Some([*points.last()?, *points.first()?]));
            let pieces = points.windows(2).map(|w| [w[0], w[1]]);
            for [a, b] in pieces.chain(last.flatten()) {
                trace.line(*room, a, b);
            }
        }
    }

    /// Something that is not a line, and is not to be covered either.
    fn mark(&mut self, place: Rect) {
        let corners = [
            place.left_top(),
            place.right_top(),
            place.right_bottom(),
            place.left_bottom(),
        ];
        self.follow(&corners, true);
        if let Some(lines) = &mut self.lines {
            let mut y = place.top();
            while y < place.bottom() {
                lines.line(pos2(place.left(), y), pos2(place.right(), y));
                y += 4.0;
            }
        }
    }

    pub fn stroke(&mut self, points: Vec<Pos2>, closed: bool, width: f32, color: Color32) {
        let edge = Color32::from_black_alpha(color.a() / 2);
        if let Some(lines) = &mut self.lines {
            let last = closed.then(|| Some([*points.last()?, *points.first()?]));
            let pieces = points.windows(2).map(|w| [w[0], w[1]]);
            for [a, b] in pieces.chain(last.flatten()) {
                lines.line(a, b);
            }
        }
        self.follow(&points, closed);
        if let Some(sheet) = &mut self.sheet {
            let clip = self.painter.clip_rect().expand(width + 1.5);
            if !Rect::from_points(&points).intersects(clip) {
                return;
            }
            let last = closed.then(|| Some([*points.last()?, *points.first()?]));
            let pieces = points.windows(2).map(|w| [w[0], w[1]]);
            let pieces = pieces.chain(last.flatten());
            for (width, color) in [(width + 1.5, edge), (width, color)] {
                pieces
                    .clone()
                    .for_each(|ends| sheet.line(ends, width, color));
            }
            return;
        }
        let line = |points, stroke| {
            if closed {
                Line::closed_line(points, stroke)
            } else {
                Line::line(points, stroke)
            }
        };
        let points_again = points.clone();
        self.painter
            .add(line(points_again, Stroke::new(width + 1.5, edge)));
        self.painter.add(line(points, Stroke::new(width, color)));
    }

    /// A ring with a dot in it.
    pub fn point(&mut self, at: Pos2, r: f32, width: f32, color: Color32) {
        if self.sheet.is_some() {
            let corner = |i: u8| at + r * Vec2::angled(f32::from(i) * std::f32::consts::FRAC_PI_4);
            self.stroke((0..8).map(corner).collect(), true, width, color);
            self.stroke(vec![at, at], false, 3.0, color);
            return;
        }
        self.mark(Rect::from_center_size(at, Vec2::splat(2.0 * r)));
        let edge = Stroke::new(width + 1.5, Color32::from_black_alpha(120));
        self.painter.circle_stroke(at, r, edge);
        self.painter.circle_stroke(at, r, Stroke::new(width, color));
        self.painter.circle_filled(at, 1.5, color);
    }

    /// A point of a selected ROI.
    fn handle(&mut self, mesh: &mut Mesh, at: Rect, fill: Color32) {
        for (rect, color) in [(at.expand(1.0), Color32::BLACK), (at, fill)] {
            match &mut self.sheet {
                Some(sheet) => sheet.rect(rect, color),
                None => mesh.add_colored_rect(rect, color),
            }
        }
    }

    fn finish(self, kept: &mut Option<Kept>) {
        match self.sheet {
            Some(sheet) => sheet.show(self.painter, kept),
            None => *kept = None,
        }
    }
}

/// An ROI as it is now, also in the middle of a drag.
struct Now {
    id: Option<RoiId>,
    roi: Arc<Roi>,
    selected: bool,
    /// The document has another state of it.
    moving: bool,
}

impl Rois {
    /// Draws the ROIs of the images of one tile. [`Self::prepare`] comes before.
    pub fn paint(&mut self, ui: &Ui, tile: usize, mut canvases: Vec<Canvas>, settings: &Settings) {
        let shown = settings.shown || self.tool.is_some();
        let mut sheets = std::mem::take(&mut self.sheets);
        for (n, canvas) in canvases.iter_mut().enumerate().filter(|_| shown) {
            let painter = ui
                .painter()
                .with_clip_rect(canvas.rect.intersect(ui.clip_rect()));
            let document = &self.document;
            let shown = self.editor.shown(document, canvas.key).map(|s| {
                let stored = s.id.and_then(|id| document.get(id));
                let stored = stored.filter(|roi| std::ptr::eq(&***roi, s.roi));
                Now {
                    id: s.id,
                    roi: stored.map_or_else(|| Arc::new(s.roi.clone()), Arc::clone),
                    selected: s.selected,
                    moving: stored.is_none(),
                }
            });
            let shown: Vec<Now> = shown.collect();
            let many = shown.len() > MANY;
            let contours = match settings.contours {
                true => self.contours_on(canvas),
                false => 0,
            };
            let mut pen = Pen::new(&painter, shown.len() + contours);
            if contours > 0 {
                self.paint_contours(&mut pen, canvas, settings, true);
            }
            // Not the contours: there can be so many that nothing else is left.
            pen.lines = (!many).then(|| Lines::new(room_of(canvas)));
            // Of very many only those that can have their values beside them.
            let under = many.then(|| self.under_pointer(ui, canvas)).flatten();
            let most = points_of_each(shown.len());
            let mut selected = 0;
            let mut outlines = Vec::with_capacity(shown.len());
            for now in &shown {
                selected += usize::from(now.selected);
                let is_first = now.id.is_none() || now.id == under;
                let traced = !many || is_first || now.selected && selected <= 2 * CHOSEN;
                pen.trace = traced.then(|| (canvas.rect, Trace::default()));
                self.outline(ui, &mut pen, canvas, now, many);
                let mut points = pen.trace.take().map_or_else(Vec::new, |t| t.1.points(most));
                if let Shape::Brush(mask) = &now.roi.shape
                    && traced
                {
                    let stored = now.id.filter(|_| !now.moving);
                    let edge = self.drawings.edge(stored, &now.roi, mask);
                    let edge = edge.iter().step_by(edge.len().div_ceil(2 * most).max(1));
                    let edge = edge.map(|p| canvas.to_screen(*p));
                    points = edge.filter(|p| canvas.rect.contains(*p)).collect();
                }
                outlines.push(Arc::new(points));
            }
            self.handles(&mut pen, canvas, &shown);
            let lines = pen.lines.take();
            let mut kept = sheets.remove(&(tile, n));
            pen.finish(&mut kept);
            if let Some(kept) = kept {
                self.sheets_now.insert((tile, n), kept);
            }
            let preview = self.growing.as_ref().and_then(|g| g.preview(canvas.key));
            if let Some(roi) = preview.cloned()
                && let Shape::Brush(mask) = &roi.shape
            {
                let drawings = self.previews.entry(canvas.key).or_default();
                if drawings.load(ui.ctx(), None, mask) {
                    brush(drawings, &painter, canvas, None, theme::WARN);
                }
            }
            let mut painter = painter.clone();
            if self.faded {
                painter.set_opacity(0.25);
            }
            self.labels_of(
                ui,
                &painter,
                tile,
                canvas,
                (&shown, outlines),
                lines,
                settings,
            );
            painter.set_opacity(1.0);
            self.graph_mark(&painter, canvas);
            if let Some([a, b]) = self.editor.selection_frame(canvas.key) {
                let corners = [a, Point::new(b.x, a.y), b, Point::new(a.x, b.y)];
                let corners = corners.map(|p| canvas.to_screen(p)).to_vec();
                painter.add(Line::closed_line(corners, Stroke::new(1.0, theme::ACCENT)));
            }
        }
        self.sheets = sheets;
        self.pointer(ui, &canvases);
        let on = canvases.into_iter().map(|c| (tile, c));
        self.on_screen.extend(on);
    }

    /// The outlines again under the magnifying glass.
    pub fn paint_lens(&mut self, ui: &Ui, canvas: Canvas, settings: &Settings) {
        if !settings.shown {
            return;
        }
        let mut canvas = [canvas];
        self.prepare(&mut canvas);
        let [canvas] = &mut canvas;
        let painter = ui.painter().with_clip_rect(canvas.rect);
        let shown = self.document.rois(canvas.key);
        let shown = shown.map(|(id, roi)| Now {
            id: Some(id),
            roi: Arc::clone(roi),
            selected: false,
            moving: false,
        });
        let shown: Vec<Now> = shown.collect();
        // They are kept for another scale than those of the image.
        std::mem::swap(&mut self.drawings, &mut self.lens);
        let contours = match settings.contours {
            true => self.contours_on(canvas),
            false => 0,
        };
        let mut pen = Pen::new(&painter, shown.len() + contours);
        if contours > 0 {
            self.paint_contours(&mut pen, canvas, settings, false);
        }
        for now in &shown {
            self.outline(ui, &mut pen, canvas, now, shown.len() > MANY);
        }
        let place = (usize::MAX, 0);
        let mut kept = self.sheets.remove(&place);
        pen.finish(&mut kept);
        if let Some(kept) = kept {
            self.sheets_now.insert(place, kept);
        }
        std::mem::swap(&mut self.drawings, &mut self.lens);
    }

    fn outline(&mut self, ui: &Ui, pen: &mut Pen, canvas: &Canvas, now: &Now, many: bool) {
        let painter = pen.painter;
        let roi = &now.roi;
        // While it is dragged, the one in the document keeps its drawing.
        let color = color_of(roi).gamma_multiply(roi.opacity.clamp(0.0, 1.0));
        let width = roi.thickness.clamp(0.5, 20.0);
        let stored = now.id.filter(|_| !now.moving);
        // Of many, only what can be seen of them.
        // Zooming works them out again only now and then.
        let scale = many.then(|| canvas.scale().map(|s| s.log2().ceil().exp2()));
        // One that is only moved has the outline of before, at another place.
        let before = now.id.filter(|_| now.moving);
        let before = before.and_then(|id| {
            let before = self.document.get(id)?;
            Some((id, Arc::clone(before), shift(before, roi)?))
        });
        let (paths, by) = match before {
            Some((id, before, by)) => (self.drawings.outline(Some(id), &before, scale), by),
            None => (self.drawings.outline(stored, roi, scale), [0.0; 2]),
        };
        if let Shape::Layer(layer) = &roi.shape {
            // Below its frame.
            let opacity = roi.opacity.clamp(0.0, 1.0);
            self.layers.draw(painter, canvas, now.id, layer, opacity);
        }
        for path in paths.iter() {
            let to = |p: &Point| canvas.to_screen(Point::new(p.x + by[0], p.y + by[1]));
            let points = path.points.iter().map(to).collect();
            pen.stroke(points, path.closed, width, color);
        }
        match &roi.shape {
            Shape::Length { a, b } => {
                let [a, b] = [*a, *b].map(|p| canvas.to_screen(p));
                let across = (b - a).normalized().rot90() * (width + 4.0);
                for end in [a, b] {
                    pen.stroke(vec![end - across, end + across], false, width, color);
                }
            }
            Shape::Arrow { head, tail } => {
                let [head, tail] = [*head, *tail].map(|p| canvas.to_screen(p));
                let back = (tail - head).normalized() * (width * 3.0 + 8.0);
                let side = back.rot90() * 0.45;
                for end in [head + back + side, head + back - side] {
                    pen.stroke(vec![head, end], false, width, color);
                }
            }
            Shape::Cobb { first, second } => {
                let middle =
                    |l: &[Point; 2]| canvas.to_screen(l[0]).lerp(canvas.to_screen(l[1]), 0.5);
                let line = Stroke::new(1.0, color);
                let ends = [middle(first), middle(second)];
                pen.follow(&ends, false);
                painter.extend(Line::dashed_line(&ends, line, 4.0, 4.0));
            }
            Shape::Axis(p) => {
                // As far as in Horos, to compare them with other bones.
                const BEYOND: f32 = 125.0;
                let line = Stroke::new(1.0, color);
                for axis in axes(p) {
                    let [a, b] = axis.map(|p| canvas.to_screen(p));
                    let on = (b - a).normalized() * BEYOND;
                    pen.follow(&[a - on, a], false);
                    pen.follow(&[b, b + on], false);
                    painter.extend(Line::dashed_line(&[a, a - on], line, 6.0, 4.0));
                    painter.extend(Line::dashed_line(&[b, b + on], line, 6.0, 4.0));
                }
            }
            shape @ Shape::Perpendicular { line, .. } => {
                // One can stand beside the end of the line.
                let [a, b] = line.map(|p| canvas.to_screen(p));
                let stroke = Stroke::new(1.0, color);
                for foot in shape.feet().into_iter().flatten() {
                    let foot = canvas.to_screen(foot);
                    let along = (foot - a).dot(b - a) / (b - a).length_sq().max(1e-6);
                    let end = if along < 0.0 { a } else { b };
                    if !(0.0..=1.0).contains(&along) {
                        pen.follow(&[end, foot], false);
                        painter.extend(Line::dashed_line(&[end, foot], stroke, 4.0, 4.0));
                    }
                }
            }
            Shape::Point(p) => {
                let at = canvas.to_screen(*p);
                let r = width + 4.0;
                pen.point(at, r, width.min(4.0), color);
            }
            Shape::Text { at, text } => {
                let at = canvas.to_screen(*at);
                let size = 12.0 + width;
                for (i, line) in text.lines().enumerate() {
                    let at = at + vec2(0.0, i as f32 * size * 1.25);
                    pen.mark(image_text(painter, at, Align2::LEFT_TOP, line, size, color));
                }
            }
            Shape::Brush(mask) => {
                let small = match stored {
                    Some(id) => self.drawings.blocks(id, roi, mask),
                    None => blocks(mask).map(Arc::new),
                };
                if let Some(blocks) = small {
                    draw_blocks(painter, canvas, &blocks, color);
                } else if match stored {
                    Some(id) => self.drawings.load_stored(ui.ctx(), id, roi, mask),
                    None => self.drawings.load(ui.ctx(), now.id, mask),
                } {
                    brush(&self.drawings, painter, canvas, now.id, color);
                } else {
                    let (x, y, w, h) = mask.bounds();
                    let at = Point::new(
                        f64::from(x) + f64::from(w) / 2.0,
                        f64::from(y) + f64::from(h) / 2.0,
                    );
                    let text = "Not enough graphics memory to show this brush";
                    let at = canvas.to_screen(at);
                    image_text(painter, at, Align2::CENTER_CENTER, text, 12.0, theme::WARN);
                }
                if now.selected {
                    let (x, y, w, h) = mask.bounds();
                    let [l, t] = [x, y].map(|v| f64::from(v) - 0.5);
                    let [r, b] = [l + f64::from(w), t + f64::from(h)];
                    let corners = [(l, t), (r, t), (r, b), (l, b), (l, t)];
                    let corners = corners.map(|(x, y)| canvas.to_screen(Point::new(x, y)));
                    let line = Stroke::new(1.0, color);
                    if many {
                        // Thousands of dashed ones take too long.
                        pen.stroke(corners.to_vec(), false, 1.0, color);
                    } else {
                        painter.extend(Line::dashed_line(&corners, line, 4.0, 4.0));
                    }
                }
            }
            _ => {}
        }
        for (at, letter) in letters(&roi.shape) {
            let at = canvas.to_screen(at) + vec2(7.0, -5.0);
            pen.mark(image_text(
                painter,
                at,
                Align2::LEFT_BOTTOM,
                letter,
                13.0,
                color,
            ));
        }
    }

    /// Of the selected ones, in one mesh: there may be thousands.
    fn handles(&self, pen: &mut Pen, canvas: &Canvas, shown: &[Now]) {
        let painter = pen.painter;
        let active = self.editor.active_point(&self.document);
        let mut mesh = Mesh::default();
        for now in shown.iter().filter(|now| now.selected) {
            let mut last: Option<Pos2> = None;
            for (i, p) in now.roi.shape.handles().iter().enumerate() {
                let center = canvas.to_screen(*p);
                let handle = Rect::from_center_size(center, Vec2::splat(HANDLE));
                if !handle.intersects(painter.clip_rect()) {
                    continue;
                }
                let on = now.id.is_some_and(|id| active == Some((id, i)));
                // The line stays to be seen between them. All points can be taken.
                if !on && last.is_some_and(|l| l.distance(center) < 1.5 * HANDLE) {
                    continue;
                }
                last = Some(center);
                let fill = if on { theme::WARN } else { Color32::WHITE };
                pen.handle(&mut mesh, handle, fill);
            }
        }
        painter.add(mesh);
    }

    /// The values beside the ROIs of an image. Of many ROIs only those that the user looks at.
    #[allow(clippy::too_many_arguments)]
    fn labels_of(
        &mut self,
        ui: &Ui,
        painter: &Painter,
        tile: usize,
        canvas: &Canvas,
        (shown, outlines): (&[Now], Vec<Arc<Vec<Pos2>>>),
        lines: Option<Lines>,
        settings: &Settings,
    ) {
        let has_text = |now: &&Now| settings.values || !now.roi.name.is_empty();
        let mut all: Vec<&Now> = shown.iter().filter(has_text).collect();
        if settings.only_selected {
            let under = self.under_pointer(ui, canvas);
            all.retain(|now| now.selected || now.id.is_none() || now.id == under);
        }
        let chosen = if all.len() <= MANY && self.labels.len() + all.len() <= IN_A_FRAME {
            all
        } else {
            self.crowded.push((tile, canvas.place.clone(), all.len()));
            let under = self.under_pointer(ui, canvas);
            let is_first = |now: &&&Now| now.id.is_none() || now.id == under;
            let selected = all.iter().filter(|now| now.selected && !is_first(now));
            // What is drawn or pointed at now is never the one that is left out.
            let selected: Vec<&&Now> = selected.take(CHOSEN).collect();
            all.iter()
                .filter(is_first)
                .chain(selected)
                .copied()
                .collect()
        };
        let mut all_cards = |small: bool| -> Vec<Card> {
            let all = chosen.iter().filter_map(|now| {
                let mut card = self.card(painter, canvas, now, settings, small)?;
                card.wanted.own = shown.iter().position(|n| std::ptr::eq(n, *now));
                Some(card)
            });
            all.collect()
        };
        let mut cards = all_cards(false);
        // So many cards would hide the image, and leave no way for the lines between them.
        let area: f32 = cards
            .iter()
            .map(|c| c.wanted.size.x * c.wanted.size.y)
            .sum();
        if cards.len() > 1 && area > 0.35 * room_of(canvas).area() && cards[0].card {
            cards = all_cards(true);
        }
        let of = chosen.iter().map(|now| extent(&now.roi, canvas));
        let boxes = if shown.len() <= MANY {
            // Of the others the lines are enough: the box of a slanting one is nearly empty.
            let with_area = shown.iter().filter(|now| has_area(&now.roi.shape));
            with_area.map(|now| extent(&now.roi, canvas)).collect()
        } else {
            of.collect()
        };
        let scene = Scene {
            room: room_of(canvas),
            texts: canvas.texts.clone(),
            boxes,
            lines: lines.unwrap_or_else(|| Lines::new(room_of(canvas))),
            outlines,
            crowded: shown.len() > MANY,
            wanted: cards.iter().map(|c| c.wanted.clone()).collect(),
        };
        let places = self.places.of(tile, canvas.key, scene);
        // No line goes over the values of another ROI.
        let ties = self.places.ties(tile, canvas.key);
        for (i, (card, line)) in cards.iter().zip(ties).enumerate() {
            let others = places.iter().enumerate().filter(|(n, _)| *n != i);
            if let Some(line) = line {
                tie(painter, *line, others.map(|o| *o.1), card.color);
            }
        }
        let ties = ties.to_vec();
        for ((card, at), line) in cards.into_iter().zip(places).zip(ties) {
            card.draw(painter, at);
            self.labels.push(Label {
                tile,
                id: card.wanted.id,
                rect: at,
                base: card.wanted.base(),
                card: card.card,
                tie: line,
                lines: card.lines,
            });
        }
    }

    /// The part of the screen with the selected ROIs of the active image, or some of them.
    pub(super) fn selected_extent(&self) -> Option<Rect> {
        let canvas = self.active_canvas()?;
        let on = |id: &&RoiId| self.document.image_of(**id) == Some(canvas.key);
        let selected = self.editor.selection().iter().filter(on).take(CHOSEN);
        let all = selected.filter_map(|id| Some(extent(self.document.get(*id)?, canvas)));
        let all = all.filter(|of| of.is_finite());
        all.reduce(|a, b| a.union(b))
    }

    /// On the image of a tile, as it was drawn before.
    pub fn is_any_under_pointer(&self, ui: &Ui, tile: usize) -> bool {
        let own = |c: &&(usize, Canvas)| c.0 == tile;
        let mut own = self.on_screen.iter().filter(own);
        own.any(|c| self.under_pointer(ui, &c.1).is_some())
    }

    /// The ROI under the pointer, with or without a tool.
    fn under_pointer(&self, ui: &Ui, canvas: &Canvas) -> Option<RoiId> {
        let pos = ui.input(|i| i.pointer.hover_pos())?;
        let is_free = ui.ctx().layer_id_at(pos).is_none_or(|l| l == ui.layer_id());
        if !is_free || !canvas.rect.contains(pos) {
            return None;
        }
        let view = View {
            image: &self.images.facts(canvas.key)?.info,
            scale: canvas.scale(),
        };
        let hit = self
            .editor
            .hit(&self.document, view, canvas.to_image(pos))?;
        Some(hit.0)
    }

    /// Text for an ROI: never of an older outline than the one that is drawn.
    fn card(
        &mut self,
        painter: &Painter,
        canvas: &Canvas,
        now: &Now,
        settings: &Settings,
        small: bool,
    ) -> Option<Card> {
        let roi = &now.roi;
        let mut lines = Vec::new();
        if !roi.name.is_empty() {
            lines.push(roi.name.clone());
        }
        if settings.values {
            match (self.images.facts(canvas.key).cloned(), now.id) {
                (Some(facts), Some(id)) if !now.moving => {
                    lines.extend(self.text_of(id, roi, &facts, canvas));
                }
                (Some(facts), _) => lines.extend(live(roi, &facts)),
                (None, _) => lines.extend(match self.images.known(canvas.key) {
                    Some(super::images::Known::No(why)) => Some(format!("Not measured: {why}")),
                    _ => Some("Values: \u{2026}".into()),
                }),
            }
        }
        if lines.is_empty() {
            return None;
        }
        let of = extent(roi, canvas);
        if !of.is_finite() || !of.expand(40.0).intersects(canvas.rect) {
            return None;
        }
        let color = color_of_values(roi);
        let room = room_of(canvas);
        let card = !small && !self.plain && has_room_for_cards(room, &canvas.texts);
        let scale = settings.letters() / LETTERS;
        let galley = if card {
            let named = !roi.name.is_empty();
            let width = room.width() * 0.5;
            card_text(painter, &lines, named, color, width, scale)
        } else {
            let font = theme::font(theme::SMALL * scale);
            let width = room.width().max(80.0) - 12.0;
            painter.layout(lines.join("\n"), font, color, width)
        };
        let (margin, gap) = if card {
            (vec2(16.0, 9.0), 30.0)
        } else {
            (vec2(4.0, 2.0), 6.0)
        };
        let size = galley.size() + 2.0 * margin;
        let moved = now.id.and_then(|id| self.moved_labels.get(&id)).copied();
        Some(Card {
            wanted: Wanted {
                id: now.id,
                of,
                size,
                gap,
                moved,
                own: None,
                tied: card,
            },
            lines,
            galley,
            margin,
            color,
            card,
        })
    }

    /// The brush at its size, the picture of the tool, and what it refused.
    fn pointer(&mut self, ui: &Ui, canvases: &[Canvas]) {
        let (pos, now) = ui.input(|i| (i.pointer.hover_pos(), i.time));
        let painter = ui.painter();
        if let (Some(pos), Some(tool)) = (pos, self.tool)
            && let Some(canvas) = canvases.iter().find(|c| c.rect.contains(pos))
            && ui.ctx().layer_id_at(pos).is_none_or(|l| l == ui.layer_id())
        {
            let painter = painter.with_clip_rect(canvas.rect);
            match tool {
                Tool::Brush | Tool::Eraser => {
                    let r = self.brush_radius();
                    let middle = canvas.to_image(pos);
                    let points = (0..48).map(|i| {
                        let (s, c) = (f64::from(i) * std::f64::consts::TAU / 48.0).sin_cos();
                        canvas.to_screen(Point::new(middle.x + r * c, middle.y + r * s))
                    });
                    let color = if tool == Tool::Brush {
                        Color32::WHITE
                    } else {
                        theme::WARN
                    };
                    Pen::new(&painter, 1).stroke(points.collect(), true, 1.0, color);
                    painter.circle_filled(pos, 1.0, color);
                }
                Tool::Select | Tool::Text => {}
                Tool::Repulsor if self.repulsor_on(&painter, canvas) => {}
                _ => {
                    let at = pos + vec2(16.0, 16.0);
                    icons::ToolIcon(tool).draw(&painter, at + vec2(1.0, 1.0), Color32::BLACK);
                    icons::ToolIcon(tool).draw(&painter, at, Color32::WHITE);
                }
            }
        }
        let here = |s: &super::input::Said| canvases.iter().any(|c| c.rect.contains(s.at));
        let Some(said) = self.message.as_ref().filter(|s| here(s)) else {
            return;
        };
        if now > said.until {
            self.message = None;
            return;
        }
        let left = std::time::Duration::from_secs_f64((said.until - now).max(0.05));
        ui.ctx().request_repaint_after(left);
        let font = theme::font(theme::BODY);
        let galley = painter.layout(said.text.clone(), font, theme::WARN, 320.0);
        let size = galley.size() + vec2(12.0, 8.0);
        let room = ui.max_rect().shrink(4.0);
        let at = said.at + vec2(14.0, -size.y - 6.0);
        let x = at.x.min(room.right() - size.x).max(room.left());
        let at = Rect::from_min_size(pos2(x, at.y.max(room.top())), size);
        let mut taken: Vec<Rect> = self.labels.iter().map(|l| l.rect).collect();
        taken.extend(crate::viewer::places_taken(ui.ctx()));
        let at = super::places::beside(at, room, &taken);
        self.said_at = Some(at);
        painter.rect_filled(at, theme::RADIUS, Color32::from_black_alpha(250));
        painter.galley(at.min + vec2(6.0, 4.0), galley, theme::WARN);
    }

    /// The images whose ROIs are too many to show the values of all, with their number.
    pub fn crowded_before(&self, tile: usize) -> Vec<(Place, usize)> {
        let here = self.crowded_before.iter().filter(|c| c.0 == tile);
        here.map(|(_, place, rois)| (place.clone(), *rois))
            .collect()
    }

    /// The study is behind another tab.
    pub fn hide(&mut self) {
        self.drawings.clear();
        self.lens.clear();
        self.layers.clear();
        self.labels.clear();
        self.on_screen.clear();
    }

    /// Before the tiles are drawn.
    pub fn begin_paint(&mut self) {
        let unit = crate::length::unit();
        if std::mem::replace(&mut self.unit, unit) != unit {
            self.texts.clear();
            self.slabs.clear();
        }
        self.labels.clear();
        self.on_screen.clear();
        // Those that were not drawn in this frame are given back.
        self.sheets = std::mem::take(&mut self.sheets_now);
        self.crowded_before = std::mem::take(&mut self.crowded);
    }

    /// After all of them.
    pub fn end_paint(&mut self, ctx: &Context) {
        self.drawings.end_frame();
        self.lens.end_frame();
        self.contours.end_frame();
        self.layers.end_frame();
        // The note about values that are left out is written before the ROIs.
        if self.places.end_frame() || self.crowded != self.crowded_before {
            ctx.request_repaint();
        }
    }
}

impl Rois {
    /// The circle of the repulsor while it pushes.
    fn repulsor_on(&self, painter: &Painter, canvas: &Canvas) -> bool {
        let facts = self.images.facts(canvas.key);
        let Some((at, [rx, ry])) = facts.and_then(|f| self.editor.repulsor(&f.info)) else {
            return false;
        };
        let points = (0..48).map(|i| {
            let (s, c) = (f64::from(i) * std::f64::consts::TAU / 48.0).sin_cos();
            canvas.to_screen(Point::new(at.x + rx * c, at.y + ry * s))
        });
        Pen::new(painter, 1).stroke(points.collect(), true, 1.5, theme::WARN);
        true
    }
}

/// The values of an ROI, before they have a place.
struct Card {
    wanted: Wanted,
    lines: Vec<String>,
    galley: Arc<Galley>,
    margin: Vec2,
    color: Color32,
    /// In the look of the panels, or a small box.
    card: bool,
}

impl Card {
    fn draw(&self, painter: &Painter, at: Rect) {
        if self.card {
            let ground = crate::look::shape(painter.ctx(), at, 16.0);
            painter.add(ground);
            // As dark as the edge of the lines, for light images.
            let dark = Stroke::new(1.0, Color32::from_black_alpha(150));
            painter.rect_stroke(at, 16.0, dark, StrokeKind::Outside);
            let edge = Stroke::new(1.5, self.color);
            painter.rect_stroke(at, 16.0, edge, StrokeKind::Inside);
        } else {
            painter.rect_filled(at, theme::RADIUS, Color32::from_black_alpha(215));
            // Beside the image all is black, and the box would not be seen.
            let edge = Stroke::new(1.0, self.color);
            painter.rect_stroke(at, theme::RADIUS, edge, StrokeKind::Inside);
        }
        let galley = Arc::clone(&self.galley);
        painter.galley(at.min + self.margin, galley, self.color);
    }
}

/// The first value large, in the colour of the ROI, and all the rest small.
fn card_text(
    painter: &Painter,
    lines: &[String],
    named: bool,
    color: Color32,
    width: f32,
    scale: f32,
) -> Arc<Galley> {
    use crate::look::{BODY, DIM, INK, Weight, text};
    let mut job = LayoutJob::default();
    job.wrap.max_width = width.max(120.0);
    let mut put = |words: &str, size: f32, weight: Weight, ink: Color32| {
        job.append(
            words,
            0.0,
            TextFormat::simple(text(size * scale, weight), ink),
        );
    };
    // The name can end with a number as well.
    let name = usize::from(named);
    let large = lines.iter().skip(name).position(|l| value_in(l).is_some());
    let large = large.map(|i| i + name);
    for (i, line) in lines.iter().enumerate() {
        if i > 0 {
            put("\n", BODY, Weight::Medium, INK);
        }
        match value_in(line).filter(|_| large == Some(i)) {
            Some((what, value)) => {
                put(&format!("{value}  "), 22.0, Weight::Bold, color);
                put(what, 14.0, Weight::Medium, DIM);
            }
            None => put(line, 13.0, Weight::Medium, INK),
        }
    }
    painter.layout_job(job)
}

/// Such as "Length" and "14.6 mm", and "Axis 1" and "30.0 mm".
fn value_in(line: &str) -> Option<(&str, &str)> {
    let is_number = |text: &str| text.starts_with(|c: char| c.is_ascii_digit());
    let mut ends = line
        .match_indices(' ')
        .map(|(i, _)| (&line[..i], &line[i + 1..]));
    let (what, value) = ends.find(|(_, rest)| {
        let next = rest
            .split_once(' ')
            .is_some_and(|(_, next)| is_number(next));
        is_number(rest) && !next
    })?;
    // The place of a point has two numbers.
    (line.starts_with(char::is_alphabetic) && what != "X").then_some((what, value))
}

/// From the outline of an ROI to its values. A little bent, so that nobody takes it for a line
/// that was measured, unless the bend would go through other values.
fn tie(
    painter: &Painter,
    [from, turn, to]: [Pos2; 3],
    others: impl Iterator<Item = Rect>,
    color: Color32,
) {
    let line = Stroke::new(1.5, color.gamma_multiply(0.8));
    let bent = turn + (to - from).rot90() * 0.18;
    let is_straight = turn.distance(from.lerp(to, 0.5)) < 0.5;
    let is_free = |at: Rect| !goes_through([from, bent, to], at);
    let mut others = others;
    if is_straight && others.all(is_free) {
        let points = [from, bent, to];
        let none = Color32::TRANSPARENT;
        painter.add(QuadraticBezierShape::from_points_stroke(
            points, false, none, line,
        ));
    } else {
        painter.add(Line::line(vec![from, turn, to], line));
    }
    // Which of two lines it belongs to.
    painter.circle_filled(from, 2.5, color);
}

/// Points on the edge of the painted pixels and some between them, of not too many rows and
/// columns.
fn edge_of(mask: &Mask) -> Vec<Point> {
    const EACH: usize = 100;
    const MOST: usize = 1000;
    let (x, y, w, h) = mask.bounds();
    let (wide, high) = (w as usize, h as usize);
    let data = mask.data();
    let at = |col: f64, row: f64| Point::new(f64::from(x) + col - 0.5, f64::from(y) + row - 0.5);
    let mut points = Vec::new();
    // Where it begins and ends, and every so often between that.
    let mut along = |length: usize, is_on: &dyn Fn(usize) -> bool, to: &dyn Fn(f64) -> Point| {
        let between = length.div_ceil(10).max(1);
        let mut before = false;
        for i in 0..=length {
            let on = i < length && is_on(i);
            if on != before || on && i % between == 0 {
                points.push(to(i as f64));
            }
            before = on;
        }
    };
    for row in (0..high).step_by(high.div_ceil(EACH).max(1)) {
        along(wide, &|col| data[row * wide + col] != 0, &|v| {
            at(v, row as f64 + 0.5)
        });
    }
    for col in (0..wide).step_by(wide.div_ceil(EACH).max(1)) {
        along(high, &|row| data[row * wide + col] != 0, &|v| {
            at(col as f64 + 0.5, v)
        });
    }
    let step = points.len().div_ceil(MOST).max(1);
    points.into_iter().step_by(step).collect()
}

fn brush(
    drawings: &Drawings,
    painter: &Painter,
    canvas: &Canvas,
    id: Option<RoiId>,
    color: Color32,
) {
    let Some(parts) = drawings.brushes.get(&id) else {
        return;
    };
    // The image must be seen through it, however opaque the ROI is.
    let color = color.gamma_multiply(0.5);
    for ((px, py), part) in parts {
        let mut mesh = Mesh::with_texture(part.texture.id());
        // Pixels reach half a pixel around their centre.
        let [left, top] = [*px, *py].map(|v| f64::from(v * PART) - 0.5);
        let side = f64::from(PART);
        for (u, v) in [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)] {
            mesh.vertices.push(Vertex {
                pos: canvas.to_screen(Point::new(left + u * side, top + v * side)),
                uv: pos2(u as f32, v as f32),
                color,
            });
        }
        mesh.add_triangle(0, 1, 2);
        mesh.add_triangle(0, 2, 3);
        painter.add(mesh);
    }
}

fn draw_blocks(painter: &Painter, canvas: &Canvas, blocks: &[Block], color: Color32) {
    // As in `brush`.
    let color = color.gamma_multiply(0.5);
    let mut mesh = Mesh::default();
    for [left, top, right, bottom] in blocks {
        let n = mesh.vertices.len() as u32;
        for (x, y) in [(left, top), (right, top), (right, bottom), (left, bottom)] {
            let at = Point::new(f64::from(*x) - 0.5, f64::from(*y) - 0.5);
            mesh.colored_vertex(canvas.to_screen(at), color);
        }
        mesh.add_triangle(n, n + 1, n + 2);
        mesh.add_triangle(n, n + 2, n + 3);
    }
    painter.add(mesh);
}

/// How far an ROI was moved, when nothing else of its outline has changed.
fn shift(before: &Roi, now: &Roi) -> Option<[f64; 2]> {
    let same = std::mem::discriminant(&before.shape) == std::mem::discriminant(&now.shape);
    if !same || before.smooth != now.smooth {
        return None;
    }
    let (from, to) = (before.shape.handles(), now.shape.handles());
    let (a, b) = (from.first()?, to.first()?);
    let by = [b.x - a.x, b.y - a.y];
    let is_moved = |(a, b): (&Point, &Point)| {
        (b.x - a.x - by[0]).abs() < 1e-6 && (b.y - a.y - by[1]).abs() < 1e-6
    };
    let all = from.len() == to.len() && from.iter().zip(&to).all(is_moved);
    all.then_some(by)
}

/// In a small image, or beside a control that takes much of it, a card would have no place but
/// over its own ROI or over a text. Then the values are in a small box.
fn has_room_for_cards(room: Rect, texts: &[Rect]) -> bool {
    let wide = texts.iter().map(|t| t.intersect(room));
    let wide = wide.filter(|t| t.is_positive() && t.width() > room.width() * 0.4);
    let free = room.height() - wide.map(|t| t.height()).sum::<f32>();
    room.width() >= 380.0 && free >= 320.0
}

/// Where the values can be.
fn room_of(canvas: &Canvas) -> Rect {
    canvas.room.intersect(canvas.rect).shrink(4.0)
}

/// Whether there is something inside its outline.
fn has_area(shape: &Shape) -> bool {
    matches!(
        shape,
        Shape::Rect { .. }
            | Shape::Oval { .. }
            | Shape::ClosedPolygon(_)
            | Shape::Pencil(_)
            | Shape::Brush(_)
            | Shape::Layer(_)
    )
}

/// The part of the screen that an ROI takes. Not finite when it has no points.
fn extent(roi: &Roi, canvas: &Canvas) -> Rect {
    let points = match &roi.shape {
        Shape::Brush(mask) => {
            let (x, y, w, h) = mask.bounds();
            let (right, bottom) = (x + w as i32, y + h as i32);
            let ends = [(x, y), (right, y), (x, bottom), (right, bottom)];
            ends.map(|(x, y)| Point::new(x.into(), y.into())).to_vec()
        }
        shape => shape.ends(),
    };
    let points: Vec<Pos2> = points.iter().map(|p| canvas.to_screen(*p)).collect();
    Rect::from_points(&points)
}

/// While the outline moves, only what is known at once.
fn live(roi: &Roi, facts: &Facts) -> Vec<String> {
    values::lines(roi, facts, Pixels::Coming)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_small_brush_is_drawn_in_blocks() {
        // An L: two columns by three rows, and four more pixels to the right of the last row.
        let row = |on: usize| (0..6).map(move |i| u8::from(i < on));
        let data = [2, 2, 6].into_iter().flat_map(row).collect();
        let mask = Mask::new(-1, 5, 6, 3, data).unwrap();
        let mut found = blocks(&mask).unwrap();
        found.sort();
        assert_eq!(found, [[-1, 5, 1, 7], [-1, 7, 5, 8]]);
        // The same pixels again, whatever the pattern.
        let data: Vec<u8> = (0..20 * 10_u32).map(|i| u8::from(i * i % 7 < 3)).collect();
        let mask = Mask::new(3, -4, 20, 10, data).unwrap();
        let found = blocks(&mask).unwrap();
        for (x, y) in (-6..8).flat_map(|y| (1..26).map(move |x| (x, y))) {
            let on = |b: &&Block| (b[0]..b[2]).contains(&x) && (b[1]..b[3]).contains(&y);
            let times = found.iter().filter(on).count();
            assert_eq!(times, usize::from(mask.contains(x.into(), y.into())));
        }
        // A pattern with too many parts.
        let data = (0..32 * 32_u32).map(|i| u8::from((i + i / 32) % 2 == 0));
        assert!(blocks(&Mask::new(0, 0, 32, 32, data.collect()).unwrap()).is_none());
    }

    #[test]
    fn the_value_of_a_line() {
        for (line, expected) in [
            ("Length 14.6 mm", Some(("Length", "14.6 mm"))),
            ("Axis 1 30.0 mm", Some(("Axis 1", "30.0 mm"))),
            ("Cobb angle 12.5\u{b0}", Some(("Cobb angle", "12.5\u{b0}"))),
            ("Values: \u{2026}", None),
            ("10 ROIs", None),
            ("X 110 Y 80", None),
            ("", None),
        ] {
            assert_eq!(value_in(line), expected, "{line}");
        }
    }

    #[test]
    fn a_control_over_the_image_leaves_no_room_for_cards() {
        let room = Rect::from_min_size(pos2(100.0, 50.0), vec2(700.0, 400.0));
        assert!(has_room_for_cards(room, &[]));
        // Texts in the corners.
        let corner = Rect::from_min_size(room.min, vec2(150.0, 60.0));
        assert!(has_room_for_cards(room, &[corner, corner]));
        let bar = Rect::from_min_max(pos2(300.0, 350.0), pos2(1200.0, 460.0));
        assert!(!has_room_for_cards(room, &[corner, bar]));
        // Over another image.
        assert!(has_room_for_cards(room, &[bar.translate(vec2(0.0, 200.0))]));
        // One of four in a small window.
        let quarter = Rect::from_min_size(room.min, vec2(680.0, 294.0));
        assert!(!has_room_for_cards(quarter, &[]));
    }

    #[test]
    fn values_have_the_colour_of_their_roi_and_can_be_read() {
        let of = |color: [f32; 3]| {
            let mut roi = Roi::new(Shape::Point(Point::new(0.0, 0.0)));
            roi.color = color;
            color_of_values(&roi)
        };
        // Light ones are the very same, as is each colour of new ROIs.
        assert_eq!(of([0.0, 1.0, 0.0]), Color32::from_rgb(0, 255, 0));
        let light = |c: Color32| {
            let c = eframe::egui::Rgba::from(c);
            0.2126 * c.r() + 0.7152 * c.g() + 0.0722 * c.b()
        };
        let glass = light(Color32::from_rgb(50, 54, 62));
        for color in [
            [0.0, 0.0, 0.0],
            [0.0, 0.0, 1.0],
            [0.5, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.3, 0.0, 0.4],
            [1.0, 1.0, 1.0],
        ] {
            let shown = of(color);
            let contrast = (light(shown) + 0.05) / (glass + 0.05);
            assert!(contrast > 4.4, "{color:?} {shown:?} {contrast}");
            // Still the same hue: the strongest part stays the strongest.
            let strongest = color.iter().copied().fold(0.0, f32::max);
            let parts = [shown.r(), shown.g(), shown.b()];
            for (part, was) in parts.iter().zip(color) {
                assert!(was < strongest || parts.iter().all(|p| p <= part));
            }
        }
        for n in 0..8 {
            let color = crate::roi::settings::color_in_turn(n);
            let same = color.map(|c| (c * 255.0).round() as u8);
            let shown = of(color);
            let off = [shown.r(), shown.g(), shown.b()];
            let off = off.iter().zip(same).map(|(a, b)| a.abs_diff(b)).max();
            assert!(off.unwrap() < 60, "{n}: {shown:?}");
        }
    }

    #[test]
    fn a_moved_outline_is_the_one_of_before_elsewhere() {
        for roi in crate::roi::store_tests::all_kinds() {
            let moved = |x, y| Roi {
                shape: roi.shape.translated(x, y),
                ..roi.clone()
            };
            let now = moved(3.5, -20.25);
            let Some([x, y]) = shift(&roi, &now) else {
                assert!(matches!(roi.shape, Shape::Brush(_) | Shape::Layer(_)));
                continue;
            };
            assert_eq!([x, y], [3.5, -20.25]);
            for (a, b) in paths(&roi).iter().zip(paths(&now)) {
                for (a, b) in a.points.iter().zip(b.points) {
                    let off = (b.x - a.x - x).hypot(b.y - a.y - y);
                    assert!(off < 1e-6, "{off}");
                }
            }
            // One point elsewhere, or another size.
            if roi.shape.handles().len() > 1 {
                let to = Point::new(500.0, 400.0);
                let shape = roi.shape.with_handle_moved(1, to).unwrap();
                let other = Roi {
                    shape,
                    ..roi.clone()
                };
                assert_eq!(shift(&roi, &other), None);
            }
        }
    }

    #[test]
    fn points_that_nobody_sees_are_left_out() {
        let circle = |n: u32| -> Vec<Point> {
            let at = |i| f64::from(i) * std::f64::consts::TAU / f64::from(n);
            (0..n)
                .map(|i| Point::new(100.0 + 10.0 * at(i).cos(), 10.0 * at(i).sin()))
                .collect()
        };
        let all = circle(1000);
        let seen = as_seen(&all, [2.0, 2.0]);
        assert!((8..40).contains(&seen.len()), "{}", seen.len());
        assert_eq!((seen[0], seen.last()), (all[0], all.last()));
        // By hand: the middle of each piece is not further from the circle than 0.4 points,
        // here 0.2 pixels, and a little for the points between.
        for w in seen.windows(2) {
            let middle = (w[0].x + w[1].x - 200.0) / 2.0;
            let off = 10.0 - middle.hypot((w[0].y + w[1].y) / 2.0);
            assert!((0.0..0.21).contains(&off), "{off}");
        }
        assert_eq!(as_seen(&all[..1], [1.0; 2]).len(), 1);
        assert_eq!(as_seen(&all[..2], [100.0; 2]).len(), 2);
        let corner = [(0.0, 0.0), (5.0, 0.0), (10.0, 0.0), (10.0, 5.0)];
        let corner = corner.map(|(x, y)| Point::new(x, y));
        assert_eq!(
            as_seen(&corner, [1.0; 2]),
            [corner[0], corner[2], corner[3]]
        );
    }

    #[test]
    fn a_brush_is_split_without_a_loss() {
        // Across a border of the parts, and partly outside the image.
        let (w, h) = (300_u32, 20_u32);
        let data: Vec<u8> = (0..w * h).map(|i| u8::from(i % 3 == 0)).collect();
        let mask = Mask::new(-10, 250, w, h, data).unwrap();
        let parts = split(&mask, |_| None);
        assert_eq!(parts.len(), 6);
        let mut count = 0;
        for ((px, py), pixels) in &parts {
            for (i, v) in pixels.as_ref().unwrap().iter().enumerate() {
                let (x, y) = (i as i32 % PART + px * PART, i as i32 / PART + py * PART);
                assert_eq!(*v != 0, mask.contains(x.into(), y.into()), "{x} {y}");
                count += usize::from(*v != 0);
            }
        }
        assert_eq!(count, mask.count());
        // Of a small change only the part with it, and nothing of one that is empty now.
        let known = |at| parts.iter().find(|p| p.0 == at)?.1.as_deref();
        let new = |mask: &Mask| -> Vec<bool> {
            let new = split(mask, known).into_iter();
            new.map(|(_, pixels)| pixels.is_some()).collect()
        };
        assert_eq!(new(&mask), [false; 6]);
        let other = |on: fn(usize) -> bool| {
            let data = mask.data().iter().zip(0..);
            let data = data.map(|(v, i)| u8::from(*v != 0 && on(i))).collect();
            Mask::new(-10, 250, w, h, data).unwrap()
        };
        // Column 90 of row 252.
        let changed = new(&other(|i| i != 2 * 300 + 99 + 1 && i != 2 * 300 + 99));
        assert_eq!(changed.iter().filter(|c| **c).count(), 1);
        // All above row 256.
        assert_eq!(new(&other(|i| i >= 6 * 300)), [false; 3]);

        // Every part counts in the budget, for as long as the brush is shown.
        let ctx = Context::default();
        let mut drawings = Drawings::default();
        let bytes = |d: &Drawings| -> Vec<u64> {
            let parts = d.brushes.values().flat_map(HashMap::values);
            parts.map(|p| p.memory.bytes()).collect()
        };
        for _ in 0..2 {
            assert!(drawings.load(&ctx, None, &mask));
            assert_eq!(bytes(&drawings), [PART_BYTES; 6]);
            drawings.end_frame();
        }
        let small = Mask::new(0, 0, 3, 3, vec![1; 9]).unwrap();
        assert!(drawings.load(&ctx, None, &small));
        assert_eq!(bytes(&drawings), [PART_BYTES]);
        drawings.end_frame();
        drawings.end_frame();
        assert!(bytes(&drawings).is_empty());
    }
}
