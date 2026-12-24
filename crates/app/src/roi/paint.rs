//! ROIs on the image: outlines, handles, brushes and the values beside them.

use super::images::Facts;
use super::values::{self, Pixels};
use super::{Canvas, Label, Rois, Settings, icons};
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
use viewer_roi::{Mask, Point, Roi, Shape};
use viewer_roi_tools::{RoiId, Tool};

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
    outlines: HashMap<RoiId, (Arc<Roi>, Arc<Vec<Path>>)>,
    drawn: HashSet<Option<RoiId>>,
}

/// Points that are joined by lines.
pub(super) struct Path {
    pub points: Vec<Point>,
    pub closed: bool,
}

impl Drawings {
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// After a frame: what was not shown gives its memory back.
    pub fn end_frame(&mut self) {
        let drawn = std::mem::take(&mut self.drawn);
        self.brushes.retain(|id, _| drawn.contains(id));
        self.outlines.retain(|id, _| drawn.contains(&Some(*id)));
    }

    /// False when there is no room for it on the graphics card. Nothing is kept of it then.
    fn load(&mut self, ctx: &Context, id: Option<RoiId>, mask: &Mask) -> bool {
        self.drawn.insert(id);
        let parts = self.brushes.entry(id).or_default();
        let new = split(mask);
        parts.retain(|at, _| new.iter().any(|n| n.0 == *at));
        // For all of it at once, or a part of a brush would look like the whole.
        let missing = new.iter().filter(|n| !parts.contains_key(&n.0)).count();
        let room = (0..missing).map(|_| Reservation::new("a brush ROI", PART_BYTES));
        let Ok(mut room) = room.collect::<Result<Vec<_>, _>>() else {
            self.brushes.remove(&id);
            return false;
        };
        for (at, pixels) in new {
            if parts.get(&at).is_some_and(|p| p.pixels == pixels) {
                continue;
            }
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

    fn outline(&mut self, id: Option<RoiId>, roi: &Arc<Roi>) -> Arc<Vec<Path>> {
        self.drawn.insert(id);
        let Some(id) = id else {
            return Arc::new(paths(roi));
        };
        match self.outlines.get(&id) {
            Some((of, paths)) if Arc::ptr_eq(of, roi) => Arc::clone(paths),
            _ => {
                let paths = Arc::new(paths(roi));
                self.outlines
                    .insert(id, (Arc::clone(roi), Arc::clone(&paths)));
                paths
            }
        }
    }
}

/// Parts of a mask that are not empty. They lie on a fixed grid of the image, so that a stroke
/// changes few of them.
fn split(mask: &Mask) -> Vec<((i32, i32), Vec<u8>)> {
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
                out.push(((px, py), pixels));
            }
        }
    }
    out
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
        shape @ (Shape::Rect { .. } | Shape::Oval { .. }) => {
            vec![closed(shape.segments().iter().map(|s| s[0]).collect())]
        }
        Shape::ClosedPolygon(p) | Shape::Pencil(p) => vec![closed(p.clone())],
        Shape::OpenPolygon(p) => vec![open(p.clone())],
        Shape::Point(_) | Shape::Text { .. } | Shape::Brush(_) => Vec::new(),
    }
}

pub(super) fn color_of(roi: &Roi) -> Color32 {
    let [r, g, b] = roi.color.map(|c| (c.clamp(0.0, 1.0) * 255.0).round() as u8);
    Color32::from_rgb(r, g, b)
}

