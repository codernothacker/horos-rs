//! What is on a page, in mm, and how it becomes dots.
//!
//! Each dot depends on its own place only, so it does not matter which rows are drawn together.

use crate::paper::{Rect, Surface};
use crate::text::Mask;
use std::ops::Range;
use std::sync::{Arc, Mutex, PoisonError};
use viewer_engine::{Affine2, CancelToken, Cover, LoadedFrame};
use viewer_render::{Clut, DisplayParams, Interpolation, Layer, Overlay, ViewTransform, reference};
use viewer_types::{Frame, Pixels, VoiFunction, Window};

/// At most this many samples across and down in a dot, for images with smaller pixels.
const MOST_SAMPLES: f64 = 8.0;

pub(crate) enum Op {
    /// With exact edges, also between two dots.
    Fill {
        rect: Rect,
        color: [u8; 3],
        /// From 0 to 1, for something that can be seen through.
        alpha: f64,
    },
    /// From point to point, with round ends and corners.
    Path {
        points: Vec<[f64; 2]>,
        width: f64,
        color: [u8; 3],
        alpha: f64,
        clip: Rect,
    },
    /// Pixels of an image that something covers.
    Pixels {
        /// Column and row.
        first: [i32; 2],
        size: [u32; 2],
        /// Not 0 where they are covered.
        inside: Arc<[u8]>,
        /// From mm in the cell.
        to_pixel: Affine2,
        /// Of the cell.
        origin: [f64; 2],
        bounds: Rect,
        color: [u8; 3],
        alpha: f64,
    },
    Text {
        /// At the dots per mm across.
        mask: Mask,
        /// Top left corner.
        at: [f64; 2],
        color: [u8; 3],
        clip: Rect,
    },
    Image(Box<ImageOp>),
    /// An image that is drawn already.
    Dots(Dots),
}

/// Whole dots of a page.
pub(crate) struct Dots {
    columns: Range<usize>,
    rows: Range<usize>,
    rgb: Vec<u8>,
}

pub(crate) struct ImageOp {
    pub rect: Rect,
    pub loaded: Arc<LoadedFrame>,
    /// Instead of the frame that was loaded.
    pub without_gaps: Option<Frame>,
    /// Drawings of the file, dot for dot over the image.
    pub overlay: Option<Frame>,
    pub window: Window,
    pub voi: VoiFunction,
    pub invert: bool,
    pub clut: Option<Clut>,
    pub nearest: bool,
    /// Above the image and its drawings.
    pub cover: Option<Cover>,
    /// For a view of the size of `rect`, both in mm.
    pub view: viewer_engine::ViewTransform,
}

impl ImageOp {
    pub fn to_pixel(&self) -> Affine2 {
        self.view
            .screen_to_pixel([self.rect.width, self.rect.height])
    }
}

/// Rows of a page.
pub(crate) struct Target<'a> {
    pub surface: &'a Surface,
    pub first_row: u32,
    /// Whole rows.
    pub rgb: &'a mut [u8],
}

impl Target<'_> {
    fn width(&self) -> usize {
        self.surface.size[0] as usize
    }

    fn rows(&self) -> usize {
        self.rgb.len() / (self.width() * 3)
    }

    /// The dots that are at least partly between two places, limited to the target.
    fn span(&self, axis: usize, from: f64, to: f64) -> std::ops::Range<usize> {
        let (first, count) = if axis == 0 {
            (0.0, self.width())
        } else {
            (f64::from(self.first_row), self.rows())
        };
        let limit = |v: f64| (v - first).clamp(0.0, count as f64) as usize;
        limit(from.floor())..limit(to.ceil())
    }

    fn blend(&mut self, x: usize, row: usize, color: [u8; 3], alpha: f64) {
        if alpha <= 0.0 {
            return;
        }
        let at = (row * self.width() + x) * 3;
        for (out, c) in self.rgb[at..at + 3].iter_mut().zip(color) {
            let old = f64::from(*out);
            *out = (old + (f64::from(c) - old) * alpha.min(1.0)).round() as u8;
        }
    }

    fn row_number(&self, row: usize) -> f64 {
        f64::from(self.first_row) + row as f64
    }
}

