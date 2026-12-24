//! Text on images.

use super::Settings;
use crate::look::{self, Weight};
use crate::theme::{self, font};
use eframe::egui::text::{LayoutJob, TextWrapping};
use eframe::egui::{Align2, Color32, Galley, Painter, Pos2, Rect, Stroke, pos2, vec2};
use std::sync::Arc;
use viewer_engine::{
    AnnotationField, AnnotationInput, AnnotationLayout, AnnotationLine, Corner, FitLine,
    FrameHeader, Identity, Rect as Area, ViewTransform, Viewport, annotation_field,
    annotation_lines, fit_text, header_edge_labels, scale_bar,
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
    outlined(painter, at, align, galley, color)
}

/// The same for text that is laid out already.
pub fn outlined(
    painter: &Painter,
    at: Pos2,
    align: Align2,
    galley: Arc<Galley>,
    color: Color32,
) -> Rect {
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

/// What the images say about their study when they say little.
pub struct Title {
    /// The date in words, or "Today".
    pub title: String,
    /// The date.
    pub day: String,
    /// The name, and the ID with the birth date. `None` where it is already, or must not be.
    pub who: Option<(String, String)>,
    pub color: Color32,
}

/// What is written on one image.
pub struct ImageText<'a> {
    /// Only this, and where, which image and its window. Otherwise the corners have all.
    pub title: Option<&'a Title>,
    /// Its description.
    pub series: String,
    /// What floats above the images.
    pub obstacles: Vec<Rect>,
    /// Where nothing else is at the edges.
    pub free: Rect,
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

impl ImageText<'_> {
    /// Returns every text that was drawn and its place.
    pub fn draw(&self, painter: &Painter, rect: Rect) -> Vec<(String, Rect)> {
        let Some(view) = self.viewport.view() else {
            return Vec::new();
        };
        if let Some(title) = self.title {
            return self.simple(painter, rect, title, &view);
        }
        let rect = self.free;
        let small = rect.width() < 300.0 || rect.height() < 240.0;
        let size = if small { 10.5 } else { 12.0 };
        let step = size + 3.0;
        // Frames are at the edge.
        let mut inner = rect.shrink(8.0);
        inner.max.x -= self.right;
        let width = |text: &str, size: f32| {
            painter
                .layout_no_wrap(text.to_owned(), font(size), theme::ANNOTATION)
                .size()
                .x
        };

        let mut written = Vec::new();
        let mut taken = self.taken.clone();
        taken.extend(self.obstacles.iter().filter(|o| o.intersects(rect)));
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

        if !self.repeated {
            let (label, places) = self.rulers(painter, rect, size);
            taken.extend(places);
            written.extend(label);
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
            top_right.clear();
            bottom_right.clear();
            top_left.retain(|line| line.rank == 0);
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
        // The value under the pointer comes last, so that the lines above it do not move.
        let probe = self.probe.as_ref();
        if let Some(text) = probe.filter(|_| !self.settings.graphic_only) {
            top_left.push(AnnotationLine {
                text: text.clone(),
                rank: 4,
            });
        }
        let fit = |line: AnnotationLine| FitLine {
            size: [width(&line.text, size).into(), step.into()],
            rank: line.rank,
            text: line.text,
        };
        let lines = [top_left, top_right, bottom_left, bottom_right]
            .map(|l| l.into_iter().map(fit).collect());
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
            written.push((line.text, place));
        }
        written
    }

    /// Who and when at the top, how large at the bottom left, which image and its window at the
    /// bottom right.
    fn simple(
        &self,
        painter: &Painter,
        rect: Rect,
        title: &Title,
        view: &ViewTransform,
    ) -> Vec<(String, Rect)> {
        let free = self.free;
        let (large, body) = match free.width().min(free.height() * 1.6) {
            w if w >= 480.0 => (look::TITLE, look::NOTE),
            w if w >= 330.0 => (18.0, look::SMALL),
            _ => (13.0, 11.0),
        };
        let mut out = Out {
            painter,
            obstacles: &self.obstacles,
            written: Vec::new(),
        };
        let edge = if large > 20.0 { 14.0 } else { 7.0 };
        let inner = free.shrink(edge);
        let whole = inner.width();
        let line = |words: &str, size, weight, color: Color32, width: f32| {
            let mut job =
                LayoutJob::simple_singleline(words.to_owned(), look::text(size, weight), color);
            job.wrap = TextWrapping::truncate_at_width(width.max(20.0));
            painter.layout_job(job)
        };
        let dim = Color32::from_rgb(0xd2, 0xd8, 0xe0);

        let letters = header_edge_labels(self.header, view);
        let letter = if large > 20.0 { 19.0 } else { 14.0 };
        for (text, align) in [
            (letters.left, Align2::LEFT_CENTER),
            (letters.right, Align2::RIGHT_CENTER),
            (letters.top, Align2::CENTER_TOP),
            (letters.bottom, Align2::CENTER_BOTTOM),
        ] {
            if !text.is_empty() {
                let color = theme::ANNOTATION;
                let galley = line(&text, letter, Weight::Semi, color, whole);
                let mut inner = inner;
                if align == Align2::RIGHT_CENTER {
                    // Beside the bar with the colours.
                    *inner.right_mut() -= self.right;
                }
                let place = align.anchor_size(align.pos_in_rect(&inner), galley.size());
                let place = if align == Align2::CENTER_BOTTOM {
                    out.dodge(place)
                } else {
                    place
                };
                out.put(align.pos_in_rect(&place), align, galley, color);
            }
        }

        let mut top = inner.top();
        let mut right = inner.top();
        if !self.repeated {
            // Who it is comes first, and is never cut.
            let who = title.who.iter();
            let who = who.flat_map(|(name, about)| {
                [
                    (name, Weight::Semi, theme::ANNOTATION),
                    (about, Weight::Medium, dim),
                ]
            });
            let mut widest: f32 = 0.0;
            let who: Vec<_> = who
                .filter(|w| !w.0.is_empty())
                .map(|(words, weight, color)| {
                    let job = LayoutJob::simple(
                        words.clone(),
                        look::text(body, weight),
                        color,
                        whole.max(40.0),
                    );
                    let galley = painter.layout_job(job);
                    widest = widest.max(galley.size().x);
                    (galley, color)
                })
                .collect();
            let day = line(
                &title.title,
                large,
                Weight::Bold,
                Color32::WHITE,
                whole - 24.0,
            );
            // Below each other where they do not fit beside each other.
            let beside = widest + day.size().x + 48.0 <= whole;
            for (galley, color) in who {
                let height = galley.size().y;
                let at = pos2(inner.right(), right);
                out.put(at, Align2::RIGHT_TOP, galley, color);
                right += height;
            }
            if !beside {
                top = right;
            }
            let dot = (large * 0.24).max(3.5);
            let height = day.size().y;
            let at = pos2(inner.left() + dot, top + height / 2.0);
            painter.circle_filled(at, dot + 1.0, Color32::BLACK);
            painter.circle_filled(at, dot, title.color);
            let left = inner.left() + 2.0 * dot + large * 0.4;
            let room = |right: f32| if beside { right - widest - 24.0 } else { right };
            out.put(pos2(left, top), Align2::LEFT_TOP, day, Color32::WHITE);
            top += height;
            let series = &self.series;
            let about = if title.title == title.day || title.title != "Today" {
                series.clone()
            } else {
                format!("{}, {series}", title.day)
            };
            let about = line(
                &about,
                body,
                Weight::Medium,
                dim,
                room(inner.right()) - left,
            );
            let height = about.size().y;
            out.put(pos2(left, top), Align2::LEFT_TOP, about, dim);
            top += height + 2.0;
            let probe = self.probe.iter().filter(|p| !p.trim().is_empty());
            let more = self.more.iter().map(|l| &l.text).chain(probe);
            for words in more {
                let galley = line(words, body, Weight::Medium, dim, room(inner.right()) - left);
                let height = galley.size().y;
                out.put(pos2(left, top), Align2::LEFT_TOP, galley, dim);
                top += height;
            }
        }

        // The lowest corners are beside the controls, not above them.
        let low = if self.repeated {
            inner
        } else {
            rect.shrink2(vec2(edge.max(10.0) + 8.0, edge))
        };
        let low = Rect::from_min_max(pos2(inner.left().min(low.left()), low.top()), low.max);
        let mut lines = Vec::new();
        if !self.repeated {
            let input = AnnotationInput {
                header: self.header,
                viewport: self.viewport,
                identity: Identity::Hide,
            };
            lines.extend(annotation_field(AnnotationField::Window, &input).map(|w| (w, dim)));
            lines.extend(annotation_field(AnnotationField::Rotation, &input).map(|w| (w, dim)));
        }
        let state = self.viewport.state();
        let number = format!("{} of {}", state.frame + 1, self.viewport.frame_count());
        lines.push((number, Color32::WHITE));
        let lines: Vec<_> = lines
            .into_iter()
            .map(|(words, color)| {
                let weight = if color == Color32::WHITE {
                    Weight::Semi
                } else {
                    Weight::Medium
                };
                (line(&words, body, weight, color, whole * 0.6), color)
            })
            .collect();
        let size = vec2(
            lines.iter().map(|l| l.0.size().x).fold(0.0, f32::max),
            lines.iter().map(|l| l.0.size().y).sum(),
        );
        let at = low.right_bottom() - vec2(self.right, 0.0);
        let block = out.dodge(Align2::RIGHT_BOTTOM.anchor_size(at, size));
        let mut bottom = block.bottom();
        for (galley, color) in lines {
            let height = galley.size().y;
            let at = pos2(block.right(), bottom);
            out.put(at, Align2::RIGHT_BOTTOM, galley, color);
            bottom -= height;
        }
        if !self.repeated {
            self.scale(&mut out, low, view, body);
        }
        out.written
    }

    /// A line of a round length at the bottom left.
    fn scale(&self, out: &mut Out, low: Rect, view: &ViewTransform, size: f32) {
        let Some(spacing) = self.header.pixel_spacing else {
            return;
        };
        let room = f64::from((low.width() * 0.3).min(150.0)) * self.scale;
        let Some(bar) = scale_bar(spacing, view, room) else {
            return;
        };
        let length = (bar.pixels / self.scale) as f32;
        let label = if self.header.spacing_at_detector {
            format!("{} at the detector", bar.label)
        } else {
            bar.label
        };
        let color = Color32::WHITE;
        let font = look::text(size, Weight::Semi);
        let label = out.painter.layout_no_wrap(label, font, color);
        let space = vec2(length.max(label.size().x), label.size().y + 9.0);
        let place = out.dodge(Align2::LEFT_BOTTOM.anchor_size(low.left_bottom(), space));
        let y = place.top() + 5.0;
        let (a, b) = (pos2(place.left(), y), pos2(place.left() + length, y));
        for (width, color) in [(3.5, Color32::BLACK), (1.5, theme::ANNOTATION)] {
            let line = Stroke::new(width, color);
            out.painter.line_segment([a, b], line);
            for end in [a, b] {
                out.painter.line_segment([end, end - vec2(0.0, 6.0)], line);
            }
        }
        out.put(place.left_bottom(), Align2::LEFT_BOTTOM, label, color);
    }

    /// Below the middle of the image and at its left. Returns the text and the places.
    fn rulers(
        &self,
        painter: &Painter,
        rect: Rect,
        size: f32,
    ) -> (Option<(String, Rect)>, Vec<Rect>) {
        let none = (None, Vec::new());
        let (Some(spacing), Some(view)) = (self.header.pixel_spacing, self.viewport.view()) else {
            return none;
        };
        // Ten centimetres, or less when they do not fit.
        let usual = 100.0 * view.zoom / spacing[0];
        let room = f64::from(rect.width()) * self.scale * 0.4;
        let Some(bar) = scale_bar(spacing, &view, room.min(usual)) else {
            return none;
        };
        let length = (bar.pixels / self.scale) as f32;
        let label = if self.header.spacing_at_detector {
            format!("{} at the detector", bar.label)
        } else {
            bar.label
        };
        let middle = pos2(rect.center().x, rect.bottom() - 28.0);
        let half = vec2(length / 2.0, 0.0);
        ruler(painter, middle - half, middle + half);
        let mut places = vec![Rect::from_center_size(middle, vec2(length + 6.0, 12.0))];
        // Beside the ruler, or above it when the side has no room.
        let width = painter
            .layout_no_wrap(label.clone(), font(size), theme::RULER)
            .size()
            .x;
        let (at, align) = if middle.x + half.x + 6.0 + width < rect.right() - 6.0 - self.right {
            (middle + half + vec2(6.0, 0.0), Align2::LEFT_CENTER)
        } else {
            (middle - vec2(0.0, 7.0), Align2::CENTER_BOTTOM)
        };
        let place = image_text(painter, at, align, &label, size, theme::RULER);
        places.push(place);
        // The corners need the rest of the height.
        if rect.height() > length + 12.0 * size {
            let middle = pos2(rect.left() + 32.0, rect.center().y);
            let half = vec2(0.0, length / 2.0);
            ruler(painter, middle - half, middle + half);
            places.push(Rect::from_center_size(middle, vec2(12.0, length + 6.0)));
        }
        (Some((label, place)), places)
    }
}