/// A line with a dark edge, so that it is seen on white as well.
fn stroke(painter: &Painter, points: Vec<Pos2>, closed: bool, width: f32, color: Color32) {
    let line = |points, stroke| {
        if closed {
            Line::closed_line(points, stroke)
        } else {
            Line::line(points, stroke)
        }
    };
    let edge = Color32::from_black_alpha(color.a() / 2);
    painter.add(line(points.clone(), Stroke::new(width + 1.5, edge)));
    painter.add(line(points, Stroke::new(width, color)));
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
    pub fn paint(&mut self, ui: &Ui, tile: usize, canvases: Vec<Canvas>, settings: &Settings) {
        let shown = settings.shown || self.tool.is_some();
        for canvas in canvases.iter().filter(|_| shown) {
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
            for now in &shown {
                self.outline(ui, &painter, canvas, now);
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
            let boxes: Vec<Rect> = shown.iter().map(|now| extent(&now.roi, canvas)).collect();
            for now in &shown {
                let mut painter = painter.clone();
                if self.faded {
                    painter.set_opacity(0.25);
                }
                self.values(&painter, tile, canvas, now, settings, &boxes);
            }
            if let Some([a, b]) = self.editor.selection_frame(canvas.key) {
                let corners = [a, Point::new(b.x, a.y), b, Point::new(a.x, b.y)];
                let corners = corners.map(|p| canvas.to_screen(p)).to_vec();
                painter.add(Line::closed_line(corners, Stroke::new(1.0, theme::ACCENT)));
            }
        }
        self.pointer(ui, &canvases);
        let on = canvases.into_iter().map(|c| (tile, c));
        self.on_screen.extend(on);
    }

    fn outline(&mut self, ui: &Ui, painter: &Painter, canvas: &Canvas, now: &Now) {
        let roi = &now.roi;
        // While it is dragged, the one in the document keeps its drawing.
        let color = color_of(roi).gamma_multiply(roi.opacity.clamp(0.0, 1.0));
        let width = roi.thickness.clamp(0.5, 20.0);
        let paths = if now.moving {
            Arc::new(paths(roi))
        } else {
            self.drawings.outline(now.id, roi)
        };
        for path in paths.iter() {
            let points = path.points.iter().map(|p| canvas.to_screen(*p)).collect();
            stroke(painter, points, path.closed, width, color);
        }
        match &roi.shape {
            Shape::Length { a, b } => {
                let [a, b] = [*a, *b].map(|p| canvas.to_screen(p));
                let across = (b - a).normalized().rot90() * (width + 4.0);
                for end in [a, b] {
                    stroke(
                        painter,
                        vec![end - across, end + across],
                        false,
                        width,
                        color,
                    );
                }
            }
            Shape::Arrow { head, tail } => {
                let [head, tail] = [*head, *tail].map(|p| canvas.to_screen(p));
                let back = (tail - head).normalized() * (width * 3.0 + 8.0);
                let side = back.rot90() * 0.45;
                for end in [head + back + side, head + back - side] {
                    stroke(painter, vec![head, end], false, width, color);
                }
            }
            Shape::Cobb { first, second } => {
                let middle =
                    |l: &[Point; 2]| canvas.to_screen(l[0]).lerp(canvas.to_screen(l[1]), 0.5);
                let line = Stroke::new(1.0, color);
                let ends = [middle(first), middle(second)];
                painter.extend(Line::dashed_line(&ends, line, 4.0, 4.0));
            }
            Shape::Point(p) => {
                let at = canvas.to_screen(*p);
                let r = width + 4.0;
                painter.circle_stroke(
                    at,
                    r,
                    Stroke::new(width.min(4.0) + 1.5, Color32::from_black_alpha(120)),
                );
                painter.circle_stroke(at, r, Stroke::new(width.min(4.0), color));
                painter.circle_filled(at, 1.5, color);
            }
            Shape::Text { at, text } => {
                let at = canvas.to_screen(*at);
                let size = 12.0 + width;
                for (i, line) in text.lines().enumerate() {
                    let at = at + vec2(0.0, i as f32 * size * 1.25);
                    image_text(painter, at, Align2::LEFT_TOP, line, size, color);
                }
            }
            Shape::Brush(mask) => {
                if self.drawings.load(ui.ctx(), now.id, mask) {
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
                    painter.extend(Line::dashed_line(&corners, line, 4.0, 4.0));
                }
            }
            _ => {}
        }
        if now.selected {
            let active = self.editor.active_point(&self.document);
            for (i, p) in roi.shape.handles().iter().enumerate() {
                let size = Vec2::splat(HANDLE);
                let handle = Rect::from_center_size(canvas.to_screen(*p), size);
                let on = now.id.is_some_and(|id| active == Some((id, i)));
                let fill = if on { theme::WARN } else { Color32::WHITE };
                painter.rect_filled(handle, 1.0, fill);
                let edge = Stroke::new(1.0, Color32::BLACK);
                painter.rect_stroke(handle, 1.0, edge, StrokeKind::Outside);
            }
        }
    }

    /// Text for an ROI: never of an older outline than the one that is drawn.
    #[allow(clippy::too_many_arguments)]
    fn values(
        &mut self,
        painter: &Painter,
        tile: usize,
        canvas: &Canvas,
        now: &Now,
        settings: &Settings,
        boxes: &[Rect],
    ) {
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
            return;
        }
        let of = extent(roi, canvas);
        if !of.is_finite() || !of.expand(40.0).intersects(canvas.rect) {
            return;
        }
        let color = if roi.color.iter().sum::<f32>() < 0.6 {
            theme::ANNOTATION
        } else {
            color_of(roi)
        };
        let room = canvas.room.intersect(canvas.rect).shrink(4.0);
        // Small images have no room for cards.
        let card = !self.plain && room.width() >= 380.0 && room.height() >= 280.0;
        let galley = if card {
            card_text(painter, &lines, self.accent, room.width() * 0.5)
        } else {
            let font = theme::font(theme::SMALL);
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
        let base = of.right_bottom() + vec2(gap, 4.0);
        let inside = |at: Pos2| {
            let x = at.x.min(room.right() - size.x).max(room.left());
            let y = at.y.min(room.bottom() - size.y).max(room.top());
            Rect::from_min_size(pos2(x, y), size)
        };
        let at = if let Some(moved) = moved {
            inside(base + moved)
        } else {
            let places = [
                base,
                pos2(of.right() + gap, of.top()),
                pos2(of.left(), of.bottom() + gap),
                pos2(of.left(), of.top() - size.y - gap),
                pos2(of.left() - size.x - gap, of.top()),
                pos2(of.left() - size.x - gap, of.bottom() + 4.0),
                pos2(of.right() + gap, of.top() - size.y - 4.0),
            ];
            let covered = |at: Rect, other: Rect| {
                let common = at.intersect(other);
                common.width().max(0.0) * common.height().max(0.0)
            };
            // What is written on the image is never covered. Text over text cannot be read, text
            // over an ROI only hides it.
            const NEVER: f32 = 1e9;
            let cost = |at: Rect| {
                let others = self.labels.iter().filter(|l| l.tile == tile);
                let cards: f32 = others.map(|l| covered(at, l.rect)).sum();
                let rois: f32 = boxes.iter().map(|b| covered(at, *b)).sum();
                let texts = canvas.texts.iter().filter(|t| covered(at, **t) > 0.0);
                texts.count() as f32 * NEVER + cards * 100.0 + rois
            };
            // The first of the best.
            let best = |all: &mut dyn Iterator<Item = Pos2>, far: &dyn Fn(Rect) -> f32| {
                let all = all.map(&inside).map(|at| (at, cost(at) + far(at)));
                all.reduce(|a, b| if b.1 < a.1 { b } else { a })
            };
            let near = best(&mut places.into_iter(), &|_| 0.0);
            // Anywhere on the image, but not far, where all of these would cover a text.
            let full = near.is_none_or(|n| cost(n.0) >= NEVER);
            let steps = |from: f32, to: f32| {
                (0..=((to - from) / 16.0).max(0.0) as u16).map(move |i| from + f32::from(i) * 16.0)
            };
            let mut all = steps(room.top(), room.bottom() - size.y)
                .flat_map(|y| steps(room.left(), room.right() - size.x).map(move |x| pos2(x, y)));
            let far = |at: Rect| at.center().distance(of.center());
            let best = if full { best(&mut all, &far) } else { near };
            best.map_or(inside(base), |b| b.0)
        };
        if card || moved.is_some() {
            tie(painter, at, of, color);
        }
        if card {
            let ground = crate::look::shape(painter.ctx(), at, 16.0);
            painter.add(ground);
        } else {
            painter.rect_filled(at, theme::RADIUS, Color32::from_black_alpha(150));
            // Beside the image all is black, and the box would not be seen.
            let edge = Stroke::new(1.0, theme::DIM.gamma_multiply(0.6));
            painter.rect_stroke(at, theme::RADIUS, edge, StrokeKind::Inside);
        }
        painter.galley(at.min + margin, galley, color);
        self.labels.push(Label {
            tile,
            id: now.id,
            rect: at,
            base,
            lines,
        });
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
                    stroke(&painter, points.collect(), true, 1.0, color);
                    painter.circle_filled(pos, 1.0, color);
                }
                Tool::Select | Tool::Text => {}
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
        painter.rect_filled(at, theme::RADIUS, Color32::from_black_alpha(220));
        painter.galley(at.min + vec2(6.0, 4.0), galley, theme::WARN);
    }

    /// The study is behind another tab.
    pub fn hide(&mut self) {
        self.drawings.clear();
        self.labels.clear();
        self.on_screen.clear();
    }

    /// Before the tiles are drawn.
    pub fn begin_paint(&mut self) {
        self.labels.clear();
        self.on_screen.clear();
    }

    /// After all of them.
    pub fn end_paint(&mut self) {
        self.drawings.end_frame();
    }
}