impl Op {
    pub fn draw(&self, target: &mut Target) -> Result<(), viewer_render::RenderError> {
        match self {
            Self::Fill { rect, color, alpha } => {
                fill(target, rect, *color, *alpha);
                Ok(())
            }
            Self::Path {
                points,
                width,
                color,
                alpha,
                clip,
            } => {
                path(target, points, *width, *color, *alpha, clip);
                Ok(())
            }
            Self::Pixels { .. } => {
                self.pixels(target);
                Ok(())
            }
            Self::Text {
                mask,
                at,
                color,
                clip,
            } => {
                text(target, mask, *at, *color, clip);
                Ok(())
            }
            Self::Image(image) => image.draw(target),
            Self::Dots(dots) => {
                dots.draw(target);
                Ok(())
            }
        }
    }

    fn pixels(&self, target: &mut Target) {
        let Self::Pixels {
            first,
            size,
            inside,
            to_pixel,
            origin,
            bounds,
            color,
            alpha,
        } = self
        else {
            return;
        };
        let surface = *target.surface;
        let [left, top] = surface.dot([bounds.x, bounds.y]);
        let [right, bottom] = surface.dot([bounds.right(), bounds.bottom()]);
        for row in target.span(1, top, bottom) {
            for x in target.span(0, left, right) {
                let p = surface.mm([x as f64 + 0.5, target.row_number(row) + 0.5]);
                let out = p[0] < bounds.x
                    || p[1] < bounds.y
                    || p[0] > bounds.right()
                    || p[1] > bounds.bottom();
                let [c, r] = to_pixel.apply([p[0] - origin[0], p[1] - origin[1]]);
                let at = [c - f64::from(first[0]), r - f64::from(first[1])];
                let at = at.map(|v| (v + 0.5).floor());
                let known = at[0] >= 0.0
                    && at[1] >= 0.0
                    && at[0] < f64::from(size[0])
                    && at[1] < f64::from(size[1]);
                if out || !known {
                    continue;
                }
                let at = at[1] as usize * size[0] as usize + at[0] as usize;
                if inside.get(at).is_some_and(|v| *v != 0) {
                    target.blend(x, row, *color, *alpha);
                }
            }
        }
    }

    /// Draws an image now, if its dots need less memory than its pixels. The page is the same.
    pub fn settle(
        &mut self,
        surface: &Surface,
        threads: usize,
        cancel: &CancelToken,
    ) -> crate::Result<()> {
        let Self::Image(image) = self else {
            return Ok(());
        };
        let [columns, rows] = image.dots(surface);
        let line = columns.len() * 3;
        if line * rows.len() >= image.bytes() {
            return Ok(());
        }
        let mut rgb = vec![0; line * rows.len()];
        if !rgb.is_empty() {
            let image = &**image;
            // Small parts, as some have more to draw than others.
            let parts = rgb.chunks_mut(line * 16).enumerate();
            let parts = Mutex::new(parts);
            let work = || -> crate::Result<()> {
                loop {
                    let next = parts.lock().unwrap_or_else(PoisonError::into_inner).next();
                    let Some((i, part)) = next else {
                        return Ok(());
                    };
                    if cancel.is_cancelled() {
                        return Err(crate::Error::Cancelled);
                    }
                    for (j, out) in part.chunks_mut(line).enumerate() {
                        let row = rows.start + i * 16 + j;
                        image
                            .row(surface, &columns, row, out)
                            .map_err(|e| crate::Error::Output(e.to_string()))?;
                    }
                }
            };
            std::thread::scope(|scope| {
                let started: Vec<_> = (0..threads).map(|_| scope.spawn(work)).collect();
                started.into_iter().try_for_each(|t| match t.join() {
                    Ok(result) => result,
                    Err(panic) => std::panic::resume_unwind(panic),
                })
            })?;
        }
        *self = Self::Dots(Dots { columns, rows, rgb });
        Ok(())
    }
}

