//! One image with what is written on it.

use crate::draw::{ImageOp, Op};
use crate::marks::{Mark, Place, Unseen};
use crate::page::{Layout, Scale, Scaling};
use crate::paper::{Rect, Surface};
use crate::text::{Mask, Typesetter};
use std::borrow::Cow;
use std::sync::Arc;
use viewer_engine::{
    AnnotationField, AnnotationInput, AnnotationLayout, AnnotationLine, COVERED, COVERED_BY_FILE,
    Clut, Corner, Covering, FitLine, Fitted, FrameHeader, FrameMaker, Identity, ImageInfo,
    Interpolation, JoinedHow, LoadedFrame, Rect as Area, ViewTransform, Viewport, Zoom,
    annotation_lines, color_table, fit_text, header_edge_labels, scale_bar,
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
/// Size of the side letters, in that of other text.
const LETTER: f64 = 1.3;
/// Room below the label of the scale bar, mm.
const BAR: f64 = 2.2;

/// An image to print, and how.
#[derive(Clone, Debug)]
pub struct Picture {
    pub source: FrameRef,
    /// As the source of the pixels gives it. The image is left out when that has another one
    /// by the time the page is drawn.
    pub header: Arc<FrameHeader>,
    /// For an image that is not in a file: makes it, with this header.
    pub maker: Option<Arc<dyn FrameMaker>>,
    /// Shows this image: window, colours, turns, zoom. Its size must be that on the screen;
    /// with 1 x 1 or less the whole image is shown instead of an enlarged part. For a series,
    /// one with the window of its first image already chosen, see [`Viewport::set_image`].
    pub viewport: Viewport,
    /// Measurements and drawings of the user, those of each ROI together.
    pub marks: Arc<[Vec<Mark>]>,
    /// Names and texts of ROIs that are left out because they may name the patient. The page
    /// says so.
    pub withheld: usize,
    /// The shutter that is on. What it covers is not seen, drawings of the file included. One of
    /// the user is said on the image.
    pub shutter: Option<Covering>,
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
    let mut image = Box::new(image(rect, &viewport, view, loaded, layout.overlays));
    let shutter = picture.shutter.as_ref();
    image.cover = shutter.and_then(|s| s.cover(&loaded.header));
    let covered = shutter.filter(|_| image.cover.is_some()).map(|s| s.by_hand);
    let place_of_image = writer.ops.len();
    outline(writer, rect);

    let size = text_size(rect);
    let notes = notes(
        &loaded.header,
        scale,
        &view,
        rect,
        !picture.marks.is_empty(),
        covered,
    );
    let drawn = Drawn {
        rect,
        header: &loaded.header,
        view: &view,
        size,
        notes: &notes,
    };
    let marks = Place {
        rect,
        to_paper: view.pixel_to_screen([rect.width, rect.height]),
        to_pixel: view.screen_to_pixel([rect.width, rect.height]),
        size,
        marks: &picture.marks,
    };
    let letters = drawn.letters(writer.texts);
    let fixed = drawn.fixed(writer.texts, &letters, layout);
    let (labels, _) = marks.plan(writer.texts, &fixed);
    marks.draw(writer, &mut |writer, area| shade(writer, &image, area));
    marks.write(writer, &labels);
    let labels: Vec<Rect> = labels.iter().map(|l| l.rect).collect();
    drawn.write(writer, &viewport, &image, layout, &letters, &labels);
    writer.ops.insert(place_of_image, Op::Image(image));
    true
}

/// The viewport with what the header says of the image.
fn with_header(picture: &Picture) -> Viewport {
    let header = &*picture.header;
    let info = ImageInfo {
        size: [header.width, header.height],
        pixel_aspect: header.pixel_aspect,
        window: None,
        function: VoiFunction::default(),
        lut_range: None,
        range: None,
        usual: None,
        fractional: false,
    };
    let frame = picture.viewport.state().frame;
    picture.viewport.showing(frame, info)
}

/// As [`compose`] places the image. It is not read for this.
pub(crate) fn seen(rect: Rect, picture: &Picture, layout: &Layout) -> Option<ViewTransform> {
    let header = &*picture.header;
    let scale = scale(header, layout.scaling);
    let size = [rect.width, rect.height];
    view(&with_header(picture), header, scale, size)
}

/// What will be missing of the drawings of the user. The image is not read for this.
pub(crate) fn unseen(
    texts: &mut Typesetter,
    rect: Rect,
    picture: &Picture,
    layout: &Layout,
) -> Unseen {
    if picture.marks.is_empty() {
        return Unseen::default();
    }
    let header = &*picture.header;
    let viewport = with_header(picture);
    let scale = scale(header, layout.scaling);
    let Some(view) = view(&viewport, header, scale, [rect.width, rect.height]) else {
        return Unseen {
            outside: picture.marks.len(),
            no_room: 0,
        };
    };
    let shutter = picture.shutter.as_ref();
    let covered = shutter.filter(|s| s.cover(header).is_some());
    let covered = covered.map(|s| s.by_hand);
    let drawn = Drawn {
        rect,
        header,
        view: &view,
        size: text_size(rect),
        notes: &notes(header, scale, &view, rect, true, covered),
    };
    let marks = Place {
        rect,
        to_paper: view.pixel_to_screen([rect.width, rect.height]),
        to_pixel: view.screen_to_pixel([rect.width, rect.height]),
        size: drawn.size,
        marks: &picture.marks,
    };
    let letters = drawn.letters(texts);
    let fixed = drawn.fixed(texts, &letters, layout);
    marks.plan(texts, &fixed).1
}

/// Font size on an image, mm.
pub(crate) fn text_size(rect: Rect) -> f64 {
    (rect.width.min(rect.height) / 28.0).clamp(1.4, 2.7)
}

/// What has to be said about an image. `covered` is whether the user did it, and not the file.
fn notes(
    header: &FrameHeader,
    scale: Scale,
    view: &ViewTransform,
    rect: Rect,
    marks: bool,
    covered: Option<bool>,
) -> Vec<Cow<'static, str>> {
    let to_paper = view.pixel_to_screen([rect.width, rect.height]);
    // Anything of the image beyond the edges?
    let [w, h] = [header.width, header.height].map(f64::from);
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
    let mut notes: Vec<Cow<'static, str>> = Vec::new();
    let computed = header.joined.as_ref().map(|j| j.how) == Some(JoinedHow::Computed);
    match scale {
        Scale::Unknown if computed => notes.push("Not to scale: no single scale in it".into()),
        Scale::Unknown => notes.push("Not to scale: size of the pixels unknown".into()),
        Scale::TrueAtDetector => {
            notes.push("True size at the detector, not in the patient".into());
        }
        Scale::True | Scale::Fitted => {}
    }
    if header.by_hand {
        notes.push("Size of the pixels calibrated by hand".into());
    }
    if header.changed {
        notes.push(viewer_engine::CHANGED.into());
    }
    notes.extend(header.done_to_it().into_iter().map(Cow::Owned));
    let edits = header.edits.as_ref().is_some_and(|e| e.changes_pixels());
    if marks && (edits || header.joined.is_some() && !computed) {
        notes.push("ROIs measure the values before these changes".into());
    }
    if let Some(by_hand) = covered {
        let text = if by_hand { COVERED } else { COVERED_BY_FILE };
        notes.push(text.into());
    }
    if cut {
        notes.push("Part of the image".into());
    }
    notes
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
        cover: None,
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
    /// In mm of paper.
    view: &'a ViewTransform,
    size: f64,
    notes: &'a [Cow<'static, str>],
}