/// Text that goes out of the way.
struct Out<'a> {
    painter: &'a Painter,
    obstacles: &'a [Rect],
    written: Vec<(String, Rect)>,
}

impl Out<'_> {
    fn put(&mut self, at: Pos2, align: Align2, galley: Arc<Galley>, color: Color32) {
        let text = galley.text().to_owned();
        let place = outlined(self.painter, at, align, galley, color);
        self.written.push((text, place));
    }

    /// Up, until nothing else is there.
    fn dodge(&self, mut place: Rect) -> Rect {
        for _ in 0..8 {
            let near = place.expand(4.0);
            let mut there = self.obstacles.iter().filter(|o| o.intersects(near));
            let Some(top) = there.next().map(|o| o.top()) else {
                break;
            };
            place = place.translate(vec2(0.0, top - 6.0 - place.bottom()));
        }
        place
    }
}

/// A line with eleven marks, the first, middle and last of them longer.
fn ruler(painter: &Painter, from: Pos2, to: Pos2) {
    let across = (to - from).normalized().rot90();
    for (width, color) in [(3.0, Color32::BLACK), (1.0, theme::RULER)] {
        let line = Stroke::new(width, color);
        painter.line_segment([from, to], line);
        for i in 0..=10_u8 {
            let at = from + (to - from) * (f32::from(i) / 10.0);
            let long = if i % 5 == 0 { 5.0 } else { 2.5 };
            painter.line_segment([at - across * long, at + across * long], line);
        }
    }
}