fn fill(target: &mut Target, rect: &Rect, color: [u8; 3], alpha: f64) {
    let [left, top] = target.surface.dot([rect.x, rect.y]);
    let [right, bottom] = target.surface.dot([rect.right(), rect.bottom()]);
    let part = |dot: f64, from: f64, to: f64| (to.min(dot + 1.0) - from.max(dot)).max(0.0);
    for row in target.span(1, top, bottom) {
        let down = alpha * part(target.row_number(row), top, bottom);
        for x in target.span(0, left, right) {
            target.blend(x, row, color, down * part(x as f64, left, right));
        }
    }
}

fn path(
    target: &mut Target,
    points: &[[f64; 2]],
    width: f64,
    color: [u8; 3],
    alpha: f64,
    clip: &Rect,
) {
    if !points.as_flattened().iter().all(|v| v.is_finite()) {
        return;
    }
    let surface = *target.surface;
    let per_mm = surface.per_mm();
    let fine = per_mm[0].min(per_mm[1]);
    // At least a dot wide.
    let reach = (width / 2.0).max(0.5 / fine);
    let more = reach + 1.0 / fine;
    let spans = |target: &Target, points: &[[f64; 2]]| {
        let end = |axis: usize, f: fn(f64, f64) -> f64, start| {
            points.iter().map(|p| p[axis]).fold(start, f)
        };
        let low = [0, 1].map(|axis| end(axis, f64::min, f64::INFINITY) - more);
        let high = [0, 1].map(|axis| end(axis, f64::max, f64::NEG_INFINITY) + more);
        let from = surface.dot([low[0].max(clip.x), low[1].max(clip.y)]);
        let to = surface.dot([high[0].min(clip.right()), high[1].min(clip.bottom())]);
        let columns = target.span(0, from[0], to[0]);
        let rows = target.span(1, from[1], to[1]);
        (columns.start < columns.end && rows.start < rows.end).then_some((columns, rows))
    };
    let Some((columns, rows)) = spans(target, points) else {
        return;
    };
    // Where parts of the line meet, nothing is drawn twice.
    let mut cover = vec![0.0_f32; columns.len() * rows.len()];
    for ends in points.windows(2) {
        let [from, to] = [ends[0], ends[1]];
        let along = [to[0] - from[0], to[1] - from[1]];
        let length = along[0] * along[0] + along[1] * along[1];
        let Some((part, part_rows)) = spans(target, ends) else {
            continue;
        };
        for row in part_rows {
            for x in part.clone() {
                let p = surface.mm([x as f64 + 0.5, target.row_number(row) + 0.5]);
                let d = [p[0] - from[0], p[1] - from[1]];
                let t = ((d[0] * along[0] + d[1] * along[1]) / length).clamp(0.0, 1.0);
                // Both ends in one place.
                let t = if t.is_finite() { t } else { 0.0 };
                let distance = (d[0] - along[0] * t).hypot(d[1] - along[1] * t);
                let share = ((reach - distance) * fine + 0.5).clamp(0.0, 1.0) as f32;
                let out = &mut cover[(row - rows.start) * columns.len() + x - columns.start];
                *out = out.max(share);
            }
        }
    }
    for row in rows.clone() {
        for x in columns.clone() {
            let p = surface.mm([x as f64 + 0.5, target.row_number(row) + 0.5]);
            if p[0] < clip.x || p[1] < clip.y || p[0] > clip.right() || p[1] > clip.bottom() {
                continue;
            }
            let share = cover[(row - rows.start) * columns.len() + x - columns.start];
            target.blend(x, row, color, f64::from(share) * alpha);
        }
    }
}

