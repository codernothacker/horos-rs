//! Icons that the MPR window does not have.

use super::curve::Layout;
use crate::theme::{Symbol, icon_stroke};
use eframe::egui::{Color32, Painter, Pos2, Rect, Shape, StrokeKind, vec2};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Path,
    Automatic,
    Position,
    Measure,
    Layout(Layout),
    CurvedAxis,
    /// A path in a file.
    File,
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
            Self::CurvedAxis => {
                line(&[at(-7.5, 0.0), at(7.5, 0.0)]);
                for x in [-3.0, 0.5, 4.0] {
                    line(&[at(x, -6.0), at(x, 6.0)]);
                }
            }
            Self::File => {
                let page = Rect::from_center_size(center, vec2(12.0, 15.0));
                painter.rect_stroke(page, 1.5, stroke, StrokeKind::Middle);
                line(&bend.map(|p| center + (p - center) * 0.6));
            }
            Self::Layout(layout) => {
                let frame = Rect::from_center_size(center, vec2(15.0, 13.0));
                painter.rect_stroke(frame, 1.0, stroke, StrokeKind::Middle);
                let halves = |x: f32| line(&[at(x, -6.5), at(x, 6.5)]);
                let level = |from: f32, to: f32| line(&[at(from, 0.0), at(to, 0.0)]);
                // A wave for the curved view.
                let wave = |from: f32, to: f32, y: f32| {
                    let points = (0..=8).map(|i| {
                        let part = i as f32 / 8.0;
                        let up = (part * std::f32::consts::TAU).sin() * 1.4;
                        at(from + (to - from) * part, y + up)
                    });
                    line(&points.collect::<Vec<_>>());
                };
                match layout {
                    Layout::All => {
                        halves(0.0);
                        level(-7.5, 7.5);
                        wave(1.5, 6.0, 3.2);
                    }
                    Layout::Horizontal => {
                        level(-7.5, 7.5);
                        wave(-5.5, 5.5, 3.2);
                    }
                    Layout::Vertical => {
                        halves(0.0);
                        level(-7.5, 0.0);
                        let up = (0..=8).map(|i| {
                            let part = i as f32 / 8.0;
                            let aside = (part * std::f32::consts::TAU).sin() * 1.4;
                            at(3.8 + aside, -4.8 + 9.6 * part)
                        });
                        line(&up.collect::<Vec<_>>());
                    }
                    Layout::Planes => {
                        halves(0.0);
                        level(-7.5, 0.0);
                    }
                    Layout::Curved => wave(-5.0, 5.0, 0.0),
                }
            }
        }
    }
}