/// The first value large, in the colour of the study, and all the rest small.
fn card_text(painter: &Painter, lines: &[String], accent: Color32, width: f32) -> Arc<Galley> {
    use crate::look::{BODY, DIM, INK, Weight, text};
    let mut job = LayoutJob::default();
    job.wrap.max_width = width.max(120.0);
    let mut put = |words: &str, size: f32, weight: Weight, color: Color32| {
        job.append(words, 0.0, TextFormat::simple(text(size, weight), color));
    };
    // Such as "Length 14.6 mm", but not a name with a number.
    let is_value = |l: &String| {
        let first = l.split(' ').nth(1).and_then(|w| w.chars().next());
        l.starts_with(char::is_alphabetic) && first.is_some_and(|c| c.is_ascii_digit())
    };
    let large = lines.iter().position(is_value);
    for (i, line) in lines.iter().enumerate() {
        if i > 0 {
            put("\n", BODY, Weight::Medium, INK);
        }
        match line.split_once(' ').filter(|_| large == Some(i)) {
            Some((what, value)) => {
                put(&format!("{value}  "), 22.0, Weight::Bold, accent);
                put(what, 14.0, Weight::Medium, DIM);
            }
            None => put(line, 13.0, Weight::Medium, INK),
        }
    }
    painter.layout_job(job)
}

