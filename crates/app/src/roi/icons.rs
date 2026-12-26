//! Pictures of the ROI tools.

use crate::theme::{Symbol, icon_stroke};
use eframe::egui::{Align2, Color32, Painter, Pos2, Rect, Shape, Stroke, StrokeKind, vec2};
use viewer_roi_tools::Tool;

pub struct ToolIcon(pub Tool);

/// The mouse moves the image and its window.
pub struct NoTool;

pub struct Undo;
pub struct Redo;

/// The button that shows the tools.
pub struct Measure;

impl Symbol for NoTool {
    fn draw(&self, painter: &Painter, center: Pos2, color: Color32) {
        // Half dark, half light, as for the window of an image.
        painter.circle_stroke(center, 6.5, icon_stroke(color));
        let half = (0..=16).map(|i| {
            let a = std::f32::consts::PI * (i as f32 / 16.0 - 0.5);
            center + vec2(6.5 * a.cos(), 6.5 * a.sin())
        });
        painter.add(Shape::convex_polygon(half.collect(), color, Stroke::NONE));
    }
}

fn bent(painter: &Painter, center: Pos2, color: Color32, side: f32) {
    let at = |x: f32, y: f32| center + vec2(x * side, y);
    let arc = (0..=10).map(|i| {
        let a = (-150.0 + 18.0 * i as f32).to_radians();
        at(1.0 + 5.0 * a.cos(), 1.0 + 5.0 * a.sin())
    });
    painter.add(Shape::line(arc.collect(), icon_stroke(color)));
    let head = vec![at(-7.5, -4.0), at(-1.0, -5.0), at(-5.0, 1.5)];
    painter.add(Shape::convex_polygon(head, color, Stroke::NONE));
}

impl Symbol for Undo {
    fn draw(&self, painter: &Painter, center: Pos2, color: Color32) {
        bent(painter, center, color, 1.0);
    }
}

impl Symbol for Redo {
    fn draw(&self, painter: &Painter, center: Pos2, color: Color32) {
        bent(painter, center, color, -1.0);
    }
}

impl Symbol for Measure {
    fn draw(&self, painter: &Painter, center: Pos2, color: Color32) {
        let stroke = icon_stroke(color);
        let frame = Rect::from_center_size(center, vec2(16.0, 7.0));
        painter.rect_stroke(frame, 1.0, stroke, StrokeKind::Middle);
        for i in 1..4 {
            let x = frame.left() + 4.0 * i as f32;
            painter.vline(x, frame.top()..=(frame.top() + 3.5), stroke);
        }
    }
}

