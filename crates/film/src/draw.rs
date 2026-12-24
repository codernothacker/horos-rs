//! What is on a page, in mm, and how it becomes dots.
//!
//! Each dot depends on its own place only, so it does not matter which rows are drawn together.

use crate::paper::{Rect, Surface};
use crate::text::Mask;
use viewer_engine::Affine2;
use viewer_render::{Clut, DisplayParams, Interpolation, Layer, Overlay, ViewTransform, reference};
use viewer_types::{Frame, VoiFunction, Window};

/// At most this many samples across and down in a dot, for images with smaller pixels.
const MOST_SAMPLES: f64 = 8.0;

pub(crate) enum Op {
    /// With exact edges, also between two dots.
    Fill {
        rect: Rect,
        color: [u8; 3],
    },
    Line {
        from: [f64; 2],
        to: [f64; 2],
        width: f64,
        color: [u8; 3],
        clip: Rect,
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
}

pub(crate) struct ImageOp {
    pub rect: Rect,
    pub frame: Frame,
    /// Drawings of the file, dot for dot over the image.
    pub overlay: Option<Frame>,
    pub window: Window,
    pub voi: VoiFunction,
    pub invert: bool,
    pub clut: Option<Clut>,
    pub nearest: bool,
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
            Self::Fill { rect, color } => {
                fill(target, rect, *color);
                Ok(())
            }
            Self::Line {
                from,
                to,
                width,
                color,
                clip,
            } => {
                line(target, [*from, *to], *width, *color, clip);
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
        }
    }
}

fn fill(target: &mut Target, rect: &Rect, color: [u8; 3]) {
    let [left, top] = target.surface.dot([rect.x, rect.y]);
    let [right, bottom] = target.surface.dot([rect.right(), rect.bottom()]);
    let part = |dot: f64, from: f64, to: f64| (to.min(dot + 1.0) - from.max(dot)).max(0.0);
    for row in target.span(1, top, bottom) {
        let down = part(target.row_number(row), top, bottom);
        for x in target.span(0, left, right) {
            target.blend(x, row, color, down * part(x as f64, left, right));
        }
    }
}

/// With round ends.
fn line(target: &mut Target, ends: [[f64; 2]; 2], width: f64, color: [u8; 3], clip: &Rect) {
    let [from, to] = ends;
    if !ends.as_flattened().iter().all(|v| v.is_finite()) {
        return;
    }
    let surface = *target.surface;
    let per_mm = surface.per_mm();
    let fine = per_mm[0].min(per_mm[1]);
    // At least a dot wide.
    let reach = (width / 2.0).max(0.5 / fine);
    let more = reach + 1.0 / fine;
    let bounds = Rect {
        x: from[0].min(to[0]) - more,
        y: from[1].min(to[1]) - more,
        width: (from[0] - to[0]).abs() + 2.0 * more,
        height: (from[1] - to[1]).abs() + 2.0 * more,
    }
    .meet(clip);
    let [left, top] = surface.dot([bounds.x, bounds.y]);
    let [right, bottom] = surface.dot([bounds.right(), bounds.bottom()]);
    let along = [to[0] - from[0], to[1] - from[1]];
    let length = along[0] * along[0] + along[1] * along[1];
    for row in target.span(1, top, bottom) {
        for x in target.span(0, left, right) {
            let p = surface.mm([x as f64 + 0.5, target.row_number(row) + 0.5]);
            if p[0] < clip.x || p[1] < clip.y || p[0] > clip.right() || p[1] > clip.bottom() {
                continue;
            }
            let d = [p[0] - from[0], p[1] - from[1]];
            let t = ((d[0] * along[0] + d[1] * along[1]) / length).clamp(0.0, 1.0);
            // Both ends in one place.
            let t = if t.is_finite() { t } else { 0.0 };
            let distance = (d[0] - along[0] * t).hypot(d[1] - along[1] * t);
            target.blend(x, row, color, (reach - distance) * fine + 0.5);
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

impl ImageOp {
    fn draw(&self, target: &mut Target) -> Result<(), viewer_render::RenderError> {
        let surface = *target.surface;
        // The dots whose middle is in the rectangle.
        let [left, top] = surface.dot([self.rect.x, self.rect.y]);
        let [right, bottom] = surface.dot([self.rect.right(), self.rect.bottom()]);
        let middle = |v: f64| (v - 0.5).ceil();
        let columns = target.span(0, middle(left), middle(right));
        let rows = target.span(1, middle(top), middle(bottom));
        if columns.is_empty() {
            return Ok(());
        }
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
        for row in rows {
            let mut sums = vec![[0.0; 3]; columns.len()];
            for part in 0..n {
                let y = target.row_number(row) + (part as f64 + 0.5) / samples;
                let mm = surface.mm([x, y]);
                let center = to_pixel.apply([mm[0] - self.rect.x, mm[1] - self.rect.y]);
                let line = reference::render(&self.params(center, zoom), [width, 1])?;
                for (sum, colors) in sums.iter_mut().zip(line.chunks_exact(n)) {
                    for color in colors {
                        *sum = std::array::from_fn(|i| sum[i] + color[i]);
                    }
                }
            }
            let at = (row * target.width() + columns.start) * 3;
            let out = &mut target.rgb[at..at + columns.len() * 3];
            for (out, sum) in out.as_chunks_mut::<3>().0.iter_mut().zip(&sums) {
                for (out, v) in out.iter_mut().zip(sum) {
                    *out = (v / (samples * samples) * 255.0).round() as u8;
                }
            }
        }
        Ok(())
    }

    /// The same as the viewer gives to the graphics card.
    fn params(&self, center: [f64; 2], zoom: f64) -> DisplayParams<'_, Frame, Clut> {
        let v = &self.view;
        DisplayParams {
            base: Layer {
                image: &self.frame,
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
