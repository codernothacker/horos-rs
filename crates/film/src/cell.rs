//! One image with what is written on it.

use crate::draw::{ImageOp, Op};
use crate::page::{Layout, Scale, Scaling};
use crate::paper::{Rect, Surface};
use crate::text::{Mask, Typesetter};
use std::sync::Arc;
use viewer_engine::{
    AnnotationField, AnnotationInput, AnnotationLayout, AnnotationLine, Clut, Corner, FitLine,
    Fitted, FrameHeader, Identity, ImageInfo, Interpolation, LoadedFrame, Rect as Area,
    ViewTransform, Viewport, Zoom, annotation_lines, color_table, fit_text, header_edge_labels,
    scale_bar,
};
use viewer_types::{Frame, FrameRef, Pixels, VoiFunction, Window};

const WHITE: [u8; 3] = [255; 3];
const BLACK: [u8; 3] = [0; 3];
/// Around white text and lines, mm.
const HALO: f64 = 0.12;
/// From the edge of the image to text, and between texts, mm.
const EDGE: f64 = 1.2;
/// The patient is named on each image that is at least this wide, mm. At the top of the page
/// always.
const NAMED: f64 = 80.0;
/// Images with a side shorter than this have no text over the anatomy, mm.
const SMALL: f64 = 45.0;
/// Room below the label of the scale bar, mm.
const BAR: f64 = 2.2;

/// An image to print, and how.
#[derive(Clone, Debug)]
pub struct Picture {
    pub source: FrameRef,
    /// As the source of the pixels gives it. The image is left out when that has another one
    /// by the time the page is drawn.
    pub header: Arc<FrameHeader>,
    /// Shows this image: window, colours, turns, zoom. Its size must be that on the screen;
    /// with 1 x 1 or less the whole image is shown instead of an enlarged part. For a series,
    /// one with the window of its first image already chosen, see [`Viewport::set_image`].
    pub viewport: Viewport,
    /// Measurements and drawings of the user.
    pub marks: Arc<[Mark]>,
}

/// Something drawn over an image, at image coordinates as in [`viewer_engine`].
#[derive(Clone, Debug, PartialEq)]
pub enum Mark {
    /// From point to point.
    Line {
        points: Vec<[f64; 2]>,
        /// On the paper, mm.
        width: f64,
        color: [u8; 3],
    },
    /// Beside and below its point.
    Text {
        at: [f64; 2],
        text: String,
        color: [u8; 3],
    },
}

/// Puts text on a surface.
pub(crate) struct Writer<'a> {
    pub texts: &'a mut Typesetter,
    pub surface: &'a Surface,
    pub ops: Vec<Op>,
}

pub(crate) struct Style {
    /// Font size, mm.
    pub size: f64,
    pub color: [u8; 3],
    pub halo: bool,
}

/// Height of a line for a font size.
pub(crate) const LINE: f64 = 1.3;

impl Writer<'_> {
    /// Draws a line. `align` is 0 at the left and 1 at the right of `at`, which is at the top.
    pub fn text(&mut self, at: [f64; 2], align: f64, text: &str, style: &Style, clip: Rect) {
        if text.is_empty() {
            return;
        }
        let per_mm = self.surface.per_mm()[0];
        let mask = self.texts.mask(text, style.size * per_mm);
        let size = |mask: &Mask| mask.size.map(|n| n as f64 / per_mm);
        let at = [at[0] - align * size(&mask)[0], at[1]];
        if style.halo {
            let by = (HALO * per_mm).round().max(1.0);
            self.ops.push(Op::Text {
                mask: mask.grown(by as usize),
                at: at.map(|v| v - by / per_mm),
                color: BLACK,
                clip,
            });
        }
        self.ops.push(Op::Text {
            mask,
            at,
            color: style.color,
            clip,
        });
    }

    pub fn fill(&mut self, rect: Rect, color: [u8; 3], alpha: f64) {
        self.ops.push(Op::Fill { rect, color, alpha });
    }

    /// A horizontal bar with ends upwards, from the left. The outer edges are `length` apart.
    pub fn bar(&mut self, at: [f64; 2], length: f64, color: [u8; 3], halo: bool) {
        const THICK: f64 = 0.25;
        let mut layers = vec![(0.0, color)];
        if halo {
            layers.insert(0, (HALO, BLACK));
        }
        for (more, color) in layers {
            let up = 1.4;
            for (x, y, width, height) in [
                (0.0, -THICK, length, THICK),
                (0.0, -up, THICK, up),
                (length - THICK, -up, THICK, up),
            ] {
                let rect = Rect {
                    x: at[0] + x,
                    y: at[1] + y,
                    width,
                    height,
                };
                self.ops.push(Op::Fill {
                    rect: rect.inset(-more),
                    color,
                    alpha: 1.0,
                });
            }
        }
    }
}

