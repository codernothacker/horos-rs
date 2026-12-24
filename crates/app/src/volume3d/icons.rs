//! Icons for what the mouse does.

use super::scene::Tool;
use crate::theme::{Symbol, icon_stroke};
use eframe::egui::{Color32, Painter, Pos2, Shape, Stroke, vec2};

impl Symbol for Tool {
    fn draw(&self, painter: &Painter, center: Pos2, color: Color32) {
        let stroke = icon_stroke(color);
        let at = |x: f32, y: f32| center + vec2(x, y);
        let filled = |points: Vec<Pos2>| {
            painter.add(Shape::convex_polygon(points, color, Stroke::NONE));
        };
        // Parts of an ellipse, in degrees.
        let arc = |from: f32, to: f32, rx: f32, ry: f32| -> Vec<Pos2> {
            (0..=16)
                .map(|i| {
                    let a = (from + (to - from) * i as f32 / 16.0).to_radians();
                    at(rx * a.cos(), ry * a.sin())
                })
                .collect()
        };
        match self {
            Self::Turn => {
                painter.add(Shape::line(arc(-50.0, 250.0, 7.0, 3.6), stroke));
                painter.line_segment([at(0.0, -7.0), at(0.0, 7.0)], stroke);
                filled(vec![at(2.0, -4.6), at(7.6, -4.2), at(4.6, 0.2)]);
            }
            Self::Window => {
                painter.circle_stroke(center, 6.5, stroke);
                filled(arc(90.0, 270.0, 6.5, 6.5));
            }
            Self::Pan => {
                painter.line_segment([at(-6.0, 0.0), at(6.0, 0.0)], stroke);
                painter.line_segment([at(0.0, -6.0), at(0.0, 6.0)], stroke);
                for (x, y) in [(1.0, 0.0), (-1.0, 0.0), (0.0, 1.0), (0.0, -1.0)] {
                    let side = |s: f32| at(x * 5.0 + y * s, y * 5.0 + x * s);
                    filled(vec![at(x * 8.0, y * 8.0), side(2.6), side(-2.6)]);
                }
            }
            Self::Zoom => {
                painter.circle_stroke(at(-1.5, -1.5), 4.8, stroke);
                painter.line_segment([at(2.0, 2.0), at(6.8, 6.8)], stroke);
            }
            Self::Scissor => {
                painter.line_segment([at(-3.2, 2.6), at(5.0, -7.0)], stroke);
                painter.line_segment([at(3.2, 2.6), at(-5.0, -7.0)], stroke);
                for x in [-4.4, 4.4] {
                    painter.circle_stroke(at(x, 4.8), 2.4, stroke);
                }
            }
            // A bone with a cross.
            Self::Connected => {
                painter.line_segment([at(-3.0, 4.0), at(3.0, -2.0)], Stroke::new(3.4, color));
                for (x, y) in [(-5.6, 3.6), (-2.8, 6.4), (2.8, -4.4), (5.6, -1.6)] {
                    painter.circle_filled(at(x, y), 2.3, color);
                }
                painter.line_segment([at(-7.0, -6.6), at(-2.6, -2.2)], stroke);
                painter.line_segment([at(-2.6, -6.6), at(-7.0, -2.2)], stroke);
            }
        }
    }
}
