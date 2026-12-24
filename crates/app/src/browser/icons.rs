//! Icons of the study list.

use crate::theme::{Symbol, icon_stroke};
use eframe::egui::{Color32, Painter, Pos2, Shape, Stroke, vec2};

pub struct Folder;

impl Symbol for Folder {
    fn draw(&self, painter: &Painter, center: Pos2, color: Color32) {
        let outline = [
            (-7.5, -5.5),
            (-2.5, -5.5),
            (-1.0, -3.5),
            (7.5, -3.5),
            (7.5, 6.0),
            (-7.5, 6.0),
        ];
        let points = outline.map(|(x, y)| center + vec2(x, y));
        painter.add(Shape::closed_line(points.to_vec(), icon_stroke(color)));
    }
}

/// Three lines, each shorter than the one above.
pub struct Funnel;

impl Symbol for Funnel {
    fn draw(&self, painter: &Painter, center: Pos2, color: Color32) {
        for (half, y) in [(7.0, -4.5), (4.5, 0.0), (2.0, 4.5)] {
            let at = center + vec2(0.0, y);
            let ends = [at - vec2(half, 0.0), at + vec2(half, 0.0)];
            painter.line_segment(ends, icon_stroke(color));
        }
    }
}

pub struct More;

impl Symbol for More {
    fn draw(&self, painter: &Painter, center: Pos2, color: Color32) {
        for x in [-5.5, 0.0, 5.5] {
            painter.circle_filled(center + vec2(x, 0.0), 1.6, color);
        }
    }
}

/// Small, for the end of a cell.
pub struct Lock;

impl Symbol for Lock {
    fn draw(&self, painter: &Painter, center: Pos2, color: Color32) {
        let body = eframe::egui::Rect::from_center_size(center + vec2(0.0, 2.0), vec2(8.0, 6.0));
        painter.rect_filled(body, 1.0, color);
        let arch = [
            (-2.5, -1.0),
            (-2.5, -3.5),
            (-1.2, -5.0),
            (1.2, -5.0),
            (2.5, -3.5),
            (2.5, -1.0),
        ];
        let points = arch.map(|(x, y)| center + vec2(x, y));
        painter.add(Shape::line(points.to_vec(), Stroke::new(1.2, color)));
    }
}

/// Small, an exclamation mark in a triangle.
pub struct Attention;

impl Symbol for Attention {
    fn draw(&self, painter: &Painter, center: Pos2, color: Color32) {
        let points = [(0.0, -5.5), (6.0, 5.0), (-6.0, 5.0)].map(|(x, y)| center + vec2(x, y));
        let line = Stroke::new(1.2, color);
        painter.add(Shape::closed_line(points.to_vec(), line));
        let ends = [center + vec2(0.0, -2.0), center + vec2(0.0, 1.6)];
        painter.line_segment(ends, line);
        painter.circle_filled(center + vec2(0.0, 3.4), 0.7, color);
    }
}

pub struct SmallClose;

impl Symbol for SmallClose {
    fn draw(&self, painter: &Painter, center: Pos2, color: Color32) {
        let stroke = Stroke::new(1.2, color);
        for d in [vec2(3.0, 3.0), vec2(3.0, -3.0)] {
            painter.line_segment([center - d, center + d], stroke);
        }
    }
}
