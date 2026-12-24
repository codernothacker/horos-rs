//! Icons of the study list.

use crate::theme::{Symbol, icon_stroke};
use eframe::egui::{Color32, Painter, Pos2, Shape, vec2};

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