/// A light curve from a card to what it is about.
fn tie(painter: &Painter, card: Rect, of: Rect, color: Color32) {
    let from = of.clamp(card.center());
    let to = card.clamp(from);
    let middle = from + (to - from) * 0.5;
    let bend = (to - from).rot90() * 0.18;
    let points = [from, middle + bend, to];
    let line = Stroke::new(1.5, color.gamma_multiply(0.8));
    let curve = QuadraticBezierShape::from_points_stroke(points, false, Color32::TRANSPARENT, line);
    painter.add(curve);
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

/// The part of the screen that an ROI takes. Not finite when it has no points.
fn extent(roi: &Roi, canvas: &Canvas) -> Rect {
    let points = match &roi.shape {
        Shape::Brush(mask) => {
            let (x, y, w, h) = mask.bounds();
            let (right, bottom) = (x + w as i32, y + h as i32);
            let ends = [(x, y), (right, y), (x, bottom), (right, bottom)];
            ends.map(|(x, y)| Point::new(x.into(), y.into())).to_vec()
        }
        shape => shape.handles(),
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
    fn a_brush_is_split_without_a_loss() {
        // Across a border of the parts, and partly outside the image.
        let (w, h) = (300_u32, 20_u32);
        let data: Vec<u8> = (0..w * h).map(|i| u8::from(i % 3 == 0)).collect();
        let mask = Mask::new(-10, 250, w, h, data).unwrap();
        let parts = split(&mask);
        assert_eq!(parts.len(), 6);
        let mut count = 0;
        for ((px, py), pixels) in parts {
            for (i, v) in pixels.iter().enumerate() {
                let (x, y) = (i as i32 % PART + px * PART, i as i32 / PART + py * PART);
                assert_eq!(*v != 0, mask.contains(x.into(), y.into()), "{x} {y}");
                count += usize::from(*v != 0);
            }
        }
        assert_eq!(count, mask.count());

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