/// What can be said about the size of an image before it is read.
pub(crate) fn scale(header: &FrameHeader, scaling: Scaling) -> Scale {
    match scaling {
        Scaling::Fit => Scale::Fitted,
        Scaling::TrueSize => match known(header) {
            None => Scale::Unknown,
            Some(_) if header.spacing_at_detector => Scale::TrueAtDetector,
            Some(_) => Scale::True,
        },
    }
}

fn known(header: &FrameHeader) -> Option<[f64; 2]> {
    let good = |s: &[f64; 2]| s.iter().all(|v| v.is_finite() && *v > 0.0);
    header.pixel_spacing.filter(good)
}

/// The view for a cell, with a millimetre of paper as the unit of the screen.
fn view(
    viewport: &Viewport,
    header: &FrameHeader,
    scale: Scale,
    size: [f64; 2],
) -> Option<ViewTransform> {
    let mut view = viewport.view()?;
    let image = viewport.image()?.size;
    let screen = viewport.size();
    view.zoom = match (scale, viewport.state().zoom) {
        (Scale::True | Scale::TrueAtDetector, _) => {
            let [column, row] = known(header)?;
            // The same as the header says, unless that comes from something else.
            view.pixel_aspect = row / column;
            column
        }
        (_, Zoom::Fit) => view.fit_zoom(image, size),
        // The size on the screen was never set, so nobody knows which part was seen.
        (_, Zoom::Scale(_)) if screen[0] <= 1.0 || screen[1] <= 1.0 => {
            view.center = image.map(|n| (f64::from(n) - 1.0) / 2.0);
            view.fit_zoom(image, size)
        }
        // All that was on the screen, at the same proportions.
        (_, Zoom::Scale(zoom)) => zoom * (size[0] / screen[0]).min(size[1] / screen[1]),
    };
    (view.zoom.is_finite() && view.zoom > 0.0).then_some(view)
}

/// Says instead of an image why there is none.
pub(crate) fn missing(writer: &mut Writer, rect: Rect, text: &str) {
    writer.fill(rect, BLACK, 1.0);
    let size = (rect.width / 16.0).clamp(1.2, 3.0);
    let style = Style {
        size,
        color: WHITE,
        halo: false,
    };
    let at = [
        rect.x + rect.width / 2.0,
        rect.y + (rect.height - size * LINE) / 2.0,
    ];
    writer.text(at, 0.5, text, &style, rect);
}