/// Tells a side of the patient.
struct Letter {
    text: String,
    area: Rect,
}

impl Drawn<'_> {
    fn letters(&self, texts: &mut Typesetter) -> Vec<Letter> {
        let inner = self.rect.inset(EDGE);
        let letters = header_edge_labels(self.header, self.view);
        let size = self.size * LETTER;
        let high = size * LINE;
        let (middle, down) = (
            inner.x + inner.width / 2.0,
            inner.y + (inner.height - high) / 2.0,
        );
        let all = [
            (letters.left, inner.x, down, 0.0),
            (letters.right, inner.right(), down, 1.0),
            (letters.top, middle, inner.y, 0.5),
            (letters.bottom, middle, inner.bottom() - high, 0.5),
        ];
        let all = all.into_iter().filter(|l| !l.0.is_empty());
        all.map(|(text, x, y, align)| {
            let width = texts.width(&text, size);
            let area = Rect {
                x: x - align * width,
                y,
                width,
                height: high,
            };
            Letter { text, area }
        })
        .collect()
    }

    /// The scale bar, its length and text.
    fn bar(&self) -> Option<(f64, String)> {
        let bar = scale_bar(known(self.header)?, self.view, self.rect.width / 3.0)?;
        let label = bar.label + self.header.about_lengths();
        Some((bar.pixels, label))
    }

    /// Where no text of an ROI may be: letters, scale bar, notes, and usually the window.
    fn fixed(&self, texts: &mut Typesetter, letters: &[Letter], layout: &Layout) -> Vec<Rect> {
        let (inner, step) = (self.rect.inset(EDGE), self.size * LINE);
        let mut fixed: Vec<Rect> = letters.iter().map(|l| l.area).collect();
        if let Some((length, label)) = self.bar() {
            let width = texts.width(&label, self.size).max(length);
            let height = step + BAR;
            fixed.push(Rect {
                x: inner.right() - width,
                y: inner.bottom() - height,
                width,
                height,
            });
        }
        let small = self.rect.width.min(self.rect.height) < SMALL;
        let lines = if layout.text && !small { 3 } else { 0 } + self.notes.len();
        if lines > 0 {
            let widths = self.notes.iter().map(|n| texts.width(n, self.size));
            let width = widths.fold(8.0 * self.size, f64::max);
            let height = lines as f64 * step;
            fixed.push(Rect {
                x: inner.x,
                y: inner.bottom() - height,
                width: width.min(inner.width),
                height,
            });
        }
        fixed
    }

    /// Letters, corners and scale bar, in the way of the viewer. They make room for `labels`.
    fn write(
        &self,
        writer: &mut Writer,
        viewport: &Viewport,
        image: &ImageOp,
        layout: &Layout,
        letters: &[Letter],
        labels: &[Rect],
    ) {
        let (rect, size) = (self.rect, self.size);
        let step = size * LINE;
        let inner = rect.inset(EDGE);
        let mut style = Style {
            size: size * LETTER,
            color: WHITE,
            halo: true,
        };
        for letter in letters {
            shade(writer, image, letter.area);
            let at = [letter.area.x, letter.area.y];
            writer.text(at, 0.0, &letter.text, &style, rect);
        }
        let taken = letters.iter().map(|l| &l.area).chain(labels);
        let taken = taken.map(|r| Area {
            x: r.x,
            y: r.y,
            width: r.width,
            height: r.height,
        });
        let taken: Vec<Area> = taken.collect();
        style.size = size;

        let mut lines: [Vec<AnnotationLine>; 4] = Default::default();
        if layout.text {
            let input = AnnotationInput {
                header: self.header,
                viewport,
                identity: layout.identity,
            };
            lines = annotation_lines(&fields(self.header, rect.width >= NAMED), &input);
        }
        let always = self.notes.len();
        let notes = self.notes.iter().map(|note| AnnotationLine {
            text: note.clone().into_owned(),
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
        let bar = self.bar().map(|(length, label)| {
            lines[3].push(FitLine {
                size: [texts.width(&label, size).max(length), step + BAR],
                // It has to be there, as the page may not be to scale.
                rank: 0,
                text: label,
            });
            (lines[3].len() - 1, length)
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
                needed || is_empty(image, place(line))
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
                    if share(image, area, |v| v < 0.12) <= 0.97 {
                        shade(writer, image, area);
                    }
                }
                continue;
            }
            if let Some(area) = lines.reduce(|a, b| a.join(&b)) {
                shade(writer, image, area);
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

/// The corners of the viewer with the places that the user has chosen, without the zoom and the size of the view. They are those of the
/// screen, and mean nothing on paper and in a file.
fn fields(header: &FrameHeader, patient: bool) -> AnnotationLayout {
    let modality = header.file.modality.as_deref();
    let mut fields = viewer_engine::own().texts.layout(modality);
    fields.retain(|f| {
        let screen = matches!(f, AnnotationField::Zoom | AnnotationField::ViewSize);
        !screen && (patient || !f.is_of_series())
    });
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_is_said_about_the_screen() {
        for patient in [true, false] {
            let AnnotationLayout {
                top_left,
                top_right,
                bottom_left,
                bottom_right,
            } = fields(&FrameHeader::default(), patient);
            let all: Vec<_> = [top_left, top_right, bottom_left, bottom_right]
                .into_iter()
                .flatten()
                .flatten()
                .collect();
            assert!(all.contains(&AnnotationField::ImageSize));
            assert!(all.contains(&AnnotationField::Window));
            assert!(!all.contains(&AnnotationField::ViewSize));
            assert!(!all.contains(&AnnotationField::Zoom));
        }
        // As the user has placed them, and only for this modality.
        let mut own = viewer_engine::Own::default();
        let mut layout = AnnotationLayout::default();
        layout.put(AnnotationField::Window, Some(3));
        layout.put(AnnotationField::ImageSize, None);
        layout.put(AnnotationField::PatientName, None);
        own.texts.by_modality.insert("CT".into(), layout);
        own.install();
        let place = |modality: &str, field, patient| {
            let mut header = FrameHeader::default();
            std::sync::Arc::make_mut(&mut header.file).modality = Some(modality.into());
            fields(&header, patient).place(field).map(|p| p[0])
        };
        assert_eq!(place("CT", AnnotationField::Window, true), Some(3));
        assert_eq!(place("CT", AnnotationField::ImageSize, true), None);
        assert!(place("CT", AnnotationField::PatientName, true).is_some());
        assert_eq!(place("MR", AnnotationField::Window, true), Some(0));
        assert!(place("MR", AnnotationField::ImageSize, true).is_some());
        viewer_engine::Own::default().install();
    }
}
