//! Icons for what the mouse does.

use super::scene::{Panel, Tool};
use crate::theme::{Symbol, icon_stroke};
use eframe::egui::{Color32, Painter, Pos2, Rect, Shape, Stroke, StrokeKind, vec2};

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
            Self::Roll => {
                painter.add(Shape::line(arc(-60.0, 210.0, 6.4, 6.4), stroke));
                filled(vec![at(-0.6, -8.2), at(-0.6, -2.4), at(5.4, -5.4)]);
            }
            Self::Scissor => {
                painter.line_segment([at(-3.2, 2.6), at(5.0, -7.0)], stroke);
                painter.line_segment([at(3.2, 2.6), at(-5.0, -7.0)], stroke);
                for x in [-4.4, 4.4] {
                    painter.circle_stroke(at(x, 4.8), 2.4, stroke);
                }
            }
            Self::Length => {
                painter.line_segment([at(-6.0, 5.0), at(6.0, -5.0)], stroke);
                for (x, y) in [(-6.0, 5.0), (6.0, -5.0)] {
                    painter.circle_filled(at(x, y), 2.2, color);
                }
            }
            Self::Point => {
                painter.circle_stroke(center, 5.5, stroke);
                painter.circle_filled(center, 2.0, color);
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

impl Symbol for Panel {
    fn draw(&self, painter: &Painter, center: Pos2, color: Color32) {
        let stroke = icon_stroke(color);
        let at = |x: f32, y: f32| center + vec2(x, y);
        let line = |points: &[Pos2]| {
            painter.add(Shape::line(points.to_vec(), stroke));
        };
        match self {
            // A curve with its points, over a strip of colours.
            Self::Editor => {
                let curve = [at(-6.5, 2.0), at(-2.5, 0.5), at(1.0, -5.0), at(6.5, -6.0)];
                line(&curve);
                for p in curve {
                    painter.circle_filled(p, 1.6, color);
                }
                for (i, part) in [0.3, 0.55, 0.8, 1.0].into_iter().enumerate() {
                    let corner = at(-7.0 + 3.5 * i as f32, 4.2);
                    let strip = Rect::from_min_size(corner, vec2(3.5, 2.8));
                    painter.rect_filled(strip, 0.0, color.gamma_multiply(part));
                }
            }
            // A way with its key positions.
            Self::Fly => {
                line(&[at(-6.0, 6.0), at(-3.5, 0.0), at(2.0, 1.0), at(5.5, -5.5)]);
                for (x, y, r) in [(-6.0, 6.0, 2.0), (-3.5, 0.0, 1.6), (5.5, -5.5, 2.4)] {
                    painter.circle_filled(at(x, y), r, color);
                }
            }
            Self::Surface => {
                let [top, left, right, low] =
                    [at(0.0, -7.0), at(-7.0, 1.0), at(7.0, 1.0), at(0.0, 7.0)];
                line(&[top, left, low, right, top]);
                line(&[left, at(-0.6, -0.4), right]);
                line(&[top, at(-0.6, -0.4), low]);
            }
            Self::Measure => crate::mpr::icons::Icon::Measure.draw(painter, center, color),
            Self::Phases => crate::viewer::icons::Icon::Movie.draw(painter, center, color),
            // Outlines on images above each other.
            Self::Bodies => {
                for (y, r) in [(-5.0, 4.0), (0.0, 6.6), (5.0, 4.4)] {
                    let ring = (0..=20).map(|i| {
                        let a = i as f32 * std::f32::consts::TAU / 20.0;
                        at(r * a.cos(), y + r * 0.34 * a.sin())
                    });
                    line(&ring.collect::<Vec<_>>());
                }
            }
            // Two surfaces around each other before a background.
            Self::Appearance => {
                let back = Rect::from_center_size(center, vec2(14.0, 14.0));
                painter.rect_stroke(back, 2.0, stroke, StrokeKind::Middle);
                painter.circle_stroke(center, 4.8, stroke);
                painter.circle_filled(center, 2.2, color);
            }
            Self::Presets => {
                for (x, y) in [(-7.0, -7.0), (1.0, -7.0), (-7.0, 1.0), (1.0, 1.0)] {
                    let part = Rect::from_min_size(at(x, y), vec2(6.0, 6.0));
                    painter.rect_stroke(part, 1.0, stroke, StrokeKind::Middle);
                    painter.circle_filled(part.center(), 1.5, color);
                }
            }
            // A ball with its light at the upper left.
            Self::Shading => {
                painter.circle_filled(center, 7.0, color.gamma_multiply(0.45));
                painter.circle_filled(at(-1.2, -1.2), 5.0, color.gamma_multiply(0.6));
                painter.circle_filled(at(-2.4, -2.4), 2.4, color);
                painter.circle_stroke(center, 7.0, stroke);
            }
            Self::Crop => {
                let front = Rect::from_min_max(at(-7.0, -3.0), at(3.0, 7.0));
                painter.rect_stroke(front, 0.0, stroke, StrokeKind::Middle);
                line(&[at(-7.0, -3.0), at(-3.0, -7.0), at(7.0, -7.0), at(3.0, -3.0)]);
                line(&[at(7.0, -7.0), at(7.0, 3.0), at(3.0, 7.0)]);
            }
        }
    }
}
