//! Text on images.

use super::Settings;
use crate::theme::{self, font};
use eframe::egui::{Align2, Color32, Painter, Pos2, Rect, Stroke, pos2, vec2};
use std::sync::Arc;
use viewer_engine::{
    AnnotationInput, AnnotationLayout, AnnotationLine, Corner, FitLine, FrameHeader, Identity,
    Rect as Area, Viewport, annotation_lines, fit_text, header_edge_labels, scale_bar,
};

/// Text that stays readable on any image, white ones too.
pub fn image_text(
    painter: &Painter,
    at: Pos2,
    align: Align2,
    text: impl ToString,
    size: f32,
    color: Color32,
) -> Rect {
    let galley = painter.layout_no_wrap(text.to_string(), font(size), color);
    let rect = align.anchor_size(at, galley.size());
    // Whole pixels, about a point wide, so that the outline is not washed out.
    let scale = painter.pixels_per_point();
    let px = scale.round().max(1.0) / scale;
    for (x, y) in [
        (1.0, 0.0),
        (-1.0, 0.0),
        (0.0, 1.0),
        (0.0, -1.0),
        (1.0, 1.0),
        (-1.0, 1.0),
        (1.0, -1.0),
        (-1.0, -1.0),
    ] {
        let at = rect.min + vec2(x, y) * px;
        painter.galley_with_override_text_color(at, Arc::clone(&galley), Color32::BLACK);
    }
    painter.galley(rect.min, galley, color);
    rect
}

/// What is written on one image.
pub struct ImageText<'a> {
    pub header: &'a FrameHeader,
    /// As the image is shown.
    pub viewport: &'a Viewport,
    pub settings: &'a Settings,
    /// Several images of a series side by side do not all repeat who and what it is.
    pub repeated: bool,
    /// The value under the pointer.
    pub probe: Option<String>,
    /// Lines above the others at the bottom left.
    pub more: Vec<AnnotationLine>,
    /// Places that something else needs, in points.
    pub taken: Vec<Rect>,
    /// Kept free at the right edge.
    pub right: f32,
    /// Screen pixels per point.
    pub scale: f64,
}

/// Space between texts beside each other.
const GAP: f64 = 6.0;
/// Room below the label of the scale bar.
const BAR: f32 = 9.0;

impl ImageText<'_> {
    /// Returns every text that was drawn and its place.
    pub fn draw(&self, painter: &Painter, rect: Rect) -> Vec<(String, Rect)> {
        let Some(view) = self.viewport.view() else {
            return Vec::new();
        };
        let small = rect.width() < 300.0 || rect.height() < 240.0;
        let size = if small { 10.5 } else { 12.0 };
        let step = size + 3.0;
        let mut inner = rect.shrink(6.0);
        inner.max.x -= self.right;
        let width = |text: &str, size: f32| {
            painter
                .layout_no_wrap(text.to_owned(), font(size), theme::ANNOTATION)
                .size()
                .x
        };

        let mut written = Vec::new();
        let mut taken = self.taken.clone();
        let letters = header_edge_labels(self.header, &view);
        let letter = if small { 12.0 } else { 14.0 };
        for (text, align) in [
            (letters.left, Align2::LEFT_CENTER),
            (letters.right, Align2::RIGHT_CENTER),
            (letters.top, Align2::CENTER_TOP),
            (letters.bottom, Align2::CENTER_BOTTOM),
        ] {
            if text.is_empty() {
                continue;
            }
            let at = align.pos_in_rect(&inner);
            let place = image_text(painter, at, align, &text, letter, theme::ANNOTATION);
            taken.push(place);
            written.push((text, place));
        }

        let input = AnnotationInput {
            header: self.header,
            viewport: self.viewport,
            identity: if self.settings.hide_identity {
                Identity::Hide
            } else {
                Identity::Show
            },
        };
        let [
            mut top_left,
            mut top_right,
            mut bottom_left,
            mut bottom_right,
        ] = annotation_lines(&AnnotationLayout::default(), &input);
        if self.repeated {
            top_left.clear();
            top_right.clear();
            bottom_right.clear();
            bottom_left.retain(|line| line.rank == 0);
        }
        if self.settings.graphic_only {
            for corner in [
                &mut top_left,
                &mut top_right,
                &mut bottom_left,
                &mut bottom_right,
            ] {
                corner.clear();
            }
        }
        bottom_left.splice(0..0, self.more.iter().cloned());
        // The value under the pointer comes last, so that the lines below it do not move.
        let probe = self.probe.as_ref();
        if let Some(text) = probe.filter(|_| !self.settings.graphic_only) {
            let line = AnnotationLine {
                text: text.clone(),
                rank: 4,
            };
            bottom_left.insert(0, line);
        }
        let fit = |line: AnnotationLine| FitLine {
            size: [width(&line.text, size).into(), step.into()],
            rank: line.rank,
            text: line.text,
        };
        let mut lines = [top_left, top_right, bottom_left, bottom_right]
            .map(|l| l.into_iter().map(fit).collect());
        let bar = (!self.repeated).then(|| self.bar(rect)).flatten();
        if let Some((length, label)) = &bar {
            let [_, _, _, last]: &mut [Vec<FitLine>; 4] = &mut lines;
            last.push(FitLine {
                size: [
                    f64::from(width(label, size).max(*length)),
                    f64::from(step + BAR),
                ],
                rank: 5,
                text: label.clone(),
            });
        }
        let bar_at = lines[3].len().wrapping_sub(1);

        let to_area = |r: &Rect| Area {
            x: r.left().into(),
            y: r.top().into(),
            width: r.width().into(),
            height: r.height().into(),
        };
        let taken: Vec<Area> = taken.iter().map(to_area).collect();
        let measure = |text: &str| f64::from(width(text, size));
        for line in fit_text(to_area(&inner), &lines, &taken, GAP, measure) {
            let align = match line.corner {
                Corner::TopLeft | Corner::BottomLeft => Align2::LEFT_TOP,
                Corner::TopRight | Corner::BottomRight => Align2::RIGHT_TOP,
            };
            let r = line.rect;
            let place = Rect::from_min_size(
                pos2(r.x as f32, r.y as f32),
                vec2(r.width as f32, r.height as f32),
            );
            let at = align.pos_in_rect(&place);
            image_text(painter, at, align, &line.text, size, theme::ANNOTATION);
            if let Some((length, _)) = &bar
                && line.corner == Corner::BottomRight
                && line.index == bar_at
            {
                draw_bar(painter, place.right_bottom() - vec2(0.0, 2.0), *length);
            }
            written.push((line.text, place));
        }
        written
    }

    /// Length in points and label of the scale bar.
    fn bar(&self, rect: Rect) -> Option<(f32, String)> {
        let spacing = self.header.pixel_spacing?;
        let view = self.viewport.view()?;
        let bar = scale_bar(spacing, &view, f64::from(rect.width()) * self.scale / 4.0)?;
        let label = if self.header.spacing_at_detector {
            format!("{} at the detector", bar.label)
        } else {
            bar.label
        };
        Some(((bar.pixels / self.scale) as f32, label))
    }
}

fn draw_bar(painter: &Painter, end: Pos2, length: f32) {
    let start = end - vec2(length, 0.0);
    for (width, color) in [(3.5, Color32::BLACK), (1.2, theme::ANNOTATION)] {
        let line = Stroke::new(width, color);
        painter.line_segment([start, end], line);
        for x in [start, end] {
            painter.line_segment([x, x - vec2(0.0, 5.0)], line);
        }
    }
}