/// Returns false when the image cannot be drawn.
pub(crate) fn compose(
    writer: &mut Writer,
    rect: Rect,
    picture: &Picture,
    loaded: &Arc<LoadedFrame>,
    layout: &Layout,
) -> bool {
    let state = picture.viewport.state();
    let viewport = picture.viewport.showing(state.frame, ImageInfo::of(loaded));
    let scale = scale(&loaded.header, layout.scaling);
    let Some(view) = view(&viewport, &loaded.header, scale, [rect.width, rect.height]) else {
        return false;
    };
    writer.fill(rect, BLACK, 1.0);
    let image = Box::new(image(rect, &viewport, view, loaded, layout.overlays));
    let to_paper = view.pixel_to_screen([rect.width, rect.height]);
    let place_of_image = writer.ops.len();
    outline(writer, rect);

    let place = |pixel: [f64; 2]| {
        let [x, y] = to_paper.apply(pixel);
        [rect.x + x, rect.y + y]
    };
    let size = (rect.width.min(rect.height) / 28.0).clamp(1.4, 2.7);
    for mark in picture.marks.iter() {
        match mark {
            Mark::Line {
                points,
                width,
                color,
            } => {
                let halo = [(width + 2.0 * HALO, BLACK), (*width, *color)];
                for (width, color) in halo {
                    writer.ops.extend(points.windows(2).map(|ends| Op::Line {
                        from: place(ends[0]),
                        to: place(ends[1]),
                        width,
                        color,
                        clip: rect,
                    }));
                }
            }
            Mark::Text { at, text, color } => {
                let style = Style {
                    size,
                    color: *color,
                    halo: true,
                };
                let [x, mut y] = place(*at);
                let width = |line| writer.texts.width(line, size);
                let area = Rect {
                    x,
                    y,
                    width: text.lines().map(width).fold(0.0, f64::max),
                    height: size * LINE * text.lines().count() as f64,
                };
                shade(writer, &image, area);
                for line in text.lines() {
                    writer.text([x, y], 0.0, line, &style, rect);
                    y += size * LINE;
                }
            }
        }
    }

    // Anything of the image beyond the edges?
    let [w, h] = [loaded.frame.width, loaded.frame.height].map(f64::from);
    let half_a_pixel = view.zoom / 2.0;
    let cut = [
        [-0.5, -0.5],
        [w - 0.5, -0.5],
        [-0.5, h - 0.5],
        [w - 0.5, h - 0.5],
    ]
    .map(|corner| to_paper.apply(corner))
    .iter()
    .any(|[x, y]| {
        let out = |v: f64, end: f64| v < -half_a_pixel || v > end + half_a_pixel;
        out(*x, rect.width) || out(*y, rect.height)
    });
    let mut notes = Vec::new();
    match scale {
        Scale::Unknown => notes.push("Not to scale: size of the pixels unknown"),
        Scale::TrueAtDetector => notes.push("True size at the detector, not in the patient"),
        Scale::True | Scale::Fitted => {}
    }
    if cut {
        notes.push("Part of the image");
    }
    let drawn = Drawn {
        rect,
        header: &loaded.header,
        viewport: &viewport,
        view: &view,
        image: &image,
        size,
    };
    drawn.write(writer, &notes, layout);
    writer.ops.insert(place_of_image, Op::Image(image));
    true
}

/// Where an image ends that is as white as the paper.
fn outline(writer: &mut Writer, rect: Rect) {
    const WIDTH: f64 = 0.12;
    const GRAY: [u8; 3] = [112; 3];
    let (right, bottom) = (rect.right() - WIDTH, rect.bottom() - WIDTH);
    let flat = |y| Rect {
        y,
        height: WIDTH,
        ..rect
    };
    let upright = |x| Rect {
        x,
        width: WIDTH,
        ..rect
    };
    for edge in [flat(rect.y), flat(bottom), upright(rect.x), upright(right)] {
        writer.fill(edge, GRAY, 1.0);
    }
}

/// Share of places in the image for which something holds.
fn share(image: &ImageOp, area: Rect, test: impl Fn(f64) -> bool) -> f64 {
    let light = image.look(area);
    light.iter().filter(|v| test(**v)).count() as f64 / light.len().max(1) as f64
}

/// Black throughout, or white in an inverted image. An edge between them is anatomy.
fn is_empty(image: &ImageOp, area: Rect) -> bool {
    let (dark, light) = (
        share(image, area, |v| v < 0.12),
        share(image, area, |v| v > 0.88),
    );
    dark.max(light) > 0.97
}