impl Symbol for ToolIcon {
    fn draw(&self, painter: &Painter, center: Pos2, color: Color32) {
        let stroke = icon_stroke(color);
        let at = |x: f32, y: f32| center + vec2(x, y);
        let line = |points: Vec<Pos2>| {
            painter.add(Shape::line(points, stroke));
        };
        let filled = |points: Vec<Pos2>| {
            painter.add(Shape::convex_polygon(points, color, Stroke::NONE));
        };
        let dots = |points: &[Pos2]| {
            for p in points {
                painter.circle_filled(*p, 1.8, color);
            }
        };
        let polygon = [
            at(-6.5, -1.0),
            at(-1.5, -6.0),
            at(6.0, -3.5),
            at(5.0, 5.0),
            at(-3.5, 5.5),
        ];
        match self.0 {
            Tool::Select => {
                filled(vec![at(-4.0, -7.0), at(5.5, 2.0), at(-4.0, 5.5)]);
                line(vec![at(0.0, 2.0), at(3.0, 7.5)]);
            }
            Tool::Length => {
                line(vec![at(-6.0, 5.0), at(6.0, -5.0)]);
                line(vec![at(-7.7, 3.0), at(-4.3, 7.0)]);
                line(vec![at(4.3, -7.0), at(7.7, -3.0)]);
            }
            Tool::Arrow => {
                line(vec![at(-6.5, 6.0), at(4.0, -4.0)]);
                filled(vec![at(7.0, -7.0), at(5.0, 0.5), at(-0.5, -5.0)]);
            }
            Tool::Angle => {
                line(vec![at(5.0, -6.5), at(-6.0, 5.5), at(7.0, 5.5)]);
                line(vec![at(-1.0, 0.3), at(1.2, 2.6), at(1.7, 5.5)]);
            }
            Tool::Cobb => {
                line(vec![at(-7.0, -6.0), at(6.0, -3.0)]);
                line(vec![at(-6.0, 6.0), at(7.0, 3.0)]);
                line(vec![at(-0.5, -4.0), at(0.5, -1.0)]);
                line(vec![at(0.2, 1.5), at(0.5, 4.0)]);
            }
            Tool::Axis => {
                let bone = [at(-3.5, -7.0), at(3.5, -7.0), at(4.0, 7.0), at(-4.0, 7.0)];
                painter.add(Shape::closed_line(bone.to_vec(), stroke));
                line(vec![at(0.0, -8.0), at(0.0, 8.0)]);
                line(vec![at(-7.5, 0.0), at(7.5, 0.0)]);
            }
            Tool::Perpendicular => {
                line(vec![at(-7.5, -5.5), at(7.5, -5.5)]);
                line(vec![at(-3.5, -5.5), at(-3.5, 6.0)]);
                line(vec![at(3.5, -5.5), at(3.5, 2.0)]);
            }
            Tool::Rect => {
                let rect = Rect::from_center_size(center, vec2(14.0, 10.0));
                painter.rect_stroke(rect, 0.0, stroke, StrokeKind::Middle);
            }
            Tool::Oval => {
                painter.add(eframe::egui::epaint::EllipseShape::stroke(
                    center,
                    vec2(7.5, 5.0),
                    stroke,
                ));
            }
            Tool::ClosedPolygon => {
                painter.add(Shape::closed_line(polygon.to_vec(), stroke));
                dots(&polygon);
            }
            Tool::OpenPolygon => {
                let points = [at(-7.0, 4.5), at(-3.0, -4.0), at(2.0, 3.0), at(7.0, -4.5)];
                line(points.to_vec());
                dots(&points);
            }
            Tool::Pencil => {
                line(vec![
                    at(-4.5, 1.5),
                    at(3.0, -6.0),
                    at(6.0, -3.0),
                    at(-1.5, 4.5),
                ]);
                filled(vec![at(-4.5, 1.5), at(-1.5, 4.5), at(-7.0, 7.0)]);
            }
            Tool::Point => {
                painter.circle_stroke(center, 5.0, stroke);
                painter.circle_filled(center, 1.8, color);
            }
            Tool::Text => {
                let font = crate::theme::font(15.0);
                painter.text(center, Align2::CENTER_CENTER, "T", font, color);
            }
            Tool::Brush => {
                line(vec![at(7.0, -7.0), at(0.5, 0.5)]);
                painter.circle_filled(at(-2.5, 3.5), 4.0, color);
            }
            Tool::Eraser => {
                let block = vec![at(-7.0, 2.0), at(0.5, -6.0), at(6.0, -1.0), at(-1.5, 7.0)];
                painter.add(Shape::closed_line(block, stroke));
                line(vec![at(-3.5, -1.5), at(2.0, 3.5)]);
            }
            Tool::Repulsor => {
                // A line that gives way to a disc.
                painter.circle_filled(at(-2.5, 0.0), 3.6, color);
                line(vec![
                    at(1.5, -7.5),
                    at(2.0, -5.5),
                    at(5.0, -3.5),
                    at(6.5, 0.0),
                    at(5.0, 3.5),
                    at(2.0, 5.5),
                    at(1.5, 7.5),
                ]);
            }
        }
    }
}
