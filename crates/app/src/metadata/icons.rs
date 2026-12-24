//! Icons of the list of elements.

use crate::theme::{Symbol, icon_stroke};
use eframe::egui::{Color32, Painter, Pos2, Rect, Shape, Stroke, StrokeKind, vec2};

#[derive(Clone, Copy, Debug)]
pub enum Icon {
    /// Lines of a list, of which some belong to others.
    Tree,
    Expand,
    Collapse,
    Save,
    /// To the image before, or the next one.
    Step(bool),
    Dock,
    OwnWindow,
}

impl Symbol for Icon {
    fn draw(&self, painter: &Painter, center: Pos2, color: Color32) {
        let stroke = icon_stroke(color);
        let at = |x: f32, y: f32| center + vec2(x, y);
        let line = |a: Pos2, b: Pos2| {
            painter.line_segment([a, b], stroke);
        };
        let square = Rect::from_center_size(center, vec2(13.0, 13.0));
        match *self {
            Self::Tree => {
                painter.rect_stroke(square, 1.5, stroke, StrokeKind::Middle);
                for (y, left) in [(-3.5, -4.0), (0.0, -1.0), (3.5, -1.0)] {
                    painter.circle_filled(at(left, y), 1.0, color);
                    line(at(left + 2.2, y), at(4.5, y));
                }
            }
            Self::Expand | Self::Collapse => {
                painter.circle_stroke(center, 6.5, stroke);
                line(at(-3.5, 0.0), at(3.5, 0.0));
                if matches!(self, Self::Expand) {
                    line(at(0.0, -3.5), at(0.0, 3.5));
                }
            }
            Self::Save => {
                let sheet = vec![
                    at(-5.0, -7.0),
                    at(2.0, -7.0),
                    at(5.0, -4.0),
                    at(5.0, 7.0),
                    at(-5.0, 7.0),
                ];
                painter.add(Shape::closed_line(sheet, stroke));
                for (y, right) in [(-2.5, 1.5), (0.5, 2.5), (3.5, 2.5)] {
                    line(at(-2.5, y), at(right, y));
                }
            }
            Self::Step(next) => {
                let s = if next { 1.0 } else { -1.0 };
                let tip = vec![at(4.5 * s, 0.0), at(-3.5 * s, -5.0), at(-3.5 * s, 5.0)];
                painter.add(Shape::convex_polygon(tip, color, Stroke::NONE));
            }
            Self::Dock => {
                painter.rect_stroke(square, 1.0, stroke, StrokeKind::Middle);
                let inner = Rect::from_min_max(at(-6.5, 0.0), at(1.0, 6.5));
                painter.rect_filled(inner, 0.0, color);
            }
            Self::OwnWindow => {
                let back = Rect::from_min_max(at(-6.5, -2.0), at(3.0, 6.5));
                painter.rect_stroke(back, 1.0, stroke, StrokeKind::Middle);
                line(at(-1.0, 1.0), at(6.0, -6.0));
                painter.add(Shape::line(
                    vec![at(1.5, -6.5), at(6.5, -6.5), at(6.5, -1.5)],
                    stroke,
                ));
            }
        }
    }
}