fn text(target: &mut Target, mask: &Mask, at: [f64; 2], color: [u8; 3], clip: &Rect) {
    let surface = *target.surface;
    let [x0, y0] = surface.dot(at).map(f64::round);
    // Rows of the mask in one dot, when the dots are not square.
    let step = surface.dpi[0] / surface.dpi[1];
    let [left, top] = surface.dot([clip.x, clip.y]);
    let [right, bottom] = surface.dot([clip.right(), clip.bottom()]);
    let [w, h] = [mask.size[0] as f64, mask.size[1] as f64 / step];
    for row in target.span(1, y0.max(top), (y0 + h).min(bottom)) {
        let from = (target.row_number(row) - y0) * step;
        let to = from + step;
        for x in target.span(0, x0.max(left), (x0 + w).min(right)) {
            let column = (x as f64 - x0) as i64;
            let mut sum = 0.0;
            let mut line = from.floor();
            while line < to {
                let part = to.min(line + 1.0) - from.max(line);
                sum += part * f64::from(mask.at(column, line as i64));
                line += 1.0;
            }
            target.blend(x, row, color, sum / step / 255.0);
        }
    }
}

impl Dots {
    fn draw(&self, target: &mut Target) {
        let (width, first) = (target.width(), target.first_row as usize);
        let line = self.columns.len() * 3;
        let rows = self.rows.start.max(first)..self.rows.end.min(first + target.rows());
        for row in rows {
            let from = (row - self.rows.start) * line;
            let to = ((row - first) * width + self.columns.start) * 3;
            target.rgb[to..to + line].copy_from_slice(&self.rgb[from..from + line]);
        }
    }
}

impl ImageOp {
    fn frame(&self) -> &Frame {
        self.without_gaps.as_ref().unwrap_or(&self.loaded.frame)
    }

    /// What it keeps in memory.
    fn bytes(&self) -> usize {
        let frame = |f: &Frame| match &f.pixels {
            Pixels::Gray(v) => size_of_val(&v[..]),
            Pixels::Rgba8(v) => v.len(),
        };
        let more = [self.without_gaps.as_ref(), self.overlay.as_ref()];
        frame(&self.loaded.frame) + more.into_iter().flatten().map(frame).sum::<usize>()
    }

    /// Columns and rows of the page: those whose middle is in the rectangle, and where the
    /// image is.
    fn dots(&self, surface: &Surface) -> [Range<usize>; 2] {
        let frame = self.frame();
        let [w, h] = [frame.width, frame.height].map(f64::from);
        let to_paper = self
            .view
            .pixel_to_screen([self.rect.width, self.rect.height]);
        // A pixel more than there is.
        let ends = [-1.5, 0.5].map(|e| [e, e]);
        let corners = [
            ends[0],
            [w + ends[1][0], ends[0][1]],
            [ends[0][0], h + ends[1][1]],
            [w + ends[1][0], h + ends[1][1]],
        ]
        .map(|c| to_paper.apply(c));
        let offset = [self.rect.x, self.rect.y];
        let from = surface.dot(offset);
        let to = surface.dot([self.rect.right(), self.rect.bottom()]);
        std::array::from_fn(|axis| {
            let places = corners.map(|c| {
                let mut at = offset;
                at[axis] += c[axis];
                surface.dot(at)[axis]
            });
            let low = places.into_iter().fold(f64::INFINITY, f64::min).floor();
            let high = places.into_iter().fold(f64::NEG_INFINITY, f64::max).ceil();
            let limit = |v: f64| v.clamp(0.0, f64::from(surface.size[axis])) as usize;
            let middle = |v: f64| (v - 0.5).ceil();
            let first = limit(middle(from[axis]).max(low));
            first..limit(middle(to[axis]).min(high)).max(first)
        })
    }

    fn draw(&self, target: &mut Target) -> Result<(), viewer_render::RenderError> {
        let [columns, rows] = self.dots(target.surface);
        if columns.is_empty() {
            return Ok(());
        }
        let first = target.first_row as usize;
        for row in rows.start.max(first)..rows.end.min(first + target.rows()) {
            let at = ((row - first) * target.width() + columns.start) * 3;
            let out = &mut target.rgb[at..at + columns.len() * 3];
            self.row(target.surface, &columns, row, out)?;
        }
        Ok(())
    }