/// Makes light parts of an image dark enough for white text.
fn shade(writer: &mut Writer, image: &ImageOp, area: Rect) {
    let area = area.inset(-0.3).meet(&image.rect);
    if area.width > 0.0 && area.height > 0.0 && share(image, area, |v| v > 0.45) > 0.03 {
        writer.fill(area, BLACK, 0.62);
    }
}

fn image(
    rect: Rect,
    viewport: &Viewport,
    view: ViewTransform,
    loaded: &Arc<LoadedFrame>,
    overlays: Option<[u8; 3]>,
) -> ImageOp {
    let state = viewport.state();
    // Colour images have neither window nor table.
    let windowing = viewport.windowing();
    let table = match &state.clut {
        Clut::Named(name) if windowing.is_some() => color_table(name),
        _ => None,
    };
    let (window, voi) = windowing.map_or(
        (
            Window {
                center: 0.5,
                width: 1.0,
            },
            VoiFunction::LinearExact,
        ),
        |w| (w.window, w.function),
    );
    ImageOp {
        rect,
        loaded: Arc::clone(loaded),
        without_gaps: without_gaps(loaded),
        overlay: overlays.and_then(|color| loaded.overlay_image(1, color)),
        window,
        voi,
        invert: state.invert,
        clut: table.map(|t| viewer_render::Clut(*t)),
        nearest: state.interpolation == Interpolation::Nearest,
        view,
    }
}

/// Values that are not numbers are drawn like the smallest one, as in the viewer.
fn without_gaps(loaded: &LoadedFrame) -> Option<Frame> {
    let Pixels::Gray(values) = &loaded.frame.pixels else {
        return None;
    };
    if values.iter().all(|v| v.is_finite()) {
        return None;
    }
    let low = loaded.range.map_or(0.0, |r| r[0]);
    let fill = |v: &f32| if v.is_finite() { *v } else { low };
    Some(Frame {
        pixels: Pixels::Gray(values.iter().map(fill).collect()),
        ..loaded.frame.clone()
    })
}

struct Drawn<'a> {
    rect: Rect,
    header: &'a FrameHeader,
    viewport: &'a Viewport,
    /// In mm of paper.
    view: &'a ViewTransform,
    image: &'a ImageOp,
    size: f64,
}

