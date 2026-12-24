//! Icons that the MPR window does not have.

use crate::theme::{Symbol, icon_stroke};
use eframe::egui::{Color32, Painter, Pos2, Shape, vec2};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Path,
    Automatic,
    Position,
    Measure,
}

impl Symbol for Icon {
    fn draw(&self, painter: &Painter, center: Pos2, color: Color32) {
        let stroke = icon_stroke(color);
        let at = |x: f32, y: f32| center + vec2(x, y);
        let line = |points: &[Pos2]| {
            painter.add(Shape::line(points.to_vec(), stroke));
        };
        let bend = [
            at(-6.0, 5.0),
            at(-3.5, 0.0),
            at(0.0, -1.0),
            at(3.5, -2.0),
            at(6.0, -5.5),
        ];
        match self {
            Self::Path => {
                line(&bend);
                for p in [bend[0], bend[2], bend[4]] {
                    painter.circle_filled(p, 2.4, color);
                }
            }
            Self::Automatic => {
                // Between the walls of a vessel.
                for side in [-3.5, 3.5] {
                    line(&bend.map(|p| p + vec2(side * 0.4, side)));
                }
                painter.extend(Shape::dashed_line(&bend, stroke, 2.0, 2.0));
            }
            Self::Position => {
                line(&[at(-7.0, 0.0), at(7.0, 0.0)]);
                line(&[at(0.0, -6.5), at(0.0, 6.5)]);
                painter.circle_filled(center, 2.6, color);
            }
            Self::Measure => {
                line(&[at(-7.0, 0.0), at(7.0, 0.0)]);
                for x in [-7.0, 7.0] {
                    line(&[at(x, -4.0), at(x, 4.0)]);
                }
            }
        }
    }
}