    /// Draws a part of a row of the page.
    fn row(
        &self,
        surface: &Surface,
        columns: &Range<usize>,
        row: usize,
        out: &mut [u8],
    ) -> Result<(), viewer_render::RenderError> {
        let per_mm = surface.per_mm();
        let pixel = self.view.zoom * self.view.pixel_aspect.min(1.0);
        let dots = pixel * per_mm[0].min(per_mm[1]);
        // Every pixel has a part in the page when several fall on one dot.
        let samples = (1.0 / dots - 1e-6).ceil().clamp(1.0, MOST_SAMPLES);
        let zoom = self.view.zoom * per_mm[0] * samples;
        let to_pixel = self.to_pixel();
        let n = samples as usize;
        let width = (columns.len() * n) as u32;
        let x = (columns.start + columns.end) as f64 / 2.0;
        let mut sums = vec![[0.0; 3]; columns.len()];
        for part in 0..n {
            let y = row as f64 + (part as f64 + 0.5) / samples;
            let mm = surface.mm([x, y]);
            let center = to_pixel.apply([mm[0] - self.rect.x, mm[1] - self.rect.y]);
            let line = self.render(center, zoom, [width, 1])?;
            for (sum, colors) in sums.iter_mut().zip(line.chunks_exact(n)) {
                for color in colors {
                    *sum = std::array::from_fn(|i| sum[i] + color[i]);
                }
            }
        }
        for (out, sum) in out.as_chunks_mut::<3>().0.iter_mut().zip(&sums) {
            for (out, v) in out.iter_mut().zip(sum) {
                *out = (v / (samples * samples) * 255.0).round() as u8;
            }
        }
        Ok(())
    }

    /// How light the image is at places in a rectangle on the page, from 0 to 1.
    pub fn look(&self, at: Rect) -> Vec<f64> {
        let step = (at.height / 4.0).max(at.width / 256.0).max(1e-3);
        let size = [at.width, at.height].map(|v| (v / step).ceil().clamp(1.0, 256.0) as u32);
        let middle = [
            at.x + at.width / 2.0 - self.rect.x,
            at.y + at.height / 2.0 - self.rect.y,
        ];
        let center = self.to_pixel().apply(middle);
        let colors = self.render(center, self.view.zoom / step, size);
        let light = |c: &[_; 3]| {
            let [r, g, b] = c.map(f64::from);
            0.3 * r + 0.59 * g + 0.11 * b
        };
        colors.unwrap_or_default().iter().map(light).collect()
    }

    /// Dots as they are seen: the image with its drawings, and the shutter over them.
    fn render(
        &self,
        center: [f64; 2],
        zoom: f64,
        size: [u32; 2],
    ) -> Result<Vec<[f64; 3]>, viewer_render::RenderError> {
        let params = self.params(center, zoom);
        let mut colors = reference::render(&params, size)?;
        if let Some(cover) = &self.cover {
            let to_pixel = params.view.screen_to_pixel(size.map(f64::from));
            let to_pixel = Affine2 {
                m: to_pixel.m,
                t: to_pixel.t,
            };
            cover.draw(&mut colors, size, &to_pixel);
        }
        Ok(colors)
    }

    /// The same as the viewer gives to the graphics card.
    fn params(&self, center: [f64; 2], zoom: f64) -> DisplayParams<'_, Frame, Clut> {
        let v = &self.view;
        DisplayParams {
            base: Layer {
                image: self.frame(),
                window: self.window,
                voi: self.voi,
                invert: self.invert,
                clut: self.clut.as_ref(),
                interpolation: if self.nearest {
                    Interpolation::Nearest
                } else {
                    Interpolation::Linear
                },
            },
            overlay: self.overlay.as_ref().map(|image| Overlay {
                layer: Layer {
                    image,
                    window: Window {
                        center: 0.5,
                        width: 1.0,
                    },
                    voi: VoiFunction::LinearExact,
                    invert: false,
                    clut: None,
                    interpolation: Interpolation::Nearest,
                },
                pixel_from_base: viewer_render::Affine2::IDENTITY,
                opacity: 1.0,
            }),
            view: ViewTransform {
                center,
                zoom,
                rotation: v.rotation,
                flip_h: v.flip_h,
                flip_v: v.flip_v,
                pixel_aspect: v.pixel_aspect,
            },
            background: [0.0; 3],
        }
    }
}