impl Drawn<'_> {
    /// Letters, corners and scale bar, in the way of the viewer.
    fn write(&self, writer: &mut Writer, notes: &[&str], layout: &Layout) {
        let (rect, size) = (self.rect, self.size);
        let step = size * LINE;
        let inner = rect.inset(EDGE);
        let mut style = Style {
            size,
            color: WHITE,
            halo: true,
        };
        let mut taken = Vec::new();
        let letters = header_edge_labels(self.header, self.view);
        style.size = size * 1.3;
        let high = style.size * LINE;
        let (middle, down) = (
            inner.x + inner.width / 2.0,
            inner.y + (inner.height - high) / 2.0,
        );
        for (text, x, y, align) in [
            (letters.left, inner.x, down, 0.0),
            (letters.right, inner.right(), down, 1.0),
            (letters.top, middle, inner.y, 0.5),
            (letters.bottom, middle, inner.bottom() - high, 0.5),
        ] {
            if text.is_empty() {
                continue;
            }
            let width = writer.texts.width(&text, style.size);
            let area = Rect {
                x: x - align * width,
                y,
                width,
                height: high,
            };
            shade(writer, self.image, area);
            writer.text([x, y], align, &text, &style, rect);
            taken.push(Area {
                x: area.x,
                y,
                width,
                height: high,
            });
        }
        style.size = size;

        let mut lines: [Vec<AnnotationLine>; 4] = Default::default();
        if layout.text {
            let input = AnnotationInput {
                header: self.header,
                viewport: self.viewport,
                identity: layout.identity,
            };
            lines = annotation_lines(&fields(rect.width >= NAMED), &input);
        }
        let always = notes.len();
        let notes = notes.iter().map(|note| AnnotationLine {
            text: (*note).into(),
            rank: 0,
        });
        lines[2].splice(0..0, notes);
        let texts = &mut *writer.texts;
        let mut lines = lines.map(|lines| {
            let fit = |line: AnnotationLine| FitLine {
                size: [texts.width(&line.text, size), step],
                rank: line.rank,
                text: line.text,
            };
            lines.into_iter().map(fit).collect::<Vec<_>>()
        });
        let bar = known(self.header).and_then(|s| scale_bar(s, self.view, rect.width / 3.0));
        let bar = bar.map(|bar| {
            let label = if self.header.spacing_at_detector {
                format!("{} at the detector", bar.label)
            } else {
                bar.label
            };
            lines[3].push(FitLine {
                size: [texts.width(&label, size).max(bar.pixels), step + BAR],
                // It has to be there, as the page may not be to scale.
                rank: 0,
                text: label,
            });
            (lines[3].len() - 1, bar.pixels)
        });
        let area = Area {
            x: inner.x,
            y: inner.y,
            width: inner.width,
            height: inner.height,
        };
        let measure = |text: &str| texts.width(text, size);
        let mut placed = fit_text(area, &lines, &taken, EDGE, measure);
        let place = |line: &Fitted| Rect {
            x: line.rect.x,
            y: line.rect.y,
            width: line.rect.width,
            height: line.rect.height,
        };
        let small = rect.width.min(rect.height) < SMALL;
        if small {
            // There is no room beside the anatomy, and little of it to see.
            placed.retain(|line| {
                let needed = match line.corner {
                    Corner::BottomLeft => line.index < always,
                    Corner::BottomRight => bar.is_some_and(|b| b.0 == line.index),
                    _ => false,
                };
                needed || is_empty(self.image, place(line))
            });
        }
        for corner in [
            Corner::TopLeft,
            Corner::TopRight,
            Corner::BottomLeft,
            Corner::BottomRight,
        ] {
            let lines = placed.iter().filter(|l| l.corner == corner).map(place);
            if small {
                // One ground for all of them would reach over the anatomy. Those on black need
                // none, also when something light begins beside them.
                for area in lines {
                    if share(self.image, area, |v| v < 0.12) <= 0.97 {
                        shade(writer, self.image, area);
                    }
                }
                continue;
            }
            if let Some(area) = lines.reduce(|a, b| a.join(&b)) {
                shade(writer, self.image, area);
            }
        }
        for line in placed {
            let right = matches!(line.corner, Corner::TopRight | Corner::BottomRight);
            let x = if right {
                line.rect.x + line.rect.width
            } else {
                line.rect.x
            };
            let align = f64::from(u8::from(right));
            writer.text([x, line.rect.y], align, &line.text, &style, rect);
            if let Some((_, length)) =
                bar.filter(|b| line.corner == Corner::BottomRight && line.index == b.0)
            {
                let y = line.rect.y + line.rect.height - 0.4;
                writer.bar([x - length, y], length, WHITE, true);
            }
        }
    }
}

/// The corners of the viewer, without the zoom, which means nothing on paper.
fn fields(patient: bool) -> AnnotationLayout {
    let mut fields = AnnotationLayout::default();
    if !patient {
        fields.top_right.clear();
    }
    for line in &mut fields.bottom_left {
        line.retain(|f| !matches!(f, AnnotationField::Zoom | AnnotationField::ImageSize));
    }
    fields
}

/// A value of the header, as the viewer writes it.
pub(crate) fn value(
    picture: &Picture,
    identity: Identity,
    field: AnnotationField,
) -> Option<String> {
    let layout = AnnotationLayout {
        top_left: vec![vec![field]],
        top_right: Vec::new(),
        bottom_left: Vec::new(),
        bottom_right: Vec::new(),
    };
    let input = AnnotationInput {
        header: &picture.header,
        viewport: &picture.viewport,
        identity,
    };
    let [lines, ..] = annotation_lines(&layout, &input);
    lines.into_iter().next().map(|line| line.text)
}
